# RIS Fixture Coverage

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

RIS format is defined by Research Information Systems. Each record begins with a `TY` tag
and ends with `ER`. Fields are two-letter tags followed by two spaces, a dash, two spaces,
and the value.

Records parse into `bibliography`/`bibliography_entry`/`bibliography_field` IR nodes (see
ADR 0005 and `rescribe_std::node`), not the legacy flat `definition_list` shape. Each field
node carries both `field:role` (the semantic vocabulary) and `ris:field` (the exact RIS tag).
`SP`/`EP` map directly to `page_first`/`page_last` (RIS already keeps them as separate tags,
unlike BibTeX/CSL-JSON's combined page string). Any RIS tag with no `field:role` equivalent
(`AB`, `N1`/`N2`, `KW`, `AN`, ...) round-trips as a `misc` field distinguished by `ris:field`.

## Record types (TY tag)

### Common types
- [x] JOUR (journal article) — `article`
- [x] BOOK — `book`
- [x] CONF (conference paper) — `conference`
- [x] THES (thesis) — `thesis`
- [x] ELEC (electronic/web) — `with-url`
- [x] ABST (abstract) — `record-types`
- [x] ADVS (audiovisual material) — `record-types`
- [x] AGGR (aggregated database) — `record-types`
- [x] ANCIENT (ancient text) — `record-types`
- [x] ART (art work) — `record-types`
- [x] BILL (bill/resolution) — `record-types`
- [x] BLOG (blog) — `record-types`
- [x] CASE (case) — `record-types`
- [x] CHAP (book chapter) — `record-types`
- [x] CHART (chart) — `record-types`
- [x] CLSWK (classical work) — `record-types`
- [x] COMP (computer program) — `record-types`
- [x] CPAPER (conference paper — alias) — `record-types`
- [x] CTLG (catalog) — `record-types`
- [x] DATA (data file) — `record-types`
- [x] DBASE (online database) — `record-types`
- [x] DICT (dictionary) — `record-types`
- [x] EBOOK (electronic book) — `record-types`
- [x] ECHAP (electronic book section) — `record-types`
- [x] EDBOOK (edited book) — `record-types`
- [x] EJOUR (electronic article) — `record-types`
- [x] ENCYC (encyclopedia) — `record-types`
- [x] EQUA (equation) — `record-types`
- [x] FIGURE (figure) — `record-types`
- [x] GEN (generic) — `record-types`
- [x] GOVDOC (government document) — `record-types`
- [x] GRNT (grant) — `record-types`
- [x] HEAR (hearing) — `record-types`
- [x] ICOMM (internet communication) — `record-types`
- [x] INPR (in press) — `record-types`
- [x] JFULL (journal, full) — `record-types`
- [x] LEGAL (legal rule) — `record-types`
- [x] MAP (map) — `record-types`
- [x] MANSCPT (manuscript) — `record-types`
- [x] MGZN (magazine article) — `record-types`
- [x] MPCT (motion picture) — `record-types`
- [x] MULTI (online multimedia) — `record-types`
- [x] MUSIC (music score) — `record-types`
- [x] NEWS (newspaper) — `record-types`
- [x] PAMP (pamphlet) — `record-types`
- [x] PAT (patent) — `record-types`
- [x] PCOMM (personal communication) — `record-types`
- [x] RPRT (report) — `record-types`
- [x] SER (serial) — `record-types`
- [x] SLIDE (slide) — `record-types`
- [x] SOUND (sound recording) — `record-types`
- [x] STAND (standard) — `record-types`
- [x] STAT (statute) — `record-types`
- [x] STD (standard — alias) — `record-types`
- [x] UNPB (unpublished work) — `record-types`
- [x] VIDEO (video recording) — `record-types`
- [x] WEB (web page) — `record-types`

## Tags (fields)

### Identifier / type tags
- [x] TY (type) — all fixtures
- [x] ID (reference ID) — `reference-id`

### Author / contributor tags
- [x] AU (author, single) — `article`
- [x] AU (multiple — repeated tag) — `multi-author`
- [x] A1 (first author — alias) — `more-tags`
- [x] A2 (secondary author / editor) — `more-tags`
- [x] A3 (tertiary author) — `more-tags`
- [x] A4 (subsidiary author) — `more-tags`
- [x] ED (editor) — `more-tags`

### Title tags
- [x] TI (title) — `article`
- [x] T1 (primary title — alias) — `more-tags`
- [x] T2 (secondary title / container) — `more-tags`
- [x] T3 (tertiary title / series) — `more-tags`
- [x] BT (book title — BibTeX compat) — `more-tags`
- [x] CT (caption title) — `more-tags`
- [x] ST (short title) — `more-tags`
- [x] TT (translated title) — `more-tags`

### Date tags
- [x] PY (publication year) — `article`
- [x] Y1 (primary date — alias for PY) — `date-y1`
- [x] Y2 (access date) — `more-tags`
- [x] DA (date) — `more-tags`, `date-da-only`
- [x] DA completing the year in PY — `date-full`
- [x] DA with another year than PY — `date-da-other-year`

### Source / publication tags
- [x] JO (journal name) — `article`
- [x] JF (journal name — full) — `more-tags`
- [x] JA (journal name — abbrev) — `more-tags`
- [x] J1 / J2 (alternate journal names) — `more-tags`
- [x] PB (publisher) — `book`
- [x] CY (city/place) — `more-tags`
- [x] PP (place of publication) — `more-tags`

### Volume / issue / page tags
- [x] VL (volume) — `pages-volume-issue`
- [x] IS (issue) — `pages-volume-issue`
- [x] SP (start page) — `pages-volume-issue`
- [x] EP (end page) — `pages-volume-issue`
- [x] LP (last page — alias) — `more-tags`
- [x] CP (chapter / issue — alias) — `more-tags`

### Identifier tags
- [x] DO (DOI) — `with-doi`
- [x] UR (URL) — `with-url`
- [x] SN (ISSN/ISBN) — `field-order`
- [x] AN (accession number) — `more-tags`
- [x] M1 / M2 / M3 (misc fields) — `more-tags`

### Content tags
- [x] AB (abstract) — `multi-line-value`
- [x] N1 (notes) — `more-tags`
- [x] N2 (abstract — alias) — `more-tags`
- [x] KW (keywords — repeated) — `field-order`
- [x] RP (reprint status) — `more-tags`

### Record terminator
- [x] ER (end of record) — `article`
- [x] missing ER (implied end) — `rare-no-er`

## Special syntax

- [x] multiple records in one file — `multiple-records`
- [x] repeated tags for multi-value fields — `field-order`
- [x] CR/LF vs LF line endings — `rare-crlf`
- [x] UTF-8 encoded values — `utf8`
- [x] tag with no value (empty) — `rare-empty-value`
- [x] value continued on untagged lines — `multi-line-value`
- [x] `YYYY/MM/DD/other` date — `rare-date-other`

## Composition (integration)

- [x] journal article with volume, issue, pages, and DOI — `integration-article`
- [x] book with publisher, city, and ISBN — `integration-book`
- [x] multiple records in one file — `multiple-records`

## Adversarial

- [x] empty file — `adv-empty`
- [x] record without TY tag — `adv-outside-entry`
- [x] unknown TY value — `adv-unknown-names`
- [x] unknown tag — `adv-unknown-names`
- [x] malformed tag line (no `  - ` separator) — `adv-missing-separator`
- [x] tag with the wrong spacing — `adv-malformed-tag`
- [x] record without ER terminator (last record) — `rare-no-er`
- [x] truncated file mid-record — `adv-truncated`

## Pathological

- [x] file with 1000 records — `path-many-records`
- [x] record with 100 keyword tags — `path-many-keywords`
- [x] very long abstract field — `path-long-abstract`
