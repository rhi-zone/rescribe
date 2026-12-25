# EndNote XML Fixture Coverage

A fixture suite is complete when all items below are checked.
See `fixtures/spec.md` for category definitions.

EndNote doesn't publish the schema. The elements and the reference type numbers below are
those of Zotero's EndNote XML translator, whose field list follows EndNote's DTD, and so is
what an element means for each reference type. Whether
the list is complete hasn't been verified against the DTD itself.

The root element is `<xml>`; it holds `<records>`, which holds one `<record>` per reference.
A record becomes a `bibliography_entry`. Each field becomes a `bibliography_field` in source
order, with its semantic role in `field:role` and its element path below the record (without
`contributors/`) in `endnote:field`. `ref-type`, `rec-number`, `label` and `dates/year`
become properties of the entry instead. The record's XML is kept in `endnote:raw`, which
preserves attributes and comments that have no place in the fields.

## Reference types (`ref-type`)

- [x] every type with its number and name, and an unknown one — `ref-types`
- [x] no `ref-type` — `multiple-records`

## Fields

### Record metadata
- [x] rec-number — `conference`, `multiple-records`
- [x] label — `style-combined`
- [x] foreign-keys / key with `app` and `db-id` — `conference`
- [x] database, source-app, with attributes — `record-metadata`

### Contributors
- [x] authors — `article`, `multi-author`
- [x] secondary-, tertiary- and subsidiary-authors — `all-contributors`
- [x] translated-authors — `title-variants`
- [x] roles that depend on the reference type — `roles-by-type`
- [x] auth-address, auth-affiliaton — `contributor-addresses`

### Titles
- [x] title, secondary-title — `article`
- [x] tertiary-title — `all-titles`
- [x] alt-title, short-title, translated-title — `title-variants`
- [x] periodical and alt-periodical: full-title, abbr-1 to abbr-3 — `periodical`, `title-variants`

### Dates
- [x] year — `article`
- [x] pub-dates / date — `pub-date`
- [x] copyright-dates / date — `more-dates`
- [x] access-date — `publication-details`
- [x] modified-date — `more-dates`

### Publication
- [x] volume — `article`
- [x] number, num-vols, edition, section — `publication-details`
- [x] issue, secondary-volume, secondary-issue, reprint-edition, reprint-status —
      `issue-and-reprint`
- [x] pages: a number range — `article`; anything else — `pages-unsplit`
- [x] publisher, pub-location — `publication-details`
- [x] orig-pub — `issue-and-reprint`

### Identifiers and links
- [x] electronic-resource-num — `with-doi`
- [x] isbn, issn — `identifiers`; what isbn holds in other types — `isbn-by-type`
- [x] accession-num, call-num — `publication-details`
- [x] report-id, coden — `report-id-and-coden`
- [x] urls / related-urls — `webpage`
- [x] urls / pdf-urls — `pdf-urls`
- [x] urls / web-urls, text-urls, image-urls — `url-lists`
- [x] url directly in the record — `with-url`

### Content
- [x] abstract, notes — `abstract-and-notes`; line breaks in them — `line-breaks`
- [x] keywords — `keywords-multi`
- [x] research-notes, language — `custom-fields`
- [x] work-type, reviewed-item — `publication-details`
- [x] image, caption — `media-and-source`
- [x] availability, remote-source, remote-database-name, remote-database-provider —
      `media-and-source`
- [x] meeting-place, work-location, work-extent, pack-method, size, repro-ratio —
      `physical-description`
- [x] custom1, custom7 — `custom-fields`, `record-metadata`
- [x] custom2 to custom6, misc1 to misc3 — `custom-and-misc-fields`; custom1 and custom3 of
      proceedings — `roles-by-type`
- [x] elements outside the schema — `record-metadata`

### `<style>` runs
- [x] normal, bold, italic, with `font` and `size` — `rare-style-markup`
- [x] underline, superscript, subscript — `style-variety`
- [x] two faces on one run, `font` and `size`; runs in label and year — `style-combined`

## XML

- [x] entities, character references, CDATA — `character-references`
- [x] comments — `multiple-records`
- [x] processing instructions — `processing-instruction`
- [x] DOCTYPE, entities declared in it, reference to an undeclared one — `entity-declarations`
- [x] white space around and within values — `indented-values`
- [x] text directly in a container — `text-in-containers`
- [x] encodings other than UTF-8 — unit tests in `crates/formats/endnotexml-fmt/src/batch.rs`
      and `emit.rs`, since a fixture's input has to be UTF-8

## Composition

- [x] article with authors, titles, volume, pages and year — `article`
- [x] several records in one file — `multiple-records`
- [x] records in a citation of a Word document — `word-citation`

## Adversarial

- [x] no records — `adv-empty`
- [x] input that ends early — `adv-malformed-xml`
- [x] `<` in text, stray end tag — `adv-malformed-tag`
- [x] markup in a field of plain text; empty title — `adv-markup-in-url`

## Pathological

- [x] 1000 keywords, long abstract — `path-many-keywords`
