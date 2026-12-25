# dokuwiki, second review

Read as of the 21:45 source state (last change: writer.rs). Everything is from reading the code and DokuWiki's source (DW), plus
pandoc on small samples; no cargo command was run. Lines are in `crates/formats/dokuwiki/src/`. Findings are confirmed by
reading unless marked.

## First-round findings

| # | Cause fixed | Would a test catch it coming back |
|---|---|---|
| 1 footnote with `)` / `))` | yes, `writer.rs:387-402, 979-983` | yes: `values_with_closing_delimiters_stay_whole`, writer fixture `footnote-parens` |
| 2 delimiters joining neighbors | yes, `scan::joins` and `Writer::text/token/end_format` | yes: `delimiters_at_text_edges_stay_text` (every construct x 39 edges, in 5 containers), 2 writer fixtures |
| 3 blocks in footnotes | yes, `machine.rs:1072-1106` | yes: `footnotes_hold_blocks`, 2 fixtures. The fix adds finding 5 below |
| 4 format in a footnote in the same format | yes, in the writer; warned | yes: test, writer fixture, `losses_are_reported` |
| 5 code starting with `>` in a quote | yes, a blank is added; warned | yes. Code inside a list in a quote gets the blank without a warning (`rescribe.rs:552-562` looks at direct children only) |
| 6 code with its closing tag | yes, the other tag, then indented code or `''%%..%%''` | yes: test, writer fixture |
| 7 last separator counts for the head | yes | yes: test, `table-row-end` |
| 8 `:::` under the head | yes in the reader; **the writer wasn't adapted, see 1** | reader only: `table-rowspan-head` |
| 9 dropped properties | only `start` and `title`, see 3 | yes for those two |
| 10 contract of `emit` | yes, `ast.rs:204-206`, `writer.rs:82-96` | - |
| 11 raw HTML/PHP needs a plugin | yes, in the fixtures' descriptions | - |
| 12 headline after code | yes | yes: fixture and sample |
| 13 indented line after a table | documented and diagnosed | yes |
| 14 `---- ` | yes | yes |
| 15 diagnostics from the streaming APIs | yes, `take_diagnostics`, `SpannedParser` | yes |

## Must change

1. **Ordinary two-level table headers lose their row spans, without a warning.** `push_covered` (`rescribe.rs:1105-1112`) writes every
   covered cell as `| :::`, also below a header cell. The reader (now right about DW) counts that `|`. For
   `A(rowspan 2) B(rowspan 2) C(colspan 2)` over `x y` the output is

       ^ A ^ B ^ C ^^
       | ::: | ::: ^ x ^ y ^

   The second row has two `|` and three `^`, and DW needs twice as many `^` as `|`, so it isn't a head row. The head is then one row,
   and `:::` right below the head spans nothing: A and B get empty cells below them, in DW and in our own reader
   (`machine.rs:724-727`, `rescribe.rs:205-211`). Fix: write `^ :::` below a header cell. A header cell that really reaches from the head
   into the body can't be written and needs a warning. No test checks this: the samples in
   `documents_round_trip_through_rescribe` contain `:::`, but it compares only the words, and there is no writer fixture with a table.

2. **Cells move sideways under row spans.**
   - Writer, `rescribe.rs:799-822`: covered columns are used up only while they are contiguous with the cells before them. For
     `[A, B, C(rowspan 2)]`, `[x]`, `[p, q, r]`, row 2 stops after `x`; column 2 is still marked as covered in row 3, which becomes
     `| p | q | ::: | r |`. C spans the wrong row and `r` moves one column right. Row 2 needs empty cells up to the covered column.
   - Reader, `rescribe.rs:189-234`: `above` keeps a cell from earlier rows when a row is too short to reach its column. In
     `| a | b |`, `| c |`, `| x | ::: |`, b gets `rowspan: 2`, which covers row 2 instead of 3. DW (`Handler/Table.php`, `rowspan` case)
     finds no spanning cell and shows an empty one.
   - Reader: `:::` below the second column of a wide cell (`| a || b |`, `| x | ::: | y |`) raises the wide cell's row span, so it also
     covers x's column. Written back, that is `| ::: || x | y |`, with x moved from column 0 to 2. In DW, a's row span is unchanged.
   No warning in any of them.

3. **Content and properties are dropped without a warning when writing** (`rescribe.rs`).
   - `598-600`: a labeled `footnote_def` is skipped because it is "emitted where it is referenced", but nothing checks that it is. One
     without a reference disappears. One that isn't a direct child of the document (in a `div`, say) is never collected
     (`406-412`), so it disappears too and its reference becomes `[label]`. asciidoc has `is_referenced` for this.
   - Document metadata (title, author, date) and embedded resources are never looked at. The vimwiki crate warns for both.
   - List item `checked` (task lists); `style:align` on paragraphs and headings.
   - Images: `style:align` is ignored unless it came from DokuWiki (`1130` reads only `dokuwiki:align`), though the syntax has it.
     A height without a width, and widths such as `50%`, are dropped (`1119-1125`).
   `lost_props` exists; it needs these keys.

## Should change

4. **Pandoc shows the `%%%%` separators.** In DW they are right (next section). pandoc 3.7 reads `((Foo (2001)%%%%))` as a note with the
   text "(2001)%%%%", and `**%%%%*a*%%%%**` as strong `%%*a*%%`. It reads `<nowiki></nowiki>` as nothing in the same places, and so
   does DW. So `<nowiki></nowiki>` would be the better default, with `%%%%` kept for after a `<`, where `<<` is an entity. This is a
   choice between shorter output and output that pandoc also reads.

5. **Reading and emitting two adjacent blocks in a footnote inside a format adds a node.** For
   `**b ((x\n  code\n| t |\n)) c**`, `begin_block` calls `blank_line` (`writer.rs:527-530, 553-562`), which writes `%%%%` on a line of its
   own. That reads back as an empty `Nowiki` between the code and the table, so `parse(emit(parse(x))) != parse(x)`. Two rules (`----`) do
   the same. The separator is only needed after a list or table, which take the line end with them. No sample has two blocks in a
   footnote inside a format.

6. **Output grows with the square of the nesting depth past what the reader accepts.** The reader stops at 100 levels
   (`machine.rs:15`); the writer doesn't. A list or quote nested 5,000 deep in a `Document` writes about 25 MB of indentation or 12 MB of
   `>` (`writer.rs:208, 814`), and what is below level 100 doesn't read back as nested. No warning. Capping at `MAX_DEPTH`
   with a warning fixes both. Below the cap the growth is the format's own.

## The empty separators in DokuWiki

`Unformatted.php` enters on `%%(?=.*%%)` and `<nowiki>(?=.*</nowiki>)`, with `.` matching line ends. For `%%%%` the lookahead is met at once and
the exit pattern matches at the next byte. `Lexer::parse` stops only if no byte was consumed, which isn't so here, and `invokeHandler`
skips empty text. The handler adds a call only for text inside. So both are accepted and leave nothing in the output. Also checked:
- They work as neighbors: openers want a following character other than a blank or the delimiter, closers a preceding non-blank;
  `%`, `<` and `>` are all of that.
- The closer scan skips them: a mode with only exit patterns is opaque, and its body may be empty (`Lexer::opaqueSpans`).
- They are allowed in formats, lists, tables, footnotes and quotes.
- `| %%%%::: |`: DW's `:::` pattern isn't tied to the start of the cell, so it does match. The blank before `%%%%` makes the previous call
  text, and `Handler/Table.php` then turns the marker into text, as intended. This relies on that blank, which the writer always writes.
- `== x ==%%%%` isn't a headline: the pattern needs the line end after the `=`.
- After `%` or a URL, where `%%%%` would be swallowed, the writer uses `<nowiki></nowiki>`. Right.

## Also checked

`joins` looks at a bounded tail, so the writer stays linear in the text. `flatten` moves content once per level at most. Nothing in the
`rescribe` module tokenizes. No fixture bends to the parser.

## Verdict

**Commit after fixes: 1, 2 and 3.** They lose or misplace content of ordinary documents silently, and 1 comes from adapting only the
reader in the first round. 4 to 6 are small and can follow.
