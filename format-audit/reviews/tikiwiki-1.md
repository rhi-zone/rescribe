# tikiwiki review

Reference: Tiki master (`lib/core/WikiParser/PluginMatcher.php`, `PluginMatcherMatch.php`, `ParsableWiki.php`,
`lib/parser/parserlib.php`), spot-checked against branches 21.x, 24.x and 27.x. Copies are in `tiki-ref/`.
The crate was read, not run. "Tiki" below is what that source does, by reading; PluginMatcher's matching rule was also
ported to `tiki-ref/scripts/m.pl` (without its pass limit) and compared on 100,000 random inputs.

## 1. The limit of 16 misreads valid markup (scan.rs:90, 98-103)

`Missing` maps a closer to the position after which it is known not to occur. Up to 16 entries that is exact. With 16
entries, `contains` returns true for every closer *not* in the list, without looking for it. So after 16 different
unclosed openers, constructs that are properly closed are read as text:

    {A()} {B()} {C()} ... {P()}          16 names, none closed
    ~np~__x__~/np~                       becomes bold x between literal ~np~ and ~/np~
    a {FADE(label="y")}b{FADE}           becomes text; its body is parsed as wiki markup

- Affected: inline plugins including inline {CODE()}, {SUP()}, {SUB()} and {FOOTNOTE()}, and ~np~ ~pp~ ~pre~ ~tc~ ~hc~
  (block.rs:430 for block ~pp~/~pre~). ~tc~ comments become visible text. Block {CODE()}, QUOTE, DIV, CENTER and BOX
  don't consult `Missing`.
- Silent: `Found::Nothing(1)` at scan.rs:289 gives no diagnostic, although each of the 16 before it did.
- The harness can't see it: the misread tree is written escaped and round-trips.
- `scan_closed` (scan.rs:331) has the same limit for each title bar, definition line and {SUP}/{SUB} body.

Can a real document get there? It needs 16 different names, so repeating one is harmless. Nothing in Tiki discourages
it: an unclosed opener displays literally, so authors have no reason to escape one. Plausible cases are a page that
lists plugins by their opening tags, and notation such as {P(A)} {F(X)}, which has the exact form of a tag. I found no
actual page: in the rendered text of the archived doc.tiki.org pages Wiki-Plugins, PluginList and PluginCode at most 1
name had no closer (rendered text hides whether the source escaped it). Rare, then, but wrong and silent when it happens.
Tiki has no counterpart: its `wikiplugin_maximum_passes` (500) counts attempted plugin bodies, and an opener with no
closer costs none.

### Designs without the limit

A. Smallest change, same matching rule (first closer wins). At the first missing closer, go once over the text already
held (from that opener to the end) and record the last position of each `{NAME}` and `~/xx~`. An opener is then text
exactly when its closer's last position is before its body. `Missing` becomes a map from closer to last position. All
later openers are decided on sight, so there is one reread for closers instead of up to 16, and time is linear. The map
has one entry per different closer in text that is held anyway. `scan_closed` needs the same over its own range.

B. Tiki's rule, which also fixes finding 2. PluginMatcher accepts a closer only if everything opened in the body is
closed in it. That equals one stack: push an opener; a closer pops if it matches the top and is ignored otherwise; what
is left at the end of the input is text, and pairs matched above it stay matched. The port and the stack agreed on all
100,000 inputs; first-closer differed on 19,420 (inputs dense in tags, so not a real-world rate). One pass finds all
pairs, then the text is read once with the pairs known. ~np~ has to be resolved first, as Tiki does. An unclosed
verbatim opener costs one rescan per kind, and there are five kinds, so the bound comes from the grammar.
Cost: under Tiki's rule an unclosed {DIV()} is text too, so a container can't be streamed until its closer is seen.
Streaming containers early and matching Tiki exclude each other; that choice is the user's. A leaves it as it is.

## 2. Plugins close at the first {NAME}, not the matching one (scan.rs:69, 293)

`{FADE()}a {FADE()}b{FADE} c{FADE}`: Tiki nests them. The crate ends the plugin after `b` and leaves ` c{FADE}` as text.
Same for SUP, SUB, FOOTNOTE and CODE. The comments at inline.rs:556 and rescribe/read.rs:330 state the wrong rule as a
fact. A closer inside ~np~ also counts: `{CODE()}~np~{CODE}~/np~ x{CODE}` ends early, while Tiki takes ~np~ out first.

## 3. A plugin tag that spans lines is not recognized (scan.rs:176, called with `end` = end of line)

    {CODE(colors="php"
     caption="x")}
    __init__
    {CODE}

Tiki looks for the `}` across line breaks (`findArguments`). Here the tag is text and the code body is parsed, so
`__init__` becomes bold. Same for `{img src="a.png"⏎ width="3"}`. No diagnostic. The writer builds on the same
assumption: "A plugin tag has to stay on one line" (syntax.rs, format_params) and writer.rs:836 replace line breaks in
arguments with spaces.

## 4. Unclosed {CODE()}, QUOTE, DIV, CENTER and BOX swallow the rest of the document (block.rs:369-377, 385-392)

In Tiki all of them are text when not closed, like any plugin, and what follows is parsed normally. Here a stray
`{CODE()}` turns everything after it into one code block. There is a diagnostic, but the crate's own rule ("read as text")
applies to every other plugin. pandoc also reads it as text. Two fixtures fix the deviation in place:
- `adv-unclosed-code` (older, unchanged) expects a code_block.
- `adv-crossed-containers` (new) expects `{QUOTE()}{DIV()}a{QUOTE}` to be a quote with a div. In Tiki the unclosed DIV
  makes the QUOTE incomplete, and both are text. This expectation follows the parser, not the reference.

## 5. Tables (block.rs:444, 938)

- A blank line ends the table: `||a|b⏎⏎c|d||` is read as text. In Tiki's default `new` syntax the table runs to the next
  `||` across blank lines and the blank row is skipped (21.x to master). pandoc reads it as the crate does.
- `text ||a|b||` is not a table because `||` must start the line; Tiki accepts it anywhere.
- `\|` (a literal pipe in a cell) is not handled. Only in master among the versions checked.

## 6. A blank line splits a list (block.rs:557-566)

`# a⏎⏎# b` gives two lists, so the second is numbered from 1 again. Tiki 27.x and master keep the list open over blank
lines; 21.x and 24.x close it, as pandoc does. The crate should say which version it follows.

## 7. parse() is built from Event values (parse.rs:190)

`TreeBuilder` implements `Sink` and builds every node from an `Event`. CLAUDE.md rules this out: parse() is to build the
tree directly.

## 8. Losses without a warning

- writer.rs:183: a code block whose content contains `{CODE}` is written as ~pp~; its parameters, language included, are
  dropped, and `rescribe::emit` reports nothing.
- writer.rs:830: a plugin body that contains its own `{NAME}` is written as is and reads back cut short.
- rescribe/read.rs:331: diagnostics from parsing a footnote body are discarded.

## 9. Smaller points

- StreamingParser memory: `Repairs.ends` (batch.rs:46) gets an entry per invalid UTF-8 sequence and is never trimmed, so
  it grows with malformed input. Only BatchParser uses spans; the streaming parser doesn't need it.
- Plugin names: `_` is accepted (syntax.rs:179), Tiki allows only letters and digits, so `{A_B()}x{A_B}` is text there.
  `{img(src="a.png")}` is a plugin in Tiki and text here (scan.rs:182).
- `a-+b+-` is monospace here (inline.rs:435); Tiki requires a blank or line start before `-+`.

## Fixtures

The other changed expectations are justified: `,,x,,` is not in Tiki's parser, `^x^` is a box, `||a||⏎||b||` is two
tables, there is no header syntax. List items holding paragraphs, and `link` for `wikilink`, are IR choices. Missing:
nested same-name plugins, a tag over several lines, a blank line in a table, more than 16 unclosed names.

No parsing or emitting of format bytes inside the `rescribe` module: it calls `crate::parse` and `emit`.

## Verdict: commit after fixes

The structure is sound: one block state machine, an inline delimiter stack, shared by the three readers. The errors are in
how plugins are matched, which is confined to scan.rs and its callers. Fix 1 to 4 before the commit; 2 and 4 need the
decision under design B. 5 to 8 can follow.
