# MultiMarkdown Fixture Coverage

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

MultiMarkdown (MMD) extends Markdown with tables, footnotes, definition lists,
math, metadata, cross-references, glossaries, abbreviations, and more.

## Block constructs (Markdown baseline)
- [x] paragraph — `paragraph`
- [x] heading — `heading`
- [ ] heading levels h2–h6 individually — (missing)
- [x] setext heading — `setext-heading`
- [x] fenced code block — `code-block`
- [x] indented code block — `code-block-indented`
- [x] blockquote — `blockquote`
- [x] unordered list — `list-unordered`
- [x] ordered list — `list-ordered`
- [x] horizontal rule — `horizontal-rule`
- [x] raw HTML block — `raw-html-block`
- [x] link reference definition — `link-reference`

## Block constructs (MMD extensions)
- [x] table (with alignment) — `table`
- [x] footnote definition — `footnote`
- [x] definition list — `definition-list`
- [x] metadata block, bare (`Key: value`) — `metadata-bare`
- [x] metadata block, `---`-delimited — `metadata-delimited`
- [x] metadata value over several lines — `metadata-continuation`, `metadata-unindented`
- [x] citation definition (`[#refname]: content`) — `citation-definition`, `citation-definition-one-word`, `citation-definitions-adjacent`, `citation-definition-emphasis`
- [ ] table of contents placeholder (`{{TOC}}`) — (missing)
- [x] abbreviation definition — `abbreviation`
- [x] glossary term definition — `glossary`
- [ ] file transclusion (`{{file}}`) — (missing)
- [ ] comment block (`<!--` ... `-->`) — (missing)

## Inline constructs (Markdown baseline)
- [x] emphasis (italic) — `emphasis`
- [x] strong (bold) — `strong`
- [x] strikethrough — `strikeout`
- [x] inline code — `code-inline`
- [x] link (inline) — `link`
- [x] image — `image`
- [x] raw HTML inline — `raw-html-inline`
- [x] hard line break — `line-break`
- [x] soft line break — `soft-break`
- [ ] autolink — (missing)
- [x] backslash escape — `backslash-escape`, `escaped-sigil`
- [x] characters written as entities — `entity-brackets`
- [x] CriticMarkup substitution, kept as text — `critic-substitution`
- [ ] entity reference — (missing)

## Inline constructs (MMD extensions)
- [x] footnote reference — `footnote`
- [x] subscript — `subscript`, `superscript-bare`
- [x] superscript — `superscript`, `superscript-bare`, `superscript-paragraph-start`
- [x] math between `\\(` and `\\)`, `\\[` and `\\]` — `math-backslashes`
- [x] inline math — `math-inline`
- [x] display math — `math-display`
- [x] citation with locator (`[locator][#refname]`) — `citation-with-locator`
- [x] citation without locator (`[][#refname]`) — `citation-no-locator`
- [x] citation, inline-content form (`text.[#content]`) — `citation-inline`
- [x] cross-reference, shortcut form (`[Anchor]`) — `cross-reference-shortcut`
- [x] cross-reference, collapsed form (`[Header Text][]`) — `cross-reference-collapsed`
- [x] heading anchor label (`### Heading [Anchor] ###`) — `heading-anchor`
- [ ] image with dimensions (`![alt][ref]{width=...}`) — (missing)
- [ ] critic markup (addition/deletion/substitution) — (missing)
- [x] abbreviation inline — `abbreviation`
- [x] glossary reference — `glossary`
- [x] metadata variable (`[%key]`) — `metadata-variable`
- [x] citation locator with markup — `citation-locator-markup`

## Properties
- [ ] fenced code block language — (missing; `code-block` present but lang not separately tested)
- [x] table column alignment — `table-alignment`
- [ ] ordered list start number — (missing)
- [x] link title — `link-reference`
- [ ] image alt text — `image`
- [ ] image title — (missing)
- [ ] image dimensions — (missing)
- [ ] heading level — `heading`
- [ ] metadata title — (missing)
- [ ] metadata author — (missing)
- [ ] metadata date — (missing)
- [ ] footnote reference label — `footnote`

## Composition (integration)
- [ ] emphasis inside table cell — (missing)
- [ ] footnote reference inside list item — (missing)
- [ ] math inside blockquote — (missing)
- [ ] definition list inside blockquote — (missing)
- [ ] nested list with footnotes — (missing)
- [ ] table with formatted cells — (missing)
- [x] cross-reference to heading — `cross-reference-shortcut` (also exercised in `e2e-academic-document`)
- [x] citation inside a list item — `integration-citation-in-list`
- [x] citation inside a blockquote — `integration-citation-in-blockquote`

## End-to-end
- [x] realistic academic document (metadata, heading anchor, citation, cross-reference, math, table, footnote, citation definition) — `e2e-academic-document`

## Rare
- [ ] table with colspan (MMD extension) — (missing)
- [ ] multiline table cell — (missing)
- [ ] footnote with multiple paragraphs — (missing)
- [ ] nested footnote references — (missing)
- [ ] file transclusion — (missing)
- [ ] TOC placeholder — (missing)

## Adversarial
- [ ] empty document — (missing)
- [ ] whitespace-only document — (missing)
- [ ] unclosed fenced code block — (missing)
- [ ] unclosed emphasis — (missing)
- [ ] broken link — (missing)
- [ ] footnote reference with no definition — (missing)
- [ ] malformed math (unclosed `$`) — (missing)
- [ ] malformed table — (missing)
- [x] unclosed citation-definition bracket — `adv-malformed-citation-def`
- [x] citation with empty label — `adv-empty-citation-label`

## Pathological
- [ ] 1000-item list — (missing)
- [ ] deeply nested blockquotes — (missing)
- [ ] very long paragraph (>64 KB) — (missing)
- [ ] large table (many rows/columns) — (missing)
- [ ] many footnotes — (missing)
- [ ] large math block — (missing)
