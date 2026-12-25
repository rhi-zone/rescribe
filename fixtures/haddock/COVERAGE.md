# Haddock Fixture Coverage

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

Haddock is the documentation markup language used in Haskell source code (GHC Haddock tool).
Reference: https://haskell-haddock.readthedocs.io/
Grammar: haddock-library's `Documentation.Haddock.Parser` and its `ParserSpec.hs`.

## Block constructs

- [x] paragraph — `paragraph`
- [x] markers on later lines of a paragraph are text — `paragraph-markers`
- [x] heading levels 1 to 4 — `heading`, `heading-h2`, `heading-h3`, `heading-h4`
- [x] heading levels 5 and 6 — `heading-h6`
- [x] text right after a heading — `heading-then-text`
- [x] unordered list with `*` — `list-unordered`
- [x] unordered list with `-` — `list-dash`
- [x] ordered list with `(1)` — `list-ordered`
- [x] ordered list with `1.` — `list-nested`
- [x] lines that continue an item — `list-continuation`
- [x] paragraphs, lists and code in an item — `list-nested`, `nested-lists`
- [x] definition list, without and with `:` — `definition-list`, `e2e-module`
- [x] code block with `>` — `code-block`
- [x] code block with `@` lines — `code-block-at`, `code-block-at-markup`
- [x] paragraph that is a single `@...@` — `code-block-paragraph`
- [x] example (`>>>`), `<BLANKLINE>` — `doctest`, `doctest-blankline`
- [x] property (`prop>`) — `property`
- [x] `@since` — `property-since`
- [x] grid table, header, spans — `table`, `table-spans`
- [x] `@deprecated`, `@param`, `@returns` are not Haddock — `property-deprecated`,
  `property-param`, `property-returns`

## Inline constructs

- [x] bold — `bold`
- [x] emphasis — `italic`
- [x] monospace — `code-inline`
- [x] link `<url>`, `<url label>` — `rare-link-bare`, `link-angle-label`
- [x] link `[label](url)` — `link-markdown`, `link-at-paragraph-start`
- [x] bare URL — `link-auto`
- [x] quoted word before `<url>` is a module, not a label — `link`
- [x] image `![alt](url)`, `<<url title>>` — `image`, `image-angle`
- [x] identifier, operator, namespace — `rare-identifier`, `identifier-operator`,
  `identifier-namespace`
- [x] identifier in backquotes — `identifier-backquote`
- [x] module link, with label — `module-link`, `module-link-label`
- [x] anchor — `anchor`
- [x] math — `math-inline`, `math-display`
- [x] character reference — `character-reference`
- [x] backslash escape — `special-chars`

## Composition (integration)

- [x] bold inside list item — `bold-in-list`
- [x] code inside paragraph — `code-in-paragraph`
- [x] link inside bold — `link-in-bold`
- [x] definition list with inline markup in description — `deflist-inline-markup`
- [x] whole document — `e2e-module`

## Adversarial

- [x] empty document — `adv-empty`
- [x] unclosed bold markup — `adv-unclosed-bold`
- [x] emphasis across lines — `adv-emphasis-across-lines`
- [x] unclosed `@` block — `adv-unclosed-code-block`
- [x] malformed table — `adv-malformed-table`
- [x] unknown @ command — `adv-unknown-command`
- [x] link after an escaped `[` — `link-after-escaped-bracket`
- [x] `|` within a table cell — `table-cell-pipe`
- [x] apostrophe that is no identifier — `adv-malformed-ident`
- [x] bird-track code with trailing spaces — `adv-bird-trailing-spaces`

## Pathological

- [x] very long paragraph (>64 KB) — `path-long-paragraph`
- [x] ten levels of nested lists — `path-deeply-nested-lists`
- [x] definition list with hundreds of entries — `path-large-deflist`
- [x] long identifier — `path-long-ident-ref`
