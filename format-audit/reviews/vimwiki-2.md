# vimwiki-fmt, second review

Read as of the 21:50 source state (last change: block.rs). Everything is from reading the code and vimwiki's converter
(`autoload/vimwiki/html.vim`); no cargo command was run. Lines are in `crates/formats/vimwiki-fmt/src/`. Findings are confirmed by reading
unless marked.

## First-round findings

| # | Cause fixed | Would a test catch it coming back |
|---|---|---|
| 1 caption | yes, a paragraph above, with a warning | yes: `table_caption_is_kept` |
| 2 inexpressible markup unreported | mostly: HTML tags or braces where they work, else `misread_blocks`; see 1 and 2 | yes for each listed case except a link target with `]]` |
| 3 row headings taken for a header | yes | yes: `row_headings_do_not_make_a_header` |
| 4 blank line at the end of math | yes | yes: round-trip sample |
| 5 placeholder order | yes | yes: round-trip sample |
| 6 comments and line classification | yes, `line.rs` cuts them first | yes: `a_line_is_classified_without_its_comments`, fixture `comment-inline` |
| 7 placeholders splitting blocks | yes | yes: test, fixture `placeholders-in-text` |
| 8 HTML tags, keywords | yes | yes: test, 2 fixtures |
| 9 departures from the converter | listed in `lib.rs:7-19` | - |
| 10 multi-line comment buffered | yes, streams by line | yes: `open_comment_streams_line_by_line` |
| 11 diagnostics | can be taken from every streaming API | yes for events |
| 12 spans when streaming | yes, `SpannedParser` | yes |
| 13 wrong writer fixture | yes | it is the test |
| 14 streaming test, fuzz targets, features, centered table | yes | partly: nothing checks single features |
| 15 pandoc harness | yes, it now fails on a difference | only on request (`#[ignore]`) |

## Must change

1. **One harmless empty paragraph hides every later loss.** `misread_blocks` (`emit.rs:35-55`) compares block i with block i, and returns
   at the first difference if the number of blocks differs. An empty paragraph (`<p></p>`, common from HTML and DOCX) is translated to
   an empty `Block::Paragraph` (`rescribe.rs:808-814`), prints nothing, and so changes the count. The result is one Major warning about
   nothing, and silence about everything after it: `[empty, "x", "*bold-looking*"]` never reports the third block. A real difference, such
   as two adjacent lists that merge, hides later ones the same way. The doc comment admits "only the first", but the repository's rule
   is that each loss is reported. Fix: don't emit empty paragraphs, and realign after a difference: skip ahead on whichever side is
   longer until the fingerprints match, with a bounded window to stay linear.

2. **It warns, as Major, about differences that don't matter.** `fingerprint` (`emit.rs:59-84`) should ignore these too:
   - The words TODO, DONE, FIXME, XXX, ... in plain text read back as `Keyword`. The text is the same and vimwiki only highlights it.
     Any document with "TODO" in it gets the warning.
   - A bare URL in plain text reads back as `Url`. Nothing is lost, though it becomes a link. Minor at most.
   - A line break in inline math or an image's alt text is written as a blank. `InlineCode` is normalized for that; `InlineMath` and
     `InlineImage` aren't.
   - Blanks at the end of a `%plainhtml` line; an empty paragraph in a list item; an empty definition on its term's line.
   A block that was already reported as unsupported (a heading in a list item) is reported again. The test
   `what_reads_back_differently_is_reported` checks only three plain documents for false alarms.

3. **Cells move sideways under row spans, without a warning.**
   - Writer, `table_cells` (`rescribe.rs:1139-1180`): `skip_covered` runs only while the covered columns are contiguous with the cells
     before them. For `[A, B, C(rowspan 2)]`, `[x]`, `[p, q, r]`, row 2 is `| x |` and column 2 stays covered in row 3:
     `| p | q | \/ | r |`. C spans the wrong row and `r` moves right. Row 2 needs empty cells up to the covered column.
     `misread_blocks` can't see this, because it compares the already wrong tree with its own output.
   - Reader, `cell`/`table` (`rescribe.rs:318-327`): `\/` below a `>`, as in `| a | > | b |`, `| x | \/ | y |`, has no node, and
     `GridCell::column` isn't used, so the IR row is x, y and is written back as `| x | y |`: y moves from column 2 to 1. The same for `>`
     after `\/` when the cell above isn't wide. vimwiki's own HTML has the same shape, so the reading is faithful, but the source
     is changed and nothing says so. It needs a property or a warning.
   Tests cover only spans that fit together (`table-spans`, `grid_resolves_header_alignment_and_spans`).

4. **IR properties dropped without a warning.** `check_props` covers link and image `title` and `style:align` of paragraphs and headings.
   Missing: image `width` and `height` (which `{{url|alt|style="..."}}` could even express), and `id` and `classes` on headings, divs and
   other blocks. The re-read doesn't catch these either, for the reason in 3.

## Can follow

5. **Output grows with the square of the nesting depth.** Each list level adds two blanks per line and each quote level `> `. The parser
   stops at 100 levels (`block.rs:19`), the writer doesn't, so a list 5,000 deep in a `Document` writes about 25 MB. Unlike in
   dokuwiki, a warning is given, by the re-read. Capping the depth in the translator would bound it.
6. `settle_delimiters` moves the flattened children up once per level when styles become tags, so styles alternating thousands of levels
   deep take quadratic time, though not output. Unlikely in practice.

## Is the re-read linear

Yes. `misread_blocks` parses the output once and prints each block twice, once per side; `emit::source` for the excerpt runs once per
reported block. The parser's closer searches are memoized per line segment, and comments are found in one pass. The cost is a constant
factor: roughly one extra parse and two extra emits, and a second tree in memory. It is only paid in `rescribe::emit`, not in the
crate's own `emit`.

The check compares the translated tree with the output, not the original `Document`, so it can only find what the writer loses, never what
the translation loses. Findings 3 and 4 are in that gap; the doc comment and the warnings shouldn't be relied on for them.

## Also checked

Comment cutting keeps spans right for the cases I traced (cut at the start, middle and end of a line). `parse`, `events` and the chunked readers
still drive one parser. The `rescribe` module parses only through the crate's own `parse`. The changed fixtures follow the help file.

## Verdict

**Commit after fixes: 1 to 4.** The parser changes are good and well covered. The new loss check is the right idea, but as it is it both
raises false alarms on ordinary text and goes silent after the first difference in block count.
