# RST Fixture Coverage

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
- [x] heading (h1) — `heading`
- [x] heading (h2) — `heading-h2`
- [x] heading (h3–h6) — `heading-h3`
- [x] unordered list — `list-unordered`
- [x] ordered list — `list-ordered`
- [x] ordered list, items separated by blank lines — `list-ordered-blank-separated`
- [x] nested list — `nested-list`
- [x] definition list — `definition-list`
- [x] blockquote — `blockquote`
- [x] code block (fenced / `::`) — `code-block`
- [x] code block (.. code-block:: directive) — `code-block-directive`
- [x] horizontal rule (transition) — `horizontal-rule`
- [x] figure (.. figure:: directive) — `figure`
- [x] image (.. image:: directive) — `rare-image`
- [x] admonition (.. note::, .. warning::) — `admonition-warning`
- [x] admonition important — `admonition-important`
- [x] admonition tip — `admonition-tip`
- [x] rare admonitions (danger, caution, hint, attention, error) — `rare-admonition`
- [x] math block (.. math:: directive) — `math-display`
- [x] raw block (.. raw:: directive) — `raw-block`
- [x] topic (.. topic:: directive) — `topic`
- [x] sidebar (.. sidebar:: directive) — `sidebar`
- [x] rubric (.. rubric:: directive) — `rubric`
- [x] epigraph (.. epigraph:: directive) — `epigraph`
- [x] highlights (.. highlights:: directive) — `highlights`
- [x] pull-quote (.. pull-quote:: directive) — `pull-quote`
- [x] compound (.. compound:: directive) — `compound`
- [x] container (.. container:: directive) — `container`
- [x] table (.. table:: directive) — `table-directive`
- [x] csv-table (.. csv-table:: directive) — `csv-table`
- [x] list-table (.. list-table:: directive) — `list-table`
- [x] grid table (parsed; header rows via +===+ separator) — `table-grid`
- [x] simple table (parsed; first row is header before second ===== border) — `table-simple`
- [x] line block (| prefix) — `line-block`
- [x] bullet list with auto-enumeration (#.) — `list-auto-enum`
- [x] field list — `field-list`
- [x] option list — `option-list`
- [x] footnote definition (numbered, auto-symbol `[*]`, auto-numbered `[#]`, named `[#label]`) — `footnote-def`, `footnote`
- [x] citation definition — `citation`
- [x] comment (.. ) — `comment`
- [x] section numbering (.. sectnum:: → div with rst:directive; heading preserved) — `sectnum`
- [ ] include directive (.. include::) — (N/A: requires filesystem; out of scope for fixture testing)
- [x] class directive (.. class:: → div with rst:directive=class) — `class-directive`
- [x] definition classifiers — `definition-classifier`
- [x] enumerator styles, formats and start values — `list-enum-styles`
- [x] doctest block — `doctest-block`
- [x] quoted literal block — `literal-block-quoted`
- [x] block quote attribution — `blockquote-attribution`
- [x] line block indentation, continuation and empty lines — `line-block-nested`
- [x] table column and row spans — `table-spans`
- [x] internal and indirect hyperlink targets — `indirect-target`, `indirect-target-multiline`
- [x] parsed-literal — `parsed-literal`
- [x] docinfo (bibliographic fields: document metadata, and still a field list) — `docinfo`
- [x] block quote whose first paragraph is indented more than a later one — `blockquote-deeper-first`
- [x] the same in definition and field bodies — `body-deeper-first`
- [x] option list with plus signs — `option-list-plus`

## Inline constructs
- [x] emphasis (*text*) — `emphasis`
- [x] strong (**text**) — `strong`
- [x] inline code (``text``) — `code-inline`
- [x] hyperlink (`text <url>`_) — `link`
- [x] named hyperlink reference — `rare-link-named`
- [x] subscript (:sub:`text`) — `subscript`
- [x] superscript (:sup:`text`) — `superscript`
- [x] strikeout — `strikeout`
- [x] underline — `underline`
- [x] small-caps — `small-caps`
- [x] role at the start of a paragraph (not a field) — `paragraph-role-first`
- [x] math inline (:math:`expr`) — `math-inline`
- [x] custom role span (.. role:: or :role:`text`) — `rst-span`
- [x] anonymous hyperlink (`text`__) — `anonymous-link`
- [x] embedded URI (`text <url>`_) — `link`
- [x] footnote reference (numbered, auto-symbol, auto-numbered, named) — `footnote-def`, `footnote`
- [x] citation reference — `citation`
- [x] substitution reference (|sub|) — `substitution`
- [x] substitution definition (.. |sub| replace::) — `substitution`, `substitution-unused`
- [x] interpreted text, unknown role — `rst-span`
- [x] interpreted text, default role — `role-default`
- [x] interpreted text, role as suffix — `role-suffix`
- [x] inline internal target — `inline-target`
- [x] reference with embedded alias — `alias-reference`, `embedded-alias-name`
- [x] standalone URL and email address — `standalone-hyperlink`
- [x] unicode substitution — `substitution-unicode`
- [ ] date substitution (N/A: depends on the current time)
- [x] escaped markup (`\*`, `` \` ``, `\\` → literal characters, no markup) — `escaped-markup`
- [x] escaped whitespace (`word\ *markup*` → escape removed, markup adjacent) — `escaped-whitespace`
- [x] image substitution, inline — `image-inline`
- [ ] line break (hard) — (N/A: RST has no hard line break outside line blocks)

## Properties

Options of a directive that no other property expresses are in `rst:options`, a map from
option name to value. Values are strings, as written: `{ "width": "200px" }`.

- [x] image URI, alt and other options — `image-props`, `image-uri-wrapped`
- [x] image target (the image is in a link) — `image-target`
- [x] csv-table delimiter, escape character and title — `csv-table-dialect`
- [x] figure caption and legend — `figure-caption`, `figure-legend`
- [x] code block language — `code-block-directive`
- [x] link target URL — `link-target-url`, `link-url-underscore`
- [x] admonition title (custom) — `admonition-custom-title`
- [x] list item continuation — `integration-list-item-blockquote`
- [x] heading overline style — `heading-overline`
- [x] raw directive format attribute — `raw-format-attr`
- [x] table widths, header-rows — `table-props`
- [x] role options (.. role:: with :language: or :format: → div with rst:directive=role; usage becomes code or raw_inline) — `role-options`, `role-raw`

## Composition (integration)
- [x] nested blockquotes — `integration-nested-blockquote`
- [x] list item with a second paragraph — `integration-list-item-blockquote`
- [x] list item containing a code block — `integration-code-in-list`
- [x] heading followed immediately by a list — `integration-heading-then-list`
- [x] inline markup inside a link label — `integration-inline-in-link`
- [x] admonition containing a list — `integration-list-in-admonition`
- [x] table cell with inline formatting — `integration-inline-in-table`
- [x] table cell containing a list — `integration-list-in-table-cell`
- [x] figure with alt text and caption — `figure-caption`

## Adversarial
- [x] empty document — `adv-empty`
- [x] unknown directive — `adv-unknown-directive`, `adv-unknown-directive-content`
- [x] unmatched emphasis delimiter — `adv-unmatched-emphasis`
- [x] malformed hyperlink target — `adv-malformed-hyperlink`
- [x] overline/underline mismatch — `adv-heading-mismatch`
- [x] duplicate section title — `adv-duplicate-heading`
- [x] unterminated inline literal — `adv-unterminated-literal`
- [x] deeply nested sections — `adv-deeply-nested`
- [x] truncated document — `adv-truncated`

## Pathological
- [x] document with 50 sections — `path-many-sections`
- [x] very long paragraph (no newlines) — `path-long-paragraph`
- [x] deeply nested lists (9 levels) — `path-deep-list`
- [x] wide table (20 columns) — `path-wide-table`
- [x] many substitution definitions (55 defs + refs; all expand without panic) — `path-substitutions`
