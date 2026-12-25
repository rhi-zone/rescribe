# Djot Fixture Coverage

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

Djot is a light markup language designed by John MacFarlane as a CommonMark successor
with an unambiguous grammar and richer inline/block extensibility.

## Block constructs
- [x] paragraph — `paragraph`
- [x] heading (ATX-style, levels 1–6) — `heading`
- [x] heading h2 — `heading-h2`
- [x] heading h3–h6 individually — `heading-h3`, `heading-h4`, `heading-h5`, `heading-h6`
- [x] fenced code block — `code-block`
- [x] blockquote (`>`) — `rare-blockquote`
- [x] unordered list — `list-unordered`
- [x] ordered list — `list-ordered`
- [x] horizontal rule — `horizontal-rule`
- [x] table — `table`
- [x] table with caption (`^` line after the table) — `table-caption`
- [x] task list — `task-list`
- [x] footnote definition — `footnote`
- [x] div (fenced with `:::`) — `div`
- [x] raw block — `raw-block`
- [x] definition list — `definition-list`
- [x] block-level attributes (`{.class #id key=val}`) — `block-attributes`
- [x] thematic break (alternative forms) — `thematic-break-alt`

- [x] heading continued over several lines — `heading-continuation`
- [x] heading directly after a heading of another level — `heading-adjacent-levels`
- [x] heading not interrupted by other block markers — `heading-uninterrupted`
- [x] paragraph not interrupted by block markers — `paragraph-uninterrupted`
- [x] lazy continuation in containers — `lazy-continuation`
- [x] tight and loose lists — `list-tightness`
- [x] list split by a change of marker style — `list-style-change`
- [x] code block with tilde fence — `code-block-tilde`
- [x] code block closed by its container — `code-block-implicit-close`
- [x] table without header, with alignments — `table-headerless`
- [x] footnote with several blocks — `footnote-blocks`
- [x] nested divs — `div-nested`
- [x] accumulating and multi-line block attributes — `block-attributes-stacked`
- [x] block attributes on table, list, thematic break, div, raw block — `attributes-on-blocks`
- [x] reference definition with attributes and split URL — `reference-attributes`
- [x] attributes of a reference definition on its links — `reference-attributes-inherited`
- [x] implicit heading reference — `heading-reference`
- [x] generated heading identifier — `heading-id`, `heading-id-collision`
- [x] caption over several lines — `table-caption-lines`

## Inline constructs
- [x] emphasis (italic, `_..._`) — `italic`
- [x] strong (bold, `*...*`) — `bold`
- [x] strikethrough (`{-...-}`) — `rare-strikeout`
- [x] underline (`{+...+}`) — `underline`
- [x] mark / highlight (`{=...=}`) — `mark`
- [x] subscript (`~...~`) — `subscript`
- [x] superscript (`^...^`) — `superscript`
- [x] inline code (`` `...` ``) — `code-inline`
- [x] link (`[text](url)`) — `link`
- [x] image (`![alt](url)`) — `image`
- [x] hard line break — `line-break`
- [x] soft line break — `soft-break`
- [x] raw inline — `raw-inline`
- [x] footnote reference — `footnote`
- [x] span (`[text]{attrs}`) — `span`
- [x] math inline — `math`
- [x] math display — `math-display`
- [x] autolink (`<url>`) — `autolink`
- [x] smart punctuation (em-dash, en-dash, ellipsis, smart quotes) — `smart-punctuation`
- [x] insert (`{+...+}`) — `insert`
- [x] delete (`{-...-}`) — `delete`

- [x] matched quotation marks — `smart-quotes`
- [x] apostrophe and forced quotation marks — `smart-quotes-unmatched`
- [x] backslash escape and non-breaking space — `escapes`
- [x] symbol (`:name:`) — `symbol`
- [x] email autolink — `autolink-email`
- [x] full and collapsed reference links, reference image — `link-reference`, `reference-attributes`
- [x] attributes on a word and on inline containers — `inline-attributes`
- [x] attributes on verbatim, math, raw, symbol, footnote reference, autolink — `attributes-on-leaves`
- [x] comments and unattached attributes — `comments`
- [x] braced delimiters — `emphasis-braced`

## Properties
- [x] fenced code block language — `code-block-lang`, `code-block-lang-braces`
- [x] heading level — `heading`, `heading-h2`, `heading-h3`, `heading-h4`, `heading-h5`, `heading-h6`
- [x] link title — `link-title`
- [x] image alt text — `image`
- [x] image title — `image-title`
- [x] task list item checked state — `task-list`
- [x] block-level class attribute — `block-attributes`
- [x] block-level id attribute — `block-attributes`
- [x] span class attribute — `span`
- [x] inline-level id attribute — `link-title`
- [x] div class attribute — `div`
- [x] raw block format — `raw-block`
- [x] raw inline format — `raw-inline`
- [x] footnote reference label — `footnote`
- [x] table cell alignment — `table-alignment`
- [x] ordered list style (decimal, roman, alpha) — `list-alpha`, `list-roman`
- [x] ordered list start number — `list-ordered-start`

## Composition (integration)
- [x] emphasis inside table cell — `emphasis-in-table`
- [x] footnote inside list item — `footnote-in-list`
- [x] math inside blockquote — `math-in-blockquote`
- [x] span with attributes inside heading — `span-in-heading`
- [x] div containing list and table — `div-with-list-and-table`
- [x] nested lists — `nested-lists`
- [x] raw block inside div — `raw-block-in-div`
- [x] strikethrough inside emphasis — `strikethrough-in-emphasis`
- [x] code block inside list item — `code-block-in-list`
- [x] link inside strong — `link-in-strong`

## End-to-end
- [x] realistic multi-section document — `e2e-multi-section`
- [x] document using div, span, attributes, math, footnotes — `e2e-rich`

## Rare
- [x] blockquote — `rare-blockquote`
- [x] strikethrough — `rare-strikeout`
- [x] spaced thematic break — `rare-thematic-break`
- [x] autolink — `autolink`
- [x] smart punctuation — `smart-punctuation`
- [x] insert / delete inline — `rare-insert-delete`
- [x] definition list — `definition-list`
- [x] ordered list with letter numbering — `list-alpha`
- [x] ordered list with roman numerals — `list-roman`
- [x] nested spans with multiple attributes — `nested-spans`
- [x] block attribute on fenced code block — `block-attr-on-code`
- [x] link reference definition — `link-reference`

- [x] delimiter precedence — `delimiter-precedence`
- [x] backticks in verbatim — `code-inline-backticks`
- [x] split URL and parentheses in URL — `link-url-forms`
- [x] escaped pipe and pipe in verbatim in a cell — `table-escaped-pipe`
- [x] several headers in a table — `table-multiple-headers`
- [x] nested divs with equal fences — `div-equal-fences`
- [x] list marker that is letter and numeral — `list-ambiguous`
- [x] letters that are no numeral — `list-invalid-roman`
- [x] line break next to a backtick — `code-inline-newline`, `math-display-lines`
- [x] attributes at the end of a div — `div-trailing-attributes`
- [x] padded separator cells — `table-separator-spaces`
- [x] second caption, caption without a table — `table-caption-second`, `caption-without-table`
- [x] comment over unindented lines — `comment-lines`
- [x] brackets in link text — `link-nested-brackets`
- [x] footnote reference in superscript — `footnote-in-superscript`
- [x] blanks after a reference definition — `reference-trailing-blanks`

## Adversarial
- [x] empty document — `adv-empty`
- [x] whitespace-only document — `adv-whitespace-only`
- [x] unclosed fenced code block — `adv-unclosed-fence`
- [x] unclosed inline markup — `adv-unclosed-inline`
- [x] broken link (no closing paren) — `adv-broken-link`
- [x] malformed attribute block (`{...` unclosed) — `adv-malformed-attr`
- [x] malformed table — `adv-malformed-table`
- [x] unclosed verbatim — `adv-unclosed-verbatim`
- [x] undefined link reference — `adv-undefined-reference`
- [x] footnote reference with no definition — `adv-footnote-no-def`
- [x] deeply nested divs — `adv-nested-divs`

## Pathological
- [x] 1000-item list — `path-large-list`
- [x] deeply nested divs (100 levels) — `path-deep-divs`
- [x] very long paragraph (>64 KB) — `path-long-paragraph`
- [x] large table (many rows/columns) — `path-large-table`
- [x] many footnotes — `path-many-footnotes`
- [x] document with many span attributes — `path-many-spans`
