# CSV Fixture Coverage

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

CSV (Comma-Separated Values) is defined by RFC 4180. The rescribe reader maps CSV to a
`table` with `table_header` cells for the first row and `table_cell` cells for data rows.

## Table structure

- [x] basic table (header + data rows) — `basic`
- [x] single-column table — `single-column`
- [x] three-column table — `three-columns`
- [x] table with a single data row — `single-row`
- [x] table with many columns — `many-columns`

## Header handling

- [x] first row as header (table_header cells) — `basic`
- [x] header-only (no data rows) — `adv-header-only`
- [ ] no header (all rows as data) — (the format does not mark headers; the first row is always the header)

## Field/cell types

- [x] plain unquoted text — `basic`
- [x] quoted field (field containing comma) — `quoted-field`
- [x] quoted field containing embedded quotes (`""`) — `escaped-quotes`
- [x] empty field — `rare-empty-field`
- [x] field containing newline — `quoted-newline`
- [x] field containing only whitespace — `rare-whitespace-cells`
- [x] numeric field (stored as text) — `basic`
- [x] field with leading/trailing whitespace — `rare-spaces`

## Delimiter / encoding

- [x] CRLF line endings — `rare-crlf`
- [x] LF-only line endings — `basic`
- [x] file with BOM — `rare-bom`
- [x] UTF-8 encoded field values — `utf8`

## Quoted field variants

- [x] field with comma inside quotes — `quoted-field`
- [x] rare: comma in field (alias for quoted-field) — `rare-comma-in-field`
- [x] field with newline inside quotes — `quoted-newline`
- [x] field with double-quote escaped as `""` — `escaped-quotes`
- [x] field with double-quote at start — `rare-leading-quote`

## Edge cases

- [x] empty file — `adv-empty`
- [x] empty field value — `rare-empty-field`
- [x] trailing comma (empty last field) — `rare-trailing-comma`
- [x] rows with different column counts — `rare-uneven-rows`
- [x] file with only a newline — `adv-only-newline`
- [x] blank line between rows — `rare-blank-line`

## Composition (integration)

- [x] table with quoted fields in header and data — `integration-quoted-header`
- [x] table with empty cells interspersed — `integration-empty-cells`

## Adversarial

- [x] empty file — `adv-empty`
- [x] header row with no data rows — `adv-header-only`
- [x] unclosed quote in field — `adv-unclosed-quote`
- [x] row with more fields than header — `rare-uneven-rows`
- [x] row with fewer fields than header — `rare-uneven-rows`
- [x] text after a closing quote — `adv-text-after-quote`
- [x] quote inside an unquoted field — `adv-stray-quote`
- [ ] non-UTF-8 bytes in field — (the fixture runner only passes on UTF-8 input; tested in the crate)

## Pathological

- [x] table with 10,000 rows — `path-many-rows`
- [x] table with 1,000 columns — `path-many-columns`
- [x] single field containing 1 MB of text — `path-long-field`
- [x] deeply quoted nested commas — `path-nested-quotes`
