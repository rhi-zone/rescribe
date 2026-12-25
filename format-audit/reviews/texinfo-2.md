# texinfo, second review

By reading only: no cargo command was run, and our crate's behavior below is traced in the code. **[ref]** means checked with
`makeinfo` 7.3 (inputs in `tixrev2/`). `out-r6/texinfo` is newer than every file in the crate and its fixtures: the crate's
tests pass, and its IR report has only ASCII `'` read back as `’`, which `rescribe/mod.rs` documents.
Paths are under `crates/formats/texinfo/`.

## The first review's findings

| # | Cause fixed | Would a test or fixture catch it coming back |
|---|---|---|
| 1 blocks in notes | Yes: `Inline::Note` holds blocks, and the parser sets the interrupted text aside | Yes: `note_holds_blocks`, fixtures `footnote-blocks`, `caption-list` |
| 2 conditionals | Yes in the parser and AST. **The rescribe writer can lose an `@end`, see 4** | Yes: `items_under_a_conditional_are_items`, `conditional_does_not_interrupt_a_paragraph`, two fixtures. Not 4 |
| 3 raw content | Yes for `@@` and braces. **Wrong for `@\` in math, see 3** | Yes: `raw_content_is_unescaped_and_escaped`, `raw-html`, `raw-inline`. Not `@\` |
| 4 image extension | Yes | Yes: `image_extension_is_its_own_argument` |
| 5 silent drops on write | Yes for the cases listed. New ones: 2, 9 | Yes: `unwritten_content_is_reported` |
| 6 quotes and dashes | Yes, both ways | Yes: `reads_ascii_conventions_outside_code`, `writes_literal_ascii_so_that_it_stays`, `quotes-dashes` |
| 7 comment after argument | Yes: `split_comment` | Yes: `comment_is_not_part_of_an_argument`, `comment-argument` |
| 8 accents without braces | Yes | Yes: `accents_need_no_braces`, `accents-word` |
| 9 missing commands | Yes | Yes: `page_heading_and_index_commands_are_not_text` |
| 10 stale source | Yes for `texinfo:source`, list markers, `@float` and definition lines. **Not for `@multitable` columns, see 6** | Yes: `changed_nodes_are_not_written_from_their_source`. Not columns |
| 11 invalid UTF-8 | Yes in `parse_bytes`. The event APIs have no diagnostics; `EventIter::from_bytes` says so, `StreamingParser` doesn't | Yes: `invalid_utf8_is_reported` |
| 12 `@end` within a line | Yes for ordinary blocks, not for raw formatter blocks, see 8 | Yes: `end_within_a_line_closes_its_block`, `adv-end-within-line` |
| 13 no rescribe tests | Yes: 17 tests | Not applicable |
| 14 missing fixtures | Mostly, see 12 | Not applicable |
| 15 `raw-html` asserted the wrong rule | Yes | Not applicable |
| 16 narrating comment | Yes | Not applicable |
| 17 raw blocks buffered | Yes: one `RawText` per line | Yes: `raw_block_arrives_line_by_line` and a memory test |
| 18 features gate nothing | Yes: `src/lib.rs` | No test |

## Must fix

1. **`parse()` builds its tree from `Event` values.** `src/parse.rs:1881-1884`, `src/builder.rs`. `Builder::push` takes an
   `Event`, and stores each `Start*` as an `OwnedEvent` until its end. CLAUDE.md and WAVE2.md rule this out. The first review
   missed it. WAVE2's remedy fits: a sink method per construct, with the builder making nodes and the event APIs events.

2. **Footnotes from other formats: exponential output, and silent loss.** `src/rescribe/write.rs:807-820`, `:261-267`.
   - Each `footnote_ref` writes its definition in full. A note is only unavailable inside itself, so if each of n notes
     refers twice to the next, the last is written 2^(n-1) times. A Markdown file of 30 short lines is enough.
   - Without nesting, a note referred to twice is still written twice, as two notes, without a warning.
   - A labeled definition is skipped if any reference to it exists, even if that reference is never reached. A note that only
     refers to itself, or two that only refer to each other, disappear without a warning. So does the first of two
     definitions with the same label.
   Fix: write each definition at most once, warn for further references, and at the end write or report those not written.

3. **`@\` in math changes meaning.** `src/raw.rs:22`. In math `@\` is a literal backslash: `@math{a @\ b}` gives
   `a \backslash{} b` with `--latex` and with MathJax [ref]. We decode it to `a \ b`, a TeX space, with no warning and no
   `texinfo:source`, so it is also written back as `@math{a \ b}`. In `@html`, `\` is right [ref].
   `decode` needs to know whether it is for math. In math, map `@\` to `\backslash{}` and keep the source, or return `None`.

4. **The rescribe writer drops an `@end` that is inside a brace command.** `src/rescribe/write.rs:149-154`, reached from
   `:831`. Valid input [ref]: `a` / `@ifnottex` / `b @emph{c` / `@end ifnottex` / `d} e`. The reader makes the `@end` a
   `raw_inline`. On writing, `parse_raw_inlines` parses `x\n@end ifnottex`; with no conditional open there, that is a block of
   its own, so the paragraph is just `x` and the result is empty. The output has an `@ifnottex` without its end. With such a
   file, makeinfo reports "no matching `@end`", and leaves out the rest of the document if the condition is false [ref].
   `parse_raw_blocks` handles this for blocks; the inline version needs the same.

5. **The reader hides or mixes up content without a warning.** All in `src/rescribe/read.rs`; only a `texinfo:` property that
   other writers ignore has the truth.
   - `block_text` (`:1012`) and `plain_text` (`:1003`) skip conditional marks. In `@example`, `A` under `@iftex` and `B` under
     `@ifnottex` give the content `A\nB`. makeinfo shows only `B` in HTML [ref]. In a paragraph the same marks do become nodes.
   - `plain_text` puts a note's text into the text around it (`:950`): `@code{x@footnote{note}}` gives `xnote`, and a note in
     `@example` becomes part of the code. makeinfo gives a footnote [ref].
   - Text before the first `@item` goes only into `texinfo:lead` (`:874`). makeinfo shows it [ref]; every other output of ours
     loses it. Comments and index entries there need no warning; other blocks do.

6. **A changed table keeps its old column specification.** `src/rescribe/write.rs:399`. This is finding 10 again:
   `texinfo:argument` is used without checking it. Add a third cell to the rows of a table read from `@multitable {a} {b}`,
   and makeinfo fails with "too many columns in multitable item (max 2)" and merges the cells [ref]. Use the property
   only if it has at least as many columns as the widest row.

## Should fix

7. **Growth that is quadratic, not linear.** I found no escape that doubles per level: `raw::encode` is applied once, sources
   are stored as strings and not escaped again, and nested tables and lists have no `texinfo:source`.
   - `texinfo:source` is stored at every level where a node has both source and children: a nested `@uref` (`read.rs:663`) and
     a nested `@menu` (`read.rs:374`). `@uref{a, b, ` nested 1,000 deep (12 KB) gives about 6 MB of properties. If such a node
     has changed, the writer parses the source again at each level (`write.rs:334`, `:774`). Real documents hardly nest these.
   - `src/parse.rs:755` searches all `@defindex` names for every command that starts a line. n lines of `@defindex a` take n²
     comparisons. Use a set.
   - `trim_line_end` (`src/parse.rs:1450`) scans the spaces at the end of the line each time text resumes in it. `x @tab `
     repeated n times and then n spaces, in a table, takes n² steps. Compute it once per line.

8. **`@end html` later in a line does not close the block.** `src/parse.rs:633`. `<b>x</b> @end html` leaves the block open to the
   end of the file, chapters included. makeinfo warns and closes it [ref]. There is a diagnostic. (For `@verbatim`, makeinfo
   also ignores such an `@end` [ref], so that must stay.)

9. **Row headers become header rows.** `src/rescribe/write.rs:655-659`. A row whose first cell is a `table_header` and the rest
   `table_cell`, as in HTML tables with row headers, is written as `@headitem`. If the header cell isn't first, it becomes
   an ordinary cell. No warning either way.

10. **The category of a definition is not code.** `src/rescribe/read.rs:386`. In `@deffn {Cat--egory} na--me ar--g`, makeinfo makes
    an en dash in the category and the arguments, but not in the name [ref]. We read the whole line as code.

11. **Two small losses on write, without a warning.** A menu entry changed by a transformer loses its separate entry name
    (`src/rescribe/write.rs:566`). `raw_inline` (`:140`) removes empty lines from another format's raw text.

12. **Tests.** Nothing covers items 2 to 6. These parsed constructs are in no fixture: `@shortcaption`, `@subentry`,
    `@sortas`, `@seealso`, `@seeentry`, `@clicksequence`, `@click`, `@nodedescription`, `@documentdescription`,
    `@hyphenation`, `@errormsg`, `@headitemfont`, `@refill`, `@everyheading` and its relatives, and `@deftypefn`.
    The `fuzz_texinfo_roundtrip` target only makes plain paragraphs, headings and code, so notes, conditionals and raw
    content are not fuzzed.

## The two changed expected.json files

Git shows only `node-header` changed against HEAD. The other file the fixes changed is `raw-html`, which is not in git yet.
- `node-header`: right. It adds `texinfo:node`, which the old parser dropped, and the description no longer says "skipped".
- `raw-html`: right. It now has `@@` in the input and `@` in the content, which is what makeinfo writes.
Neither was bent to the parser.

## What holds up

- Conditionals as marks: the pairing in `divide`, `partners` and `join_paragraphs` is linear, and handles conditionals that
  start or end inside a paragraph, enclose items, or enclose part of a block. Apart from 4 and 5 I found no wrong case.
- Notes: a note is closed correctly by its brace, by the `@end` of an outer block, and by a sectioning command. Notes of
  several paragraphs in a heading, `@center`, `@item` or `@deffn` line, as our writer makes them, are accepted by makeinfo;
  it only warns that a note shouldn't be on a heading or `@deffn` line [ref].
- Quotes and dashes: which styles count as code agrees with makeinfo for all those I compared [ref] (definition lines aside, see 10), and the writer keeps
  literal runs apart, also across neighboring text nodes.
- Except for `@\`, `raw.rs` is right and small. Unpaired braces are escaped, paired ones are not.

## Verdict

**Commit after fixes: 1 to 6.** The parser and AST changes are sound and answer the first review. 2 to 6 are local to the
`rescribe` module and `raw.rs`. 1 is mechanical but touches the parser, `builder.rs` and `strip_spans`.
