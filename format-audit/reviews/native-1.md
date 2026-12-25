# native

Paths are relative to `crates/formats/native/`. Everything here comes from reading the code; nothing was compiled or run.
The reference is rescribe's own IR (`rescribe-core`) and this crate's writer, as the format has no other specification.

## Findings

1. **Reading turns every number and boolean into a string.** `src/rescribe.rs:96-101` (`to_prop_value`). The dump says
   `heading( { level: 3 })`, the AST has `Int(3)`, and the document gets `"3"`. Writers read typed properties:
   html-fmt's `rescribe/write.rs:326` and `:357` use `get_int(LEVEL).unwrap_or(1)` and `get_bool(ORDERED)`. So converting
   native to HTML makes every heading `<h1>` and every ordered list `<ul>`, without a warning. Dumping the result again
   gives `level: "3"`, so the format does not round-trip the tree it exists to dump. The old code did this too; the
   rewrite kept it and documents it (lines 3-5). `Int`, `Float` and `Bool` should map to the same `PropValue`.

2. **A fixture protects that bug.** `fixtures/native/heading/expected.json` asserts `"level": "1"`, described as "stored
   as string". The author did not change it and did not flag it. It should assert the number 1. `list-ordered` and
   `list-unordered` do not assert `ordered` at all, so they miss it.

3. **A byte order mark replaces the document's root.** `src/lex.rs:120` classes U+FEFF as `Other`, and `src/scan.rs:204`
   then gives up on the header. For `\u{feff}Document { content: document() [...] }` the BOM, `Document` and `{` each
   become a top-level `raw_inline`. `NativeDoc::content()` and the adapter (`src/rescribe.rs:37-44`) take the first
   content node as the root, so the root is a `raw_inline` and the real document is one of its children. Any stray token
   before `Document` does the same. There are diagnostics, but the tree is useless. The other three crates accept a BOM.
   For stray tokens, the adapter could prefer the first root that is not raw.

4. **Duplicate keys lose values silently.** `src/rescribe.rs:47-49, 88-93`: the AST keeps every property, but
   `Properties` holds one per key. `a( { k: 1, k: 2 })` loses `1` with no diagnostic. Unexpected tokens between properties
   all get the empty key (`src/scan.rs:544`), so of `a( { ? : ! })` only the last survives in the document, although the
   scanner says each "was kept as text".

5. **Resource metadata can collide with the fixed keys.** `src/rescribe.rs:141-150` appends a resource's metadata to
   `id`, `mime`, `size` and `name` in one list. A metadata key named `size` or `id` is written twice; the reader skips it
   as metadata (line 60), and `get` takes the last one, so an `id` in the metadata renames the resource.

6. **The writer drops `Document::source` and every node's `span` without a warning.** `src/rescribe.rs:118-172`. For a dump
   of the tree, either write them or say so. Resource data is also not written, but that is reported as a major loss.
   Whether a dump format should leave the data out is a question for the user.

7. **The adapter recurses.** `to_node`, `to_prop_value`, `from_node` and `from_prop_value` recurse per level, while the
   core is careful not to (its test nests 200,000 levels). Such input overflows the stack on conversion. `rescribe-core`'s
   own `Node` is also dropped recursively, so this crate cannot fix it alone.

8. Minor: `events()` and `StreamingParser` skip `Problem` steps (`src/events.rs:75`), so a streaming caller cannot tell a
   repaired document from a well-formed one. The comment there says so, but the public documentation does not.

## Checked, no problem found

- The lexer and scanner are a real tokenizer and an explicit-stack parser for the grammar in `src/scan.rs:4-14`, which
  matches what the writer produces. The old parser's identifier rule rejected `style:align`; quoted names fix that.
- Strings use Rust's `{:?}` escapes, and `unescape` decodes all of them. Floats are written so that they read as floats.
- Memory in both streaming readers is the unfinished token, a name before it, and the nesting stack.
- No native parsing or emitting in the `rescribe` module.
- No existing `expected.json` changed (see 2). The four new fixtures are meaningful; none covers a list, map, number or
  boolean value, metadata, or resources.

## Verdict

**Commit after fixes** (1 to 4). The parser and writer are sound, but item 1 defeats the format's purpose, and it is a
change of a few lines plus the fixture.
