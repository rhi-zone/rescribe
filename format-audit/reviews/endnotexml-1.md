# endnotexml-fmt review

Read against Zotero's EndNote XML translator (`../endnote-ref/zotero-endnote.js`), pandoc's reader
(`../endnote-ref/pandoc-endnote.hs`) and `git show HEAD:`. Nothing was compiled or run except a small pandoc sample.
Findings are confirmed by following the code by hand unless marked. Paths are relative to
`crates/formats/endnotexml-fmt/src/` unless they start with `crates/` or `fixtures/`.

`xml.rs` and `node.rs` are byte-identical to opml-fmt's. **Findings 1, 2 and 6-9 marked [xml] in opml.md, and its table of
tei-fmt's XML bugs, apply here unchanged** and are not repeated. The first, wrong bytes under ISO-8859-1 and US-ASCII
declarations, must be fixed here too.

## The parser

Real, with the same design as opml-fmt. The tree is generic XML with `Record` as a typed view, which suits a format
without a published schema. `parse()` doesn't go through `Event`. No tokenizing or printing in `rescribe.rs`.

## Reference type numbers: no errors found

- 17 of the 19 numbers in `ref_type_for` (rescribe.rs:949-973) are confirmed: Zotero exports the same name with the same
  number (`exportItemType` with `exportRefNumber`).
- The other two, Dataset 59 and Unpublished Work 34, are only consistent with Zotero. Its import tables map both number
  and name to the same item type, but share that type with others (59 with 50, 54, 58; 34 with 24, 36).
- The 48 in `fixtures/endnotexml/ref-types` are consistent in the same way, but Zotero can't tell apart, for example,
  Classical Work 49 and Ancient Text 51. Those would need a real EndNote export to settle.
- Names are spelled as Zotero expects.

The numbers in HEAD's COVERAGE.md were wrong in many places (Bill 53, Case 17, Hearing 19) and are gone. `ORDER` (:743)
matches Zotero's field lists, including its spelling `auth-affiliaton`.

What is wrong is the coverage: finding 1.

## Findings, most severe first

1. **Most reference types become "Generic" without a warning.** rescribe.rs:930-971.
   - RIS types name nearly the same set as EndNote's, but only 18 are mapped. `EJOUR` (43), `EBOOK` (44), `CASE` (7),
     `STAT` (31), `HEAR` (14), `BILL` (4), `ENCYC` (53), `DICT` (52), `STAND` (58), `MUSIC` (61), `EDBOOK` (28), `ECHAP`
     (60) and others give `<ref-type name="Generic">13</ref-type>`. `crates/formats/ris/src/rescribe/write.rs:406`
     maps Electronic Article, Electronic Book and Edited Book the other way, so for those the two directions disagree.
   - Same for CSL's `legal_case`, `legislation`, `motion_picture`, `entry-encyclopedia`, `graphic`, `standard`.
   - `docbook:type` and types from jats and tei are not looked at (:935).
   - The type's name appears nowhere in the output and no `FidelityWarning` is given.

2. **White space around values is kept, though both references strip it.** rescribe.rs:121-137, 188, 229, 252-275. In an
   indented file, `<title>\n  <style face="normal">A title</style>\n </title>` becomes three text nodes, the outer two
   being line breaks and indentation. `<rec-number> 7 </rec-number>` gives the key ` 7 `, and a DOI, URL or `ref-type` on
   its own line keeps the line breaks. pandoc strips every field (`T.strip`; its output for this sample is `A title` and
   `7`), and Zotero uses `trimInternal`. Only the year and page numbers are trimmed here. `endnote:raw` already keeps the
   exact text, so trimming the fields loses nothing.

3. **EndNote's line breaks are carriage returns, and nothing converts them.** Zotero's exporter writes every newline as
   `&#xD;` ("Follow EndNote convention for newlines") and its importer turns `\r` into `\n`. Here the text of an abstract
   or note contains U+000D, which goes as is to every other output format. The writer in turn emits `\n` for a line break
   and between joined notes (:714, :894). No fixture has a `&#xD;`.

4. **An ISSN is labeled an ISBN.** rescribe.rs:182. EndNote has one field, `isbn`, for both, as the writer's own comment
   says (:651). Zotero reads it as ISSN for journal, magazine and newspaper articles, as the report number for reports and
   as the patent number for patents. Here it always gets `field:scheme` = `isbn`, so BibTeX to EndNote to BibTeX turns
   `issn` into `isbn`. No fixture has an article with `isbn`. HEAD had the same fault.

5. **`secondary-authors` and `secondary-title` are mapped without regard to the type.** rescribe.rs:194-196, 637-641. In
   Zotero's table a Book's `secondary-authors` are series editors and its editors are `tertiary-authors`; its
   `secondary-title` is the series. So a CSL book with an editor is written where Zotero reads a series editor.
   `fixtures/writers/endnotexml-fmt/book-with-editor` asserts exactly that and says these are "the elements EndNote uses".
   For a Patent they are the issuing authority, for a Bill the sponsor. pandoc also ignores the type for titles, and
   doesn't read these authors at all. The comments on `AuthorRole` ("Usually editors") show the author knew.

6. **Content lost without a warning.**
   - :164 Text directly in a container is skipped: `<keywords>a; b</keywords>`, or text the parser recovered from a broken
     tag (`stray` in `<record>`). It survives only in `endnote:raw`, so every other output format loses it.
   - :888-922 In a field, a link's URL, and `code`, `small_caps` or `strikeout`, are reduced to text.
   - :361-378 `emit` never looks at the document's metadata: a title or author of the document vanishes.
   - :463-501 Unknown properties of an entry are ignored. A `date` map without an integer `year` is dropped whole (:728).
   - :252-275 `font`, `size` and `charset` of `<style>` are not in the fields. `font="Symbol" charset="2"` changes which
     character is meant (`a` is alpha), so this is not only layout. HEAD listed the gap in COVERAGE.md; the new file
     doesn't. `endnote:raw` keeps them for EndNote output.

7. **Records elsewhere than under `<xml>` and `<records>` are not found.** rescribe.rs:90-115, ast.rs:53. Zotero and
   pandoc both search for `record` at any depth. Word documents with EndNote citations use
   `<EndNote><Cite>...<record>`, which pandoc reads; here it becomes one `raw_block`. The only sign is "no <xml> element".

8. **Keys and numbers can collide.**
   - :464-474 Built records are numbered from 1 regardless of the unchanged records around them. A document with a
     source record 1 followed by a new entry gives two `<rec-number>1</rec-number>`.
   - :278-293 Without a label or number, as in Zotero's own exports, the key is author and year, with nothing to keep two
     `smith2020` apart.

9. **Dead code that would write garbage.** rescribe.rs:541-618. `entry_from_props` and `is_flat_entry` serve entries whose
   fields are properties. I found no reader in the repo that produces them; only this module's test does. If one did, a
   list value would be written as Rust debug output, `List([String("a"), ...])` (:557). About 80 lines to delete.

10. **Smaller points.**
    - `emit_fragment(&[element.clone().into()])` (:123) uses the derived, recursive `Clone`; with `inlines`, deep nesting
      inside a record overflows the stack in `rescribe::parse` (opml.md 7).
    - Papers in proceedings (`inproceedings`, `paper-conference`) are written as Conference Paper (47), which Zotero
      imports by name as a presentation; Zotero itself exports them as Conference Proceedings (10).
    - URLs from other formats go to `related-urls`, which Zotero imports as an attachment; it reads `web-urls` as the URL.
      Which one EndNote itself prefers is unconfirmed.
    - `periodical/full-title` is `misc` even when there is no `secondary-title`, though it is then the only journal name.
    - Unconfirmed: EndNote marks corporate authors with a trailing comma (`World Health Organization,`). Neither direction
      handles that.
    - `rescribe.rs` is 1070 lines, about 720 of them writing without tests, against CLAUDE.md's 300 per direction.

What works well: the writer compares each entry with a fresh conversion of its source record and reuses the record only
if nothing changed, so edits take effect and are reported. opml-fmt should do the same.

## Fixtures

- No `expected.json` was bent to fit the parser. `conference` and `webpage` changed because `foreign-keys` now keeps its
  source position, which their inputs bear out. `adv-malformed-xml` and `reference-entry` assert more than before.
- `book-with-editor` asserts a questionable mapping (finding 5).
- `title-variants` counts `alt-periodical` but doesn't assert its content.
- `adv-malformed-*` fix this repo's recovery rule, which XML doesn't define; it belongs in `fixtures/spec.md`.
- Missing: indented values with `<style>`, `&#xD;`, an article's ISSN, a type that can't be mapped, an edited record.

## Verdict

**Commit after fixes.** The parser and the record comparison are sound, and the type numbers hold up. Before the commit:
opml.md 1 (shared), then 1, 2, 3 and 4 here, all small changes in `rescribe.rs`. 5 needs a decision on type-dependent
roles. 6-10 can follow.
