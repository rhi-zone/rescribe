# RTF Fixture Coverage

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

RTF reference: Microsoft RTF Specification 1.9.1.
RTF format crate is at 5-Production on API/fuzz/fixture-suite grounds; whether this
checklist validates *full* construct coverage is the open question the caveat above
covers — see `docs/format-audit.md`'s `CC` column.

## Block constructs

- [x] paragraph — `paragraph` (`\par`)
- [x] multiple paragraphs — `multiple_paragraphs`
- [x] empty paragraph — `paragraph-empty`
- [x] paragraph properties last until `\pard` — `paragraph-props-persist`
- [x] horizontal rule — `horizontal-rule` (bottom border of an empty paragraph)
- [x] cell with several paragraphs or none — `table-cell-paragraphs`
- [x] line end after a backslash — `rare-newline-escape`
- [x] heading — `heading` (`\outlinelevelN` is heading level N + 1)
- [x] unordered list — `list-bullet` (`{\*\pn\pnlvlblt…}`)
- [x] ordered list — `list-ordered` (`{\*\pn\pnlvlbody…}`)
- [x] table (simple) — `table-simple` (`\trowd` / `\cellx` / `\intbl` / `\cell` / `\row`)
- [x] table with formatted cells — `table-formatted-cells`
- [x] line break (within paragraph) — `line_break` (`\line`)
- [x] code block / preformatted — `code-block` (paragraphs in a monospaced font; RTF has no control word for it)
- [x] blockquote — `blockquote` (indented paragraphs; RTF has no control word for it)
- [x] page and section break — `breaks` (`\page`, `\sect`, `\sectd`)
- [x] page border — `page-borders` (`\pgbrdrt` …; kept in the `rtf:prolog` metadata)
- [x] table header row — `table-merged` (`\trhdr`)
- [x] merged cells — `table-merged` (`\clmgf`, `\clmrg`, `\clvmgf`, `\clvmrg`)
- [x] column break — `breaks` (`\column`)
- [x] multi-column layout — `breaks` (`\cols`; kept as raw source)
- [x] header / footer — `document-header` (`{\header …}`; kept in the `rtf:prolog` metadata)
- [x] list using `{\*\listtable}` — `list-table`
- [x] nested list — `list-table` (`\ilvl`)

## Inline constructs

- [x] bold — `bold`, `mixed_bold`, `adjacent_bold`, `nested_bold_italic`, `nested_bold_underline`
- [x] italic — `italic`, `mixed_italic`, `nested_bold_italic`
- [x] underline — `underline`, `mixed_underline`, `nested_bold_underline`
- [x] strikethrough — `strikethrough` (`\strike`)
- [x] subscript — `subscript` (`\sub`)
- [x] superscript — `superscript` (`\super`)
- [x] small caps — `small_caps` (`\scaps`)
- [x] all caps — `all_caps` (`\caps`)
- [x] hidden text — `hidden` (`\v`)
- [x] color (foreground) — `color`, `color_font_size` (`\cf` + `\colortbl`)
- [x] background color — `background-color` (`\cb` + `\colortbl`)
- [x] highlight and shading — `highlight` (`\highlight`, `\chcbpat`)
- [x] runs by kind of script — `script-runs` (`\loch`, `\hich`, `\dbch`, `\ltrch`, `\rtlch`)
- [x] font face — `font-face` (`\f` + `\fonttbl`)
- [x] font size — `font_size`, `color_font_size` (`\fs`)
- [x] language — `language` (`\lang` + LCID)
- [x] footnote — `footnote` (`{\footnote …}`)
- [x] special characters — `special_chars` (`\emdash`, `\endash`, `\lquote`, `\rquote`, `\ldblquote`, `\rdblquote`)
- [x] control symbols — `special-symbols` (`\~`, `\_`, `\-`, `\\`, `\{`, `\}`)
- [x] reset — `plain-reset` (`\plain`)
- [x] Unicode alternative — `rare-alternatives` (`\upr`, `\ud`)
- [x] character properties (raw) — `char_props` (`\dn` lowered baseline; `rtf:char-props`)
- [x] double strikethrough — `strikethrough-double` (`\striked1`)
- [x] outline — `char-effects` (`\outl`)
- [x] shadow — `char-effects` (`\shad`)
- [x] emboss / engrave — `char-effects` (`\embo`, `\impr`)
- [x] animated text — `char-effects` (`\animtext`)
- [x] hyperlink — `hyperlink`, `hyperlink-bookmark`, `hyperlink-title`
- [x] field (general) — `field`
- [x] bookmark — `bookmark`
- [x] endnote — `endnote` (`{\footnote\ftnalt …}`)
- [x] comment / annotation — `annotation`
- [x] revision mark (tracked change) — `revision-marks`
- [x] double underline — `underline-variants` (`\uldb`)
- [x] word underline — `underline-variants` (`\ulw`)
- [x] dotted underline — `underline-variants` (`\uld`)
- [x] colored underline — `char-effects` (`\ulc`)
- [x] raised text — `char-effects` (`\up`)
- [x] lowered text — `char_props` (`\dn`)

## Properties

- [x] paragraph alignment — `alignment` (`\ql`, `\qc`, `\qr`, `\qj`)
- [x] paragraph indents / raw para-props — `para_props` (`\li`, `\ri`, `\fi`; stored as `rtf:para-props`)
- [x] code page — `codepage-1250` (`\ansicpg`)
- [x] font charset — `font-charset` (`\fcharset`)
- [x] two-byte code pages — `codepage-east-asian`
- [x] paragraph spacing — `para_props`, `tabs-borders` (`\sb`, `\sa`)
- [x] tab stops — `tabs-borders` (`\tx` with alignment and leader)
- [x] border on paragraph — `tabs-borders`, `horizontal-rule`
- [x] page size / margins — `document-header` (`\paperw`, `\margl`; kept in the `rtf:prolog` metadata)
- [x] default font — `fonts-multiple` (`\deff`)
- [x] info block (metadata) — `document-header`, `info-unicode`
- [x] stylesheet — `stylesheet` (kept in the `rtf:prolog` metadata; styles are not applied to paragraphs)
- [x] table cell width / alignment — `table-cell-props`
- [x] table row height — `table-row-props` (`\trrh`)
- [x] table cell vertical alignment — `table-row-props` (`\clvertalc`)
- [x] table cell border — `table-row-props` (`\clbrdrt`)
- [x] table cell background color — `table-row-props` (`\clcbpat`)
- [x] table nested — `rare-table-nested`, `rare-table-nested-word` (`\itap`, `\nestcell`, `\nesttableprops`)
- [x] Unicode escape — `unicode-escape`, `rare-unicode-fallback` (`\u`, surrogate pairs, `\uc`)
- [x] picture — `picture` (`\pict`)
- [x] object — `object` (`\object`)
- [x] drawing shape position/size/z-order/named property (`\shp`/`\shpinst`) — `shape` (maps to `positioned_container`; see ADR 0015; coordinates are in twips, and no rotation control word exists so `position:rotation` is never set)
- [x] grouped shapes and absolute tabs — `shape-group` (`\shpgrp`, `\ptabldot`; kept as raw source)
- [x] legacy `\do` drawing object — `drawing-object` (kept as raw source)
- [x] shape old-reader fallback content (`\shprslt`) — `shape-fallback`

## Composition (integration)

- [x] mixed bold + normal text — `mixed_bold`
- [x] mixed italic + normal text — `mixed_italic`
- [x] mixed underline + normal text — `mixed_underline`
- [x] bold + italic nested — `nested_bold_italic`
- [x] bold + underline nested — `nested_bold_underline`
- [x] color + font size combined — `color_font_size`
- [x] table with footnote — `table-footnote`
- [x] footnote in a shape — `note-in-shape`
- [x] footnote in formatted text — `footnote-formatting`
- [x] list with bold items — `list-formatted`
- [x] heading levels — `heading-levels`
- [x] paragraph with hyperlink — `hyperlink`
- [x] document with info block + body — `document-header`
- [x] multiple font faces in one document — `fonts-multiple`

## Adversarial

- [x] empty document — `adv-empty`
- [x] truncated input — `adv-truncated`
- [x] binary / non-RTF input — `adv-binary`
- [x] unknown control word — `adv-unknown-word`, `adv-unknown-group`
- [x] deeply nested groups — `adv-deep-groups`
- [x] unmatched closing brace — `adv-extra-close`
- [x] unmatched opening brace — `adv-unclosed`
- [x] `\bin` binary data — `adv-bin`
- [x] invalid code page — `adv-codepage-unknown`
- [x] `\uN` with no fallback character — `adv-unicode-no-fallback`
- [x] `\fonttbl` with duplicate font indices — `adv-font-duplicate`
- [x] `\colortbl` with out-of-range `\cf` index — `adv-color-out-of-range`
- [x] `\pict` with unsupported image type — `adv-pict-unsupported`
- [x] half of a surrogate pair — `adv-lone-surrogate`
- [x] malformed `\'hh` — `adv-bad-hex`

## Pathological

- [x] very large table — `path-large-table`
- [x] deeply nested list (nine levels) — `path-deep-list`
- [x] document with many footnotes — `path-many-footnotes`
- [x] long document (many paragraphs) — `path-long-document`
- [x] heavily formatted paragraph (many inline spans) — `path-many-spans`
- [x] fonttbl with many fonts — `path-many-fonts`
- [x] colortbl with many colors — `path-many-colors`
