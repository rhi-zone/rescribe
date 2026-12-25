# TikiWiki Fixture Coverage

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

TikiWiki markup reference: https://doc.tiki.org/Wiki-Syntax

## Block constructs

- [x] paragraph — `paragraph`
- [x] line break in the source — `soft-break`
- [x] heading h1 (`!`) — `heading`
- [x] heading h2 (`!!`) — `heading-h2`
- [x] heading h3–h6 (`!!!` through `!!!!!!`) — `heading-h3-h6`
- [x] foldable heading (`!+`, `!-`) — `heading-fold`
- [x] numbered heading (`!#`, `!#)`) — `heading-numbering`
- [x] title bar (`-=text=-`) — `titlebar`
- [x] horizontal rule (`---`) — `horizontal-rule`
- [x] page separator (`...page...`) — `page-break`
- [x] unordered list (`*`) — `list-unordered`
- [x] ordered list (`#`) — `list-ordered`
- [x] nested list (2+ levels) — `nested-list`
- [x] list of the other type in an item — `list-mixed`
- [x] foldable list item (`*+`, `*-`) — `list-fold`
- [x] continuation line (`+`) — `list-continuation`
- [x] list starting below the first level — `rare-list-skipped-level`
- [x] blank line between list items — `list-blank-line`
- [x] definition list (`;term:description`) — `definition-list`
- [x] code block (`{CODE()}`) — `code-block`
- [x] table (`||a|b||`) — `table`
- [x] table rows separated by line breaks — `table-newline-rows`
- [x] table rows separated by `||` — `table-pipe-rows`
- [x] row with fewer cells than the widest — `table-colspan`
- [x] blank line in a table — `table-blank-line`
- [x] table starting or ending within a line — `table-in-text`
- [x] literal pipe in a cell (`\|`) — `table-escaped-pipe`
- [x] blockquote (`{QUOTE()}`) — `blockquote`
- [x] other block containers (`{DIV()}`, `{CENTER()}`, `{BOX()}`) — `containers`
- [x] preformatted (`~pp~`, `~pre~`) — `preformatted`

Tiki has no table header syntax; `table-header` covers what is often taken for it.

## Inline constructs

- [x] bold (`__text__`) — `bold`
- [x] italic (`''text''`) — `italic`
- [x] underline (`===text===`) — `rare-underline`
- [x] strikethrough (`--text--`) — `strikethrough`
- [x] dashes that are not strikethrough — `rare-dashes`
- [x] monospace (`-+text+-`) — `rare-code-inline`
- [x] monospace after other text (`{MONO()}`) — `rare-code-after-text`
- [x] subscript (`{SUB()}`) — `subscript`
- [x] superscript (`{SUP()}`) — `superscript`
- [x] box (`^text^`) — `box`
- [x] centered (`::text::`) — `center`
- [x] color (`~~color:text~~`, `~~color,background:text~~`) — `color`
- [x] color within color — `color-nested`
- [x] line break (`%%%`) — `line-break`
- [x] link (`[url|text]`) — `link`
- [x] external link (`[url]`) — `external-link`
- [x] link relation (`[url|text|relation]`) — `link-relation`
- [x] image (`{img src=...}`) — `image`
- [x] image with parentheses (`{img(src=...)}`) — `image-parentheses`
- [x] wiki link (`((page))`) — `wikilink`
- [x] wiki link label (`((page|text))`) — `wikilink-label`
- [x] wiki link anchor (`((page|#anchor|text))`) — `wikilink-anchor`
- [x] wiki link relation (`(relation(page))`) — `wikilink-relation`
- [x] footnote (`{FOOTNOTE()}`) — `footnote`
- [x] footnote in a footnote — `footnote-nested`
- [x] other plugins (`{NAME()}...{NAME}`, `{name}`) — `plugin`
- [x] plugin within a plugin of the same name — `plugin-nested`
- [x] plugin tag over several lines — `plugin-multiline-tag`
- [ ] CamelCase links, `))Word((` and bare URLs: links only if a site setting says so
- [ ] dynamic content and variables (`%name%`): depend on a site setting and stored values

## Escapes

- [x] unparsed text (`~np~...~/np~`) — `nowiki`
- [x] ASCII character by number (`~95~`) — `char-escape`
- [x] other characters by name or number (`~hs~`, `~169~`, `&amp;`) — `char-ref`
- [x] literal bracket (`[[`) — `bracket-escape`
- [x] comments (`~tc~`, `~hc~`) — `comment`

## Properties

- [x] heading levels h3–h6 — `heading-h3-h6`
- [x] link display text — `link`
- [x] image alt text — `image`
- [x] code block language — `code-block-language`

## Composition (integration)

- [x] nested lists (2+ levels) — `nested-list`
- [x] inline markup inside table cells — `inline-in-table`
- [x] pipes in links and unparsed text in a table — `table-link-pipes`
- [x] inline markup inside list items — `inline-in-list`

## Adversarial

- [x] empty document — `adv-empty`
- [x] unclosed bold/italic — `adv-unclosed-bold`
- [x] overlapping bold and italic — `rare-crossed-delimiters`
- [x] unclosed `{CODE}` block — `adv-unclosed-code`
- [x] unclosed `~np~` — `adv-unclosed-nowiki`
- [x] many plugins that are not closed — `adv-many-unclosed-plugins`
- [x] plugins closed in the wrong order — `adv-crossed-plugins`
- [x] end tag in `~np~` — `plugin-closer-in-nowiki`
- [x] braces that are not plugins — `adv-not-plugins`
- [x] unclosed table — `adv-unclosed-table`
- [x] containers closed in the wrong order — `adv-crossed-containers`
- [x] table with missing row delimiter — `adv-table-missing-delim`
- [x] adjacent tables — `adv-nested-tables`

## Pathological

- [x] deeply nested lists (5+ levels) — `nested-list-deep`
- [x] very wide table (20+ columns) — `path-wide-table`
- [x] heading containing inline markup — `path-heading-inline`
- [x] paragraph with many consecutive inline spans — `path-many-inline-spans`
