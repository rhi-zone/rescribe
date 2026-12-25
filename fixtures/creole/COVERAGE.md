# Creole Fixture Coverage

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

Creole 1.0 is a lightweight wiki markup standard defined at wikicreole.org.

## Block constructs

- [x] paragraph — `paragraph`
- [x] heading h1 — `heading`
- [x] heading h2 — `heading-h2`
- [x] heading h3–h6 — `heading-h3-h6`
- [x] horizontal rule (`----`) — `horizontal-rule`
- [x] unordered list (`*`) — `list-unordered`
- [x] ordered list (`#`) — `list-ordered`
- [x] nested list (mixed ordered/unordered, 2+ levels) — `nested-list`
- [x] preformatted / code block (`{{{...}}}`) — `code-block`
- [x] table — `table`
- [x] forced line break (`\\`) — `line-break`
- [x] definition list (`;` term / `:` description) — `definition-list`
- [x] indented paragraph with `>` (Additions), nested — `blockquote`, `blockquote-nested`
- [x] indented paragraph with `:` (Additions) — `blockquote-colon`
- [x] definition on its title's line; several definitions — `rare-definition-same-line`, `rare-definition-several`
- [x] heading with unbalanced or no closing signs — `rare-heading-unbalanced`
- [x] list item over several lines — `comp-list-multiline`
- [x] vertical table headers — `rare-table-vertical-header`
- [x] closing braces and markup in a preformatted block — `rare-code-block-braces`, `rare-code-block-markup`, `rare-code-block-tab-before-braces`

## Inline constructs

- [x] bold (`**text**`) — `bold`
- [x] italic (`//text//`) — `italic`
- [x] inline nowiki / code (`{{{text}}}`) — `rare-code-inline`
- [x] link (`[[url]]` / `[[url|text]]`) — `link`
- [x] link without description — `rare-link-bare`
- [x] free-standing URL — `link-free`
- [x] link description is literal; image in link — `rare-link-description-literal`, `comp-image-in-link`
- [x] inline nowiki ending in braces — `rare-nowiki-trailing-brace`
- [x] placeholder (`<<<…>>>`) — `rare-placeholder`
- [x] monospace (`##text##`, Additions) — `monospace`
- [x] superscript (`^^text^^`, Additions) — `superscript`
- [x] subscript (`,,text,,`, Additions) — `subscript`
- [x] underline (`__text__`, Additions) — `underline`
- [x] plug-in (`<<body>>`, Additions) — `plugin`
- [x] alternate link syntax (`[[text -> url]]`, Additions) — `link-arrow`, `rare-link-arrow-with-pipe`
- [x] image (`{{url}}` / `{{url|alt}}`) — `rare-image`
- [x] bold+italic combined — `bold-italic`
- [x] escape character (`~`) — `escape`, `escape-url`, `rare-escape-blank`

## Properties

- [x] heading levels h3–h6 — `heading-h3-h6`
- [x] link with explicit display text — `link` (tests `url` and child text)
- [x] image with alt text — `rare-image` (tests `url` and `alt`)
- [ ] table cell alignment (extension) — (not part of Creole 1.0 spec)

## Composition (integration)

- [x] nested lists (2+ levels) — `nested-list`
- [x] inline markup inside table cells — `comp-inline-in-table`
- [x] inline markup inside list items — `comp-inline-in-list`
- [x] list immediately following heading — `comp-list-after-heading`
- [x] multiple paragraphs with mixed inline — `comp-mixed-paragraphs`
- [x] bold/italics across lines, not paragraphs — `comp-italic-across-lines`
- [x] bold at line start versus nested list — `rare-bold-at-line-start`
- [x] list directly after a definition — `comp-list-after-definition`
- [x] mixed nested lists — `comp-list-mixed`
- [x] pipes inside links and nowiki in cells — `comp-table-pipes`
- [x] link inside italics — `comp-link-in-italic`
- [x] rule interrupting a paragraph — `rare-rule-in-paragraph`
- [x] whole page — `e2e-page`

## Adversarial

- [x] empty document — `adv-empty`
- [x] unclosed bold/italic — `adv-unclosed-bold`
- [x] unclosed `{{{` preformatted block — `adv-unclosed-nowiki`
- [x] link with no closing `]]` — `adv-unclosed-link`
- [x] image with no closing `}}` — `adv-unclosed-image`
- [x] plug-in with no closing `>>` — `adv-unclosed-plugin`
- [x] table row with missing closing `|` — `adv-table-missing-pipe`
- [x] seven equal signs — `adv-heading-level-7`
- [x] five hyphens — `adv-rule-five-hyphens`

## Pathological

- [x] deeply nested lists (5+ levels) — `path-deep-list`
- [x] very wide table (20+ columns) — `path-wide-table`
- [x] heading containing inline markup — `path-heading-inline`; Creole 1.0 leaves open whether
  headings parse markup, and these fixtures keep it literal
- [x] paragraph with many consecutive inline spans — `path-many-inlines`
- [x] deeply nested bold and italics — `path-deep-emphasis`
