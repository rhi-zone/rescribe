# JATS Fixture Coverage

A fixture suite is complete when all items below are checked.
See `fixtures/spec.md` for category definitions.

The list below is written by hand. `crates/formats/jats-fmt/tests/registry_coverage.rs` reports the
elements of the JATS 1.3 schema that the adapter has no mapping for; those are kept as tagged nodes.

JATS reference: JATS 1.3 (NISO Z39.96-2021), Journal Archiving and Interchange Tag Set.
https://jats.nlm.nih.gov/archiving/tag-library/1.3/

Archiving (not Publishing or Authoring) is the deliberate reference tag set — it is the
element superset of the three journal-article tag sets (Publishing and Authoring are
validity-constrained subsets of the same vocabulary, not divergent element sets), so a
fixture suite and adapter element-mapping table built against Archiving already covers
Publishing/Authoring documents. `jats-fmt` itself parses any well-formed XML with no
DTD/schema validation, so this choice affects fixture/mapping scope only, not parser
behavior. See `docs/adr/0012-jats-archiving-tag-set-scope.md` for the full rationale,
including why BITS (book content) and the `ooxml-wml`/`ooxml-sml`/`ooxml-pml` precedent
do not apply here.

## Block constructs

- [x] paragraph — `paragraph` (`<p>`)
- [x] section with heading — `heading` (`<sec>` with `<title>`)
- [x] blockquote — `blockquote` (`<disp-quote>`)
- [x] code block — `code-block` (`<preformat>`)
- [x] ordered list — `list-ordered` (`<list list-type="order">`)
- [x] unordered list — `list-unordered` (`<list list-type="bullet">`)
- [x] definition list — `definition-list` (`<def-list>` / `<def-item>`),
  `definition-list-several-terms`
- [x] table — `table` (`<table-wrap>` / `<table>`)
- [x] table with thead/tbody/tfoot — `table-sections`, `table-foot`
- [x] figure — `figure` (`<fig>` with `<caption>` and `<graphic>`)
- [x] display math — `math-display` (`<disp-formula>` / `<tex-math>`)
- [x] footnote — `footnote-def` (`<fn>`)
- [x] nested section — `nested-section`
- [x] abstract — `abstract`
- [x] structured abstract — `structured-abstract`
- [x] code block (`<code>`) — `code-block-vs-preformat`
- [x] verse-group — `verse-group`
- [x] speech — `speech`
- [x] statement (theorem, proof, etc.) — `adv-unknown-block-element` (unrecognized
  block-level element, raw-preserved as a tagged `div` rather than silently dropped)
- [x] boxed-text — `boxed-text`
- [x] supplementary-material — `supplementary-material`
- [x] caption as standalone block — `caption-standalone`
- [x] list with `list-type="alpha-lower"` / `"alpha-upper"` / `"roman-lower"` — `list-type-alpha`
- [x] table-wrap-group — `table-wrap-group`
- [x] alternatives — `math-display-mathml-alternatives`, `math-inline-mathml-alternatives`,
  `figure-alternatives-graphics`, `textual-form`
- [x] horizontal rule — `horizontal-rule`
- [x] sub-article / response — `sub-article`, `response`
- [x] block inside a paragraph — `list-in-paragraph`
- [x] ruby annotation — `ruby` (tagged spans; rescribe-std has no node kind for ruby)
- [x] question-and-answer set — `question-answer`, `question-group`
- [x] chemical structure — `chemical-structure`
- [x] array (untagged tabular data) — `array`
- [x] index term — `index-term`
- [x] alternative text of a graphic — `graphic-alt-text`
- [x] media / accessibility description — `media`, `textual-form`
- [x] appendix — `appendix` (`<app-group>` / `<app>`)
- [x] signature block — `signature-block`
- [x] custom-meta-group / product / kwd-group — `custom-metadata`, `categories-and-related`,
  `keyword-structure`

## Inline constructs

- [x] emphasis (italic) — `emphasis` (`<italic>`)
- [x] strong (bold) — `strong` (`<bold>`)
- [x] strikeout — `strikeout` (`<strike>`)
- [x] underline — `underline` (`<underline>`)
- [x] subscript — `subscript` (`<sub>`)
- [x] superscript — `superscript` (`<sup>`)
- [x] small caps — `small-caps` (`<sc>`)
- [x] link (external) — `link` (`<ext-link>`)
- [x] image (inline graphic) — `image` (`<graphic>`)
- [x] line break — `line-break` (`<break>`)
- [x] inline math — `math-inline` (`<inline-formula>` / `<tex-math>`)
- [x] monospace — `monospace`
- [x] overline — `overline`
- [x] roman — `roman`
- [x] sans-serif — `sans-serif`
- [x] code (inline) — `inline-code`
- [x] named-content — `named-content`
- [x] styled-content — `adv-unknown-inline-element` (unrecognized inline element,
  raw-preserved as a tagged `span` in place rather than silently dropped)
- [x] xref (cross-reference) — `xref-internal-link`
- [x] internal link — `xref-internal-link` (`<xref ref-type="fig">`; same mapping covers `table`, `sec`, etc.)
- [x] citation (inline xref to ref-list) — `xref-citation`
- [x] footnote reference (xref to fn) — `xref-footnote`
- [x] abbrev — `abbrev`
- [x] inline-supplementary-material — `inline-supplementary-material`
- [x] milestone-start / milestone-end — `milestone`
- [x] target (anchor) — `target-anchor`
- [x] CDATA section — `cdata`
- [x] white space between inline elements — `space-between-inlines`, `space-inside-inlines`
- [x] formula written as marked-up text — `formula-marked-up-text`
- [x] article title with markup — `title-markup`
- [x] comment and processing instruction, also outside the root element — `comments`
- [x] open-access license statements — `permissions-details` (`<ali:free_to_read>` /
  `<ali:license_ref>`)
- [x] private character / glyph / fixed case — `special-characters`

## Metadata (front matter)

- [x] article-meta / article title — `header-contrib-group` (`<article-meta>` /
  `<title-group>` / `<article-title>` extracted into `title` metadata)
- [x] subtitle — `subtitle`
- [x] author / contrib — `header-contrib-group`
- [x] the same element in journal-meta and article-meta — `contributors-of-journal-and-article`
- [x] affiliation — `affiliation`
- [x] abstract — `abstract`
- [x] keywords — `keywords`
- [x] journal-meta — `journal-meta`
- [x] pub-date — `pub-date`
- [x] volume / issue / fpage / lpage — `pagination`
- [x] doi / article-id — `article-id-doi`
- [x] permissions / license — `permissions-license`
- [x] funding-group — `funding-group`
- [x] history (received/accepted dates) — `history`
- [x] contrib name subfields — `contributor-details`
- [x] journal identification — `journal-details`
- [x] funding/awards detail — `funding-details`
- [x] conference metadata — `conference`
- [x] keyword structure — `keyword-structure`
- [x] article counts — `counts`
- [x] article categorization / related links — `categories-and-related`
- [x] copyright detail — `permissions-details`
- [x] custom metadata fields — `custom-metadata`
- [x] volume/issue detail — `issue-details`

## Back matter

- [x] reference list — `citation-simple-author`
- [x] element-citation (structured ref) — `citation-simple-author`,
  `citation-multi-author`, `citation-date`
- [x] mixed-citation (text ref) — `citation-mixed-citation`
- [x] several citations in a reference, with its label and notes — `citation-alternatives`
- [x] appendix — `appendix`
- [x] glossary — `glossary`
- [x] acknowledgments — `acknowledgments`
- [x] fn-group (footnote group in back) — `fn-group-back`
- [x] notes (back notes) — `back-notes`

## Properties

- [x] list type (ordered vs unordered) — `list-ordered`, `list-unordered`
- [x] figure caption — `figure`
- [x] table header cells — `table-sections`
- [x] section id (`id` attribute) — `section-id`
- [x] xml:lang — `xml-lang`
- [x] figure id / label — `figure-id-label`
- [x] table caption — `table-caption`
- [x] table id / label — `table-id` (id on `<table-wrap>` covered by
  `table-caption`, id on the inner `<table>` by `table-id`)
- [x] list continuation / start value — `list-continued-from` (idref raw-preserved
  via `jats:continued-from`; not resolved to an actual numeric start value, which
  would need a second document pass this single-pass conversion doesn't do)
- [x] colgroup / colspec in table — `table-colgroup`
- [x] table cell spanning — `table-cell-spanning`
- [x] underline style — `underline-style`
- [x] ext-link type — `ext-link-type`
- [x] MathML math — `math-display-mathml`, `math-inline-mathml`, `mathml-inherited-namespace`
- [x] attribute declared in the internal subset — `attribute-defaults`
- [x] table sub-elements — `table-colgroup`, `table-sections`, `table-foot`, `table-wrap-foot`

## Composition (integration)

- [x] nested sections (2 levels) — `nested-section` (Block constructs dimension)
- [x] inline formatting inside list items — `list-item-inline-formatting`
- [x] table with inline formatting in cells — `table-cell-inline-formatting`
- [x] figure with supplementary content — `figure-with-supplementary-material`
- [x] footnote in table cell — `footnote-in-table-cell`
- [x] citation + reference list roundtrip — `citation-markup-in-field`
  (`<italic>`/`<bold>` nested inside an `article-title`/`collab` field,
  proving `bibliography_field`'s children are ordinary markup-capable inline
  nodes, not a flat string)
- [x] display formula with label — `disp-formula-with-label`
- [x] full article with front/body/back — `e2e-full-article`

## Adversarial

- [x] empty document — `adv-empty`
- [x] malformed XML (unclosed tag, truncated input) — `adv-malformed-xml`
- [x] mismatched end tag (nested unclosed `<p>` closed by an ancestor's end
  tag) — `adv-mismatched-end-tag` (reported as a diagnostic; distinct from
  `adv-malformed-xml`, which is a truncation case, not a mismatch case)
- [x] stray closing tag with no matching open tag at all — `adv-unmatched-end-tag`
- [x] unknown element (extension) — `adv-unknown-block-element` (block-shaped,
  raw-preserved as a tagged `div`), `adv-unknown-inline-element` (inline-shaped,
  raw-preserved as a tagged `span` in place) — neither is silently dropped
- [x] missing xlink namespace — `adv-missing-xlink-ns`
- [x] broken xref (rid pointing to nonexistent id) — `adv-broken-xref`
- [x] entity references — `adv-entity-references`
- [x] numeric character references — `adv-numeric-char-ref`
- [x] entity declared in the document's own DOCTYPE internal subset,
  resolved via the `xml-entities` crate — `dtd-entity-resolution`
- [x] named entity resolved via the standard WHATWG/ISO table with no
  DOCTYPE present — `rare-named-entity-standard-table`
- [x] named entity unresolvable by either layer, still raw-preserved as
  `raw_inline` — `adv-unresolvable-entity`
- [x] empty paragraph — `adv-empty-paragraph`
- [x] entity whose value contains markup — `adv-entity-with-markup`
- [x] stray `&` and `<` — `adv-stray-ampersand`
- [x] unresolvable entity in an attribute value — `adv-entity-in-attribute`
- [x] malformed comment — `adv-malformed-comment`
- [x] text outside the root element — `adv-text-outside-root`

## Pathological

- [x] very large table — `path-large-table` (200 rows x 10 columns)
- [x] deeply nested sections — `path-deeply-nested-sections` (10 levels)
- [x] many references in ref-list — `path-many-references` (60 references)
- [x] large number of footnotes — `path-many-footnotes` (100 footnotes)
