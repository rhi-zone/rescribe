# Format crate audit

State on 2026-12-25. The audit checked each format crate against its format's specification or reference
implementation, and against the three reader and two writer APIs that CLAUDE.md asks for.

- **Finished, on `master`:** csv, fb2, fountain, latex, native, pod, t2t, texinfo, tsv, zimwiki, xml-entities.
  Clippy, the fixture tests and the streaming tests passed on those commits together.
- **Unfinished, on the branch `format-audit-wip`:** everything below. The branch also holds the reviews
  (`format-audit/reviews/`), the harness (`format-audit/harness/`) and the list of failing fixtures
  (`format-audit/fixture-failures.md`).
- **Decisions that are still open:** [QUESTIONS.md](QUESTIONS.md).

Not covered: epub, odf and ooxml. The fuzz targets were rewritten but have never been built or run.

## How to continue

Take a few crates at a time, all the way to a commit on `master`. For each one:

1. Fix what the table lists, and what `reviews/<format>-2.md` lists if there is a second review.
2. Run the crate's tests, the harness, clippy and `cargo test -p rescribe-fixtures`.
3. Have someone who didn't write the change read the diff, then commit.

## Closest to done

None of the crates below has passed clippy as a group yet. These fail it for sure: asciidoc, dokuwiki, haddock, html, jats, jira, man,
markua, multimarkdown, org, ris, rst, rtf, tei, tikiwiki, typst, xwiki.

These passed their own tests, the harness's markup and nesting tests and their fixtures, unless noted. They have only had
a first review, so they need a second read.

| Format | Left to do |
|---|---|
| creole | Second read. |
| djot | Second read. |
| endnotexml | Second read. |
| jats | Second read. Remove the unused `quick-xml` dependency. The reader drops the `href` of an `ext-link` in a citation. |
| opml | Second read. |
| ris | Had its second read, and passes. Its tests use the new endnotexml, jats, docbook and tei crates, so commit it after them. Map `secondary-title` with role `misc`, and the schemes `report-number` and `patent-number`. |
| html | Had its second read, and passes. Breaks 37 epub fixtures: the XML declaration of a chapter now stays as a raw comment, so epub-fmt has to remove it first. epub-fmt should also strip `epub:*` properties before it calls the HTML writer. One clippy error in `source.rs` (identical `if` blocks). |

## Small fixes left

| Format | Left to do |
|---|---|
| ansi | Had its second read. The fixture `rare-push-sgr-partial` fails; find out whether the fixture or the parser is wrong. |
| asciidoc | 3 samples change on a round trip, and streaming memory grows with the input. Second read. |
| bbcode | `round_trip_and_writer_agree_on_short_inputs` fails. Check the 12 fixtures whose expectations changed. Second read. |
| commonmark | Had its second read, and passes. Commit it together with its dependents, below. |
| docbook | A streaming test fails (`docbook_streaming_parser_matches_events_under_adversarial_chunking`), and one sample changes on a round trip. The writer prefers `docbook:raw`, so edits to such a node may be ignored. Second read. |
| jira | Had its second read. 31 cases fail where text is split over several nodes. |
| markua | `emitted_neighbors_parse_the_same` and the writer fixture `paragraph` fail. Second read. |
| muse | The fixtures `link-to-image` and `writers/muse/code-block` fail. Second read. |
| org | `entities_need_no_warning`, `text_that_looks_like_markup_stays_text` and `nesting_too_deep_is_reported` fail. Second read. |
| rst | `markup_like_text_round_trips` fails. Second read. |
| rtf | `character_properties_with_a_general_meaning` and one fixture fail. Backgrounds are now `style:bg_color`; check that other formats use the same key. Second read. |
| tei | The fixture `definition-list` fails, and one sample changes on a round trip. Second read. |
| textile | Failed 3 of its own tests, one round trip and 20 markup cases, and the fixture `table-pipe-in-link`. Second read. |
| tikiwiki | 16 markup cases fail. Second read. |
| twiki | One sample changes on a round trip. Second read. |
| typst | `deep_input_ends_at_a_boundary`, `deep_nesting`, `short_forms_do_not_absorb_what_follows` and the writer fixture `image` fail, and 5 samples change on a round trip. Second read. |

## Another round after the second read

The second reviews found bugs in these that nobody has fixed yet.

| Format | Most important finding |
|---|---|
| dokuwiki | Two-level table headers lose their row spans; cells shift under row spans; several silent losses. `events_have_spans` failed. |
| haddock | Links and nested emphasis inside emphasis are lost; 3 of its own tests failed. |
| man | A heading swallows the macro after it; each round trip adds an `.sp` after a horizontal rule. `truncated_samples_round_trip` failed. |
| mediawiki | Bold italic that is still open at the end of a line breaks earlier bold. |
| vimwiki | The check of the written output stops at the first difference, so later losses go unseen; cells shift under row spans. 2 of its own tests failed. |
| xwiki | Output doubles with each nested link label; text after a closing marker isn't escaped. `round_trip` failed. |

## commonmark and its dependents

Commit these together: commonmark-fmt, multimarkdown-fmt, and the commonmark, gfm, markdown and markdown-strict readers and
writers.

- commonmark-fmt now has `Extensions`, `parse_with`, `events_with` and `StreamingParser::with_extensions`. The gfm and
  markdown-strict readers don't use them yet, so both read every extension (see the TODO in
  `rescribe-read-gfm/src/translate.rs`). That is why `gfm/rare-not-gfm` fails; `gfm/autolink` fails too.
- List items carry their own number in `ListItem.number`. The readers, `rescribe-write-markdown` and multimarkdown-fmt
  still ignore it.
- multimarkdown-fmt: `diagnostics_quote_the_source` fails, and `emit.rs` should drop its `definition_lists` hold-back.
- `run.rs` has no test for the markdown-strict reader fixtures.
- The four writers and the two rewritten readers have not been reviewed.

## Shared files

- `rescribe-core`: dropping a deeply nested `Node` recurses and can overflow the stack. rst, opml and jats all ran into it.
- Pandoc JSON bridge: it drops footnote definitions at block level, inline children of `definition_desc`, and
  `table_foot`. The reader should set `math:format` to `latex`.
- BibTeX bridge: date ranges come out as Rust debug text.
- xml-entities: `try_resolve` could mark which characters came from references. Without that, `&#38;#10;` in an attribute
  wrongly becomes a space.
- `fixtures/spec.md`: say that recovering from malformed XML is this repository's own rule.
- `crates/rescribe-fixtures/src/streaming_harness.rs`: many comments describe the old crates.
- `docs/format-audit.md` and `TODO.md`: the ratings and gaps predate this audit.
- Root `Cargo.toml`: `markup5ever_rcdom` is unused.
