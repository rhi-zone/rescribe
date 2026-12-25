# Jira Fixture Coverage

A fixture suite is complete when all items below are checked.
See `fixtures/spec.md` for category definitions.

**Coverage-completeness caveat (2026-07-28):** the checklist below is a hand-curated list of
constructs, not yet verified against a spec-derived, machine-readable construct index. An
audit of `fixtures/docbook/COVERAGE.md` and `fixtures/jats/COVERAGE.md` against authoritative
element indexes found hundreds of element names enumerated nowhere, moving denominators
mid-session purely from incidentally-noticed gaps -- a ratio over a hand-written list like this
one is not a coverage measurement. See `docs/format-audit.md`'s "Construct Coverage (CC)"
section for the full evidence; this format's `CC` status there is `U` (unverified) until a
construct registry (in design, see `docs/adr/`) checks this list against the format's own
spec.

Jira wiki markup reference (Atlassian): https://jira.atlassian.com/secure/WikiRendererHelpAction.jspa

## Block constructs

- [x] paragraph — `paragraph`
- [x] heading h1 (`h1.`) — `heading`
- [x] heading h2 (`h2.`) — `heading-h2`
- [x] heading h3 (`h3.`) — `heading-h3`
- [x] heading h4 (`h4.`) — `heading-h4`
- [x] heading h5 (`h5.`) — `heading-h5`
- [x] heading h6 (`h6.`) — `heading-h6`
- [x] horizontal rule (`----`, `-----`) — `horizontal-rule`, `rare-rule-five`
- [x] one-line quote (`bq.`) — `quote-line`
- [x] unordered list (`*`) — `list-unordered`
- [x] ordered list (`#`) — `list-ordered`
- [x] square-bullet list (`-`) — `list-dash`
- [x] nested list (mixed `*` and `#`, 2+ levels) — `nested-list`
- [x] code block (`{code}` / `{code:lang}`) — `code-block`
- [x] code block with language — `code-block-lang`
- [x] blockquote (`{quote}`) — `rare-blockquote`
- [x] panel (`{panel}`) — `panel`
- [x] noformat block (`{noformat}`) — `noformat`
- [x] table — `table`
- [x] table with header row (`||`) — `table-header`

## Inline constructs

- [x] bold (`*text*`) — `bold`
- [x] italic (`_text_`) — `italic`
- [x] underline (`+text+`) — `underline`
- [x] strikethrough (`-text-`) — `rare-strikeout`
- [x] subscript (`~text~`) — `subscript`
- [x] superscript (`^text^`) — `superscript`
- [x] inline code / monospace (`{{text}}`), literal content — `rare-code-inline`, `rare-code-literal`
- [x] link with alias (`[text|url]`) — `link`
- [x] bare link (`[url]`) — `link-bare`
- [x] URL in running text — `link-autolink`
- [x] anchor link (`[#name]`) and anchor (`{anchor:name}`) — `link-anchor`
- [x] attachment link (`[^file]`) — `link-attachment`
- [x] mail link (`[mailto:address]`) — `link-mailto`
- [x] image (`!image.png!`) — `image`
- [x] image with attributes (`!image.png|width=100!`) — `image-attrs`
- [x] mention (`[~user]`) — `mention`
- [x] color macro (`{color:red}text{color}`) — `color`
- [x] citation (`??text??`) — `citation`
- [x] line break (`\\`, end of line) — `line-break`
- [x] two backslashes that are no line break — `backslash-path`
- [x] en and em dash (`--`, `---`), also at a line start — `dashes`, `dash-line-start`
- [x] plain delimiters inside a word — `rare-intraword-delimiter`
- [x] macro name in other case — `rare-macro-case`
- [x] emoticons — `emoticon`
- [x] escape (`\X`) — `escape`
- [x] character reference (`&copy;`) — `entity`
- [x] braced delimiter (`{*}`) — `rare-braced-delimiter`
- [x] unmodeled macro (`{toc}`), also twice in a paragraph — `rare-unknown-macro`, `rare-repeated-macro`
- [x] macro whose body isn't wiki markup (`{html}`) — `rare-unknown-macro-body`, `rare-html-lines`
- [ ] color around several blocks — `rare-color-blocks` (tags kept as raw content with a warning; not modeled)
- [x] embedded object (`!movie.mov!`) — `embedded-object`

## Properties

- [x] heading levels h3–h6 — `heading-h3`, `heading-h4`, `heading-h5`, `heading-h6`
- [x] link display text — covered by `link`
- [x] image width/height/thumbnail attributes — `image-attrs`
- [x] code block language — `code-block-lang`
- [x] panel with title attribute — `panel-title`
- [x] table header row (`||`) — `table-header`
- [x] code block parameters — `code-block-params`
- [x] header cell in a data row — `rare-row-header`

## Composition (integration)

- [x] nested lists (2+ levels, mixed ordered/unordered) — `nested-list`
- [x] inline markup inside table cells — `comp-inline-table`
- [x] inline markup inside list items — `comp-inline-list`
- [x] panel containing a code block — `comp-panel-code`
- [x] blockquote with inline markup — `comp-blockquote-inline`
- [x] list in a table cell — `comp-cell-list`
- [x] heading in a table cell — `comp-cell-heading`
- [x] line break in a table cell — `comp-cell-line-break`
- [x] code block in a list item — `comp-list-code`
- [x] block macro inside a line — `rare-inline-block-macro`

## Adversarial

- [x] empty document — `adv-empty`
- [x] unclosed bold/italic — `adv-unclosed-bold`
- [x] unclosed `{code}` block — `adv-unclosed-code`
- [x] unclosed `{color}` — `adv-unclosed-color`
- [x] unclosed `{html}` — `adv-unclosed-html`
- [x] unclosed `{panel}` or `{quote}` — `adv-unclosed-panel`
- [x] table with missing closing `|` — `adv-missing-pipe`
- [x] nested tables (Jira does not support; parser must not crash) — `adv-nested-table`

## Pathological

- [x] deeply nested lists (5+ levels) — `path-deep-list`
- [x] very wide table (20+ columns) — `path-wide-table`
- [x] heading containing inline markup — `path-heading-inline`
- [x] code block with thousands of lines — `path-long-code`
