# jira-fmt review

Read-only review; the crate was not run. Inputs below were traced through the code. Line numbers are in
`crates/formats/jira-fmt/src/` unless a path is given.

## Primary source used

- Jira's notation help page redirects to a login, and issues.apache.org's copy answered 401. Neither was read.
- `@atlaskit/editor-wikimarkup-transformer` 12.2.8 (npm, Apache-2.0) is Atlassian's own wiki markup parser for Jira. Its
  comments quote regexes from Jira's Java renderer. Unpacked in `../jira-src/npm/package/dist/esm/` ("AK" below).
- Rules marked **[Java]** are quoted there from the Java renderer. The others are the behavior of the port, which can
  differ from Jira Server.
- pandoc 3.7.0.2 for comparison.

The harness can't see findings 1-4: reader and writer share the same wrong rule, so round trips agree.

## Must fix

1. **Escapes: the wrong character set; loses backslashes and writes visible ones.** `syntax.rs:24`, `inline.rs:189`,
   `writer.rs:224-235`, `writer.rs:258-290`.
   [Java] (AK `parser/utils/escape.js`): only `- # * _ + ? ^ ~ | % { } [ ] ( ) ! @` can be escaped. The crate accepts all
   ASCII punctuation except `\`.
   - Reading: `C:\.git`, `\$HOME`, `\"`, `\/` lose their backslash, without a diagnostic.
   - Writing: it emits `\.`, `\:`, `\;` and `\&`, none of which is an escape, so Jira shows the backslash. Text `h1. x`
     becomes `h1\. x`, `:)` becomes `\:)`, literal `&copy;` becomes `\&copy;`.
   - Worst case: a Jira Cloud smart link `[https://a.b|https://a.b|smart-link]` (the form AK's `inline-card.js` writes) is
     rewritten as `[https\://a.b|https://a.b|smart-link]`. `Writer::text` escapes URLs even inside a link label.

2. **`{color}` around several blocks is destroyed on write.** `inline.rs:156-163`, `inline.rs:338-345`, `writer.rs:269`.
   For `{color:red}a`, blank line, `b{color}`, both tags become ordinary `Text`, and the writer escapes every `{`:
   `\{color:red}a`, `b\{color}`. Reading and re-emitting a document turns working color into literal text. The same happens
   for color around a list. AK `common-macro.js` pairs the tags across blank lines and blocks.
   COVERAGE.md and lib.rs say this is "kept as text"; they don't say the tags stop working. At the least, keep unmatched
   tags as a verbatim node.

3. **`\\` breaks a line where Jira doesn't.** `inline.rs:188`.
   [Java] `(?<!\\)\\{2}(?!\S*\\)` (AK `force-line-break.js`): no break if another backslash follows in the same run of
   non-space. `\\server\share` must stay text; the crate gives a line break and `server\share`. pandoc has this bug too.
   The writer needs the inverse: a LineBreak followed by text such as `b\c` is written `\\b\c`, which Jira shows literally.

4. **Dashes and rules at the start of a line are read as lists.** `block.rs:252`, `block.rs:624`.
   AK `keyword.js`: a list starts with `[*#]{1,20}` or a single `-`; `-- ` and `--- ` are dashes; `-{4,5}` followed by
   space or end of line is a rule.
   - `-- a` gives a two-level list, not an en dash. `--- a` gives three levels.
   - `---- x` gives a four-level list, not a rule.
   - `-----` gives text, not a rule.
   `--` as a nested marker is right only inside a list that is already open (AK `list.js`). pandoc agrees with the crate on
   `-- a` and `---- x`, so this is Atlassian's port against pandoc.

5. **Macro names are case-sensitive.** `block.rs:500`, `inline.rs:349`.
   AK matches macro names other than `color` ignoring case. `{CODE}` becomes an unmodeled macro and its body is parsed as
   markup and rewritten: `a[0]` in the code comes out as `a\[0]`. (AK's closing tag must match the opening tag's case.)

6. **Bodies of unmodeled macros are parsed and re-escaped, with no warning.** `inline.rs:350`, `rescribe.rs:244`.
   `{html}a[0]{html}` is written as `{html}a\[0]{html}`. lib.rs documents that the body is parsed, not that it changes.
   In `rescribe`, `{toc}` becomes a plain `text` node with a `jira:source` property and no FidelityWarning, so any other
   writer prints `{toc}` as prose. CLAUDE.md asks for a warning or raw content.

## Should fix

7. **`bq.` and headings are recognized too narrowly.** `block.rs:288-297`. AK `^bq\.` needs no space after it, and pandoc
   agrees; `bq.x` is a paragraph here. AK skips leading whitespace, so ` h1. x`, ` bq. x` and ` ----` count; the crate
   (and pandoc) reject them. AK also reads headings and `bq.` in table cells; the crate doesn't, but its writer still
   writes them there, so a heading in a cell from another format comes back as the text `h1. x`.

8. **Code containing its own closing tag is cut short.** `writer.rs:365`. A code block from another format whose content
   contains `{code}` is written unchanged. Its tail then becomes live markup. No warning, no switch to `{noformat}`.

9. **Empty list items disappear.** `writer.rs:485-490`. An item without children writes no marker, and `rescribe` emits no
   warning.

10. **Monospaced content is parsed as markup.** AK `monospace.js` ignores every other token inside `{{...}}`. Here
    `{{*args*}}` contains Bold, and `rescribe` flattens it to `args`, with a warning. pandoc does the same as the crate.
    Jira Server's rule was not found, so which is right for Server is **unconfirmed**.

11. **Emoticons missing**: `:-)` `:-(` `:-P` `:p` `:-p` `:-D` `;-)`. `syntax.rs`, `EMOTICONS`; AK `emoji.js`.

12. **Autolinks lose trailing `_ - + * ~ :`.** `syntax.rs`, `autolink_at`. AK `link-text.js` keeps them:
    `https://a.b/x_` links to `https://a.b/x` here. Dropping `_` or `*` may be deliberate for `_https://a.b_`; decide and
    document it.

## Fixtures

- `subscript` and `superscript` changed input from `H~2~O` and `mc^2^` to the braced form. Correct: AK and pandoc both
  leave the plain form as text inside a word. No fixture now asserts that for `~` and `^`; add one.
- `mention` changed from `@alice` to `[~alice]`. Correct (AK `mention-link.js`).
- `adv-unclosed-code` and `adv-unclosed-panel` went from no assertions to "runs to the end of the input". That is the
  crate's choice, not the format's: AK ends an unclosed macro at its tag and reads the rest as normal content. pandoc
  gives empty output for unclosed `{code}` and `{quote}`. As shared fixtures they would fail Atlassian's parser.
- No fixture covers findings 1, 3 or 4, or the output for finding 2.

## Design

- The parser is real: a block state machine with a container stack, then a tokenizer with delimiter stacks. No re-parsing
  or repeated look-ahead found. Streaming holds one paragraph, line or code block. `rescribe.rs` does no parsing of its own.
- `parse()` builds the tree from the same `Event` values the other APIs deliver (`parse.rs`, `TreeBuilder`). CLAUDE.md and
  `docs/format-library-design.md` ask for no events there. BRIEF.md asks for shared functions, so this is a decision for
  the orchestrator.
- The Cargo features (`reader-*`, `writer-*`) gate nothing outside `rescribe.rs`. It was already so at HEAD.

## Verdict: commit after fixes

Fix 1-6 first. They corrupt ordinary Jira text on read or on write, and the harness can't detect most of them. The
structure is sound and the fixes are local, so no rewrite is needed.
