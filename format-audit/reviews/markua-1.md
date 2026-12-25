# Review: markua

Read against the Markua 0.30 specification (markua.com, fetched 2026-12-25). Section numbers are the spec's. Nothing was
executed except pandoc; every finding is from tracing the code unless marked unconfirmed. Paths are relative to
`crates/formats/markua/src/`.

## The four replaced fixtures: the author is right

- `footnote-ref`: `^[text]` occurs nowhere in the spec. 11.20.1 defines `[^tag]` plus `[^tag]: ...`.
- `index-term`: `i[term]` occurs nowhere. 11.25 defines `word{i: "entry"}`.
- `math-inline`: `$...$` is not Markua. 11.14.6.1 defines `` `...`$ `` and `` `...`@ ``.
- `oracle`: used all three; same replacements.

None bends to the parser. The new expectations assert more than the old ones, two of which only checked for a paragraph.

## Writer: output that reads back as something else

1. **A line break at the end of a block or of emphasis becomes the text `&#10;`.** writer.rs:1152-1158 (`take`) and
   1217-1218 (`settle`). `[Text "foo", LineBreak{backslash: true}]` leaves `foo\` + newline; `take` sees trailing
   whitespace and turns the newline into a reference, giving `foo\&#10;`. That reads as an escaped `&` followed by
   `#10;`, so the reader sees `foo&#10;`. Same for `Emphasis[foo, LineBreak]`. The parser never produces this tree, so
   round trips can't find it, but the rescribe writer does (rescribe/write.rs:557 always sets `backslash: true`): any
   `<p>foo<br></p>` or `<em>foo<br></em>` from HTML.
2. **A line break in a table cell, ATX heading or term leaves a literal backslash.** writer.rs:185, 742, 755 replace the
   newline with a space after the marker was written: `foo\` newline `bar` becomes `foo\ bar`, which reads as the text
   `foo\ bar`. With `backslash: false` the break vanishes. No warning either way. `<td>a<br>b</td>` triggers it.
3. **Adjacent text nodes join into markup.** writer.rs:1298, 1299-1304, 1307 look ahead only within one `text()` call.
   `Text "&"` + `Text "amp;"` is written `&amp;` and reads as `&`; `Text ".."` + `Text "."` becomes an ellipsis;
   `Text ":a"` + `Text ":"` becomes an emoji. Only hyphens are handled across calls. This crate's own reader makes
   adjacent text nodes (rescribe/read.rs:340, 396-402), and the rescribe writer does not merge them.
4. **A paragraph starting with an HTML comment loses its text.** `guard` (writer.rs:792) doesn't check
   `scan::html_block`. `[Html "<!-- c -->", Text " b"]` is written `<!-- c --> b`, which reads as one HtmlBlock, and
   Markua drops HTML from its output. `starts_block`, used for the other lines, does check.
5. **A paragraph holding only a blank becomes a horizontal rule.** `guard` checks thematic breaks only for `-`
   (writer.rs:808). `Paragraph[Blank{5}]` is written `_____`.
6. **Adjacent underlines turn into italics.** `Leaf::open` (writer.rs:1430-1432) swaps `_` and `*` to keep neighbors
   apart without looking at `italicize-underlines`; `close` does look. With the setting `false`,
   `Underline a, Underline b` is written `_a_*b*`, and `Emphasis a, Emphasis b` is written `*a*_b_`: the second changes
   meaning. The rescribe writer sets that option whenever a document has an underline.
7. **Emphasis after a character that is neither alphanumeric, punctuation nor space doesn't open.** writer.rs:1232-1234
   encodes the character before only if `is_alphanumeric`, but `flanking` fails for the others too. An emoji ending in
   U+FE0F followed by `Strong["(b)"]`, or NFD `e` + U+0301 followed by it, is written `X**(b)**` and reads as literal
   asterisks.
8. **Emphasis starting with a soft break is lost.** `line_break` (writer.rs:1367) discards the result of `settle`.
   `Emphasis[SoftBreak, Text "foo"]` is written `*` newline `foo*`; a `*` before whitespace can't open.
9. Rarer:
   - `Text "a "` + `AttributeList` is written `a {x: y}` and reads as text. Reachable by parsing `a&#32;{x: y}`.
   - A shortcut `Reference` + `AttributeList` is written `[a]{x: y}` and reads as a span, not a link (writer.rs:1246
     separates only before `[`).
   - `_` is left unescaped between two alphanumerics (writer.rs:1291), but circled letters such as U+24B6 are both
     alphanumeric and punctuation, so with one on each side of `_a_` the text reads as emphasis.

## Parser against the specification

10. **The spec's own `only` example fails.** 10.2: `This applies [to both formats]{only: book, course}.`
    `attributes` (scan.rs:138-145) takes `course` for a key, finds no colon and rejects the whole list. The result is a
    reference to `to both formats` and the visible text `{only: book, course}`, with no diagnostic.
11. **Hints of several lines are split.** 9.8: a hint spans lines that each start with `%`, "similar to" blockquotes.
    block.rs:623-639 makes one `Hint` per line, with empty ones for `%` alone, so paragraphs in a hint and markup across
    its lines are lost. Written answers (9.7) work the same way with `!`, but there the lines can also be separate
    fill-in answers, so that needs a decision.
12. **Settings after a byte order mark are not recognized.** block.rs:596 compares the whole line, BOM included, with
    `{`. The settings become a paragraph and have no effect.
13. **Super- and subscripts starting with punctuation are text after a letter or digit.** They use emphasis flanking
    (inline.rs:353), so `10^-3^`, `Na^+^` and `x^(n+1)^` stay literal, without a diagnostic. 11.23 says only "surround it
    with carets" and has no flanking rule; pandoc's Markdown reads all three as superscript.
14. **`adv-malformed-attributes` asserts what the spec rules out.** 3.2.1: a line that starts with `{` and ends with `}`
    is assumed to be an attribute list and is not output; a malformed one is ignored with an error. The new fixture
    expects `{a: b, c}` as visible paragraph text. Keeping it raw with a warning, as for detached lists, would satisfy
    both the spec and losslessness.

## `rescribe` module

15. **Attributes are dropped silently when nothing precedes them.** read.rs:486-488 (`attach`) returns if there is no
    previous node. `*{i: "x"}foo*` reaches it, since the parser accepts a list after `*`. No warning.
16. **Settings.** Three problems:
    - With several blocks the first value wins in the metadata (read.rs:298); 4.5 says the last must win, and the parser
      itself does that for its own options (inline.rs:24).
    - `settings_entries` (ast.rs:587) splits JSON by line, so the example in 4.5 yields `figure-classes` = `[`. Its
      comment mentions array elements but not this.
    - The one-line form `{title: X}` at the start (3.2.1, item 3) never reaches the metadata.
17. **Metadata is ignored without a warning if the document has a settings block** (write.rs:30-32), so an added or
    changed title is lost.
18. **Attributes move to the wrong block.** write.rs:221-228 emits the list, then the block. For an empty paragraph with
    an id, or an empty `div` without a class, nothing follows, so the list attaches to the next block. For a `div` with
    several children it lands on the first.
19. **Losses without a warning.** `KNOWN` (write.rs:80) applies to every kind, so `id` or `classes` on a list item or
    table cell passes the check but is never written. Properties of table rows, terms and definitions are not checked.
    A plain `div` is unwrapped, and a `raw_block` of another format becomes a code block (write.rs:306); the inline
    equivalent warns.
20. **Math figures are read as code.** 11.14.6.2: `` ```$ `` is a LaTeX figure. The writer maps `math_block` to it, but
    the reader (read.rs:180-199) returns `code_block` with language `$`, so other formats get a code listing. Not listed
    under "Not covered yet" in COVERAGE.md.

## Structure

- **`parse()` builds the tree from events**, which CLAUDE.md forbids: `TreeBuilder` in parse.rs is a `Sink` of
  `MarkuaEvent`, and `Frame` stores the start event to match on again at the end.
- Otherwise it is a real parser: a container stack and one open leaf per line, a delimiter stack for inlines. `events()`
  and `StreamingParser` drive it line by line and hold the open leaf and the container stack, which the format needs.
  Block starts and inline constructs are shared by reader and writer through scan.rs. I found no parsing of Markua in
  the `rescribe` module outside calls into the crate.
- `Queue::push` (events.rs:306) finds the text to borrow by assuming it is centered in its span and comparing bytes. It
  is safe, but the text has already been copied into `Content`, so it saves no copying during parsing.
- Weak fixtures: `oracle` asserts one heading; `endnote` asserts none of the note's text. COVERAGE.md admits the first.

## Verdict

Commit after fixes. The parser is sound and the fixture replacements are right. Before committing: 1-8 (wrong output, mostly for
ordinary documents from other formats), 10, 12, 14, 15, 16 and 18. Items 11 and 13 need a decision on how to read the
spec. The event-built tree is a rule violation, not a bug.
