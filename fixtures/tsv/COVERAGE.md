# TSV Fixture Coverage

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

TSV (Tab-Separated Values) is a variant of CSV using tab (`\t`) as the field delimiter.
There is no formal RFC; the rescribe reader maps TSV to a `table` with `table_header` cells
for the first row and `table_cell` cells for data rows.

## Table structure

- [x] basic table (header + data rows) — `basic`
- [x] three-column table — `three-columns`
- [x] single-column table — `single-column`
- [x] table with a single data row — `single-row`
- [x] table with many columns — `many-columns`

## Header handling

- [x] first row as header (table_header cells) — `basic`
- [x] header-only (no data rows) — `adv-header-only`
- [ ] no header (all rows as data) — (the format does not mark headers; the first row is always the header)

## Field/cell types

- [x] plain unquoted text — `basic`
- [x] empty field — `rare-empty-field`
- [x] tab between quotes separates fields (TSV has no quoting) — `rare-quoted-tab`
- [x] field containing only whitespace — `rare-spaces`
- [x] numeric field (stored as text) — `basic`
- [x] field with leading/trailing whitespace — `rare-spaces`

## Delimiter / encoding

- [x] CRLF line endings — `rare-crlf`
- [x] LF-only line endings — `basic`
- [x] file with BOM — `rare-bom`
- [x] UTF-8 encoded field values — `utf8`

## Edge cases

- [x] empty file — `adv-empty`
- [x] empty field value — `rare-empty-field`
- [x] trailing tab (empty last field) — `rare-trailing-tab`
- [x] rows with different column counts — `adv-uneven-rows`
- [x] file with only a newline — `adv-only-newline`
- [x] blank line between rows — `rare-blank-line`

## Composition (integration)

- [x] table with empty cells interspersed — `integration-empty-cells`
- [x] header and data rows with whitespace-only cells — `rare-whitespace-cells`

## Adversarial

- [x] empty file — `adv-empty`
- [x] header row with no data rows — `adv-header-only`
- [x] row with more fields than header — `adv-uneven-rows`
- [x] row with fewer fields than header — `adv-uneven-rows`
- [ ] non-UTF-8 bytes in field — (the fixture runner only passes on UTF-8 input; tested in the crate)

## Pathological

- [x] table with 10,000 rows — `path-many-rows`
- [x] table with 1,000 columns — `path-many-columns`
- [x] single field containing 1 MB of text — `path-long-field`
