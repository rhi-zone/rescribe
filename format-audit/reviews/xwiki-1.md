# xwiki review

References: `XWiki21Scanner.jj`, `XWikiReferenceParser`, `XWikiScannerUtil`, `WikiScannerUtil` and
`InternalWikiScannerContext` from the xwiki-rendering checkout in `xwiki-ref/`. I did not consult the online syntax guide.
Everything below comes from reading the code; I ran none of it. Paths are relative to `crates/formats/xwiki/` unless they
start with `fixtures/`.

The reader is a real parser. I compared its tokens with the grammar one by one (parameters, macros, nested verbatim and
macros, references with nested images, URIs, list markers, cells, heading ends, groups, blank-line counting), and they
agree apart from item 10. The serious problems are in the `rescribe` module and the writer, on trees that did not come
from this parser, which is why round trips of parsed input do not show them.

## Must fix

1. **A footnote that refers to itself overflows the stack.** `src/rescribe.rs:835-848`.
   `FOOTNOTE_REF` looks its definition up with `.get(label)` and converts the definition's children, which contain the
   same reference, without end. Markdown `x[^1]` with `[^1]: see [^1]`, or two notes that refer to each other, crashes
   the process. Notes that each refer twice to the next one take exponential time. The field's comment says "Definitions
   not referenced yet" (line 472), but nothing removes them. The old adapter had no footnote code, so this is new.

2. **`{{{ }}}` content that ends in `}` or `~` is corrupted.** `src/writer.rs:939-957`, `src/lexer.rs:349-384`.
   Only runs of three braces are escaped. `\textbf{x}` is written as `{{{\textbf{x}}}}`; the first three braces close it,
   so it reads back as the verbatim `\textbf{x` followed by the text `}`. Content ending in `~` is worse: `~}` is an
   escape pair, the closer is lost, and the rest of the document becomes verbatim.
   This is the common path: `src/rescribe.rs:810-816` writes every raw inline of another format this way (most raw LaTeX
   ends in `}`), and lines 649-655 do so for unknown blocks that have a `content` property. The accompanying
   warning says the content is kept.
   A final `}` or `~` cannot be expressed in `{{{ }}}` (an escape before a single brace stays as a literal `~`), so this
   needs another construct, such as `{{code}}` or escaped text in `##`, not one more escape.

3. **Code and raw blocks can swallow the rest of the document.** `src/writer.rs:959-998`, `src/rescribe.rs:528-549`.
   Macro content is written as is. The adapter guards only against `{{code` and `{{/code`, but any `{{name ` in the
   content starts a macro tag that runs to the next `}}`, which can be the closer's own. A code block containing
   `{{The TeX}book}` gives `{{code}}\n{{The TeX}book}\n{{/code}}`; the tag starting at `{{The` ends at the `}}` of
   `{{/code}}`, so the block never closes. (The grammar's `MACRO_PARAMS` matches the same way.)
   Raw HTML and `{{quote}}` have no guard at all, and inline content ending in `~` escapes the closer's first brace.
   `Writer` and `emit` have the same hole for any caller-built AST, and no way to report it. The check should be whether
   `macro_content` finds the closer where the writer put it.

4. **The rescribe writer drops things without a warning, or with a wrong one.** `src/rescribe.rs:413-437, 512-662`.
   - Math: the source is in the `math:source` property (`latex-fmt` and `multimarkdown-fmt` put it there), but the
     fallbacks at lines 649 and 859 look only at `content`. The formula disappears, and the warning says "content kept".
   - A `footnote_def` that nothing refers to is skipped (line 646), text included.
   - `Document::metadata` and `Document::resources` are never read.
   - Properties it does not consume vanish: `start` and `list_style` on lists, `checked` on items, `id` and `classes`
     on any node, `align` on cells, `resource` on images. XWiki parameters could carry `id` and `classes`.
   - `colspan="1"` is lifted out of the parameters by the reader (line 246) and then filtered by the writer (line 419),
     so `|(% colspan="1" %)x` loses it on a round trip through `Document`.

## Should fix

5. **The adapter reads less than it writes.** `src/rescribe.rs:75-81, 188-237`.
   - The writer turns `style:color`, `style:align` and others into CSS in `(% style="..." %)`. The reader leaves that CSS
     in `xwiki:params`, so color and alignment mean nothing to other formats, and no warning says so.
   - The writer turns raw HTML into `{{html}}` and footnotes into `{{footnote}}`. The reader gives both back as raw nodes
     with format `xwiki`, so `{{html}}` does not reach the HTML writer as HTML.

6. **Diagnostics are lost in three places.**
   - `StreamingParser` and `EventIter` collect them in `Machine::diagnostics` and offer no way to read them
     (`src/batch.rs:82-102`, `src/events.rs:332-367`). In `StreamingParser` this is also memory that grows with the input:
     one entry per `~` at the end of a line or per `****`, contrary to the doc comment at `src/batch.rs:76`.
   - `{{quote}}` content is parsed again and its diagnostics are discarded (`src/rescribe.rs:195`), so an unclosed macro
     inside a quote gives no fidelity warning.

7. **`parse()` builds the tree from `Event` values.** `src/parse.rs:237-398`. `TreeBuilder` implements the same event
   sink as the other readers: each construct becomes an `Event` and is matched again into a `Kind`. CLAUDE.md rules this
   out ("No events, no intermediate representation"). It does not collect them first, and the grammar logic is shared
   properly.

8. **Normalizations the reader does silently.** `src/machine.rs:371, 988-1031, 1043-1078`.
   `======= x =======` becomes level 6 (the reference clamps too), a `(%%)` that ends nothing disappears, and an unclosed
   `**bold` is closed. The meaning is the reference's, but the source changes on a round trip with no diagnostic, though
   `src/lib.rs` promises one wherever the reference discards text.

## Minor

9. **Span of extra blank lines.** `src/machine.rs:1317, 1443` compute the end as `start + count`, one byte per line. With
   CRLF it covers half the terminators, and it starts at the block's own line end rather than at the extra lines.

10. **Nested self-closing macros differ from the reference.** `src/lexer.rs:332-336`. In
    `{{a}}{{a x="1"/}}{{/a}}` the inner tag does not add a level. In the grammar's `MACRO_CONTEXT` only `MACRO_START`
    exists, and its parameters may contain `/`, so it does. The crate's reading is more sensible, but the difference
    should be stated, as the one for an empty `image:` is.

11. **Feature flags gate nothing.** `reader-ast`, `reader-streaming`, `reader-batch`, `writer-streaming` and
    `writer-builder` only affect items in `rescribe.rs`; `src/lib.rs` compiles everything regardless. Already so before
    the rewrite.

12. **Leftovers.** `emit::collect_inline_text` has no caller in the repository. `examples/bench_writer.rs` describes
    itself as a before/after comparison for an earlier rewrite, next to a criterion bench.

## Fixtures

No changed `expected.json` bends to the parser:
- `subscript`, `path-many-spans`: `~~` was never subscript; the grammar has `,,`. Input and expectation both corrected.
- `path-wide-table`, 20 to 21 cells: in the grammar a final `|` is a cell with empty content.
- `line-break`: the space after `\\` is a token of its own in the grammar, so it is kept.
- `nested-list`, `path-deep-list`: the inputs were flat lists and now nest as their names say.
- `adv-unclosed-block`: had no assertions, now has some.

The new ones assert structure and content. Weak ones: `adv-unclosed-bold`, `adv-nested-tables` and
`adv-table-missing-pipe` assert only the kind of the first block. `html-passthrough` checks the macro name but not the
content or `format`, which is where item 5 would show. No fixture has CRLF input.

## Unconfirmed

- `blocks`/`block` in `rescribe.rs` recurse per nesting level, so tens of thousands of nested `(((` may overflow the stack
  there although `parse` itself is iterative. `rescribe-core` has no `Drop` of its own, so `Document` may have the same
  limit in any case.

## Verdict

**Commit after fixes.** The lexer and state machine follow the reference grammar and are worth keeping; no rewrite is
needed. Items 1 to 4 crash or lose content when converting from other formats and should be fixed first. Items 5 to 8 can
follow, 7 being a decision across all the crates.
