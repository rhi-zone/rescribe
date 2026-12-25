# ris, second review

Paths are relative to `crates/formats/ris/` unless they start with `crates/`. From reading the code of this crate and of
the readers it maps from; nothing was compiled. pandoc 3.7.0.2 was run on small samples.

## First review's findings

| # | Cause fixed | Caught if it comes back |
|---|---|---|
| 1 names fused | for BibTeX, CSL and JATS; new faults in A1 and A2 | `bibtex_entries_are_mapped`, `labeled_name_parts_are_ordered` (no CSL case) |
| 2 identifiers all `UR` | yes, by scheme; case matters, see B4 | `bibtex_entries_are_mapped` (doi, isbn, url) |
| 3 type lost | yes for BibTeX and CSL; EndNote is incomplete, see B3 | BibTeX: one type. CSL, EndNote, JATS: no successful mapping is tested |
| 4 diagnostics discarded | yes, and `AU - Smith` is now diagnosed | `diagnostics_become_warnings`, `normalized_and_suspicious_input_is_reported` |
| 5 dead node kinds | deleted | not applicable |
| 6 invalid tags written | yes, they become `N1` notes with a warning | `invalid_tags_become_notes`, `unrepresentable_values_are_reported` |
| 7 details lost silently | yes, `Info` diagnostics; a missing `ER` was already reported | `normalized_and_suspicious_input_is_reported` |
| 8 `ris:key` | `ID` and `A1` are used; two papers can still share `smith2020` | `cite_key_prefers_the_id`, fixture `reference-id` |
| 9 dates | changed, see C; a date without a year is reported | `nested_entries_are_flattened`, `unrepresentable_values_are_reported` |
| 10 COVERAGE line, repeated arms | yes | not applicable |

The fuzz target builds the current types. No writer fixture starts from another format, so the whole mapping rests on four
unit tests with hand-made nodes. Those can't show whether the nodes match what the readers produce, which is where most of
the problems below are.

## A. Names

1. **The lowercase guess is wrong for lowercase given names, silently.** `bibtex_name` (`src/rescribe/write.rs:381`) gets
   unlabeled parts. For `author = {hooks, bell}` the biblatex crate gives given `bell`, family `hooks`, no prefix. The
   reader passes on `["bell", "hooks"]`, and the guess makes `bell` a prefix: `AU  - bell hooks`, without a comma, so it
   reads back as one surname. `boyd, danah` and `cummings, e. e.` fail the same way. With two parts, `["van", "Gogh"]`
   (no given name) looks identical, so no rule here can be right.
   The suffix list guesses too: `{Smith, Esq., John}` gives `Esq., John Smith`, and a capitalized prefix joins the given name.
   The reader knows every part. Let `person_field` (`crates/bridges/rescribe-fmt-bibtex/src/read.rs`) label them, as the
   CSL reader does with `csl:name-part`, and delete the guess. CLAUDE.md forbids guessing.
2. **Name parts with an unknown label are dropped silently** once a surname is found (`write.rs:365`, the `_` arm).
   DocBook's `givenname` isn't in the list, though its reader knows it: `<givenname>Jane</givenname><surname>Doe</surname>`
   becomes `Doe`. `othername` (a middle name) and TEI's `addName` and `roleName` go the same way.
3. Minor: a suffix without a given name moves into the given name's place (`King, Jr.`).

## B. Fields and types

1. **Every JATS `mixed-citation` with a plain year gets two `PY` lines.** The JATS reader keeps the year in place, because
   text runs on through it, and also sets the entry's date (`crates/formats/jats-fmt/src/rescribe/bibliography.rs`,
   `entry`). The writer maps both: `"year"` to `PY` (`write.rs:223`) and the date to `PY`. Months and days become notes.
2. **JATS books have no title.** `<source>` has the role `container_title`, but with `publication-type="book"` it is the
   book's own title. The output is `TY  - BOOK`, `T2  - A Book`, no `TI`. The input is in `fixtures/jats/citation-date`.
   `<chapter-title>` becomes an `N1` note, so a chapter has no `TI` either.
3. **The EndNote type table omits types RIS has, and the warning then says RIS has none** (`write.rs:406-430`, `:144`).
   Missing among others: Film or Broadcast (`MPCT`), Artwork (`ART`), Audiovisual Material (`ADVS`), Bill (`BILL`), Case
   (`CASE`), Statute (`STAT`), Standard (`STAND`), Encyclopedia (`ENCYC`), Dictionary (`DICT`), Government Document
   (`GOVDOC`), Electronic Book Section (`ECHAP`), Music (`MUSIC`), Serial (`SER`), Pamphlet (`PAMP`), Blog (`BLOG`). The
   crate's own `record-types` fixture lists these codes. A `<ref-type>17</ref-type>` without a `name` becomes `GEN` with no
   warning, since `lost_entry_props` counts `endnote:type` as written.
4. **Schemes are compared case-sensitively** (`write.rs:203`). TEI passes on the value of `@type` as written, so
   `<idno type="DOI">` becomes `N1  - DOI: 10...`. `uri` isn't mapped to `UR`.
5. **Fields go to `N1` with the claim that RIS has no tag, when it has one:**
   - EndNote `custom1`-`custom7` (`C1`-`C7`), `tertiary-authors` (`A3`), `subsidiary-authors` (`A4`), `auth-address`
     (`AD`), `work-type` (`M3`), `num-vols` (`NV`), `section` (`SE`), `remote-database-name` (`DB`),
     and a year that isn't a number (`dates/year`; only `year` is matched).
   - DocBook `pubdate`: DocBook's reader makes only `date` the entry's date, so `<pubdate>2020</pubdate>` leaves no `PY`.
   - DocBook `pagenums` that isn't a simple range, and TEI `biblScope` pages given as text.
   - JATS `ext-link` and `uri` (`UR`); BibTeX `school` and `institution` (commonly `PB`).
6. BibTeX and CSL keywords are one string, so `keywords = {a, b}` becomes one `KW  - a, b`. RIS repeats the tag per keyword.
7. False warnings: every EndNote record reports `endnote:raw` as lost, and every BibTeX entry with a `date` field reports
   `bibtex:raw-date`, even when the date was written in full. They bury the real ones.
8. The `<ref id>`, `xml:id` of a JATS, TEI or DocBook entry is reported as lost although RIS has `ID`.
9. Minor: CSL `legislation` maps to `BILL`, but RIS has `STAT`. `bibtex_field_to_ris` is a second BibTeX field table that
   the adapter no longer uses and that can drift from `field()`. `write.rs` has about 460 lines before its tests; CLAUDE.md
   sets 300 per direction.

The rest of the mapping agrees with the readers' names: BibTeX and CSL core fields, page ranges, EndNote's main paths,
`T2` or `JO` by type, and nested TEI and DocBook entries.

## C. The year as `2020`

**Keep it.** The sources disagree:
- The older format, as RefDB's manual quotes it, wants the slashes even when parts are missing (`1999///Christmas edition`).
- Later descriptions want four digits in `PY`; Zotero writes the year in `PY` and the full date in `DA`. Wikipedia says
  unused trailing fields may be omitted.
- pandoc reads `2020` correctly. It reads `2020///` as 2020 plus three zero parts, as the code comment says.

The comment should name the deviation from the older format, not only pandoc's behavior.

**A month is less safe.** `2020/03` fits neither description (the older one wants `2020/03//`), and pandoc drops the whole
date for `2020/03`, `2020/03//` and `2020/03/15`, so the year is lost too. The alternative is `PY  - 2020` plus
`DA  - 2020/03/15`. Its cost: this crate's reader takes the date from `PY` or `Y1` only and would have to read `DA`.
That is the user's decision. Also, a date with a day but no month loses the day silently (`write.rs:308`).

## Other

- The fixtures `adv-malformed-tag` and `adv-missing-separator` have the same input.

## Verdict

**Not ready.** Fix A1, A2 and B1 to B4 first; they give wrong or missing data, A1, A2 and part of B3 without any warning.
B5 to B7 should follow. Test the mapping from real BibTeX, CSL, EndNote, JATS, TEI and DocBook input, not hand-made nodes.
The parser, core writer and RIS-to-RIS path are fine.
