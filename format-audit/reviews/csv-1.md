# csv-fmt

Paths are relative to `crates/formats/csv-fmt/`. Everything here comes from reading the code; nothing was compiled or run.

## Findings

1. **The adapter discards the parser's diagnostics.** `src/rescribe.rs:34` is `let (doc, _) = crate::parse(input);`,
   followed by `ConversionResult::ok`. `"q"r,s` becomes `qr` and is written back as `"qr",s`; `"open,\nrest` swallows the
   rest of the file into one cell. Neither gives a fidelity warning, though `parse` diagnosed both. creole, bbcode,
   dokuwiki, t2t and native turn diagnostics into warnings.

2. **The writer drops cell and table properties without a warning.** `src/rescribe.rs:116-180` reads only `csv:*` and
   `content`. An HTML `<td colspan="2">a</td><td>b</td>` has a `colspan` property (html-fmt `rescribe/read.rs:475-500`);
   it is written as `a,b`, so `b` moves to column 2, with no warning. `rowspan` shifts every following row in the same way.
   `align` is lost silently too. creole's writer reports exactly these properties. Document metadata (a title, say) is
   also dropped without a warning (`emit_with_options`, line 88).

3. **Uneven rows have no diagnostic.** RFC 4180 section 2 rule 4 says each line should have the same number of fields.
   `src/lib.rs:7-8` promises a `Diagnostic` for what the RFC does not allow, but `A,B\n1\n1,2,3` yields none.
   tsv-fmt reports the same case (`tsv::field-count`).

4. **Block content in a cell is joined without a separator.** `src/rescribe.rs:153-174` adds a line break only before a
   `paragraph`. A cell with a list whose items hold text directly (`one`, `two`) becomes `onetwo`; a paragraph `x`
   followed by a `code_block` `y` becomes `xy`. The `Simplified` warning does not say that words were fused.

5. **Other delimiters cannot be reached through the adapter.** `parse_with_options` ignores its options and always parses
   with a comma, so the reader never sets `csv:delimiter`, and lines 45-48 are dead. A semicolon file becomes a table with
   one column and no hint of why. The core API is fine (`parse_with_delimiter`).

6. **One problem per field.** `src/scan.rs`, `RawField::decode`: `InvalidUtf8` overwrites `problem`, so an unclosed quote
   whose text has one bad byte is reported only as invalid UTF-8, hiding the error that swallowed the rest of the file.

7. **A decision to confirm: blank lines.** By the RFC's ABNF (`record = field *(COMMA field)`, and a field may be empty)
   a blank line is a record with one empty field. The crate makes it a row without cells. In a one-column file `A\n\n1\n`
   the empty value is therefore a `table_row` with no children, while the same file read as TSV has an empty cell.
   Python's reader makes the crate's choice. It is documented, and the `rare-blank-line` fixture asserts it as if the
   format settled it.

8. Minor: `strip_spans` takes `self` and returns it here and in tsv-fmt, but takes `&mut self` in ris and native.

## Outside the crate

`fuzz/fuzz_targets/csv_roundtrip.rs` builds `Cell`, `Row` and `CsvDoc` with literals that lack the new fields, so it no
longer compiles. It also trims values and skips empty rows to suit the old parser; that should go.

## Checked, no problem found

- The scanner is a real state machine for the RFC's grammar, shared by the three readers, and resumes inside a field.
- `StreamingParser` holds one unfinished field. An unclosed quote buffers the rest, which the format forces.
- No CSV parsing or emitting in the `rescribe` module.
- Fixtures: no existing `expected.json` changed. New ones match the RFC, apart from item 7. None asserts a `csv:`
  property (`csv:bom`, `csv:line-ending`, `csv:quoted`), so the source details are covered only by unit tests.

## Verdict

**Commit after fixes** (1 to 4). The parser and writer are sound; the silent losses are in the adapter.
