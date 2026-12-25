# BBCode Fixture Coverage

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

## Block constructs

- [x] paragraph (plain text block) — `paragraph`
- [x] unordered list ([list]) — `list-unordered`
- [x] ordered list ([list=1]) — `list-ordered`
- [x] code block ([code]) — `code-block`
- [x] table ([table] / [tr] / [td]) — `table`
- [x] table with header ([th]) — `table-header`
- [x] blockquote ([quote]) — `rare-blockquote`
- [x] named/attributed quote ([quote=Author]) — `quote-attributed`
- [x] horizontal rule ([hr]) — `horizontal-rule`
- [x] heading ([h1]–[h6]) — `heading`
- [x] center alignment ([center]) — `align-center`
- [x] left/right alignment ([left] / [right]) — `align-left-right`
- [x] indented block ([indent]) — `indent`
- [x] spoiler ([spoiler]) — `spoiler`
- [x] preformatted ([pre]) — `preformatted`
- [x] blank line in a heading — `heading-blank-line`
- [x] leading spaces and extra blank lines — `whitespace`
- [x] line break inside a paragraph — `line-break`
- [x] quote with several paragraphs — `quote-paragraphs`

## Inline constructs

- [x] bold ([b]) — `bold`
- [x] italic ([i]) — `italic`
- [x] underline ([u]) — `underline`
- [x] strikethrough ([s]) — `rare-strikeout`
- [x] subscript ([sub]) — `subscript`
- [x] superscript ([sup]) — `superscript`
- [x] inline code ([icode]) — `rare-code-inline`
- [x] color ([color=...]) — `span-color`
- [x] link ([url]) — `link`
- [x] link with display text ([url=href]text[/url]) — `link`
- [x] image ([img]) — `image`
- [x] image with dimensions ([img=WxH]) — `image-dimensions`
- [x] font size ([size=N]) — `span-size`
- [x] font name ([font=name]) — `span-font`
- [x] email link ([email]) — `email`
- [x] noparse / no bbcode ([noparse]) — `noparse`
- [x] link without argument ([url]target[/url]) — `url-plain`
- [x] link target containing a tag name in brackets — `url-with-tag`
- [x] image URL on its own line — `image-line-ends`
- [x] email with label ([email=address]) — `email-label`
- [x] highlight ([highlight]) — `highlight`
- [x] video ([youtube]) — `media`
- [x] video with argument ([video=provider;id], [media=provider]) — `media-argument`
- [x] thread, post and attachment tags — `board-links`

## List structure

- [x] list item ([*]) — `list-item`
- [x] nested list — `list-nested`
- [x] list item with inline markup — `list-item-markup`

## Properties

- [x] color value on span — `span-color`
- [x] url attribute on link — `link`
- [x] size attribute on font — `prop-size`
- [x] language/type attribute on code block — `prop-code-language`
- [x] named quote attribution — `quote-attributed`
- [x] phpBB quote attributes, quoted argument with escapes — `quote-phpbb`
- [x] vBulletin quote post number — `quote-vbulletin`
- [x] list style ([list=a]) — `list-alpha`
- [x] spoiler title — `spoiler-title`
- [x] table options — `table-options`
- [x] image attributes ([img width=… alt=…]) — `image-attributes`
- [x] code language by name ([code lang=…]) — `attr-code-language`
- [x] list type and start ([list type=… start=…]) — `attr-list`
- [x] link title, quoted target, spaces before the bracket — `attr-link`
- [x] attributes on other tags — `attr-any-tag`

## Composition (integration)

- [x] bold inside list item — `comp-bold-in-list`
- [x] link inside table cell — `comp-link-in-table`
- [x] color + bold combined — `comp-color-bold`
- [x] code block inside blockquote — `comp-code-in-quote`
- [x] nested lists — `comp-nested-lists`
- [x] image inside link — `comp-image-in-link`
- [x] blocks and text on one line — `comp-one-line`
- [x] nested quotes — `comp-nested-quotes`
- [x] tag nested in itself — `comp-same-tag-nesting`
- [x] formatting across paragraphs and quotes — `comp-bold-across-blocks`
- [x] list inside table cell — `comp-list-in-table`
- [x] formatting that starts in a list item or quote and ends after it — `comp-bold-out-of-blocks`
- [x] color in another color, across paragraphs — `comp-color-in-color`

## Rare

- [x] mixed-case tags — `rare-mixed-case`
- [x] rule as a tag pair — `rare-hr-pair`
- [x] aliases (strike, inlinecode, nobbc, plain, php, html, h=N) — `rare-aliases`

## Adversarial

- [x] empty document — `adv-empty`
- [x] unclosed tag ([b] with no [/b]) — `adv-unclosed-tag`
- [x] unknown/unrecognized tag ([foo]) — `adv-unknown-tag`
- [x] mismatched closing tag ([b]...[/i]) — `adv-mismatched-tag`
- [x] tag with no content — `adv-empty-tag`
- [x] stray closing tag ([/b] with no open) — `adv-stray-close`
- [x] deeply nested unclosed tags — `adv-deeply-nested-unclosed`
- [x] misnested tags — `adv-misnested`
- [x] unclosed [code] — `adv-unclosed-code`
- [x] missing required argument — `adv-missing-argument`
- [x] text directly in a list — `adv-text-in-list`
- [x] unclosed heading — `adv-unclosed-heading`
- [x] link in a link — `adv-link-in-link`

## Pathological

- [x] very long line (>1 KB) — `path-long-line`
- [x] deeply nested formatting tags — `path-deeply-nested`
- [x] very large table — `path-large-table`
- [x] list with many items — `path-many-list-items`
- [x] very deep nesting — `path-too-deep`

## End-to-end

- [x] whole forum post — `e2e-forum-post`
