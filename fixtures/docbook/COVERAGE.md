# DocBook Fixture Coverage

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

DocBook 5 reference: https://tdg.docbook.org/tdg/5.2/

## Block constructs

- [x] paragraph — `paragraph` (`<para>`)
- [x] section — `section` (`<section>` with `<title>`)
- [x] heading — `heading` (`<title>` at article level)
- [x] blockquote — `blockquote` (`<blockquote>`)
- [x] code block — `code-block` (`<programlisting>` with `language` attribute)
- [x] ordered list — `list-ordered` (`<orderedlist>`)
- [x] unordered list — `list-unordered` (`<itemizedlist>`)
- [x] definition list — `definition-list`, `definition-list-multi-entry`,
  `definition-list-multi-term` (`<variablelist>` / `<varlistentry>`; flat
  `DEFINITION_TERM`/`DEFINITION_DESC` runs as direct `definition_list`
  children — no `docbook:varlistentry` wrapper node — matching the
  convention `rescribe-read-markdown`/`rescribe-read-html` already use for
  the same IR shape. Fixed a pre-existing bug this session: the old
  `docbook:varlistentry`-wrapped shape and the writer's flat-pairs
  assumption disagreed, so any `<variablelist>` with more than one
  `<varlistentry>` wrote back corrupted (entries bled together); see
  `write_definition_list` in `rescribe-write-docbook`)
- [x] table — `table` (`<informaltable>` with `<thead>` / `<tbody>`),
  `table-thead-entry` (`<entry>` in `<thead>` is a header cell)
- [x] figure — `figure` (`<figure>` with `<caption>` and `<mediaobject>`)
- [x] note admonition — `note` (`<note>`)
- [x] tip admonition — `tip` (`<tip>`)
- [x] warning admonition — `warning` (`<warning>`)
- [x] caution admonition — `caution` (`<caution>`)
- [x] important admonition — `important` (`<important>`)
- [x] formal table — `formal-table` (`<table>` with `<title>`, distinct from
  `<informaltable>`; title captured as the table's `title` property)
- [x] example — `example` (`<example>` block with `<title>`; raw-preserved as a
  tagged `div` with its title as an ordinary `caption` child — see the
  `heading_level_for_parent`/`CAPTION` title-round-trip fix)
- [x] screen / literallayout — `screen-literallayout` (mapped to `code_block`
  like `<programlisting>`, tagged `docbook:tag` so the writer restores the
  exact original element)
- [x] synopsis / cmdsynopsis — `synopsis-cmdsynopsis` (`<synopsis>` is
  verbatim like `<screen>`, mapped to `code_block`; `<cmdsynopsis>` has
  structured `command`/`arg`/`group` children rather than plain text, so it
  stays raw-preserved as a tagged `div`)
- [x] procedure — `procedure` (`<procedure>`/`<step>`/`<substeps>` are
  structurally a numbered list of instructions — mapped to the standard
  ordered `list`/`list_item` nodes, tagged so the writer restores the
  original element names)
- [x] nested section — `nested-section`, `section-levels` (heading levels from
  recursive `<section>`s and from `<sect1>`...`<sect5>`)
- [x] sidebar — `adv-unknown-block-element` (unrecognized block-level element,
  raw-preserved as a tagged `div` rather than silently dropped)
- [x] abstract — `abstract` (mapped to a `div` tagged `html:class=abstract`;
  writer previously silently dropped this tag on round-trip — fixed this
  session)
- [x] epigraph — `epigraph-attribution` (structurally a blockquote, reuses
  the `blockquote`/`docbook:type` convention already used for admonitions)
- [x] bridgehead — `bridgehead` (a free-floating `heading`, tagged
  `docbook:tag=bridgehead` so the writer re-emits a bare `<bridgehead
  renderas="sectN">` instead of wrapping it in a spurious `<sectN>` section
  the way a real nested-section heading would be)
- [x] qandaset — `qandaset` (`<qandaset defaultlabel="...">` /
  `<qandaentry>` / `<question>` / `<answer>`; resolved without any new
  `rescribe-std` node kind — `qandaset`/`qandadiv` map to `DIV` tagged
  `docbook:tag`, since `DIV` already nests arbitrarily the same way
  `generic_div`/sectioning containers do, and each `qandaentry`'s
  `question`/`answer`s flatten into a synthesized `DEFINITION_LIST` tagged
  `docbook:list-kind = "qanda"`, reusing the same flat run-grouped
  `definition_list` convention `<varlistentry>` uses — see
  `wrap_qanda_entries` in `rescribe-read-docbook` and
  `write_definition_list` in `rescribe-write-docbook`. `defaultlabel`
  preserved as `docbook:qanda-defaultlabel`; multi-answer and
  zero-answer entries both covered)
- [x] document division elements (book/chapter/part/appendix) —
  `book-chapter-part-appendix` (fixed a genuine code gap, not just a
  checklist gap: `<book>`/`<chapter>`/`<part>`/`<appendix>` — and
  `<article>`/`<section>`/`sect1`-`sect5`/`<simplesect>` alongside them —
  now carry `docbook:tag` on their `DIV`, the same convention every other
  raw-preserved element already used; the writer's `DIV` arm re-emits the
  exact original tag instead of inferring `sectN`/`section` purely from a
  `HEADING` child's outline level, which could never produce `book`/
  `chapter`/`part`/`appendix`/`article` and silently corrupted the element
  identity on every round-trip, and (a second, related identity-loss case)
  could not tell a nested `<section>` from a `<sect1>` apart either. Fixing
  this also fixed the writer side of the previously-disclosed
  "DIV containing a HEADING plus following block siblings doesn't
  reassemble" bug for these tags — see `write_sectioning_container` in
  `rescribe-write-docbook` — and the top-level `emit()` entry point, which
  previously always hardcoded an `<article>` XML root regardless of what
  `doc.content` actually held)
- [x] front-matter/back-matter division elements — `division-titles`
  (`<preface>`, `<colophon>`, `<dedication>`, `<glossary>`, `<index>`)
- [x] reference/refentry structure — `refentry-structure` (`<refentry>`,
  `<refsect1>`/`<refsect2>`/`<refsect3>` were already handled via the
  generic-div catch-all; the real gap — `<refnamediv>`, `<refsynopsisdiv>`,
  `<refmeta>` absent from `is_block_element` entirely, so a block-shaped
  container was misclassified as an inline span by the catch-all — is
  fixed; their leaf fields `<refname>`/`<refpurpose>`/`<refentrytitle>`/
  `<manvolnum>`/`<refclass>`/`<refdescriptor>`/`<refmiscinfo>` are correctly
  phrase-level and stay raw-preserved spans, verified individually against
  the DocBook 5.2 reference, not by re-patching the audit's four named
  elements only — see TODO.md's methodology finding on why the prior
  `is_block_element` pass missed these)
- [x] glossary entry structure — `glossary-glossentry` (`<glossentry>` and
  `<glossdef>` — both "Formatted as a displayed block" per the DocBook 5.2
  reference, `<glossdef>` holding real paragraph/list content — were
  genuinely unhandled and misclassified as inline spans by the catch-all;
  fixed. `<glossterm>` is genuinely phrase-level per the reference and
  correctly stays a span; `<glossdiv>`/`<glosslist>` are also now fixed —
  see `rare-additional-block-elements` and the classifier note above;
  `<glosssee>`/`<glossseealso>` remain unenumerated bookkeeping gaps, not
  verified block/inline either way this session)
- [x] index structure — `index-indexentry` (`<indexentry>`/`<indexdiv>` —
  both "Formatted as a displayed block" per the DocBook 5.2 reference —
  were genuinely unhandled and misclassified as inline spans by the
  catch-all; fixed. `<indexterm>`/`<primary>`/`<secondary>`/`<tertiary>`/
  `<see>`/`<seealso>` remain unenumerated bookkeeping gaps, not verified
  block/inline either way this session — `<indexterm>` in particular is
  plausibly inline/anchor-like rather than block, per TODO.md's audit
  writeup, so left unclassified rather than guessed at)
- [x] Q&A sub-structure — `qandaset-qandadiv` (`<qandadiv>` nests
  recursively inside `<qandaset>`, each with its own title — `DIV`'s
  existing arbitrary-nesting support handles this directly, no separate
  gap from the `qandaset` box above)
- [x] entry table (nested table in a cell) — `table-entrytbl` (`<entrytbl>`
  — "formatted, as a table, to fit within the table cell" per the DocBook
  5.2 reference — was genuinely unhandled and misclassified as inline text
  by the catch-all; fixed. Fixture-testing this also found and fixed a
  second, independent writer bug: `write_inline` (used by `TABLE_CELL`/
  `TABLE_HEADER` for their children) had no arm for a `DIV` landing in
  inline position, so its generic "unknown inline - recurse" catch-all
  recursed via `write_inline` into the `DIV`'s block children too — which
  also have no `write_inline` arm — silently flattening the entire nested
  table down to bare text and losing every intermediate tag (`<entrytbl>`,
  its `<row>`/`<entry>`). This wasn't newly introduced by the
  classification fix — the same collapse would have hit `<entrytbl>`'s
  block children even under the old, wrong inline classification — but was
  only surfaced by round-trip-testing this fixture. `<colgroup>`/`<col>`/
  `<spanspec>` remain unenumerated bookkeeping gaps, not fixture-tested this
  session)
- [x] additional `is_block_element` gaps beyond the audit's four named
  families — `rare-additional-block-elements` (a from-scratch pass cross-
  referencing every DocBook 5.2 element name against `is_block_element`,
  not just the four families the original audit named — see TODO.md's
  methodology finding on why that audit's own `is_block_element` pass
  missed these too, the same flaw being investigated. Confirmed block via
  tdg.docbook.org and added: `<refsection>` (the generic recursive
  refentry subsection, sibling of `<refsect1>`/`<refsect2>`/`<refsect3>`),
  `<bibliodiv>`, `<bibliolist>`, `<qandadiv>` (was already reachable via
  `DIV`'s arbitrary nesting per the `qandaset-qandadiv` box above, but
  hadn't been in `is_block_element` itself), `<simplelist>`, `<partintro>`,
  `<setindex>`, `<toc>`/`<tocdiv>`/`<tocentry>`, `<productionset>`/
  `<production>`/`<productionrecap>`, `<constraintdef>`, `<msgset>` — the
  fixture exercises `<simplelist>`, `<refsection>`, and `<productionset>`/
  `<production>` directly as a representative sample; the rest share the
  identical generic-div catch-all code path so are covered by the same fix
  but not independently fixture-verified this session)
- [ ] programming-language synopsis family — (missing; `<classsynopsis>`,
  `<fieldsynopsis>`, `<methodsynopsis>`, `<constructorsynopsis>`,
  `<destructorsynopsis>`, `<enumsynopsis>`/`<enumitem>`/`<enumvalue>`,
  `<typedefsynopsis>`, `<funcdef>`/`<funcparams>`/`<paramdef>`/`<void>`/
  `<varargs>`/`<initializer>`/`<modifier>` — `<funcsynopsis>` itself is
  recognized in `is_block_element` and raw-preserved as a tagged div via the
  catch-all, but its structured children are not in `is_block_element` and
  fall through as inline spans nested inside — text content survives but the
  fine-grained structure (which span is `<funcdef>` vs `<funcparams>`) is
  flattened to untagged spans; narrow API-reference-doc constructs, lower
  priority. Full-schema audit, see TODO.md)
- [x] equation (display math) — `equation-mathml`, `equation-mathphrase`
  (`<equation>` / `<informalequation>` map to `math_display`, per the DocBook 5.2
  content model's three mutually-exclusive alternatives — `<mml:math>` MathML
  raw-preserved as `math:source`/`math:format="mathml"` following the HTML
  precedent, `<mathphrase>` phrase-level markup kept as real child nodes rather
  than flattened text, `<mediaobject>` kept as a plain child `image` node;
  previously mis-classified as a genuine design fork — see TODO.md's "MathML
  resolved" entry)
- [x] mediaobject (block image) — `mediaobject-block` (a standard `image` node),
  `mediaobject-caption` (with other content, a container)
- [x] programlistingco (callout listing) — `programlistingco-areaspec`
  (`<programlistingco>` — content model `areaspec?, programlisting` per the
  DocBook 5.2 reference — maps to a `div` tagged `docbook:tag =
  "programlistingco"` wrapping the `code_block`; the paired `<areaspec>`'s
  `<area>`/`<areaset>` coordinate records fold into the `code_block`'s
  `docbook:areaspec` property rather than surviving as an unrelated sibling
  node, since `coords`/`units`/`label` never carry nested markup per ADR
  0006's content-model test. Resolved this session — see TODO.md's
  "resolved" writeup for the design)
- [x] address block — `address` (verbatim like `<screen>`, mapped to
  `code_block`)

## Inline constructs

- [x] emphasis (italic) — `emphasis` (`<emphasis>`)
- [x] strong (bold) — `strong` (`<emphasis role="strong">`)
- [x] subscript — `subscript` (`<subscript>`)
- [x] superscript — `superscript` (`<superscript>`)
- [x] code (inline) — `literal` (`<literal>`)
- [x] link — `link` (`<link url="…">`)
- [x] image (inline) — `image` (`<inlinemediaobject>` / `<imagedata>`)
- [x] line break — `line-break` (`<sbr>`)
- [x] footnote — `footnote-def` (`<footnote>`)
- [x] xref (cross-reference) — `xref` (`<xref linkend="…">`, mapped to the
  standard `link` node with a synthesized `#linkend` url)
- [x] anchor — `anchor` (`<anchor xml:id="…">`, mapped to an id-only `link` node)
- [x] abbrev / acronym — `inline-abbrev-acronym` (DocBook 5.2 reference:
  plain phrase elements, #PCDATA plus common attributes; no cross-format
  equivalent — raw-preserved as tagged spans)
- [x] trademark — `inline-trademark`
- [x] keycap / keycombo — `inline-keycap-keycombo`
- [x] guilabel / guimenu / guibutton — `inline-gui-elements`
- [x] filename / command / option — `filename-command-option` (mapped to the
  standard `code` node, same as `<literal>`)
- [x] varname / function / parameter — `inline-varname-function-parameter`
- [x] classname / methodname / interfacename — `inline-oop-elements`
- [x] replaceable — `inline-replaceable`
- [x] systemitem / envar / prompt — `inline-systemitem-envar-prompt`
- [x] citetitle — `inline-citetitle`
- [x] personname — `personname` (it and its parts are tagged spans; parts with
  nothing between them are separated by a space)
- [x] quote — `inline-quote` (the standard `quoted` node)
- [x] phrase — `inline-phrase`
- [x] token — `inline-token`
- [x] markup — `inline-markup`
- [x] tag — `inline-tag`
- [x] uri — `inline-uri`
- [x] whitespace between inline elements — `inline-whitespace`
- [x] CDATA section — `cdata`
- [x] comment and processing instruction — `comment-and-pi` (raw nodes in place)
- [x] inlineequation (inline math) — `inlineequation-mathml` (`<inlineequation>`
  maps to `math_inline`; same content-model handling as `equation` above, using
  `<inlinemediaobject>` in place of `<mediaobject>` for the image alternative —
  see TODO.md's "MathML resolved" entry)
- [ ] indexterm / primary / secondary / tertiary / see / seealso — (missing;
  genuinely unhandled — see the index-structure entry under Block constructs;
  not modeled, falls through the generic-span catch-all. Full-schema audit,
  see TODO.md)
- [ ] person/org detail phrases — (missing; `<honorific>`, `<lineage>`,
  `<jobtitle>`, `<email>` — no dedicated mapping; `personname`'s explicit
  child-element allowlist (`firstname`/`surname`/`othername`) doesn't include
  them, so they fall to the outer generic-span catch-all rather than being
  text-extracted like their siblings. Full-schema audit, see TODO.md)
- [ ] technical/UI phrase elements — (missing; `<menuchoice>`, `<shortcut>`,
  `<mousebutton>`, `<keycode>`, `<keysym>`, `<remark>`, `<firstterm>`,
  `<foreignphrase>`, `<wordasword>`, `<database>`, `<hardware>`,
  `<application>`, `<productname>`, `<productnumber>` — all raw-preserved
  correctly via the generic-span catch-all (`adv-unknown-inline-element`
  already exercises this fallback path generically); no code gap, lower
  priority, listed here for enumeration completeness. Full-schema audit, see
  TODO.md)
- [ ] keyword / keywordset / subjectset / subjectterm — (missing; document
  classification metadata, no dedicated mapping, falls to the generic-span/
  div catch-all depending on position; narrow, low priority. Full-schema
  audit, see TODO.md)
- [x] footnoteref — `footnoteref` (`<footnoteref linkend="…">`, mapped to the
  standard `footnote_ref` node with `linkend` as the standard `label` property)
- [x] co (callout reference) — `co-callout-inline` (`<co/>` embedded inline
  in a verbatim element's mixed content — valid directly inside a bare
  `<programlisting>`, no `<programlistingco>` wrapper required, per the
  DocBook 5.2 reference's `%co.class;` content-model inclusion. `<co>` itself
  is EMPTY (no markup to preserve per ADR 0006), but its *position* in the
  flat text is real information, so it's captured as a
  `docbook:callout-markers` list property on the `code_block` — one
  `{id, offset, label}` map per marker — rather than extending
  `code_block`'s flat-string `content` contract. Resolved this session — see
  TODO.md's "resolved" writeup for the design)

## Properties

- [x] code language — `code-block` (`language` attribute on `<programlisting>`)
- [x] link role / type — `prop-link-role-type` (`xlink:type`, `xlink:role` on
  `<link>`, raw-preserved as `docbook:xlink-type`/`docbook:xlink-role`)
- [x] section xml:id — `prop-section-xml-id`
- [x] list numeration — `prop-list-numeration` (`numeration` attribute on
  `<orderedlist>` maps to the standard `list_style` property; `startingnumber`
  maps to `start`)
- [x] list spacing — `prop-list-spacing` (`spacing="compact"` maps to the
  standard `tight` property)
- [x] table frame / colsep / rowsep — `table-frame-colsep-rowsep` (raw-preserved
  as `docbook:frame`/`docbook:colsep`/`docbook:rowsep`; the same attributes on
  `<tgroup>` as a finer-grained override are not separately captured — `tgroup`
  stays a pass-through wrapper — a disclosed narrow gap, not this fixture's claim)
- [x] table colspec widths — `table-colspec-widths` (`<colspec>` modeled as a
  structured `docbook:colspec` child carrying `docbook:colname`/`docbook:colwidth`/
  `align`, kept out of the row list)
- [x] table spanning cells — `table-spanning-cells` (`morerows` maps to the
  standard `rowspan` property, and `namest`/`nameend` to `colspan` by way of
  the `colspec`s; the names are kept too)
- [x] table of HTML's elements — `table-html` (`<tr>`, `<th>`, `<td>`,
  `colspan`, `rowspan`)
- [x] table with several `<tgroup>`s — `table-two-tgroups`
- [x] attributes of `<info>` and its title — `info-attributes`
- [x] attributes of `<co>` — `co-attributes`
- [x] attributes without a property of their own — `prop-unmodeled-attribute`
  (`docbook:attr:{name}`)
- [x] xml:lang — `prop-xml-lang` (standard `language` property, applied
  uniformly to every element via `attach_generic_attrs`, not just `<para>`)
- [x] revision / revhistory — `header-revhistory` (raw-preserved verbatim via
  `revhistory_raw` metadata, alongside a flattened summary — the general
  `<info>` front-matter fallback, same mechanism as `header-author`)
- [x] author / orgname in info — `header-author` (`<author>` has no
  dedicated semantic mapping; raw-preserved verbatim as `author_raw`
  metadata, alongside a flattened `author` summary — exercises the general
  `<info>` front-matter fallback, not a hardcoded special case)
- [x] pubdate / publisher — `header-pubdate-publisher` (raw-preserved verbatim
  via `pubdate_raw`/`publisher_raw` metadata, same general fallback as
  `header-author`)

## Bibliography / citation

Cross-format IR shape (`bibliography`/`bibliography_entry`/`bibliography_field`
node kinds, `field:role`/`field:scheme`/`date` properties — see
`rescribe-std`'s `node`/`prop` doc comments and `docs/adr/0005-citation-bibliography-ir-shape.md`)
schema-verified against DocBook 5.2, JATS 1.3, TEI P5, and OOXML's `b:`
namespace. This section covers the DocBook side only.

- [x] bibliography container — `citation-simple-author` (`<bibliography>`
  mapped to the standard `bibliography` node; its own `<title>` is a heading,
  same as `<chapter>`, per the `heading_level_for_parent` fix)
- [x] biblioentry, single structured author — `citation-simple-author`
  (`<biblioentry>` mapped to `bibliography_entry`; `<author>`/`<title>`/
  `<publisher>`/`<publishername>`/`<pagenums>`/`<biblioid class="...">` each
  mapped to a `bibliography_field` with the matching `field:role`; `class`
  round-trips as `field:scheme`)
- [x] biblioentry, multiple authors — `citation-multi-author` (`<authorgroup>`
  of two `<author>`s becomes two sibling `field:role=author` nodes in
  document order, not merged or overwritten; also covers `<volumenum>`/
  `<issuenum>`)
- [x] markup nested inside a field — `citation-markup-in-field` (`<emphasis>`
  inside a `<title>` survives as a real `emphasis` node inside the
  `bibliography_field`, concretely proving the field-node design — not a
  flat string property — actually preserves nested markup; round-trip
  verified through `rescribe-read-docbook` → `rescribe-write-docbook` →
  reparse)
- [x] bibliomixed (mixed free-text content) — `citation-bibliomixed`
  (`<bibliomixed>` mapped to `bibliography_entry` tagged
  `docbook:tag=bibliomixed`; plain text interspersed between `<author>`/
  `<title>` stays as ordinary sibling text nodes rather than being wrapped
  in a spurious field — writer fix: free text inside an entry is re-emitted
  via `write_inline`, not routed through the field writer)
- [x] biblioset nesting — `citation-biblioset` (`<biblioset>` grouping a
  sub-citation, e.g. a journal/article split — modeled as a nested
  `bibliography_entry`; `relation` attribute raw-preserved as
  `docbook:biblioset-relation`)
- [x] page range splitting — `citation-simple-author` (`<pagenums>12-34</pagenums>`
  splits into `page_first`/`page_last` fields; the writer's round trip
  recombines them back into one `<pagenums>`). The ambiguous/non-numeric
  case (e.g. `"12, 34, 56"`) is not covered by a dedicated fixture, only by
  manual round-trip verification during development — it's kept whole as a
  `misc` field with the original string additionally raw-preserved under
  `docbook:pagenums` rather than guessed at
- [x] bibliographic date — exercised only via `rescribe-read-docbook`'s
  manual round-trip verification, not a dedicated fixture (no fixture format
  currently asserts `PropValue::Map` properties — see `fixtures/spec.md`
  v1.2's property-matching table); an ISO 8601 `<date>`/`<pubdate>` becomes
  the structured `prop::DATE` map, a free-text one (e.g. `"Spring 2020"`) is
  kept as an ordinary `misc` field instead of being guessed at

## Composition (integration)

- [x] nested list — `int-nested-list` (`<itemizedlist>` inside `<listitem>`)
- [x] table with inline formatting in cells — `int-table-inline`
- [x] section with admonition and code block — `int-section-admonition-code`
- [x] blockquote with attribution — `int-blockquote-attribution` (`<attribution>`
  inside a plain `<blockquote>`, not just `<epigraph>`)
- [x] figure with alt text — `int-figure-alt-text` (`<textobject><phrase>` inside
  `<mediaobject>` folded into the standard `alt` property on the image node,
  rather than left as an unrelated sibling — a real gap closed this session,
  see rescribe-read-docbook's new "mediaobject"/"inlinemediaobject" arm)
- [x] footnote in table cell — `int-footnote-table-cell` (also fixed a writer
  bug found while verifying round-trip: `FOOTNOTE_DEF` embedded inline, e.g.
  in a table cell, had no `write_inline` arm and silently lost its
  `<footnote>` wrapper, splicing the note's text straight into the cell)
- [x] callout listing + callout list — `co-callout-inline`,
  `programlistingco-areaspec` (both fixtures pair a `<calloutlist>` with its
  target: the inline-marker flavor's `<co>` ids and the external-coordinates
  flavor's `<area>` ids, respectively. `<calloutlist>`/`<callout>` map to
  `list`/`list_item` tagged `docbook:tag`, matching the existing
  `procedure`/`step` convention — `<callout>`'s content is ordinary block
  markup (real prose, per ADR 0006), so it stays real child nodes; `arearefs`
  is plain IDREFS attribute data, raw-preserved as a `docbook:arearefs`
  string property. Resolved this session — see TODO.md's "resolved" writeup)
- [x] article-level metadata (info block) — `e2e-article-metadata` (`<info>`
  with `<title>`, `<author>`, `<pubdate>`)

## Adversarial

- [x] empty document — `adv-empty`
- [x] malformed XML (unclosed tag) — `adv-malformed-xml` (the element ends with
  the one around it)
- [x] stray closing tag with no matching open tag at all — `adv-unmatched-end-tag`
  (kept as text and reported as a diagnostic)
- [x] unknown DocBook element — `adv-unknown-block-element` (block-shaped,
  raw-preserved as a tagged `div`), `adv-unknown-inline-element`
  (inline-shaped, raw-preserved as a tagged `span` in place) — neither is
  silently dropped
- [x] missing required namespace declaration — `adv-no-namespace` (elements
  matched by local name, not namespace-qualified)
- [x] entity references (&amp;, &lt;, &gt;, &apos;, &quot;) — `adv-entity-references`
- [x] numeric character references (&#160;, &#x2019;) — `adv-numeric-char-ref`
- [x] entity declared in the document's own DOCTYPE internal subset,
  resolved via the `xml-entities` crate — `dtd-entity-resolution`
- [x] named entity resolved via the standard WHATWG/ISO table with no
  DOCTYPE present — `rare-named-entity-standard-table`
- [x] named entity unresolvable by either layer, still raw-preserved as
  `raw_inline` — `adv-unresolvable-entity`
- [x] entity whose replacement text has markup — `dtd-entity-with-markup`
- [x] entity whose value has escaped markup — `dtd-entity-escaped-markup`
- [x] external entity, and an undeclared one in an attribute —
  `dtd-external-entity`
- [x] input in ISO-8859-1 and UTF-16 — `encoding-latin1`, `encoding-utf16`
- [x] markup in a verbatim element — `verbatim-markup`
- [x] stray `&` and `<` — `adv-stray-markup-characters`
- [x] single-quoted and unquoted attribute values — `adv-attribute-quoting`
- [x] prefix bound to the DocBook namespace — `rare-namespace-prefix`
- [x] deeply nested sections (6+ levels) — `adv-deeply-nested-sections`
- [x] empty para — `adv-empty-para` (`<para/>`)
- [x] para with only whitespace — `adv-whitespace-para`

## Pathological

- [x] very large table (many rows/columns) — `path-large-table` (50 rows x 6 columns)
- [x] deeply nested lists (4+ levels) — `path-deeply-nested-lists` (6 levels)
- [x] section nesting at maximum DocBook depth — `path-max-section-depth`
  (15 levels — `<section>` is recursive with no schema-enforced depth limit)
- [x] long document with many sections — `path-long-document` (100 sibling
  top-level sections)
