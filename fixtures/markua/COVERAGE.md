# Markua Fixture Coverage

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

The reference is the Markua 0.30 specification (https://markua.com).

## Block constructs
- [x] paragraph — `paragraph`
- [x] heading h1 (# Heading) — `heading`
- [x] heading h2 (## Heading) — `heading-h2`
- [x] heading h3 — `heading-h3`
- [x] heading h4 — `heading-h4`
- [x] heading h5 — `heading-h5`
- [x] heading h6 — `heading-h6`
- [x] unordered list — `list-unordered`
- [x] ordered list — `list-ordered`
- [x] nested list — `list-nested`, `path-nested-lists`
- [x] several bullet items — `nested-list`
- [x] loose list — `list-loose`
- [x] ordered list with a start number — `list-start`
- [x] definition list — `definition-list`
- [x] several definitions, several paragraphs in one — `definition-list-multiple`
- [x] blockquote (> ) — `rare-blockquote`
- [x] code block fenced with backticks — `code-block`
- [x] code block fenced with tildes — `code-block-tildes`
- [x] indented code block — `code-block-indented`
- [x] setext heading — `heading-setext`
- [x] HTML block and comment — `html-raw`
- [x] footnote definition — `footnote-ref`
- [x] endnote definition with several paragraphs — `endnote`
- [x] link definition — `link-reference`
- [x] attribute list above a block, `{#id}` — `attributes-block`
- [x] `^` paragraph continuation — `paragraph-continuation`
- [x] settings block — `settings`
- [x] directive — `directive`
- [x] quiz: question, choice, answer, hint — `quiz`
- [x] `{aside}`, `{blurb}`, `{blockquote}` with attributes — `special-block-braces`
- [x] several lines of a hint — `quiz-hint-blocks`
- [x] written answer, several answers — `quiz-written-answer`
- [x] `{exercise}`, `{answer}` — `exercise`
- [x] `{book}`, `{course}`, `only` — `book-course`
- [x] LaTeX and AsciiMath figures — `math-figure`
- [x] settings as JSON, repeated key — `settings-json`
- [x] settings after a byte order mark — `settings-byte-order-mark`
- [x] image, video, audio and code from files as figures — `figure`
- [x] horizontal rule (--- or ***) — `horizontal-rule`
- [x] image (![alt](url)) — `image`
- [x] special block (A> / W> / T> etc.) — `rare-special-block`
- [x] aside block (A> ) — `special-block-aside`
- [x] blurb block (B> ) — `special-block-blurb`
- [x] center block (C> ) — `special-block-center`
- [x] question block (Q> ) — `special-block-question`
- [x] warning block (W> ) — `special-block-warning`
- [x] information block (I> ) — `special-block-information`
- [x] error block (E> ) — `special-block-error`
- [x] tip block (T> ) — `special-block-tip`
- [x] discussion block (D> ) — `special-block-discussion`
- [x] exercise block (X> ) — `special-block-exercise`
- [x] table (GFM pipe table) — `table`
- [x] column alignment, escaped pipe — `table-alignment`
- [x] page break ({pagebreak}) — `page-break`

## Inline constructs
- [x] italic (*text* or _text_) — `italic`
- [x] bold (**text** or __text__) — `bold`
- [x] strikethrough (~~text~~) — `strikethrough`
- [x] inline code (`text`) — `code-inline`
- [x] link ([text](url)) — `link`
- [x] subscript (~text~) — `subscript`
- [x] superscript (^text^) — `superscript`
- [x] superscript of punctuation — `superscript-punctuation`
- [x] footnote reference ([^label]) — `footnote-ref`
- [x] endnote reference ([^^label]) — `endnote`
- [x] index entry (word{i: "entry"}) — `index-term`
- [x] attribute list on a span, word or element — `attributes-inline`
- [x] LaTeX and AsciiMath — `math-inline`
- [x] dollar signs as text — `math-dollar-text`
- [x] reference links, undefined reference — `link-reference`
- [x] autolinks — `link-autolink`
- [x] image title — `image-title`
- [x] underline (italicize-underlines: false) — `underline`
- [x] emoji — `emoji`
- [x] fill-in blank — `blank`
- [x] dashes and ellipsis — `typography`
- [x] escapes and character references — `escapes`
- [x] raw HTML — `html-raw`
- [x] line break (two spaces), soft break — `line-break-spaces`
- [x] line break (backslash-newline) — `line-break`

## Properties
- [x] code block language — `code-block`

## Composition (integration)
- [x] special block containing a list — `comp-special-block-list`, `special-block-children`
- [x] code block inside a blockquote — `comp-code-in-blockquote`
- [x] nested inline formatting — `comp-nested-inline`
- [x] link with formatted label — `comp-link-formatted`
- [x] heading with inline code — `comp-heading-with-code`
- [x] bullet list immediately followed by a differently-marked (ordered) list — `comp-mixed-list-markers`
- [x] list item with several kinds of blocks — `comp-list-item-blocks`
- [x] whole chapter — `oracle`

## Adversarial
- [x] empty document — `adv-empty`
- [x] unclosed special block — `adv-unclosed-special-block`
- [x] unknown special block type — `adv-unknown-special-block`
- [x] unmatched inline delimiter — `adv-unmatched-delimiter`
- [x] unclosed code fence — `adv-unclosed-fence`
- [x] unclosed brace block — `adv-unclosed-brace-block`
- [x] malformed attribute list — `adv-malformed-attributes`

## Pathological
- [x] document with many chapters — `path-many-chapters`
- [x] many special blocks of different types — `path-many-special-blocks`
- [x] many list items — `path-deeply-nested-lists`
- [x] nested lists — `path-nested-lists`
- [x] thousands of nested blockquotes — `path-nested-quotes`
