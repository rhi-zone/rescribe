# VimWiki Fixture Coverage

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

Syntax reference: `:help vimwiki-syntax` (`doc/vimwiki.txt`), and `autoload/vimwiki/html.vim` where the
help is silent. Default syntax only; the Markdown and MediaWiki dialects are out of scope.

## Block constructs

- [x] paragraph — `paragraph`
- [x] heading h1 (`= h1 =`) — `heading`
- [x] heading h2 (`== h2 ==`) — `heading-h2`
- [x] heading h3–h6 — `heading-h3-h6`
- [x] horizontal rule (`----`) — `horizontal-rule`
- [x] unordered list (`*` / `-`) — `list-unordered`
- [x] ordered list (`1.`) — `list-ordered`
- [x] other number styles (`1)`, `a)`, `A)`, `i)`, `I)`, `#`) — `list-number-styles`
- [x] item continuation lines — `list-continuation`
- [x] nested list (2+ levels) — `nested-list`
- [x] code block (`{{{...}}}`) — `code-block`
- [x] blockquote (`>`) — `blockquote`
- [x] several paragraphs in one blockquote — `blockquote-paragraphs`
- [x] blockquote by indentation — `blockquote-indented`
- [x] table — `table`
- [x] task list (`- [ ]` / `- [X]`) — `task-list`
- [x] definition list (`term:: definition`) — `definition-list`, `definition-list-multiple`
- [x] math block (`{{$`, `{{$%env%`) — `math-block`, `math-block-environment`
- [x] placeholders (`%title`, `%date`, `%template`, `%nohtml`) — `placeholders`
- [x] `%plainhtml` — `rare-plainhtml`
- [x] comment line (`%%`) — `comment-line`
- [x] multi-line comment (`%%+ … +%%`) — `comment-multiline`
- [x] block constructs on a line shared with a comment — `comment-inline`
- [x] placeholder within a list or paragraph — `placeholders-in-text`

## Inline constructs

- [x] bold (`*text*`) — `bold`
- [x] italic (`_text_`) — `italic`
- [x] strikethrough (`~~text~~`) — `rare-strikeout`
- [x] inline code (`` `text` `` or `{{{text}}}`) — `rare-code-inline`
- [x] link (`[[url]]` / `[[url|text]]`) — `link`
- [x] image (`{{url}}` / `{{url|alt}}`) — `rare-image`
- [x] bold+italic combined — `bold-italic`
- [x] superscript (`^text^`) — `superscript`
- [x] subscript (`,,text,,`) — `subscript`
- [x] raw URL — `url-raw`
- [x] link without description — `link-plain`
- [x] thumbnail link — `link-thumbnail`
- [x] tags (`:one:two:`) — `tags`
- [x] math inline (`$...$`) — `math-inline`
- [x] HTML tags of `g:vimwiki_valid_html_tags` (`<br>`, `<sub>…</sub>`) — `html-tags`
- [x] `TODO` and the other keywords — `keywords`

## Properties

- [x] heading levels h3–h6 — `heading-h3-h6`
- [x] link with display text — `link-display`
- [x] image with alt text and style — `image-alt`
- [x] task list item state (done / not done) — `task-list`
- [x] table header and column alignment — `table-header`
- [x] cells spanning rows and columns — `table-spans`
- [x] checkbox progress and rejection symbols — `task-progress`
- [x] centered heading — `heading-centered`
- [x] centered table — `table-centered`
- [x] image CSS class — `rare-image-class`
- [x] code block attributes — `code-block-attributes`
- [x] code block language (`{{{lang\n...}}}`) — `code-block-lang`

## Composition (integration)

- [x] nested lists (2+ levels) — `nested-list`
- [x] inline markup inside table cells — `inline-in-table`
- [x] inline markup inside list items — `inline-in-list`
- [x] task list nested under regular list — `task-nested`
- [x] blockquote with inline markup — `blockquote-inline`
- [x] inline markup in a link description — `link-inline`
- [x] link inside a table cell — `table-link`
- [x] code block in a list item — `code-block-in-list`
- [x] bullet list immediately followed by a differently-marked (hash-ordered) list — `mixed-list-markers`

## Adversarial

- [x] empty document — `adv-empty`
- [x] unclosed bold/italic — `adv-unclosed-bold`
- [x] unclosed `{{{` code block — `adv-unclosed-code`
- [x] link with no closing `]]` — `adv-unclosed-link`
- [x] unclosed `%%+` comment — `adv-unclosed-comment`
- [x] table with missing closing `|` — `adv-table-missing-pipe`
- [x] delimiter reopened before closing — `adv-bold-restart`
- [x] delimiters inside words — `adv-bold-inside-word`
- [x] MediaWiki definition list syntax is text — `adv-semicolon-definition`

## Pathological

- [x] deeply nested lists (5+ levels) — `deep-nested-list`
- [x] very wide table (20+ columns) — `wide-table`
- [x] heading containing inline markup — `heading-inline`
- [x] paragraph with many consecutive inline spans — `many-inline-spans`
