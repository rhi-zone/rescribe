# zimwiki, second review

By reading only; I ran no cargo command. `out-r6/zimwiki/test.log` (21:44, after the last source edit at 21:42) shows the
crate's 28 tests passing. Paths are relative to `crates/formats/zimwiki/`; Zim's source is in `zimref/`.

## The first review's findings

| # | Cause fixed | Would a test or fixture catch it coming back |
|---|---|---|
| 1 | Yes: `emit_checked` (`src/check.rs`), used by `rescribe::emit` | Yes: `text_that_reads_as_markup_is_reported`, `text_that_opens_a_block_with_later_text_is_reported`, `documents::text_that_reads_as_markup_warns` |
| 2 | Yes: `src/writer.rs:397-433` | Yes: `code_that_would_close_its_block` |
| 3 | Yes: final colons are held and written after the `//` | Yes: `final_colons_follow_italics` |
| 4 | Yes: `src/writer.rs:612-632` | Yes: `markup_is_reopened_after_a_line_break` |
| 5 | Yes; nested scripts are flattened and warn | Yes: `markup_that_cannot_nest_is_left_out` |
| 6 | Yes for a link that holds only an image. An image with other label content is still written, but warns | Yes for the first: `linked_images_use_the_href_option`. The warning for the second has no test |
| 7 | Mostly. **Rowspan still shifts columns, see A** | Partly: each listed property has a test, but not a short row under a rowspan |
| 8 | Yes, by a warning | Yes: `edges_that_move_markup_are_reported` |
| 9 | Yes, by a warning; a bare address at the end of italics is rewritten | Partly: empty heading, `*`, `'`, a pipe in a target and the address. Not `}` in alt text or `]]`; the same general check covers them |
| 10 | Yes: `src/block.rs:627-632`, `src/writer.rs:418` | Yes: fixture `verbatim-blank-line` and `SAMPLES` |
| 11 | Yes: both descriptions name the difference | Not applicable |
| 12 | Yes: tests over hand-built trees | Not applicable |
| 13 | Yes: all three fixtures assert the properties | Not applicable |
| 14 | Yes: `with_language` | Yes for a changed language; not for a removed one |
| 15 | **No, see B** | No |
| 16 | Yes: `scanned` now also resumes the header search | No: `readers_agree` checks the result, nothing checks the time |

## Must fix

**A. A rowspan is not counted down in a row that ends before it.** `src/rescribe.rs:718`, `853-859`.
`fill_covered` stops at the first column that isn't covered, so later covered columns keep their count. Rows `a b c(rowspan=3)`,
`d`, `e f`, `g h i`: row 2 ends at column 1 and `c` isn't counted down, so in row 4 an empty cell is put in column 2 and `i`
lands in a new fourth column. This is finding 7's column shift again. At the end of a row, every remaining covered column
must be counted down, with empty cells up to the last covered one.

**B. Finding 15: the Cargo features gate nothing.** `Cargo.toml:9-18`, `src/lib.rs:63-121`.
Only `rescribe.rs` has any `cfg`. Many siblings do gate (`creole`, `csv-fmt`, `muse-fmt`, `texinfo`). What to mind here:
- `BatchParser` uses `parse::TreeBuilder`, so `reader-batch` needs `reader-ast`, as in `creole` and `muse-fmt`.
- `check.rs` needs `parse_bytes` and `emit`. `writer-builder` already implies `reader-ast`.
- `rescribe.rs`'s `read` module uses `emit::walk` with only `reader-ast` on, so `walk` can't go behind `writer-builder`.
- `writer.rs` uses `block::closes_block`, `inline::is_url_link` and `Event`; `StreamingParser` uses `events::OpenBlocks`.
  These stay available without the reader features.
- `src/tests.rs` needs all the features. Each feature alone should be compiled once with `--no-default-features`.

**C. Tables nested in cells grow exponentially.** `src/rescribe.rs:750-759`.
A block in a cell is emitted to ZimWiki source, which the outer cell then holds as escaped text. Each level escapes the
backslashes of the level below: `|`, `\|`, `\\\|`, and so on, doubling per level. Forty nested HTML tables, under 2 KB of
input, need far more memory than there is. The code is older than the fixes, but the first review missed it. The content can
be written without the table syntax, for example the text of the inner cells.

**D. The check misses what Zim itself loses in image addresses.** `src/check.rs:31`, `src/inline.rs:267-279`.
The output is read with this crate's parser, which is deliberately more lenient than Zim's. Zim's `parse_image_url` cuts an
image address at any `?`. `http://a.b/i.png?v=2`, common in HTML and Markdown, is written `{{http://a.b/i.png?v=2}}`; Zim
loads `http://a.b/i.png`, and nothing warns. Warn when an image's `url` has a `?` after its first character.
The same blind spot, but rare: in one list item, a list with nested items followed by a list of the other kind. `lib.rs:30`
says that Zim merges these. The doc of `emit_checked` should say whose reading it reports.

## check.rs

**Can it miss a difference?** Against this crate's reader, no loss that matters. It compares the whole page first, so an
effect across blocks can't slip through, and what `Tokens` ignores is harmless: style order, repeated styles, `[[u]]`
against a bare `u`, empty paragraphs and lists, columns without cells, `'''` against `{{{code:`. It misses in these ways:
- D: where Zim reads differently from this crate.
- Only the first difference in each top-level block is reported. A list or table with 50 lost items gives one warning. The
  doc says so, but the caller doesn't learn how much was lost.
- If the page headers differ too, a difference across blocks is not reported (line 64). The headers' warning still is.

**Does it warn about something harmless?** Yes, and `rescribe.rs:343` makes every such warning `Major`, like lost code:
- E. Whitespace that Zim trims at the edges of headings, cells and list items (`Heading "Introduction "`), a paragraph of
  only spaces, and a line break at the end of a paragraph (`<p>a<br></p>`).
- F. Italic `Note:` written as `//Note//:`, the writer's own rewrite. The test asserts the warning.
- G. A `raw_block` with format `zimwiki` (`rescribe.rs:578-580`) becomes a text paragraph, so all markup in it warns although
  it is written exactly as intended. Parsing it with `ZimwikiDoc::parse` and adding the blocks would avoid that.
- H. Only once something else on the page differs: `read_alone` puts an `x` paragraph before every block except the first of
  a page without headers. A `-----` paragraph that is first after page headers, or after an empty heading, stays text on
  the page but is a rule after `x`. It gets a false warning and a false "later blocks" warning.
For E and F the project's rule does ask for a warning, so what is wrong is the severity: `Minor` for whitespace and moved
punctuation, `Major` for the rest.

**Does it take more than linear time?** Not by its design: one parse of the page, then one per top-level block, each over
that block only. One exception:
- I. `piece` clones the link's target for every piece of its label (`src/check.rs:337`), so time and memory grow with target
  length times pieces. A 1 MB `data:` target with 1,000 pieces in its label takes 1 GB. An index into a list of targets, or
  `Rc<str>`, fixes it.
- Deep inline nesting costs depth times pieces in `check.rs:324` and `writer.rs:469`, `534`. The recursion in
  `walk_inlines` bounds the depth, so this doesn't matter in practice.

**Messages.** "reads back differently from X on" quotes the start of the piece that differs, not the place. In a long
paragraph with `** b **` near its end, it quotes the paragraph's first 60 characters. The "later blocks" message quotes
nothing.

## Smaller points in the fixes

- J. A linked image whose address has a query (`img.shields.io/x.svg?style=flat`, the usual badge) is written
  `{{...?style=flat?href=...}}`. It warns, but Zim splits options at `&`, so it reads `style` as `flat?href=...` and the
  link is lost. With `&href=` Zim would find the link; it cuts the query off the address either way (D).
- K. A link with whitespace around its only image (`<a> <img> </a>`) misses the `href` rewrite and becomes text, with a
  warning. Ignoring blank text at `rescribe.rs:791` fixes it.
- L. Unconfirmed: clippy may report the `match` at `src/tests.rs:315-319` as `match_like_matches_macro`.

The round-trip fuzz target already asserts that trees ZimWiki can express cause no warning.

The writer's new states (`Open`, `Held`) hold up: I traced colons, bare addresses, line breaks and left-out markup through
them. They stay small in the streaming writer, and nothing in the `rescribe` module parses or emits by itself.

## Verdict

**Commit after fixes.** A, B, C and D first; then G and I, which are a few lines each, and the severity for E and F. The rest
can follow. The approach of `check.rs` is sound.
