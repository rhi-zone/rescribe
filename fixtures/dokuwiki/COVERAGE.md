# DokuWiki Fixture Coverage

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

DokuWiki syntax reference: https://www.dokuwiki.org/wiki:syntax

## Block constructs

- [x] paragraph — `paragraph`
- [x] heading h1 (`======`) — `heading`
- [x] heading h2 (`=====`) — `heading-h2`
- [x] heading h3 (`====`) — `heading-h3`
- [x] heading h4 (`===`) — `heading-h4`
- [x] heading h5 (`==`) — `heading-h5`
- [x] horizontal rule (`----`) — `horizontal-rule`
- [x] unordered list (`  *`) — `list-unordered`
- [x] ordered list (`  -`) — `list-ordered`
- [x] nested list (2+ levels) — `nested-list`
- [x] code block (`<code>`) — `code-block`
- [x] blockquote (`>`) — `rare-blockquote`
- [x] file block (`<file>`) — `file-block`
- [x] inline HTML (`<html>`), from a plugin — `rare-html-block`
- [x] inline PHP (`<php>`), from a plugin — `rare-php-block`
- [x] table — `table`
- [x] indented code block — `preformatted`
- [x] raw block (`<HTML>`, `<PHP>`), from a plugin — `raw-html-block`
- [x] nested blockquote (`>>`) — `blockquote-nested`
- [x] table column spans (`||`) — `table-colspan`
- [x] table row spans (`:::`) — `table-rowspan`
- [x] row span refused under the table head — `table-rowspan-head`
- [x] separator at the row end — `table-row-end`
- [x] table cell alignment — `table-align`
- [x] table header cells in a column — `table-header-column`
- [x] feed aggregation (`{{rss>}}`) — `rss`
- [x] control macros (`~~NOTOC~~`, `~~NOCACHE~~`) — `macro`

## Inline constructs

- [x] bold (`**text**`) — `bold`
- [x] italic (`//text//`) — `italic`
- [x] underline (`__text__`) — `underline`
- [x] inline code (`''text''`) — `rare-code-inline`
- [x] strikethrough (`<del>text</del>`) — `strikethrough`
- [x] subscript (`<sub>text</sub>`) — `subscript`
- [x] superscript (`<sup>text</sup>`) — `superscript`
- [x] link (internal `[[page]]` / external `[[url|text]]`) — `link`
- [x] image (`{{image.png}}`) — `rare-image`
- [x] footnote (`((footnote text))`) — `footnote`
- [x] lists, tables, quotes, rules and indented code in a footnote — `footnote-blocks`
- [x] forced line break (`\\`) — `line-break`
- [x] nowiki / literal (`%%...%%`) — `nowiki`
- [x] nowiki tag (`<nowiki>`) — `nowiki-tag`
- [x] monospace holding other formats — `code-inline-nested`
- [x] link without label, interwiki link, section link — `link-unlabeled`
- [x] link label with literal markup — `link-label-literal`
- [x] image as link label — `link-image`
- [x] bare URL — `link-bare`
- [x] email link — `link-email`
- [x] Windows share — `link-windows-share`
- [x] typographic entities — `entities`
- [x] smileys — `smiley`

## Properties

- [x] heading levels h3–h5 — `heading-h3`, `heading-h4`, `heading-h5`
- [x] link display text — `link-display-text`
- [x] image alt text — `image-alt`
- [x] code block language (`<code lang>`) — `code-block-lang`
- [x] code block file name — `code-block-filename`, `code-block-no-language`
- [x] code block options — `code-block-options`
- [x] image size and alignment — `image-size-align`

## Composition (integration)

- [x] nested lists (2+ levels) — `int-nested-lists`
- [x] inline markup inside table cells — `int-inline-in-table`
- [x] inline markup inside list items — `int-inline-in-list`
- [x] blockquote with inline markup — `int-blockquote-inline`
- [x] multiple paragraphs with mixed inline — `int-mixed-paragraphs`
- [x] asterisk-bullet list immediately followed by a differently-marked (dash) list — `int-mixed-list-markers`
- [x] code block in a list item — `int-code-in-list`

## Adversarial

- [x] empty document — `adv-empty`
- [x] unclosed bold/italic — `adv-unclosed-bold`
- [x] unclosed `<code>` block — `adv-unclosed-code`
- [x] unclosed footnote `((` — `adv-unclosed-footnote`
- [x] nested tables (not supported; parser must not crash) — `adv-nested-tables`
- [x] crossed formats — `adv-crossed-formats`
- [x] footnote closer inside a list item — `footnote-list-hides-closer`
- [x] headline markup after a code block — `adv-headline-after-code`
- [x] spaces inside delimiters — `adv-spaced-delimiters`
- [x] literal markup in a heading — `path-heading-inline`
- [x] definition list markers, which are text — `definition-list`

## Pathological

- [x] deeply nested lists (5+ levels) — `path-deep-nested-lists`
- [x] very wide table (20+ columns) — `path-wide-table`
- [x] paragraph with many consecutive inline spans — `path-many-inline-spans`
