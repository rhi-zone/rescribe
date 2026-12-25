# ansi-fmt review

Paths are relative to crates/formats/ansi-fmt/. "Confirmed" means by reading the code; nothing was run except pandoc.
Specs consulted: the OSC 8 gist and the first half of xterm's ctlseqs, both through a summarizing fetch. ECMA-48 section
references are from memory.

## Must fix

1. **StreamingParser buffers without bound.** src/scan.rs:291-317, 109-114, 183-195, 162-164; src/batch.rs:66-83.
   Nothing caps `unfinished`. Four ways to grow it:
   - Control string: `ESC ]` (or `ESC P`, `ESC X`, `ESC ^`, `ESC _`) followed by any amount of ordinary text. Line
     endings are accepted inside the string (0x08-0x0d, line 311), so one stray `ESC ]` in a log holds back everything
     until the next ESC, BEL (OSC only) or other excluded control, or `finish()`. No event is delivered meanwhile. At
     `finish()` it is declared unterminated and re-read as text.
   - CSI: `ESC [` followed by endless digits, `;` or intermediates.
   - `ESC` followed by endless spaces or other intermediates (0x20-0x2f).
   - Plain text with no control character: one huge line is one Text event. Not an attack, but the format doesn't
     require it; a text run can be delivered in pieces.
   The work stays linear (`examined` avoids rescanning); the problem is memory and latency. The module doc
   (batch.rs:3) states the design but not that it is unbounded.
   A fix must be deterministic by byte count and live in `Scanner`, or the APIs and chunk sizes will disagree. A cap
   suits CSI, ESC and OSC (the OSC 8 document says VTE and iTerm2 limit a URI to 2083 bytes). Legitimate DCS strings
   (sixel) can be megabytes, so DCS needs either a much larger or configurable cap, or start/data/end events.

2. **C1 controls pass as text, so escape injection is still possible.** src/rescribe/write.rs:575 (`control_picture`),
   :584 (`percent_encode_controls`); src/scan.rs:340; src/parse.rs:19 (`strip_ansi`).
   All three only know ASCII controls. IR text `U+009B` + `2J` is emitted as bytes C2 9B 32 4A with no warning, and
   U+009C in a URL is emitted unencoded. A terminal that decodes UTF-8 before recognizing C1 treats these as CSI and
   ST (xterm is believed to; not tested here). `text_cannot_inject_escapes` only covers ESC. `strip_ansi` promises to
   remove "every escape sequence and control character" and leaves U+0080-U+009F; ast.rs:81 makes the same false
   promise for Text. Pandoc has the same hole. Keeping U+0080-9F in the parser's text is defensible, but the docs must
   say so and the rescribe writer and `strip_ansi` must handle them.

3. **Footnote labels are dropped.** src/rescribe/write.rs:216 against :344.
   `block()` has no FOOTNOTE_DEF arm. A definition with paragraph children, which is what djot-fmt's reader produces
   (its rescribe/read.rs:285), takes the "any child is a block" arm: the text is written without `[label]`, so the
   reference `[1]` points at nothing. The warning says "written as its content", not that the label is gone.

4. **Paragraphs inside a table cell run together.** src/rescribe/write.rs:192 and :348.
   A cell with paragraphs `one` and `two` is written `onetwo`, without a warning. The same happens to any paragraphs
   reached through `inline()`. Colspan and rowspan are ignored without a warning too.

5. **Background color on erases is lost silently.** src/rescribe/read.rs:75-76 and :96-103.
   `ESC[44m ESC[K ESC[0m` is the usual way to paint a full-width colored line: terminals erase with the current
   background. The reader drops SetStyle because "its effect is on the style of the text after it"; that is false for
   ED and EL. The IR holds a bare erase-line, the writer emits `ESC[0K` in the default color, and no warning is
   raised, because the style was reset before the end (:38 only checks what is left over). Record the style on the
   raw node, or warn.

## Links: OSC 8 instead of "label (url)"

src/rescribe/write.rs:369-402; fixtures/writers/ansi/link/expected.json.

OSC 8 is a sound default. Pandoc 3.7's ansi writer does the same, the link survives a round trip (the old form came back
as plain text), and the specification says conforming terminals without support ignore the sequence and show the label.
The costs:
- Where OSC 8 isn't supported the reader sees "Example" and the URL is nowhere. The old output always showed it. There
  is no warning and no switch. The specification says support can't be detected, so the crate can't choose on its own.
- The specification lists terminals that misbehave: VTE up to 0.46.2 and 0.48.1, Windows Terminal up to 0.9, Emacs's
  built-in terminal, and screen with very long URLs.
- Text passed through `strip_ansi` loses the URL.
Options, for the user to decide: keep OSC 8 and document the loss; add a writer option for visible URLs (`EmitOptions`
in rescribe-core has no suitable field, so this reaches outside the crate); or write both, which keeps the URL visible
everywhere but adds text to every round trip. The fixture change follows from the decision; it isn't bent to the parser.

Independent of that choice:
- **URLs aren't valid OSC 8.** The specification limits params and URI to bytes 32-126 and calls anything else
  undefined. `percent_encode_controls` passes `http://a.b/é` through as raw UTF-8. Encode all non-ASCII. (Pandoc
  doesn't either.)
- New links end with BEL (:373); the specification encourages ST. BEL is widely accepted; this is a preference.

## Should fix

6. A link without text, `ESC]8;;http://x BEL ESC]8;; BEL`, disappears from the IR without a warning.
   src/rescribe/read.rs:151-158 drops the taken link when `link_text` is empty.
7. Paragraph and heading properties (alignment, for example) are ignored without a warning; only spans check theirs.
   src/rescribe/write.rs:143-163.
8. `AstBuilder::advance` builds the tree from `Event` values (src/parse.rs:48-53, `AnsiNode::from_event`), which
   CLAUDE.md forbids. The AST is a flat 1:1 image of the events, so the practical cost is a move per node, but the rule
   has no exception for that.
9. A C0 control inside a CSI ends it: `ESC[1 LF m` gives raw `ESC[1`, a newline, and a visible `m`. Terminals in the
   VT100 line execute the control and carry on with the sequence (from memory, not checked in ctlseqs). Bytes are kept
   and a diagnostic is raised, but `m` becomes text. src/scan.rs:209-212.
10. `StyleState::observe` (src/style.rs:336) follows ESC 7/8, RIS and DECSTR, but not `CSI ? 1048 h/l` and
    `? 1049 h/l`, which ctlseqs defines as saving and restoring the cursor as in DECSC/DECRC, nor XTPUSHSGR/XTPOPSGR
    (`CSI # {`, `CSI # }`). After `ESC[1m ESC[?1049h ESC[0m ESC[?1049l x`, `x` is reported plain.

## Fixtures

- The five bg-* changes are right: `style:bg_color` is rescribe-std's constant; the old key was not.
- The new reader fixtures assert real structure. `adv-unterminated-osc` and `adv-interrupted-csi` fix this parser's
  recovery policy as if it were the format's; the specifications don't define it, so another implementation couldn't
  derive the answer. fixtures should say it is a policy.
- Missing: an unterminated string followed by more lines, U+009B in text, an erase under a background color, an empty
  link. COVERAGE.md is honest about its three open boxes (dotted/dashed underline, SOS/PM/APC, invalid UTF-8), which
  means the suite isn't complete.
- Writer fixtures are weak: strong, emphasis, underline, strikeout and code-inline assert only the bare word, so they
  pass with no SGR at all (predates this change). None covers tables, footnotes or escape injection.

## What is good

One scanner serves all the reader APIs, follows the ECMA-48 byte classes, resumes without rescanning, and keeps
every byte. The rescribe module goes through the AST and `emit`, which fixes the hand-written escapes the old one had.

## Verdict: commit after fixes

Items 1-5. The scanner and AST are a real parser and don't need rewriting; the problems are a missing bound, C1 handling,
and losses in the rescribe module. The link fallback needs the user's decision.
