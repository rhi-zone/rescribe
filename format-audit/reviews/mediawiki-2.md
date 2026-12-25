# mediawiki, second review

Paths are relative to `crates/formats/mediawiki-fmt/`. "Run" means reproduced with a copy of `vtarget/release/probe-mediawiki`
(built 21:54:11, after the last source change). Everything else comes from reading the code. No cargo command was run.
`out-r7/mediawiki` shows all tests passing and no round trip, stream or IR harness failures.

## The first review's findings

| # | Cause fixed | Would a test or fixture catch it coming back |
|---|---|---|
| 1 | Yes: `src/writer.rs:1005-1011` | Yes: `adjacent_emphasis_is_separated` |
| 2 | Yes | Yes: `writer_pairs_apostrophes_by_line` |
| 3 | For inline tags and external links. **Not for block tags, see B** | Yes for the fixed part: `apostrophes_pair_by_line_across_tags` and two fixtures |
| 4 | Yes | Yes: `writer_pairs_apostrophes_by_line` |
| 5 | Yes: text is held as one run | Yes: `text_events_may_split_anywhere` |
| 6 | Yes: `inline::find_colon` | Yes: test and fixture `definition-colon-in-bold` |
| 7 | Yes | Yes: test and fixture `adv-unclosed-bold-italic` |
| 8 | Yes | Yes for lists; for preformatted text only the round trip is checked, not the pairing |
| 9 | Yes | Yes: `a_comment_between_rows_does_not_hold_the_table` |
| 10 | Yes: the tree is built directly through `Sink` | Not applicable |
| 11 | Mostly; what is left is in C to F | Yes, except resources |
| 12 | Yes | Yes: the fixture |
| 13 | Yes | Yes: test and fixture `rare-table-late-caption` |
| 14 | Yes | Not checked by me |
| 15 | Yes: `src/lib.rs` gates every mode | No: needs a build per feature |
| 16 | Yes | Not applicable |
| 17 | Yes: new fixtures | Not applicable |

## Must fix

**A. Leaving `'''''a` open at the end of a line breaks other bold on that line** (reading of the output run).
`src/writer.rs:394-401`, used at 510-518 and 932-936. The closers of bold and italic together are dropped at the end of a line.
Both counts are then odd, and `doQuotes` turns an earlier `'''` into an apostrophe and `''`. The paragraph
`Bold[x]`, ` and `, `Bold[Italic[a]]` is written `'''x''' and '''''a`. This crate, like MediaWiki, reads that as a visible `'`,
italic `x`, bold italic ` and ` and plain `a`. No warning. Ordinary documents from other formats have such lines.
`'''x''' and '''''a''<nowiki/>'''` reads back correctly (run). Omit the closers only if the line has no other run of
apostrophes. `ROUNDTRIP` has the open form only alone on its line, so no test catches this.

## Should fix

**B. Apostrophes still pair separately on each side of a block tag** (run). `src/block.rs:376-386`.
`'''<center>T</center>''' x`: MediaWiki pairs the two runs, as they are on one line. Here the first becomes text and the second
opens bold for ` x`. `emit` then writes `&#39;&#39;&#39;` and `''' x'''`, so an unedited page changes when saved. There is a
diagnostic, but it says that the apostrophes open nothing, which is not what MediaWiki does.

**C. Nested footnotes corrupt the output without a warning.** `src/rescribe/write.rs:589-602`.
A footnote reference inside a note is written `<ref>a<ref>b</ref> c</ref>`. The first `</ref>` closes the outer note, and
` c</ref>` becomes visible text; the run of that input confirms the reading. Write the inner note elsewhere, or warn.

**D. `math_display` inside a paragraph loses `math:source`.** `src/rescribe/write.rs:615-622`, and 336-343 for blocks.
The fallback uses only `content`, while the property check counts `math:source` as kept.

**E. Raw attributes win over changed IR properties.** `src/rescribe/write.rs:67-72`.
On a node that has `html:attrs` or `mediawiki:attrs`, a new or changed `id`, class, `colspan` or `rowspan` is ignored without a
warning. After a transform changes a table, stale spans shift its cells.

**F. Other silent drops**, all in `src/rescribe/write.rs`:
- 683: the alt text of an image that has children.
- 362-374: attributes, `id` and classes of a code block whose content holds its own closing tag; preformatted text likewise.
- 332-335: figures and captions are dissolved.
- An unknown block with both `content` and children loses `content`.
- Of two footnotes with the same label, the first one's text is lost.
- Heading levels are clamped, and properties of `footnote_def` are never checked.

**G. `StreamingParser` and `EventIter` give no diagnostics.** `Sink::diagnostic` does nothing by default, and the event sink
doesn't override it. The xwiki review had the same finding, and it was fixed there.

## Minor

- `src/writer.rs:706-727`: an empty first row without attributes is not written. If it is covered by nothing this is harmless;
  otherwise the row count changes. Later empty rows are written and read back (run), and `handleTables` keeps them.
- `end_link` with a trail that isn't lowercase writes the trail directly, so it isn't held with the text that follows.

## What was asked about

**Pairing against `doQuotes`:** the run lengths, the repair when both counts are odd, its order of preference, the transitions
and the closing at the end of a line all match, with link text and references paired on their own. Besides B there is one
difference: MediaWiki removes comments first, so `'''<!-- x -->'''` is one run of six there and two runs of three here.
Unconfirmed: `; term : text` may be paired over the whole line in MediaWiki; here each side is paired alone.

**Holding consecutive `Text` events:** right, and it fixes finding 5 fully, since every escape is decided on the whole run. It
costs memory for the longest run, which the doc of `Writer` states. The crate's own readers send one event per run.

**Growth:** none found beyond linear. Nesting eight kinds of node to depth 20 stays small (run), and 11 repeated patterns
of unclosed markup up to 3.2 MB take time about in proportion to size (run). `StreamingParser` holds a whole paragraph: one
paragraph of 3.2 MB needs 230 to 450 MB, while the same text in short paragraphs needs 9 KB. The doc says so for the leaf block,
but at 70 to 140 bytes per input byte it is worth lowering later.

## Verdict

**Commit after fixes: A.** It damages ordinary documents without a warning. B to G should follow; C and E also corrupt or shift
content. No rewrite needed.
