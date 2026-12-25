# tsv-fmt

Paths are relative to `crates/formats/tsv-fmt/`. Everything here comes from reading the code; nothing was compiled or run.

## Findings

1. **The adapter discards the parser's diagnostics.** `src/rescribe.rs:30` is `let (doc, _) = crate::parse(input);`,
   followed by `ConversionResult::ok`. `A\tB\n1\n`, which breaks the registration's rule that every record has the same
   number of fields, is diagnosed by `parse` and then passes through conversion with no fidelity warning.

2. **The writer drops cell and table properties without a warning.** `src/rescribe.rs:103-164`: a cell with `colspan` 2
   is written as one field, so the cells after it move one column left; `rowspan` shifts the following rows. `align` and
   document metadata are lost silently as well. creole's writer reports these cell properties.

3. **Block content in a cell is joined without a separator.** `src/rescribe.rs:131-152` adds a break only before a
   `paragraph`. List items holding text directly (`one`, `two`) become `onetwo`; a paragraph `x` followed by a
   `code_block` `y` becomes `xy`.

4. **A leading U+FEFF in the first cell is lost on a round trip.** `src/writer.rs:47-57` writes the value as is. With
   `bom: false` and a first cell of `"\u{feff}a"`, the output reads back as `bom: true` and `a`. TSV has no quoting to
   protect it, so this can only be documented, as `Cell::value` does for tabs. csv-fmt handles it by quoting.

5. Minor: `src/rescribe.rs` is csv-fmt's adapter with small changes, about 150 lines the same (`find_table`, the table
   walk, `cell`, `lost`, `simplified`). Items 1 to 3 have to be fixed in both.

6. Minor: the `read` and `write` features are no-ops, kept because `crates/rescribe` and `crates/rescribe-fixtures` name
   them. Removing them there lets them go here.

## Outside the crate

`fuzz/fuzz_targets/tsv_roundtrip.rs` builds `Row` and `TsvDoc` with literals that lack the new fields, so it no longer
compiles. It also skips blank rows to suit the old parser.

## Checked, no problem found

- The grammar matches the IANA registration: no quoting, tabs always separate, uneven records are diagnosed. The
  registration's `field ::= [character]+` strictly forbids empty fields; accepting them is the sensible reading.
- `StreamingParser` holds one unfinished field; `events()` holds nothing.
- `rare-quoted-tab/expected.json` changed from one cell `Hello<TAB>world` to two cells, `"Hello` and `world"`. This is
  right: the old expectation applied CSV quoting that the registration does not have. The rewrite dropped the header row's
  assertions, which other fixtures cover.
- New fixtures assert the right things. None asserts `tsv:bom` or `tsv:line-ending`.

## Verdict

**Commit after fixes** (1 to 3). The parser is right and minimal; the silent losses are in the adapter.
