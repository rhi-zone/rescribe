# jira-fmt, second review

Read-only; I did not run the crate. Behavior below is traced through the code unless a harness result is named. Line
numbers are in `crates/formats/jira-fmt/src/`. "AK" is Atlassian's `editor-wikimarkup-transformer` in `../jira-src/`.
`out-r6/jira` was run after the last source change: 23 unit tests, 4 harness tests and 3 doctests pass.

## The first review's findings

| # | Cause fixed? | Would a test or fixture catch it? |
|---|---|---|
| 1 escapes | Yes. `is_escapable` is exactly the Java list; the writer uses `&#NN;` for the rest; URLs in link labels are left alone | Yes: fixture `escape`; `literal_text`, `only_escapable_characters_are_escaped`, `source_is_kept` (smart link) |
| 2 color over blocks | Yes, as the review's minimum: unmatched tags are kept as `Macro`, with a diagnostic | Writing: `source_is_kept`. No fixture, and no test of the warning |
| 3 `\\` | Yes, in reader and writer | Yes: fixture `backslash-path`; `line_breaks`, `a_line_break_stays_one_before_a_backslash` |
| 4 dashes, rules | Yes | Yes: fixtures `dash-line-start`, `rare-rule-five`; `line_starts` (also `---- x`) |
| 5 macro case | Yes. The closing tag must match the opening tag's case, `color` stays case-sensitive, as in AK | Yes: fixture `rare-macro-case`; `line_starts`, `a_closing_tag_is_spelled_like_the_opening_tag` |
| 6 unmodeled macros | The rewriting is fixed, but the fix goes too far: see 1 and 2 below | Yes for `{html}a[0]{html}` and `{toc}`; nothing covers the new problems |
| 7 `bq.`, headings | Yes, also indented and in cells | Yes: `line_starts`, `source_is_kept`, fixture `comp-cell-heading` |
| 8 code with its closing tag | Yes: another spelling of the tag, and a warning if all are taken | `{code}` yes; the warning no |
| 9 empty items | Yes outside cells. In cells there is a warning, with a gap: see 5 below | Outside cells yes; the warning no |
| 10 monospaced | Yes | Yes: fixture `rare-code-literal`, one unit test |
| 11 emoticons | Yes | Yes: `emoticons` |
| 12 autolink end | Yes, and the difference is documented | Yes: `url_ends` |
| Fixtures | `~`/`^` in a word: added (`rare-intraword-delimiter`). Unclosed macros: emptied, see below | |
| `parse()` from events | No, see below | |

## Must change before the commit

1. **Two equal `{word}` tags in a paragraph swallow the text between them.** `syntax.rs` `Closers::end`, used at
   `inline.rs:392` and `block.rs:449`. Any unmodeled `{name}` counts as a macro with a body if the same tag occurs again.
   `Replace {id} with *the id* in /a/{id}/b` becomes `Macro("{id} with *the id* in /a/{id}")`, with no diagnostic. In the IR
   that is `raw_inline` with format `jira`, which `html-fmt` drops (with a warning), so visible prose is lost. pandoc keeps
   it all as text, and AK has no such macro. Fix: only `{html}`, whose body isn't wiki markup, takes its body verbatim; for
   any other name keep the tag and parse what follows. `Closers` can then go, if `{html}` gets a simple search.
   Add a fixture with that input.

2. **An `{html}` that is never closed makes the rest of the document raw.** `block.rs:537`, `block.rs:620-631`. After
   `The {html} macro is off.`, a blank line and `h1. Rest`, everything from the tag to the end of input is one `Macro`, and
   HTML output loses it all. pandoc and AK read the tag as text. The node also gets a `{html}` appended that isn't in the
   input, though `ast.rs` says "verbatim". There is a diagnostic. Fix: in `Machine::finish`, if the open block is `Html`,
   keep the tag alone as `Macro` and run the held lines through `line()`, with `{html}` no longer opening a block, so that
   it stays linear. Add a fixture.

3. **A `|` at the end of a cell's text is written unescaped.** `writer.rs:724-731`. The last character is held back until
   the next output, but `EndTableCell` decrements `open_cells` first, so `special` no longer sees a cell. Cells `ab|` and
   `zz` are written `|ab||zz|`: the pipe is lost and `zz` becomes a header. `out-r6/jira/jira-ir.md` reports this (5 cases);
   it is not harness noise. Fix: `self.release('|')` before the decrement. Add a writer test.

4. **`parse()` is built from `Event` values**, and

   **the three `adv-unclosed-*` fixtures assert nothing.** Both below.

## Should change

5. **An item holding an empty paragraph, in a cell.** `rescribe.rs:474` only looks for items without children. An item
   with an empty paragraph passes, its marker is written (`|* |`), and that reads back as the text `*`. No warning.
6. **Text split over two events can become markup.** `writer.rs:258`, `writer.rs:352`. `Text("-")`, `Text(" x")` is
   written `- x`, a list; `Text("h1")`, `Text(". x")` becomes a heading. The parser merges text, but IR from other formats
   has adjacent text nodes, and `rescribe.rs:610` turns every soft break into its own `Text(" ")`. Fix in `rescribe.rs`:
   merge adjacent `Inline::Text`. For direct users of `Writer`, say in its docs that adjacent text must be one event.
7. **Missing fixtures**: color tags around two blocks, `{html}` over several lines. Missing tests: the warnings in
   `rescribe.rs` for findings 2, 8 and 9.
8. **`lib.rs:48` is wrong for `{code}` and `{noformat}`**: unclosed, they run to the end of the input, not of their
   container. In `{quote}{code}x{quote} y` the code is `x{quote} y`.
9. **Outside the crate**: the comment on jira in `rescribe-fixtures/src/streaming_harness.rs:1166` still describes the old
   `events()` and `Writer`. `fuzz_targets/jira_roundtrip.rs` strips nearly all punctuation from its text, so it can't find
   an escaping bug such as 3.

To decide, not a defect: a lone `{id}` in prose is also `raw_inline`, so HTML output drops the tag with a warning. Text with
a `jira:source` property would keep it visible everywhere, but the first review asked for raw content or a warning.

Unconfirmed: `&#46;` relies on Jira passing character references through. pandoc decodes them; AK has no general decoding,
so Jira Cloud may show `h1&#46; x` as it stands. I found no source for Jira Server.

## What the `adv-unclosed-*` fixtures should assert

The references disagree. AK ends the macro at its tag and reads the rest as normal content (for code: an empty block, then
a paragraph). pandoc returns an empty document for `{code}` and keeps the tag as text for `{panel}` and `{color}`.
`spec.md` wants one correct output, so the suite has to choose. I suggest the crate's present result: no text is lost, and
code isn't parsed as markup. AK's rule would also force a streaming parser to hold a whole quote or panel until it knows
whether it is closed. The cost: AK fails these fixtures. The descriptions should say that this is the suite's choice.

`adv-unclosed-code`:

    { "path": "", "kind": "document", "children_count": 1 },
    { "path": "/0", "kind": "code_block", "props": { "content": "This code block is never closed." } }

`adv-unclosed-panel`:

    { "path": "", "kind": "document", "children_count": 1 },
    { "path": "/0", "kind": "div", "props": { "title": "Oops", "jira:type": "panel" }, "children_count": 2 },
    { "path": "/0/0/0", "kind": "text", "props": { "content": "This panel is never closed." } },
    { "path": "/0/1", "kind": "blockquote", "children_count": 1 },
    { "path": "/0/1/0/0", "kind": "text", "props": { "content": "And this quote is never closed either." } }

`adv-unclosed-color` (the tag styles nothing and isn't lost):

    { "path": "", "kind": "document", "children_count": 1 },
    { "path": "/0", "kind": "paragraph", "children_count": 2 },
    { "path": "/0/0", "kind": "raw_inline", "props": { "format": "jira", "content": "{color:red}" } },
    { "path": "/0/1", "kind": "text", "props": { "content": "text" } }

The schema can't assert warnings. Extend `unclosed_markup_is_a_warning` in `rescribe.rs` to all three inputs.

## `parse()` without `Event`: the smallest change

`Machine` and the inline parser can stay as they are; only what they hand over changes. `muse-fmt` (`sink.rs`, `EventSink`
in `events.rs`) already has this shape.

1. **`events.rs`**: replace `Sink::event` with one method per construct.
   - 13 starts, each with the start position: `start_paragraph`, `start_heading(level)`, `start_quote_line`,
     `start_quote(params)`, `start_panel(title, params)`, `start_list(marker)`, `start_item`, `start_table`, `start_row`,
     `start_cell(is_header)`, `start_phrase(Phrase)`, `start_link(url, title, form)`, `start_color(color)`.
   - One `end(Construct, Span)`. `Construct` is a `Copy` enum of names without data.
   - 14 leaves, each with its span: `text`, `code`, `image`, `mention`, `anchor`, `line_break`, `newline`, `dash(em)`,
     `emoticon`, `entity`, `raw_macro`, `code_block`, `noformat`, `rule`. `diagnostic` stays.
   - A trait `EventSink` with today's `event` method, and a wrapper `ToEvents<S: EventSink>` that implements `Sink` by
     building events. `Queue`, `OwningQueue` and `ToHandler` implement `EventSink` with their present bodies. This is the
     only place where the parser's output becomes an `Event`.
2. **`block.rs`**: `open` takes no event; its callers call the start method. `pop` and `flush_leaf` call `end`,
   `end_verbatim` and the rule call the leaf methods.
3. **`inline.rs`**: `Token::Leaf`, `Open` and `Close` hold `Event`s today, so changing the sink alone isn't enough. Give
   them their own data: `Open(Phrase | Link {..} | Color(..))`, `Close(Construct)`, and a leaf enum. `Phrase::start` and
   `Phrase::end` move to `ToEvents`. `emit` calls the sink methods. The token list itself has to stay, since a delimiter's
   role is only known at the end of its line.
4. **`parse.rs`**: `Node::start` becomes a private enum of open nodes with owned data. The start methods push it, `end` runs
   today's `close`, and the leaf methods build `Inline` and `Block` directly. The big `match event` goes.
5. **`batch.rs`**: `Mapped` forwards each method with its position mapped. `Feeder`, `StreamingParser` and `BatchParser`
   keep their logic; `parse()` of invalid UTF-8 goes through `Feeder` and is fixed with the rest.

Done when `Event` is no longer named in `parse.rs`, `block.rs` or `inline.rs`. Behavior doesn't change, so the existing
tests and the harness cover it. `emit()` feeding `Event`s to `Writer` is what `docs/format-library-design.md` prescribes.

## Verdict: not ready; commit after fixes

The first review's findings are fixed at their cause, apart from the overreach in 6. Before the commit: items 1-3, the
three fixtures, and `parse()`. Items 5-9 are small and can go in the same pass. No rewrite is needed.
