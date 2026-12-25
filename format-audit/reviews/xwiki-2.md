# xwiki, second review

Paths are relative to `crates/formats/xwiki/`. "Run" means reproduced with a copy of `vtarget/release/probe-xwiki` (built
21:54:11, after the last source change). Everything else comes from reading the code. No cargo command was run.
`out-r7/xwiki/test.log` shows **`tests/reference.rs` `round_trip` failing**; the other tests pass.

## The first review's findings

| # | Cause fixed | Would a test or fixture catch it coming back |
|---|---|---|
| 1 | Yes: a footnote is taken once, `src/rescribe/write.rs:761-781` | Yes: `circular_footnotes_end`, `repeated_footnotes_do_not_multiply` |
| 2 | Yes: `verbatim_reads_back`, `src/writer.rs:999-1056` | Yes: `preformatted_content_survives`, `raw_latex_keeps_its_end` |
| 3 | Yes: `macro_reads_back`, `src/writer.rs:1221-1253` | Yes: `unwritable_macros_are_reported` and the code/quote tests |
| 4 | Mostly; what is left is in G | Yes, except the resources warning |
| 5 | Yes | Yes: `general_properties_become_parameters`, `footnotes`, fixture `html-passthrough` |
| 6 | Yes | Yes: `every_reader_gives_the_diagnostics`, `quotes_report_their_diagnostics` |
| 7 | Yes: the `Sink` trait; no `Event` on the way to the tree | Not applicable |
| 8 | Yes | Yes: `normalizations_are_reported` |
| 9 | Yes | Yes: `spans_of_blank_lines`, fixture `rare-crlf` |
| 10 | Stated in the doc, `src/lexer.rs:321-323` | No |
| 11 | **No, see C** | No |
| 12 | Yes | Not applicable |

## Must fix

**A. Text after a closing marker at the start of a line becomes a table row or a list item** (run). `src/writer.rs:527-536`.
`closing` writes the marker through `token`, which sets `After::Other`, so the text after it isn't escaped as text at the start
of a line. This is the failing `round_trip` test.
- `Format[hello, SoftBreak]` then `!!!! same` gives `hello` / `(%%)!!!! same`, which reads as a table row.
- `Bold[a, SoftBreak]` then ` b` gives `**a` / `** b`, which reads as a second-level list item. With `* b` it gives `*** b`.
Valid input reaches it too: `**a` / `**~ b`. Opening markers already set the right state (`ParamsAtLineStart`,
`StarsAtLineStart`); closing ones must do the same.

**B. Output doubles with every nested label.** `src/writer.rs:13-15`, `444-448`.
- Links: `MAX_LABELS = 24` caps the depth, but far too late. The same short text in 6, 12, 18 and 20 nested links gives 322,
  12,526, 786,778 and 3,146,110 bytes (run). At 24 that is about 50 MB for one chain, and each sibling adds as much.
- Captions: `StartCaptionedImage` opens a label without checking the cap at all. A figure with an image and a caption that
  holds another figure doubles up to the general depth limit of 80, which exhausts memory (from the code, not run).
The cap has to be a handful of levels, or a size budget, and has to cover captions. No test measures size against depth.

**C. Item 11: the Cargo features gate nothing.** `Cargo.toml:9-20`, `src/lib.rs`. Only `src/rescribe.rs` has any `cfg`.
`mediawiki-fmt`, `creole` and `bbcode-fmt` show the pattern. What to mind here:
- `batch.rs` uses `parse::TreeBuilder`, but `reader-batch = []`: it needs `reader-ast`, as in `creole`.
- `events.rs` uses `TreeBuilder` in `collect_doc_from_events`.
- `rescribe/read.rs` uses `crate::emit` and `writer::pairs_source`; `rescribe/write.rs` uses `crate::parse`. So each half needs
  `reader-ast` and `writer-builder`.
- `writer.rs` uses `events::Event`, `machine::Style` and the lexer, which must stay available without the reader features.
- Each feature alone should be compiled once with `--no-default-features`.

## Should fix

**D. An empty table row disappears and cells shift under rowspans.** `src/writer.rs:319-329`, `681-696`.
A row is written only with its first cell. Row 1 `A`, `B`, both `rowspan=2`; row 2 without cells; row 3 `C`, `D`. Row 2 vanishes
without a warning, row 3 slides under the spans, and `C`, `D` land in columns 3 and 4. The empty row's parameters are lost too.
Reduce the rowspans that cover the row, or warn.

**E. Nested spans lose the outer formatting without a warning.** `src/rescribe/write.rs:711-722`.
In XWiki `(% %)` replaces the current parameters (`onFormat(WikiParameters)` in the reference). A red span holding `a` and a span
of size 20 with `b` is written so that `b` is no longer red. Merge the outer parameters into the inner ones.

**F. Adjacent text nodes aren't escaped together.** `src/writer.rs:918-997`. Only a repeated character is checked across the
boundary. `1` + `. x` at the start of a line becomes a list; `(` + `% a %) b` becomes parameters and the text is lost;
`image` + `:x.png` becomes an image. Dissolved spans produce such neighbors. `mediawiki-fmt` solves this by holding the run.

**G. Properties dropped without a warning.** `src/rescribe/write.rs`:
- 757-760: a figure inside a paragraph loses `id`, class and style, though `is_known` counts them as kept.
- 443-467: a block quote that falls back to `{{quote}}` or a group loses its parameters.
- 390: heading levels above 6 are clamped.
- `math_display` inside a paragraph is read back as `math_inline`.
- `is_known` accepts `colspan`, `start` and similar of any type, but only integers are written.

## Minor

- `{{formula}}` content that the macro can't hold is written with the tags as visible text.
- `src/lexer.rs`, `reference()`: keeps its marks when it returns the first closer, contrary to the comment on `Marks`.
  Harmless, since a rescan gives the same result.
- Unconfirmed: bold inside a group inside bold loses its markers, because `push_container` doesn't reset the styles.

## Taking the "no closer from here" marks back

Correct and linear. Marks stay only after a scan that failed at the end of input; the rest are undone. The trail is one
byte per visited position, and a scan that needs more input resumes after the window has doubled. Run on 12 repeated patterns
of unclosed and closed parameters, macros, links and images at 0.2, 0.8 and 3.2 MB: time grows about in proportion to size for
`parse` and `StreamingParser`; the slowest took 1.3 s at 3.2 MB.

## Verdict

**Commit after fixes: A, B and C.** A fails the crate's own tests. D to G are silent losses, which the project's rules also
count as failures. The structure is sound, so no rewrite.
