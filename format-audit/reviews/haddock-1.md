# haddock review

References: haddock-library 1.11 `Parser.hs`, `Parser/Util.hs`, `Parser/Identifier.hs`, `Doc.hs`, the markup chapter, and
pandoc 3.7.0.2, whose Haddock reader is haddock-library. Findings about the crate come from reading it; I ran none of its
code. What pandoc does with an input was run. Paths are relative to `crates/formats/haddock-fmt/` unless they start with
`fixtures/`.

## Must fix

1. **The changed `link` fixture is wrong, and the crate doesn't satisfy it.** `fixtures/haddock/link/expected.json`,
   `src/inline.rs:334-351`. Input `"Example"<https://example.com>`. It expects `/0/0` to be the text `"Example"`. But
   `Example` is a valid module name, so haddock-library parses a module reference (pandoc: `Code [haskell,module]
   "Example"`, then the link). The crate does the same and yields a `code` node, so this fixture should fail. The new
   description ("a quoted text before <url> is not its label") holds, the assertion doesn't. Expect `code` with
   `haddock:module`, or use a lowercase word, as `link-in-bold` does.

2. **A literal `[` before a Markdown link is not escaped, which changes the link.** `src/emit.rs:1111-1114, 1165-1219`.
   `[` is only protected at the start of a line of a paragraph or definition. Text `see [`, link(`1`, `url`), text `]`
   is written `see [[1](url)]`. That reads back as a link labeled `[1`, followed by `]` (confirmed with pandoc).
   - Bracketed links are common in Markdown sources, so conversions hit this. At the start of a `*` item it happens too.
   - It breaks the round trip of real Haddock: `see a\[[1](url)]` parses correctly and is emitted as `see a[[1](url)]`.
   - Labeled module links and `![alt](url)` after a `[` have the same problem.

3. **`|` in a cell that spans columns can split the cell.** `src/table.rs:334-338`, `src/emit.rs:1165-1219`. Cell text is
   drawn without looking at column borders, and columns are redrawn at minimal width. Input:

       +-----+-----+
       | a   | b   |
       +-----+-----+
       | x | y     |
       +-----+-----+
       | c   | d   |
       +-----+-----+

   The middle row is one cell, `x | y`, with colspan 2. The output has columns of width 3, so the `|` lands on the
   column border and the row reads back as two cells, `x` and `y`. `&#124;` for `|` in cells that span would avoid it.

4. **Math inside emphasis is cut apart.** `src/emit.rs:693-704`. TeX is written raw whatever encloses it, but closers are
   searched for first. Emphasis(Math `a/b`) becomes `/\(a/b\)/`, which reads as emphasis of `(a` and then `b)/`
   (confirmed with pandoc). By the same rule `@` in math within code and `]` in math within a link label break. TeX that
   ends in `\\` swallows the closer anywhere: `\(a\\\)` is text. Markdown's `*$a/b$*` gets there. Haddock can't express
   these, so the writer has to drop the container or the math and `rescribe` has to warn. Now nothing is reported, and
   the list of unrepresentable trees at the top of `emit.rs` doesn't mention it.

5. **The rescribe writer loses or changes things without a warning.** `src/rescribe.rs:305-336, 412-429`.
   - `Document::metadata` and `Document::resources` are never looked at.
   - `KNOWN_PROPS` is one list for all kinds, so `id` on a heading or paragraph vanishes unreported, although Haddock
     could write it as `#id#`. The same goes for `tight` on a list, and for `start` or `name` where they mean nothing.
   - `check_props` isn't called for `table_head`, `table_body`, `table_foot`, or blocks within a cell (`:576-591, 639-648`).
   - A paragraph that holds only a `code` node is written `@x@`, which is a code block in Haddock. Two adjacent lists of
     the same kind become one. Both are known (`emit.rs:9-12`), but neither is reported.

## Should fix

6. **`e2e-module` asserts a tree that haddock-library doesn't produce.** `fixtures/haddock/e2e-module/expected.json`
   (`children_count` 7, and 2 items in `/2`). A heading takes the next paragraph with it (`header`: `rest <- try
   paragraph`), so if a list right after a heading ends in nested paragraphs, a later item starts a new list.
   Pandoc gives two lists here, and one if the heading is replaced by text. The crate's result is arguably what an author
   means, but it is a departure that `lib.rs:11-17` doesn't list, and a fixture for other implementations shouldn't
   depend on it. Put a paragraph between the heading and the list.

7. **Spans in the IR don't cover their construct.** `src/rescribe.rs:109, 114, 189, 186`. Term and description both get
   the span of the whole item. Every line of a multi-line text gets the span of the whole text, and soft breaks get none.
   `DefinitionItem` has no span for its term or description, so this needs an AST change.

8. **`Writer` holds a whole fenced `@` block.** `src/writer.rs:50`, `src/emit.rs:388-390, 467-470`. The fence is an entry
   in `inlines`, so `is_settled` is false until the block ends. Unlike an inline container it can't turn out to be empty
   and be taken back, so nothing requires holding it. The `Writer` doc comment doesn't mention it.

9. **The mode features do nothing.** `Cargo.toml`, `src/lib.rs:22-44`. `reader-streaming`, `reader-batch` and
   `writer-streaming` gate no code; `reader-ast` and `writer-builder` gate only the `rescribe` submodules. This predates
   the rewrite, but creole and pod-fmt do gate, and `CLAUDE.md` asks for it.

## Minor

10. Unreleased haddock-library 1.12 (GHC master) adds `@since pkg-1.2` and reads backquoted text that is no identifier
    as code. The crate keeps both as plain text, which matches 1.11. `lib.rs` should name the version it follows.
11. `StreamingParser` and `events()` discard diagnostics (`src/batch.rs:126`, `src/events.rs:456`). No text is lost, but
    their callers can't learn of an unclosed `@` or a malformed table. Only the `events()` side has a comment.
12. The `path-*` fixtures aren't pathological: the long paragraph is 936 bytes and the definition list has ten entries.
    COVERAGE.md was reworded to say so, dropping the template's ">64 KB" and "hundreds of entries".

## The changed fixtures

15 `expected.json` files changed, and two inputs. All but `link` agree with haddock-library:

| Fixture | Result |
|---|---|
| `heading`, `heading-h2` | Right: there is no closing `=`, it belongs to the title |
| `property-deprecated`, `property-param`, `property-returns` | Right: only `@since` exists, these are paragraphs |
| `special-chars` | Right: a backslash is dropped and the next character kept |
| `link-in-bold` | Right: `"click"` is lowercase, so it is text |
| `link` | **Wrong**, see 1 |
| `bold-in-list`, `list-unordered` | Right: items hold paragraphs. Kind is now the standard `list` |
| `code-block-at`, `doctest`, `module-link` | Same syntax; private kinds replaced by standard ones with `haddock:` properties |
| `nested-lists`, `path-deeply-nested-lists` | Input replaced: the old ones had no nesting. The new trees are right |

The unchanged fixtures and the other new ones agree with the reference too. `adv-malformed-table` differs on purpose
(haddock-library gives an empty table and drops the text) and `lib.rs` says so.

## What holds up

The parser is a real one. I compared it with `Parser.hs` rule by rule: paragraph order, `more`/`innerParagraphs`/
`dropFrontOfPara`, the `@` block, bird tracks, tables, `takeUntil` with its escape quirks, identifiers, and links. Besides
6 I found no undocumented difference that matters. `parse()` builds the tree from tokens, not from `Event` values. What the
streaming reader retains is forced by the grammar, except for the result lines of an example. The `rescribe` module calls
the crate's parser and emitter and does no tokenizing of its own.

## Verdict

Commit after fixes. The reader is faithful to haddock-library and needs no rework. Findings 1 to 5 are local: one wrong
fixture, three cases in the emitter where output reads back as something else, and missing fidelity warnings.
