# Textile Fixture Coverage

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
- [x] paragraph — `paragraph`
- [x] heading h1 (h1.) — `heading`
- [x] heading h2 (h2.) — `heading-h2`
- [x] heading h3–h6 — `heading-h3-h6`
- [x] unordered list (* item) — `list-unordered`
- [x] ordered list (# item) — `list-ordered`
- [x] nested list — `list-nested`
- [x] blockquote (bq.) — `rare-blockquote`
- [x] code block (bc.) — `code-block`
- [x] table — `table`
- [x] horizontal rule (---) — `horizontal-rule`
- [x] definition list (; term, : description) — `definition-list`
- [x] pre block (pre.) — `pre-block` (maps to code_block)
- [x] notextile block (notextile.) — `notextile-block`
- [x] extended block (bq..) — `rare-blockquote-extended` (multi-paragraph bq..)
- [x] footnote definition (fn1.) — `footnote`
- [x] extended code block (bc..) — `code-block-extended`
- [x] extended paragraph (p..) — `rare-paragraph-extended`
- [x] blockquote source (bq.:url) — `rare-blockquote-cite`
- [x] nested definition list (;; ::) — `definition-list-nested`
- [x] RedCloth definition list (- term := description) — `definition-list-redcloth`, `definition-list-redcloth-continued`
- [x] HTML block — `html-block`
- [x] text without a paragraph around it — `paragraph-bare`
- [x] comment (###.) — `rare-comment`
- [x] endnote definition and list (note#x. notelist.) — `rare-endnote`
- [x] link alias ([name]url) — `link-alias`
- [x] table signature, caption, row groups, columns — `table-signature`, `table-caption`, `table-row-groups`, `rare-table-columns`

## Inline constructs
- [x] italic (_text_ or __text__) — `italic`
- [x] bold (*text* or **text**) — `bold`
- [x] inline code (@text@) — `code-inline`
- [x] link ("label":url) — `link`
- [x] image (!url!) — `image`
- [x] strikethrough (-text-) — `rare-strikeout`
- [x] underline (+text+) — `rare-underline`
- [x] subscript (~text~) — `subscript`
- [x] superscript (^text^) — `superscript`
- [x] citation (??text??) — `citation`
- [x] acronym (ABC(title)) — `acronym`
- [x] footnote reference ([1]) — `footnote`
- [x] deleted text (-text-) — covered by `rare-strikeout` (same syntax as strikethrough)
- [x] inserted text (+text+) — covered by `rare-underline` (same syntax as underline)
- [x] span (%text%) — `span`
- [x] notextile inline (==raw==) — `notextile-inline`
- [x] line break (newline within paragraph) — `line-break`
- [x] soft break (newline, then space) — `soft-break`
- [x] bold and italic (** __) as opposed to strong and emphasis — `bold-italic-double`
- [x] endnote reference ([#x]) — `rare-endnote`
- [x] unlinked footnote reference ([1!]) — `rare-footnote-unlinked`
- [x] HTML tag and comment — `html-inline`
- [x] character reference — `entity`
- [x] source of a phrase (??:url text??) — `phrase-cite`
- [x] link showing its URL ("$":url) — `rare-link-self`
- [x] em dash (--) — not applicable: Textile transforms `--` to `&mdash;` at render time; lossless library keeps as-is
- [x] en dash (-) — not applicable: same as em dash; text passthrough preserves original
- [x] ellipsis (...) — not applicable: Textile renders `...` to `&hellip;`; library keeps literal text
- [x] typographic quotes — not applicable: transform at render time; library is lossless, keeps literal chars
- [x] dimension sign (xDIMx) — not applicable: render-time transform; library keeps literal text
- [x] registered/trademark/copyright symbols — not applicable: render-time HTML entities; library keeps literal

## Properties
- [x] block attributes (class, id, style, lang — p(class).) — `block-attrs`
- [x] inline span attributes (%{style}text%) — `inline-span-attrs`
- [x] table column alignment — `table-column-align` (combined _<. _>. _=. header+align)
- [x] table row attributes — `table-row-attrs`
- [x] table header row (|_. header|) — `table`
- [x] table cell alignment (|<. >. =. <>.|) — `table-cell-align`
- [x] image alt text (!url(alt)!) — `image`
- [x] image dimensions — not applicable: non-standard extension; standard Textile uses {style} attributes
- [x] link title ("label(title)":url) — `link-title`
- [x] list item continuation — `list-item-continuation`
- [x] code block language (bc(lang).) — `code-block-lang`
- [x] paragraph alignment (p<. p>. p=. p<>.) — `paragraph-align`
- [x] indentation (p(. p).) — covered by `block-attrs` (parsed as indent_left/indent_right props)
- [x] phrase attributes — `phrase-attrs`
- [x] link attributes — `link-attrs`
- [x] image alignment, class and link — `image-attrs`
- [x] list and list item attributes — `list-attrs`
- [x] attribute values with unusual characters — `attrs-any-characters`
- [x] list start and continuation (#5 #_) — `list-start`, `rare-list-continued`
- [x] colspan, rowspan, vertical alignment — `table-spans`

## Composition (integration)
- [x] nested blockquotes — `rare-blockquote-extended` (blockquote holds Vec<Block>, enabling multi-paragraph and nested content)
- [x] table with inline formatting in cells — `table-inline`
- [x] list item containing inline code — `list-with-code`
- [x] nested lists (unordered inside ordered) — `list-nested`, `nested-list-mixed`
- [x] heading with inline formatting — `heading-inline`
- [x] link containing formatted text — `link-formatted`
- [x] list directly after text — `list-after-text`
- [x] line break in table cell — `table-multiline-cell`
- [x] pipe within code in a cell — `table-code-pipe`
- [x] pipe within a link, comment or image in a cell — `table-pipe-in-link`
- [x] list in a table cell — `table-cell-list`
- [x] link alias in a list — `link-alias-in-list`
- [x] punctuation and brackets around links — `link-punctuation`
- [x] CRLF line ends — `crlf`

## Adversarial
- [x] empty document — `adv-empty`
- [x] unmatched markup delimiter — `adv-unmatched`
- [x] malformed link syntax — `adv-malformed-link` (parsed as plain text)
- [x] unclosed span — `adv-unclosed-span` (treated as plain text, no panic)
- [x] block type with invalid attribute — `adv-invalid-block-attr` (h7., h0. treated as paragraphs)
- [x] deeply nested inline markup — `adv-deeply-nested` (parsed without panic)
- [x] definition markers without space — `adv-definition-no-space`
- [x] delimiters within words — `adv-delimiters-in-words`
- [x] overlapping phrases — `adv-phrase-overlap`
- [x] signature within a block — `adv-signature-mid-block`
- [x] link overlapping a phrase — `adv-link-over-phrase`
- [x] list that starts below the first level — `adv-list-starts-nested`
- [x] unclosed table row — `adv-unclosed-row`

## Pathological
- [x] document with hundreds of sections — `path-many-sections` (50 sections)
- [x] very large table — `path-large-table` (20×10)
- [x] deeply nested lists — `path-deeply-nested-lists`
- [x] very long paragraph — `path-very-long-paragraph`
- [x] many footnotes — `path-many-footnotes` (20 refs + 20 defs)
