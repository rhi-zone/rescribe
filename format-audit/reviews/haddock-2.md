# haddock, second review

By reading; I ran no cargo command. `out-r6/haddock/test.log` (21:52) is newer than the last source edit (21:50), so it
describes this code: **3 tests fail** (`losses_are_reported`, `round_trip_and_writers_agree`,
`unwritable_markup_keeps_its_text`). A and B below are their causes. Each test stops at its first failing case, so later
cases in them are unchecked. How Haddock reads an output was checked with pandoc 3.7.0.2. Paths are relative to
`crates/formats/haddock-fmt/`.

## The first review's findings

| # | Cause fixed? | Would a test or fixture catch it coming back? |
|---|---|---|
| 1 `link` fixture | Yes: expects `code` with `haddock:module` | Yes, the fixture |
| 2 `[` before a link | Yes: `src/emitter.rs:917-946` | Yes: `text_is_escaped` (links, module links, images, list items, emphasis), `brackets_are_not_escaped_needlessly`. The fixture `link-after-escaped-bracket` covers the reader |
| 3 `\|` in a spanning cell | Yes: `src/table.rs:315-333` | Yes: `text_is_escaped` with `x \| y` and `\|\|\|\|\|\| ++`. The fixture `table-cell-pipe` covers the reader |
| 4 math in containers | **Not if the container opens its paragraph, see A.** Otherwise yes, with a warning | Yes: two tests, both failing now |
| 5 silent losses | Yes for everything it listed: metadata, resources, properties per kind, `id` as an anchor, table sections, blocks in cells, sole code, adjacent lists. Others remain, see C to E | Yes for most: `losses_are_reported` (failing now because of A), `metadata_and_resources_are_reported`, `ids_become_anchors`. Not for blocks in cells |
| 6 `e2e-module` | Yes: a paragraph separates heading and list; `lib.rs` lists the departure | Not applicable |
| 7 IR spans | Yes: `term_span`, texts split by line | Yes: `spans_cover_their_construct` |
| 8 `Writer` holds `@` blocks | Yes: `src/emitter.rs:221-225` | Yes: `writer_passes_on_long_code_blocks` |
| 9 features | Yes: they gate modules, exports and trait impls. I saw no missing dependency, but found no log of a build with single features | No. Compile each feature alone once with `--no-default-features` |
| 10 version | Yes, in `lib.rs` | Not applicable |
| 11 diagnostics | Yes: `finish_with_diagnostics`, `EventIter::diagnostics` | Yes: `diagnostics_are_those_of_parse` |
| 12 `path-*` | Yes: 72 KB paragraph, 300 definitions | Not applicable |

## Must fix

**A. The first container of a paragraph isn't recorded as open.** `src/emitter.rs:780-791`.
`start_delimited` sets `open.emphasis` (or `strong`, `code`) and then calls `ensure_paragraph`. For a pending paragraph that
runs `start_passage`, which resets `open`. Until the container closes, everything that asks "am I inside emphasis?" gets the
wrong answer. With the container first in a paragraph or list item:
- Emphasis around a link to `http://e.com/a`, Markdown's `*[label](http://e.com/a)*`, is written
  `/[label](http://e.com/a)/`. The slashes should be escaped. Haddock reads emphasis of `[label](http:`, then text; the link
  is gone. A bare URL in emphasis breaks the same way.
- Emphasis in emphasis becomes `//x//`, which has literal slashes, instead of dropping the inner one with a warning.
- Math `a/b` in emphasis is finding 4 again, unwarned. That is the case that fails in two tests.
- A `\n` in the text of a leading `Strong` or `Emphasis` is written as a line break, so the markup isn't recognized.

Fix: call `ensure_paragraph` before touching `open`. Add emphasis around a link with an `http://` URL, and nested emphasis, both
first in a paragraph, to the tests: no current case covers them.

**B. Identifiers turn into text after another identifier.** `src/emitter.rs:535`.
`in_name` is read before the held `tail` is written and before a pending paragraph starts, so it is stale:
- `'a' 'b'` and `'DbModule'/'DbUnitId'`: the one-character text between them is still held, and the second identifier is
  written as plain `b`. This is what fails in `round_trip_and_writers_agree`.
- `* 'a'` followed by `* 'b'`, or two paragraphs: `end_passage` doesn't clear `in_name`, so an identifier that starts a
  paragraph is lost if the previous paragraph ended in one. Lists of identifiers are common in Haddock.

There is a warning, but it is wrong: Haddock can express these. Fix: call `ensure_paragraph` first, and count a held `tail` as
continuing the name only if it is a character that would (alphanumeric, `_`, `.`, `#`; a quote gets escaped). Add the
two-item list as a case.

## Should fix

**C. Spans that no other cell makes visible are lost without a warning, and cost memory.** `src/table.rs:235-287`.
In Haddock a column exists only where some cell has a border. Two rows with one `colspan=2` cell each are drawn as one
column and read back with colspan 1 (pandoc agrees); the same goes for rows in which every cell has `rowspan=2`. `exact` stays
true. The hidden columns are still laid out: a row of 1,000 cells with `colspan=1000`, then 1,000 rows of one cell, is about
30 KB of HTML and asks for a canvas of 4 million by 2,001 characters, 32 GB. `MAX_COLSPAN` bounds one cell, not the table. Fix
both by dropping columns and rows at which no cell starts or ends before the layout, with `exact = false`.

**D. A rowspan can run from one table section into the next and shift its cells.** `src/rescribe.rs:633-635`,
`src/table.rs:241`. `table_body` and `table_foot` are joined, and only the header limits a rowspan. Body row
`a(rowspan=2) b` and foot row `c d`: `c` lands in column 2 and `d` in a new third column. HTML ends the span with the section.
There is a warning, but only that the grid was adjusted. Clip rowspans at the end of each section in `rescribe`.

**E. Still lost without a warning in `src/rescribe.rs`:**
- `definitions` (`:604-605`): two `definition_desc` for one term (`<dd>` twice) are merged into one.
- `cell` (`:675-687`): several paragraphs in a cell become lines of one text.
- `row` (`:653-656`): `rowspan=0` ("to the end of the section", which html-fmt passes on) becomes 1.
- `content` (`:412-417`) and the doctest branch (`:512-516`): `haddock:markup`, `haddock:expression` and `haddock:result` win
  over `content`. If a transformer edited `content`, the edit vanishes. Use them only if they still match it.
- `inlines` (`:725-728`): a soft break within bold, emphasis, a heading or a term becomes a space. Harmless in most output.

None of these has a test.

## What the fixes added

- **Open brackets.** Sound apart from A. I traced brackets before, in and after containers, `]` closing in another container,
  the target after a line break, math, anchors and URLs that contain `]`, and offsets after the retroactive escape. Each
  bracket is escaped at most once and the copying starts at the first open one, so the cost stays linear. One cosmetic flaw:
  if a link in a container clears `brackets`, the length saved in `InlineFrame::Delimited` (`:822`) is too large, and a later
  `[` of that container may be escaped needlessly.
- **Blank line in tables.** Correct. A split needs `|` or `+` at the column border in every line of the cell, and the blank
  line breaks that. A border can't be found partway down, because every line starts with a space after the left border. The
  reader drops the blank line again, and cells made taller by a neighbor don't need one.
- **`Writer` and `@` blocks.** Correct. Nothing reads back into output that was passed on. An unclosed `[` in the code still
  holds the rest of the block; the doc comment says so.
- **Growth with nesting.** Containers can't nest in their own kind and lists only add indentation, so output doesn't blow
  up. Nested tables in cells become text and are never escaped twice. C is the only case I found.
- **Rowspans.** Short rows under a rowspan are placed correctly: `free` stores row numbers, so nothing has to be counted
  down. D is the only shift I found.
- No parsing or emitting of its own in the `rescribe` module.

The fuzz target can't find A or B: it builds no links, nested containers or identifiers, and it skips documents with warnings.

## Verdict

**Commit after fixes.** A and B are a few lines each, but the test suite is red and common Markdown loses links until they are
in. Rerun the three tests afterwards, since they stopped at their first failure. C to E should follow; they are local too.
