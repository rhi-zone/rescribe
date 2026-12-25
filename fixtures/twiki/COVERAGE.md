# TWiki Fixture Coverage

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

TWiki markup reference: https://twiki.org/cgi-bin/view/TWiki/TextFormattingRules

## Block constructs

- [x] paragraph — `paragraph`
- [x] heading h1 (`---+`) — `heading`
- [x] heading h2 (`---++`) — `heading-h2`
- [x] heading h3–h6 (`---+++` through `---++++++`) — `heading-h3-h6`
- [x] horizontal rule (`---`) — `horizontal-rule`
- [x] unordered list (`   *`) — `list-unordered`
- [x] ordered list (`   1.`) — `list-ordered`
- [x] nested list (2+ levels) — `nested-list`
- [x] definition list (`   $ term: definition`) — `definition-list`
- [x] code block / verbatim (`<verbatim>`) — `code-block`
- [x] table (pipe-based `|`) — `table`
- [x] table with header row (`*bold cell*` or `|*header*|`) — `table-header`
- [x] blockquote (indented text via `<blockquote>`) — `blockquote`
- [x] `%INCLUDE{}%` macro — `include-macro`
- [x] `%TOC%` macro — `toc-macro`
- [x] HTML passthrough — `html-passthrough`
- [x] heading left out of the TOC (`---+!!`) — `heading-no-toc`
- [x] empty heading — `rare-heading-empty`
- [x] rule followed by text (`----- text`) — `rare-rule-with-text`
- [x] ordered list types (`A.` `a.` `I.` `i.`) — `list-styles`
- [x] list item over several lines — `list-item-continuation`
- [x] icon list (`   * icon:name`) — `icon-list`
- [x] deprecated definition list (`   term: definition`) — `rare-definition-list-legacy`
- [x] `<literal>` — `literal`
- [x] HTML comment — `html-comment`
- [x] `<pre>` — `pre-entities`
- [x] attributes on `<verbatim>` and `<blockquote>` — `tag-attributes`
- [x] `<verbatim>` within a line — `verbatim-mid-line`
- [x] table cell over several lines (`|>> ... <<|`) — `table-multiline-cell`
- [x] HTML heading — `html-heading`
- [x] `<hr />` in a list — `html-rule-in-list`
- [x] `!!` after a space in a heading — `heading-no-toc-spaced`

## Inline constructs

- [x] bold (`*text*`) — `bold`
- [x] italic (`_text_`) — `italic`
- [x] bold+italic (`__text__`) — `rare-bold-italic`
- [x] bold fixed-width (`==text==`) — `rare-bold-fixed`
- [x] inline code / fixed-width (`=text=`) — `code-inline`
- [x] strikethrough (`<del>text</del>`) — `strikethrough`
- [x] underline (`<u>text</u>`) — `underline`
- [x] subscript (`<sub>text</sub>`) — `subscript`
- [x] superscript (`<sup>text</sup>`) — `superscript`
- [x] link (`[[url]]` / `[[url][text]]`) — `link`
- [x] WikiWord auto-link — `wikiword`
- [x] `[[WikiWord][display]]` link — `wikiword-link`
- [x] image (`<img src=...>`) — `image`
- [x] forced line break (`%BR%`) — `line-break`
- [x] `%VARIABLE%` macro expansion — `variable-macro`
- [x] color (`%RED%text%ENDCOLOR%`) — `color-macro`
- [x] link without text (`[[link]]`) — `link-bare`
- [x] WikiWord with a web (`Web.TopicName`) — `wikiword-web`
- [x] automatic URL link — `autolink-url`
- [x] automatic e-mail link — `autolink-email`
- [x] `<noautolink>` — `noautolink`
- [x] anchor (`#AnchorName`) — `anchor`
- [x] escape (`!`) before links and variables — `escapes`
- [x] HTML character reference — `html-entity`
- [x] `<nop>` — `nop`
- [x] `%VBAR%`, `%CARET%` — `vbar-caret`
- [x] `<sticky>` — `sticky`
- [x] HTML element such as `<span class=...>` — `html-element`
- [x] `<script>` — `script`
- [x] comment within text — `comment-in-text`

## Properties

- [x] heading levels h3–h6 — `heading-levels`
- [x] link display text — `link-display`
- [x] table header cells — covered by `table-header`
- [x] table cell alignment (`|  centered  |`, `|      right |`) — `table-align`
- [x] column span (`||`) — `table-colspan`
- [x] row span (`|^|`) — `table-rowspan`
- [x] row split over lines (`\`) — `table-split-row`

## Composition (integration)

- [x] nested lists (2+ levels) — `nested-lists-2`
- [x] inline markup inside table cells — `inline-in-table`
- [x] inline markup inside list items — `inline-in-list`
- [x] `<verbatim>` inside table cell — `verbatim-in-table`
- [x] bullet list immediately followed by a differently-marked (ordered) list — `mixed-list-markers`
- [x] block inside a list item — `block-in-list`
- [x] blocks inside a blockquote — `blockquote-blocks`
- [x] variable over several lines — `multiline-macro`
- [x] variable with a blank line — `macro-blank-line`

## Adversarial

- [x] empty document — `adv-empty`
- [x] unclosed bold/italic — `adv-unclosed-bold`
- [x] unclosed `<verbatim>` block — `adv-unclosed-verbatim`
- [x] table with missing closing `|` — `adv-missing-pipe`
- [x] WikiWord that should not be linked (escaped with `!`) — `adv-escaped-wikiword`
- [x] emphasis indicators that are not emphasis — `adv-emphasis-boundaries`
- [x] unclosed variable — `adv-unclosed-macro`

## Pathological

- [x] deeply nested lists (5+ levels) — `deep-nested-list`
- [x] very wide table (20+ columns) — `wide-table`
- [x] heading containing inline markup — `heading-inline-markup`
- [x] paragraph with many consecutive inline spans — `many-inline-spans`
