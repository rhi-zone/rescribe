# tsv-fmt, second review

Paths are relative to `crates/formats/tsv-fmt/`. From reading the code; nothing was compiled or run.

## First review's findings

| # | Cause fixed | Caught if it comes back |
|---|---|---|
| 1 diagnostics discarded | yes, `rescribe.rs:30-54` | `diagnostics_become_warnings` |
| 2 properties and metadata lost silently | yes, `lost_properties` | `lost_properties_are_reported_once` |
| 3 blocks fused in a cell | yes; the breaks become spaces, with a warning | `blocks_in_a_cell_are_separated` |
| 4 leading U+FEFF | documented on `Cell::value`, as suggested | nothing to test; the fuzz target removes U+FEFF |
| 5 adapter duplicated from csv-fmt | no; now about 250 lines the same | not applicable |
| 6 no-op `read`/`write` features | yes, they now group the reader and writer modes | not applicable |

The fuzz target builds the current types and keeps blank rows. `rare-quoted-tab` is unchanged since the first review.

## New, all minor

- The adapter doesn't warn when the first cell starts with U+FEFF and the table has no `tsv:bom`, though the output reads
  back without it. The documentation covers the core API only.
- Properties of nodes inside a cell (a paragraph's `style:align`) are dropped without a warning (`rescribe.rs:225`).
- The semicolon problem in csv-fmt's review doesn't apply here: TSV has no quoting.

## Verdict

**Ready to commit.** Item 5 is a maintenance cost: every adapter fix has to be made twice.
