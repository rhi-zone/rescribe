# ris

Paths are relative to `crates/formats/ris/`. Everything here comes from reading the code; nothing was compiled or run.
The original specification's site could not be fetched, so points that rest on its wording are marked unconfirmed.

## Findings

1. **Author names from BibTeX and CSL JSON are fused.** `src/rescribe/write.rs:187-197` (`field_text`) concatenates the
   text children of a field. Those readers store a person as separate `text` nodes, given name first
   (`rescribe-fmt-bibtex/src/read.rs`, `person_field`; `rescribe-fmt-csl-json/src/read.rs:248`). `author = {Smith, John}`
   is written as `AU  - JohnSmith`, with no warning. RIS wants `Smith, John`. The BibTeX writer joins the parts with
   spaces. The bug predates the rewrite.

2. **Every identifier without a RIS tag is written as a URL.** `src/rescribe/write.rs:163` maps the role `identifier` to
   `UR` and never reads `field:scheme`. A BibTeX `doi = {10.1234/x}` becomes `UR  - 10.1234/x`, and an ISBN becomes
   `UR  - 978...`. Reading that back gives the scheme `url`. `doi` should be `DO`, and `isbn` and `issn` should be `SN`.
   Also older than the rewrite.

3. **The reference type is lost from other formats, silently.** `src/rescribe/write.rs:106` uses `ris:type` or `GEN`. The
   BibTeX reader sets `bibtex:entry-type` and the CSL reader `csl:type`, so every article and book becomes `TY  - GEN`
   without a warning. `bibtex_type_to_ris` and `csl_type_to_ris` exist, but only the legacy paths (item 5) call them.
   Likewise a BibTeX `abstract` or `keywords` field has the role `misc` and becomes `N1`, although `bibtex:field` names it.

4. **The adapter discards the parser's diagnostics.** `src/rescribe/read.rs:26`. In input like `adv-missing-separator`,
   nothing is even diagnosed: `AU - Smith` (one space) silently joins the title above. A missing `ER`, stray lines and
   untagged text are diagnosed by `parse`, but conversion reports nothing.

5. **About 130 lines handle node kinds nothing produces.** `src/rescribe/write.rs:12-15, 80-101, 206-340`: `ris:entry`,
   `bibtex:entry`, `citation_entry`, and nodes named `article`, `book` and so on. No reader in the workspace creates the
   first three; they appear only in writers. These paths also lose data silently: `bibtex_entry` skips every field that
   `bibtex_field_to_ris` does not know, `pages` among them, and `pages = 12--34` in `typed_entry` splits on each hyphen
   and gives an empty `EP`. Delete them, or have them warn.

6. **A field's tag is not checked when written.** `src/writer.rs:56-60` writes any tag. `add_field("TY", "x")` starts a new
   entry when read back, `ER` ends one, and a tag that is not two characters of the right kind (`DOI`) turns the field
   into a continuation of the one above. Values get this protection (lines 62-65); tags do not.

7. **Details lost without a diagnostic.** The line ending is taken from the first line only, so a CRLF file with a bare LF
   inside an abstract is rewritten throughout. Blank lines between fields are dropped, and a missing `ER` is added. The
   first two are documented (`src/ast.rs:5`, `src/lib.rs:7`), but the repository's rule asks for a warning. csv-fmt keeps
   the ending of every row.

8. **`ris:key` is not a usable key.** `src/ast.rs:126` ignores the `ID` tag and looks only at `AU`, although the reader
   treats `A1` as an author too. A record with `A1  - Doe, Jane` and `PY  - 2020` gets `unknown2020`, and two 2020 papers
   by Smith share `smith2020`. pandoc uses `ID` when present. Nothing in the workspace reads the property now.

9. Unconfirmed: `format_ris_date` (`src/rescribe/write.rs:168`) writes `2020/` for a year alone. As I remember the
   specification, all three slashes are required (`2020///`). RIS input is not affected, since its own date text is kept.
   In the same function, a date map without a `year` gives an empty `PY`, dropping month and day silently.

10. Minor: `fixtures/ris/COVERAGE.md:145` was damaged by the edit: ``KW (keywords — `field-order` `` lost "repeated)".
    `src/mapping.rs:18-24,68-69` has arms that repeat the default.

## Outside the crate

`fuzz/fuzz_targets/ris_roundtrip.rs` builds `RisDoc` without the new fields and assigns a `HashMap` to `entry.fields`, so
it no longer compiles.

## Checked, no problem found

- The parser is a proper line state machine. The order of fields, repeated tags and continuation lines are kept.
- `StreamingParser` holds the open field. A field ends only at the next tag, so the format forces that.
- No RIS parsing or emitting in the `rescribe` module, apart from `parse_date` splitting a value, which is translation.
- Fixtures: no existing `expected.json` changed. New ones are meaningful, `field-order` and `adv-outside-entry` especially.
  There is no writer fixture for entries from another format, which is where items 1 to 3 are.

## Verdict

**Commit after fixes** (1 to 4, and 5 by deletion). The parser is good. The document writer produces wrong records for
every bibliography that did not start as RIS.
