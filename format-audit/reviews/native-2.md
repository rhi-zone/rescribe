# native, second review

Paths are relative to `crates/formats/native/`. From reading the code; nothing was compiled or run.

## First review's findings

| # | Cause fixed | Caught if it comes back |
|---|---|---|
| 1 numbers and booleans became strings | yes, `rescribe.rs:241-251` | `names_escapes_and_types_round_trip`, fixture `typed-values` |
| 2 fixture protected the bug | yes, `heading`, `list-ordered`, `list-unordered` assert typed values | they are the check |
| 3 BOM or stray token replaced the root | adapter: yes. Core: only for a BOM, see below | `a_byte_order_mark_*`, `stray_text_does_not_replace_the_root`, `rare-bom`, `adv-text-before-header` |
| 4 duplicate keys lost silently | yes, reported; stray tokens under the empty key are joined | `repeated_keys_are_reported_and_stray_text_is_joined`, `adv-duplicate-key` (value only) |
| 5 resource metadata clashes | yes, nested `metadata` map | `resource_metadata_does_not_clash_with_the_description` |
| 6 `source` and spans dropped silently | yes, reported | `what_the_format_cannot_hold_is_reported` |
| 7 adapter recursed | yes, `fold` keeps the nesting on the heap | no test. `rescribe-core`'s `Node` still drops recursively, so a deep one would overflow there |
| 8 streaming hides problems | documented on `events()` | not applicable |

## Remaining, none blocking

1. **`NativeDoc::content()` still returns stray text as the root** (`src/ast.rs`, `content`). For
   `junk ; Document { content: a() }` it returns the `raw_inline` made from `junk`; only the adapter skips such nodes
   (`is_stray`). `the_root_is_found_after_stray_tokens` compares the list of items and never calls `content()`, so its
   name promises more than it checks. Moving `is_stray` into the core fixes both.
2. A second well-formed section, `Document { content: a() content: b() }`, makes `b` a child of `a` with no diagnostic.
3. A resource whose `id` or `mime` isn't a string loses it silently (`rescribe.rs:161`): `id: 5` gets a generated id.
4. The fixture `metadata-resources` asserts neither metadata nor resources, though the runner can check metadata.
5. There is a fuzz target for the reader but none for round trips, which CLAUDE.md's checklist asks for.
6. Still the user's decision: whether a dump should leave out resource data (reported as a major loss).

## Verdict

**Ready to commit.** Item 1 is a small fix worth making first.
