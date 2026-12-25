# AsciiDoc Fixture Coverage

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
- [x] heading (h1 / = Title) — `heading`
- [x] heading (h2 / == Section) — `heading-h2`
- [x] heading (h3–h6) — `heading-h3`
- [x] unordered list (* or -) — `list-unordered`
- [x] ordered list (. prefix) — `list-ordered`
- [x] nested list — `nested-list`
- [x] description list (term:: description) — `rare-description-list`
- [x] blockquote — `quote-block`, `rare-blockquote`
- [x] code block (---- or [source,...]) — `code-block`
- [x] code block with source language attribute — `code-block-source`
- [x] horizontal rule (''') — `horizontal-rule`
- [x] page break (<<<) — `page-break`
- [x] image block (image:: macro) — `figure`, `image`
- [x] admonition by style ([NOTE]) — `rare-admonition`
- [x] raw passthrough block (++++) — `raw-block`
- [x] example block (====) — `example-block`
- [x] sidebar block (****) — `sidebar-block`
- [x] verse block (____  with [verse]) — `verse-block`
- [x] literal block (.....) — `literal-block`
- [x] open block (--) — `open-block`
- [x] comment block (////) — `comment-block`
- [x] table (|=== syntax) — `table`
- [x] discrete heading ([discrete]) — `discrete-heading`
- [x] include directive (include::), kept unevaluated — `include-directive`
- [x] conditional directives (ifdef::, ifndef::, ifeval::), kept unevaluated — `conditional`
- [x] attribute definition (:attr: value) — `attribute-def`
- [x] block title (.Title) — `block-title`
- [x] list continuation (+) — `list-continuation`
- [x] ordered list start offset — `ordered-list-start`
- [x] checklist (- [ ] / - [x]) — `checklist`
- [x] callout list (<1> text) — `callout-list`
- [x] bibliography list (- [[[ref]]]) — `bibliography-list`
- [x] footnote block — `footnote`
- [x] math block ([stem] / [latexmath] / [asciimath] + ++++) — `math`
- [x] underlined heading — `heading-underlined`
- [x] heading with number signs — `heading-hash`
- [x] author and revision lines — `header-author-revision`
- [x] attribute value over several lines — `attribute-continuation`
- [x] unset attribute (:!name:) — `attribute-unset`
- [x] comment line (//) — `comment-line`
- [x] paragraph of several lines — `paragraph-lines`
- [x] literal paragraph (indented) — `literal-paragraph`
- [x] admonition paragraph (NOTE:, TIP:, …) — `admonition-paragraph`
- [x] fenced code — `code-fenced`
- [x] source paragraph — `code-paragraph`
- [x] listing with only a language — `code-language-shorthand`
- [x] quote attribution — `quote-attribution`
- [x] quote paragraph — `quote-paragraph`
- [x] open block with another style — `block-masquerade`
- [x] block of the same kind nested — `nested-delimited`
- [x] block anchor ([[id]]) — `block-anchor`
- [x] video, audio and toc macros — `media-macros`
- [x] Markdown thematic break — `rare-thematic-break`
- [x] ordered list in an unordered item — `list-ordered-in-unordered`
- [x] blank lines between items — `list-blank-between-items`
- [x] adjacent lists — `list-separated`
- [x] explicit numbers, letters, roman numerals — `list-numbered-markers`
- [x] continuation of an ancestor item — `list-ancestor-continuation`
- [x] item text over several lines — `list-item-lines`
- [x] block attached to an item — `list-continuation-code`
- [x] literal paragraph in an item — `list-literal-paragraph`
- [x] nested description list — `description-list-nested`
- [x] several terms for one description — `description-list-terms`
- [x] description on the next line or as a block — `description-list-block`
- [x] marker without a space — `description-list-no-space`
- [x] CSV table — `table-csv`
- [x] DSV table — `table-dsv`
- [x] cell spans and alignment — `table-cell-spec`
- [x] repeated cell — `table-cell-repeat`
- [x] cell with blocks — `table-cell-blocks`
- [x] escaped separator — `table-cell-escape`
- [x] cells on separate lines — `table-cells-on-lines`
- [x] nested table — `table-nested`
- [x] Markdown quote (> text) — `quote-markdown`
- [x] quoted paragraph ("text" with an attribution line after it) — `quote-quoted-paragraph`
- [x] admonition style on a list — `list-admonition-style`
- [x] lines that start with characters outside ASCII — `text-non-ascii`

## Inline constructs
- [x] italic (_text_ or __text__) — `italic`
- [x] bold (*text* or **text**) — `bold`
- [x] inline code (`text` or ``text``) — `code-inline`
- [x] underline ([.underline]#text#) — `underline`
- [x] strikethrough ([.line-through]#text#) — `strikeout`
- [x] subscript (~text~) — `subscript`
- [x] superscript (^text^) — `superscript`
- [x] small-caps ([.small-caps]#text#) — `small-caps`
- [x] highlight (#text#) — `highlight`
- [x] link macro (link:url[text]) — `rare-link-macro`
- [x] URL with text (https://…[text]) — `link`
- [x] cross reference (<<id>> and xref:) — `xref`, `bibliography-ref`
- [x] inline image (image:path[alt]) — `inline-image`
- [x] line break ( + at end of line) — `line-break`
- [x] footnote macro (footnote:[text]) — `footnote`
- [x] anchor ([[id]]) — `anchor`
- [x] bibliography ref (<<bib>>) — `bibliography-ref`
- [x] keyboard macro (kbd:[Ctrl+C]) — `kbd-macro`
- [x] button macro (btn:[OK]) — `btn-macro`
- [x] menu macro (menu:File[Open]) — `menu-macro`
- [x] attribute reference ({attr}) — `attribute-ref`
- [x] indexterm macro ((((term)))) — `indexterm`
- [x] pass macro (pass:[raw]) — `pass-macro`
- [x] inline literal passthrough (+raw+) — `inline-literal-pass`
- [x] inline math (stem:[...], latexmath:[...], asciimath:[...]) — `math`
- [x] unconstrained formatting — `formatting-unconstrained`
- [x] marks inside words — `formatting-constrained-in-word`
- [x] nested formatting — `formatting-nested`
- [x] role on formatted text — `formatting-role`
- [x] predefined roles — `formatting-role-names`
- [x] backslash escape — `escape`
- [x] curved quotes — `smart-quotes`
- [x] character replacements and references — `symbols`
- [x] bare URL and email address — `autolink`
- [x] mailto macro — `mailto`
- [x] ++text++ and +++text+++ — `passthrough-forms`
- [x] visible index term — `indexterm-visible`
- [x] attribute reference in a link target — `attribute-in-url`
- [x] latexmath and asciimath macros — `math-latex`
- [x] typographic apostrophe — `apostrophe`
- [x] attribute with a URL as the start of a link — `attribute-url`
- [x] attribute with a macro in its value — `attribute-macro`
- [x] {counter:…} and {set:…}, kept unevaluated — `attribute-counter`
- [x] pass macro with substitutions (pass:c[], pass:q[]) — `pass-macro-subs`
- [x] backslashes in front of doubled marks — `escape-doubled-marks`

## Properties
- [x] document title and attributes — `doc-metadata`
- [x] image alt text, width, height — `image-size`
- [x] code block language — `code-block-source`
- [x] table column spec (cols= attribute) — `table-col-spec`
- [x] table header row — `table-header`
- [x] link window target — `link-target`
- [x] block id ([#id]) — `block-id`
- [x] block role ([.role]) — `block-role`
- [x] block option ([%option]) — `block-option`
- [x] hardbreaks option — `block-hardbreaks`
- [x] subs attribute, kept unevaluated — `block-subs`
- [x] attribute reference in a block attribute line, kept unevaluated — `attribute-in-block-attributes`
- [x] list marker style (arabic, loweralpha, etc.) — `list-marker-style`
- [x] section numbering attribute — `section-numbering`
- [x] unknown attribute — `adv-unknown-attr`
- [x] table header option — `table-header-option`

## Composition (integration)
- [x] admonition containing a list — `integration-admonition-list`
- [x] table cell with inline formatting — `integration-table-inline`
- [x] nested lists — `integration-nested-lists`
- [x] list continuation block — `list-continuation`
- [x] example block containing a code block — `integration-example-code`
- [x] link with formatted text label — `integration-link-formatted`
- [x] heading with inline formatting — `integration-heading-inline`
- [x] callout annotation in code block — `callout-code`

## Adversarial
- [x] empty document — `adv-empty`
- [x] unknown attribute — `adv-unknown-attr`
- [x] unclosed delimiter block — `adv-unclosed-block`
- [x] malformed table — `adv-malformed-table`
- [x] unmatched inline markup — `adv-unmatched-inline`
- [x] attribute reference to undefined attribute — `adv-undef-attr-ref`
- [x] deeply nested blocks — `adv-deep-nesting`
- [x] attributes without a block — `adv-orphan-attributes`
- [x] incomplete table row — `adv-incomplete-row`
- [x] overlapping formatting — `adv-overlapping-marks`

## Pathological
- [x] document with hundreds of sections — `path-many-sections`
- [x] very large table — `path-large-table`
- [x] deeply nested lists — `path-deep-list`
- [x] many attribute definitions — `path-many-attrs`
- [x] very long line — `path-long-line`
