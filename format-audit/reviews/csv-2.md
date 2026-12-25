# csv-fmt, second review

Paths are relative to `crates/formats/csv-fmt/`. From reading the code; nothing was compiled or run.

## New problem

1. **A test in the crate must fail, and a file changes on a round trip.** `Cell::new` (`src/ast.rs`) marks a value with a
   comma as quoted, whatever the delimiter. The reader sets `csv:quoted` only for a quoted cell or a value with `"`
   (`src/rescribe.rs:90`), so `a;1,5` read with a semicolon has no property, and the writer (line 292) quotes it:
   `a;"1,5"`. `the_caller_chooses_the_delimiter` (line 435) expects `a;1,5`. `ast.rs` was last written nine minutes after
   `rescribe.rs`, so the tests may not have run since. Fix: set the property whenever `cell.quoted` differs from what
   `Cell::new(value)` would choose. The fuzz target can't see this, since it doesn't go through the adapter.

## First review's findings

| # | Cause fixed | Caught if it comes back |
|---|---|---|
| 1 diagnostics discarded | yes, `rescribe.rs:50-66` | `diagnostics_become_warnings` |
| 2 properties and metadata lost silently | yes, `lost_properties`; each kind and key reported once | `lost_properties_are_reported_once` |
| 3 uneven rows | yes, `parse.rs`, `end_row`; blank lines excluded | `uneven_rows_are_reported` |
| 4 blocks fused in a cell | yes, a line break at each block edge | `blocks_in_a_cell_are_separated` |
| 5 delimiter unreachable | yes, `parse_with_delimiter`, `emit_with_delimiter`; `parse_with_options` still means commas | yes, but by the failing test of item 1 |
| 6 one problem per field | yes, `quoting` and `invalid_utf8` are separate | `a_field_can_have_two_problems` |
| 7 blank lines | unchanged and documented; still the user's decision | `rare-blank-line` fixes the current choice |
| 8 `strip_spans` signatures | yes, all four crates take `self` | compiler |

The fuzz target now builds the current types and no longer trims values or skips rows. `rare-bom` and `rare-crlf` assert
the `csv:` properties. Fixtures can't assert warnings, so those are covered by unit tests only.

## Minor

- `cell()` reports properties of the cell but not of nodes inside it: the `style:align` of a paragraph in a cell is
  dropped without a warning (`rescribe.rs:270`). Same in tsv-fmt.

## Verdict

**Commit after item 1.**
