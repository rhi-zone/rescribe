# Zim Wiki Fixture Coverage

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

Zim wiki markup reference: https://zim-wiki.org/manual/Help/Wiki_Syntax.html

## Block constructs

- [x] paragraph — `paragraph`
- [x] heading h1 (`====== h1 ======`) — `heading`
- [x] heading h2 (`===== h2 =====`) — `heading-h2`
- [x] heading h3 (`==== h3 ====`) — `heading-h3`
- [x] heading h4 (`=== h4 ===`) — `heading-h4`
- [x] heading h5 (`== h5 ==`) — `heading-h5`
- [x] heading without closing signs — `heading-unclosed`
- [x] horizontal rule (`-----` or longer) — `horizontal-rule`
- [x] unordered list (`* item`) — `list-unordered`
- [x] ordered list (`1. item`) — `list-ordered`
- [x] nested list (one more tab per level) — `nested-list`
- [x] code block (`'''...'''`) — `code-block`
- [x] verbatim block, plain and indented — `verbatim-block`, `verbatim-indented`
- [x] verbatim block with only a blank line, or no line — `verbatim-blank-line`
- [x] `{{{code:` object — `code-object`
- [x] other plugin objects — `plugin-object`
- [x] line break in a paragraph — `line-break`
- [x] indented paragraph — `indented-paragraph`
- [x] page headers — `page-headers`
- [x] table — `table`
- [x] table with header row — `table-header`
- [x] `> text`, which Zim does not define and reads as text — `blockquote`

## Inline constructs

- [x] bold (`**text**`) — `bold`
- [x] italic (`//text//`) — `italic`
- [x] strikethrough (`~~text~~`) — `rare-strikeout`
- [x] monospace (`''text''`) — `rare-monospace`
- [x] subscript (`_{text}`) — `subscript`
- [x] superscript (`^{text}`) — `superscript`
- [x] link (`[[url]]` / `[[url|text]]`) — `link`
- [x] image (`{{./image.png}}`) — `rare-image`
- [x] bare URL — `autolink`
- [x] bare email address — `email-autolink`
- [x] tag (`@name`) — `tag`
- [x] anchor (`{{id: name}}`) — `anchor`
- [x] underline (`__text__`) — `underline`
- [x] inline verbatim (`''text''` — same as monospace in Zim) — covered by `rare-monospace`
- [x] WikiLink to sub-page (`[[+subpage]]`) — `wikilink-subpage`
- [x] interwiki link (`[[wp?PageName]]`) — `interwiki-link`
- [x] checked/unchecked checkbox items (`[ ]`, `[*]`, `[x]`, `[>]`, `[<]`) — `checkbox`, `checkbox-migrated`

## Properties

- [x] heading levels h3–h5 — `heading-h3`, `heading-h4`, `heading-h5`
- [x] link with display text — `link-display-text`
- [x] image in paragraph context — `image-in-paragraph`
- [x] table header row — `table-header`
- [x] table column alignment and wrapping — `table-alignment`
- [x] escapes in table cells — `table-escapes`
- [x] blank lines between the first rows of a table — `table-blank-lines`
- [x] image options and alternative text — `image-options`
- [x] list start number and letters — `list-letters`
- [x] Unicode bullet — `list-unicode-bullet`
- [x] stray pipes in links — `link-stray-pipes`

## Composition (integration)

- [x] inline markup inside table cells — `inline-in-table`
- [x] formatting in link labels — `link-formatted-label`
- [x] item of the other kind after a nested list — `list-after-nested`
- [x] inline markup inside list items — `inline-in-list`
- [x] image inside paragraph with text — `image-in-paragraph`
- [x] bullet list immediately followed by a differently-marked (ordered) list — `mixed-list-markers`

## Adversarial

- [x] empty document — `adv-empty`
- [x] unclosed bold/italic — `adv-unclosed-bold`
- [x] unclosed `'''` code block — `adv-unclosed-code`
- [x] link with no closing `]]` — `adv-unclosed-link`
- [x] table with missing closing row — `adv-unclosed-table`
- [x] one table row alone — `adv-single-table-row`
- [x] four dashes — `adv-short-rule`
- [x] dashes on the first line — `adv-rule-first-line`
- [x] markup across lines — `adv-markup-across-lines`
- [x] overlapping markup — `adv-overlapping-markup`
- [x] link without a target — `adv-empty-link`
- [x] unclosed object — `adv-unclosed-object`
- [x] heading without a space — `adv-heading-without-space`
- [x] extra closing brackets after a link — `adv-link-brackets`

## Pathological

- [x] long list (20 items) — `path-deep-nesting`
- [x] very wide table (20 columns) — `path-wide-table`
- [x] heading containing inline markup — `path-heading-inline`
- [x] paragraph with many consecutive inline spans — `path-many-inline-spans`
