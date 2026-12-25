# txt2tags Fixture Coverage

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

The first three lines of a txt2tags file are always the header (title, author, date); a file without a
header starts with a blank line. So every input here except `document-header`, `header-fixed-lines` and
`adv-headerless-code` starts with a blank line. The references are the markup rules (https://txt2tags.org/rules.html), the
user guide and the reference implementation.

## Block constructs
- [x] paragraph — `paragraph`
- [x] heading h1 (= Heading =) — `heading`
- [x] heading h2 (== Heading ==) — `heading-h2`
- [x] numbered heading (+ Heading +) — `heading-numbered`
- [x] heading h3 (=== Heading ===) — `heading-h3`
- [x] heading h4 (==== Heading ====) — `heading-h4`
- [x] heading h5 (===== Heading =====) — `heading-h5`
- [x] numbered heading h2 (++ Heading ++) — `heading-numbered-h2`
- [x] numbered heading h3 (+++ Heading +++) — `heading-numbered-h3`
- [x] unordered list (- item) — `list-unordered`
- [x] ordered list (+ item) — `list-ordered`
- [x] definition list (: term / definition) — `definition-list`
- [x] nested list — `nested-list`
- [x] blockquote (\t indent) — `blockquote`
- [x] code block (``` ... ```) — `code-block`
- [x] horizontal rule (20+ dashes/equals/underscores) — `horizontal-rule`
- [x] title label — `heading-label`
- [x] titles have no inline markup — `heading-no-markup`
- [x] nested quote — `nested-quote`
- [x] several paragraphs in a list item — `list-item-paragraphs`
- [x] list closed by two blank lines — `list-close`
- [x] sublist closed by an empty item — `list-close-item`
- [x] table — `table`
- [x] table with header row — `table-header`
- [x] image ([image.png]) — `image`
- [x] raw area (""" ... """) — `raw-block`
- [x] tagged area (''' ... ''') — `tagged-block`
- [x] one-line verbatim, raw and tagged — `one-line-areas`
- [x] raw and tagged areas inside a paragraph — `area-in-paragraph`
- [x] raw area inside a quote — `area-in-quote`
- [x] verbatim line closes a paragraph — `code-closes-paragraph`
- [x] cell alignment and column span — `table-align-span`
- [x] empty cell — `table-empty-cell`
- [x] centered table, table without border — `table-centered`
- [x] strong line (=) — `strong-line`
- [x] comment area — `comment-area`
- [x] comment inside a paragraph — `comment-in-paragraph`
- [x] comment between table rows — `table-comment`
- [x] setting (%!key: value) — `setting`
- [x] include that is not carried out — `setting-include`
- [x] table of contents macro — `toc`
- [x] comment line (%) — `rare-comment`

## Inline constructs
- [x] italic (//text//) — `italic`
- [x] bold (**text**) — `bold`
- [x] strikethrough (--text--) — `strikethrough`
- [x] underline (__text__) — `rare-underline`
- [x] inline code (``text``) — `rare-code-inline`
- [x] link ([label url]) — `link`
- [x] plain URL and e-mail address — `link-bare`
- [x] plain URL that ends before a non-ASCII letter — `link-bare-word-after`
- [x] no link right after an underline mark — `underline-address`
- [x] link to a local file or anchor — `link-local`
- [x] image as link label — `link-image`
- [x] macro — `macro`
- [x] greedy marks — `rare-greedy-marks`
- [x] verbatim (""text"") — `verbatim-inline`
- [x] tagged inline (''text'') — `tagged-inline`
- [x] line break — `line-break`

## Properties
- [x] document header (title, author, date — lines 1-3) — `document-header`
- [x] header is recognized by position only — `header-fixed-lines`

## Composition (integration)
- [x] table with inline formatting in cells — `comp-table-inline`
- [x] blockquote containing text — `comp-blockquote-list`
- [x] list item with inline code — `comp-list-code`
- [x] heading followed immediately by list — `comp-heading-list`
- [x] link inside bold — `comp-link-bold`

## Adversarial
- [x] empty document — `adv-empty`
- [x] unknown / unrecognized construct — `adv-unknown`
- [x] heading without closing marker — `adv-heading-no-close`
- [x] malformed table — `adv-malformed-table`
- [x] unclosed code block — `adv-unclosed-code`
- [x] link with missing closing bracket — `adv-link-no-close`
- [x] marks with spaces inside — `adv-unglued-marks`
- [x] marks across lines — `adv-marks-across-lines`
- [x] title inside a list — `adv-title-in-list`
- [x] code area on the header lines — `adv-headerless-code`

## Pathological
- [x] document with many sections — `path-many-sections`
- [x] very large table — `path-large-table`
- [x] list with many items — `path-deep-nested-list`
- [x] very long paragraph — `path-long-paragraph`
- [x] heading at every level — `path-all-headings`
