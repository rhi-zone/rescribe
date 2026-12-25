# Typst Fixture Coverage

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

Reference: Typst documentation — https://typst.app/docs/

## Block constructs

- [x] paragraph — `paragraph`
- [x] heading level 1 (= Heading) — `heading`
- [x] heading level 2 (== Heading) — `heading-h2`
- [x] heading level 3 (=== Heading) — `heading-h3`
- [x] heading level 4–6 — `heading-h6`
- [x] unordered list (- item) — `list-unordered`
- [x] ordered list (+ item or 1. item) — `list-ordered`
- [x] definition / term list (/ term: desc) — `definition-list`
- [x] code block (``` ``` ```) — `code-block`
- [x] blockquote (#quote[...]) — `blockquote`
- [x] figure (#figure(...)) — `figure`
- [x] table (#table(...)) — `table`
- [x] display math ($$ ... $$) — `math-display`
- [x] raw block (#raw(...)) — `raw-block`
- [x] grid (#grid(...)) — `grid`
- [x] horizontal line (--- / #line) — `horizontal-line`
- [x] bibliography (#bibliography) — `bibliography`
- [x] outline / table of contents (#outline) — `outline`
- [x] page break (#pagebreak) — `page-break`
- [x] content block (`#[..]`) — `content-block`
- [x] alignment (`#align(center)[..]`) — `align`
- [x] quote with an attribution — `quote-attribution`
- [x] table cell with `rowspan` — `table-rowspan`
- [x] table footer — `table-footer`
- [x] table cell that is code — `table-code-cell`
- [x] table with several headers — `table-header-groups`
- [x] code block with a longer fence — `code-block-long-fence`
- [x] shebang — `shebang`
- [x] heading with a label — `heading-label`

## Inline constructs

- [x] bold (*text*) — `bold`
- [x] italic (_text_) — `italic`
- [x] underline (#underline[...]) — `underline`
- [x] strikethrough (#strike[...]) — `strikeout`
- [x] subscript (#sub[...]) — `subscript`
- [x] superscript (#super[...]) — `superscript`
- [x] inline code (`code`) — `code-inline`
- [x] inline math ($...$) — `math-inline`
- [x] link (#link("url")[text]) — `link`
- [x] image (#image("file")) — `image`
- [x] line break (#linebreak()) — `line-break`
- [x] footnote (#footnote[...]) — `footnote-def`
- [x] reference (@label) — `reference`
- [x] label (<label>) — `label`
- [x] smartquote ("..." / '...') — `smart-quote`
- [x] highlight (#highlight[...]) — `highlight`
- [x] overline (#overline[...]) — `overline`
- [x] small caps (#smallcaps[...]) — `small-caps`
- [x] text color (#text(fill: ...)[...]) — `text-function`
- [x] font size (#text(size: ...)[...]) — `font-size`
- [x] inline code with a language (three backticks) — `code-inline-lang`
- [x] shorthand (`--`) — `shorthand`
- [x] escape (`\*`, `\u{..}`) — `escape`
- [x] soft break — `soft-break`
- [x] bare URL — `autolink`
- [x] comment — `comment`
- [x] reference with a supplement (`@label[..]`) — `reference-supplement`
- [x] ellipsis (`...`) — `shorthand-ellipsis`
- [x] no-break space (`~`) — `shorthand-nbsp`
- [x] soft hyphen (`-?`) — `shorthand-shy`
- [x] em dash (`---`) — `shorthand-em-dash`
- [x] minus before a digit — `shorthand-minus`
- [x] single smart quotes — `smart-quote-single`
- [x] nested block comment — `comment-nested`
- [x] asterisks and underscores in words — `strong-in-word`

## Math constructs

- [x] inline math — `math-inline`
- [x] display / block math — `math-display`
- [x] fractions (a/b inside math) — `math-fraction`
- [x] subscript in math — `math-subscript`
- [x] superscript in math — `math-superscript`
- [x] math functions (sum, int, etc.) — `math-functions`
- [x] roots — `math-root`
- [x] alignment points and line breaks — `math-alignment`
- [x] text and code in math — `math-text`
- [x] symbols and shorthands — `math-shorthand`
- [x] arguments with rows — `math-matrix`
- [x] delimiters and primes — `math-delimiters`

## Functions / Show rules / Metadata

- [x] #set heading — `set-heading`
- [x] #set text(...) — `set-rule`
- [x] #set page(...) — `set-page`
- [x] #show rule — `show-rule`
- [x] document title via #set document(title:) — `document-title`
- [x] author via #set document(author:) — `document-author`
- [x] #include — `include`
- [x] let binding (`#let x = 1`) — `let`
- [x] function definition (`#let f(x) = ..`) — `let-function`
- [x] destructuring (`#let (a, b) = ..`) — `let-destructuring`
- [x] import with items — `import`
- [x] import of a module, or of everything in it — `import-all`
- [x] conditional set rule — `set-if`
- [x] show rule without a selector — `show-everything`
- [x] for loop — `for-loop`
- [x] while loop, with `break` and `continue` — `while-loop`
- [x] conditional on its own — `conditional-block`
- [x] context expression — `context`
- [x] code block (`#{ .. }`) — `code-expression-block`
- [x] anonymous function, as an argument — `closure`
- [x] array and dictionary — `dictionary`
- [x] conditional in a paragraph, ended by `;` — `conditional-inline`
- [x] variable, field access and method call in a paragraph — `code-expression-inline`
- [x] number, string and keyword literals — `code-literals`

## Properties

- [x] heading level — `heading`, `heading-h2`, `heading-h3`, `heading-h6`
- [x] code block language — `code-block-lang`
- [x] list start number — `list-numbered`
- [x] list tightness — `list-loose`
- [x] table header, colspan — `table-header`
- [x] link URL — `link-url`
- [x] image source path — `image-props`
- [x] table column alignment — `table-align`
- [x] figure caption — `figure`

## Composition (integration)

- [x] bold inside list item — `list-item-bold`
- [x] table with inline formatting in cells — `table-inline`
- [x] footnote inside paragraph — `footnote-in-paragraph`
- [x] image inside figure with caption — `figure-caption-inline`
- [x] math inside heading — `heading-math`
- [x] nested lists — `list-nested`
- [x] code block inside blockquote — `blockquote-code-block`

## Adversarial

- [x] empty document — `adv-empty`
- [x] unclosed bold (*text without closing *) — `adv-unclosed-strong`
- [x] stray closing bracket — `adv-stray-bracket`
- [x] unclosed function call (#link( without )) — `adv-unclosed-call`
- [x] unknown function (#foo[...]) — `unknown-function`
- [x] unclosed code block — `adv-unclosed-code-block`
- [x] malformed math expression — `adv-malformed-math`
- [x] unclosed content block — `adv-unclosed-content`
- [x] list markers without content — `adv-empty-label-list`

## Pathological

- [x] very long paragraph (>64 KB) — `path-long-paragraph`
- [x] deeply nested lists — `path-nested-lists`
- [x] very large table — `path-large-table`
- [x] heading depth at maximum level — `path-heading-depth`
- [x] hundreds of footnotes — `path-many-footnotes`
- [x] nesting that is too deep to parse — `path-deep-nesting`
- [x] nested keywords without brackets — `path-deep-keywords`
