# typst review

References: typst-syntax 0.14.2 source (`lexer.rs`, `parser.rs`, `set.rs`), and pandoc 3.7's typst reader on small
samples. Everything comes from reading the code; I ran none of the crate's code. Paths are relative to
`crates/formats/typst-fmt/` unless they start with `fixtures/`.

## Must fix

1. **The deep-nesting guard misses keywords, so a small input can still overflow the caller's stack.**
   `src/syntax.rs:28-46, 50-54`. `nesting_bound` counts punctuation plus `not context else return include show let in`.
   `if`, `while` and `import` are missing, and each recurses without punctuation: `code_primary` -> `conditional` /
   `while_loop` / `module_import` -> `code_expr` -> `code_primary`. For `#` + `"if "` repeated 100,000 times the bound is
   1, so the parser runs on the caller's stack and recurses 100,000 levels. A stack overflow aborts the process; it
   can't be caught. (The recursion is confirmed in typst-syntax's source; I did not run it.) The doc comment's claim
   that each recursive production is counted is therefore false. `deep_nesting` in `src/writer.rs:1362` has no keyword
   case.

2. **An argument that isn't content turns into different or invalid Typst.** `src/walk.rs:1046-1056`, reached from
   `src/walk.rs:398-405` and `src/syntax.rs:548`. A table cell, `table.cell` body or figure body may be any code
   expression. The walker makes it raw source by putting `#` before it, and the writer puts that in `[..]`. After `#`
   only an atomic expression is allowed, so:
   - `#table(columns: 2, -1, [b])` is written with the cell `[#-1]`, a syntax error (pandoc rejects it too).
   - `#table(columns: 2, 1 + 2, [b])` is written with `[#1 + 2]`, which shows "1 + 2", not 3 (pandoc agrees).
   - `not x` and `x => y` fail the same way.
   No diagnostic. Negative numbers in tables are ordinary input. The expression needs parentheses unless it is atomic.

3. **`else` after a conditional is absorbed.** `src/walk.rs:644`, `src/writer.rs:365-368, 1112-1122`.
   `#if c [a]; else b` reads as raw `#if c [a]` and text ` else b`; the semicolon is discarded. The writer gives the raw
   source `Tail::Call`, which only guards against `(`, `;` and a method, so it writes `#if c [a] else b`. Typst's
   `conditional` takes the `else` across the space and then fails for lack of a block. Pandoc reads the first form and
   rejects the second.

4. **A blank line inside `*..*`, `_.._`, a heading or a term breaks the markup.** `src/writer.rs:1210-1213, 473-480`.
   `Parbreak` always writes an empty line. The readers never produce one there, but an AST or a `Document` can:
   `rescribe/write.rs:499-523` puts a `Parbreak` between two paragraphs in a `strong` node and builds
   `Strong { call: false }`. The result is `*a`, blank line, `b*`: two unclosed-delimiter errors and literal asterisks.
   In a heading the rest falls out of the heading; in a term the colon is lost. No warning. `soft_break` already
   checks `single_line`; `#strong[..]`/`#emph[..]` and `#parbreak()` would be the equivalents here.

5. **The crate's own test fails.** `src/writer.rs:651-657, 1339-1343`. `delimiter` looks at the last character before
   `raw` replaces a held bare link with `#link("..")`. For a link followed by strong text it sees the URL's final letter
   and escapes the next one, writing `*\b*` where the test expects `*b*`. `out-r3/typst/test.log` shows the failure and
   the code still does this. The output is valid Typst, just needlessly escaped.

6. **The rescribe writer loses things without a warning.** `src/rescribe/write.rs`.
   - 34-38: `Document::metadata` and `Document::resources` are never looked at.
   - 243-246: a `div` without `typst:call` is unwrapped, and its `id`, classes and style vanish. The return comes
     before `self.label`, though Typst could carry the id.
   - 539-562: a `span` keeps only `id`; `style:color`, `style:font`, `style:size` vanish, though `#text(..)` has them.
   - 709-715: an image with only a `resource` becomes `#image("")`, and its `title` vanishes. Paragraph and cell
     alignment vanish too.
   - 649-652: `math:source` is written between dollar signs whatever language it is in. Org, RST and djot documents
     carry LaTeX and HTML carries MathML (`math:format`), so `\frac{a}{b}` lands in Typst math unreported. The reader
     doesn't mark its own source as Typst either.
   Warning about every property that isn't consumed, as asciidoc's `check_props` does, would cover most of this.

## Should fix

7. **The parser thread is memory-safe but not a sound default for a library.** `src/syntax.rs:17-74`.
   What is right: it uses `thread::scope` with no `unsafe`, forwards panics, falls back where threads don't exist, and
   takes the tree apart iteratively. The problems:
   - The bound counts all punctuation, not nesting. Any input with more than 64 such characters, so nearly every real
     document, starts an OS thread. The user of a parser library doesn't expect that, and nothing in the public docs
     mentions it.
   - It reserves 16 KiB per punctuation character: a flat 10 MB file with 500,000 of them asks for about 8 GB of
     address space. Where reservations count (strict overcommit, `RLIMIT_AS`, 32-bit), that is refused.
   - A refusal is handled by halving the stack and finally by using the caller's. The guarantee silently disappears and
     deep input aborts the process, with no diagnostic.
   - 16 KiB per level is an unexplained constant; nothing ties it to typst-syntax's frame sizes.
   A cheap scan for real bracket and keyword depth, with a thread only for deep input and a documented depth limit
   beyond which the input is kept as text with a diagnostic, would remove all four. That is a design decision for the
   author.

8. **`parse()` builds the tree from `Event` values.** `src/parse.rs:17-22`, `src/build.rs:299-397`. `TreeBuilder` is a
   `Sink` that receives `Event`s, so every node goes through the event type. CLAUDE.md forbids that. `emit` likewise
   goes through `DocEvents` and the streaming writer (`src/emit.rs:8-14`).

9. **Adjacent header groups are merged.** `src/writer.rs:834-837`, `src/syntax.rs:478-479`.
   `table.header([A]), table.header([B])` in a one-column table becomes one `table.header([A], [B])`; footers do the
   same. The AST has only a row kind, so the group boundary is lost with no diagnostic, and a round trip can't show it.
   An empty `table.header()` disappears.

10. **The AST-to-`Document` step recurses.** `src/rescribe/read.rs:46-94, 166-337`. The rest of the crate takes care to
    avoid recursion on nesting depth, but `rescribe::parse` calls `block`/`inline` once per level on the caller's stack.
    Input that `parse_str` survives can still overflow here. (Overflow depth unconfirmed.)

## Minor

11. Empty inline code followed directly by one-backtick code writes ` ``` ` and one more backtick, an unclosed raw
    block (`src/writer.rs:745-754`). Only an AST or `Document` can have the two adjacent.
12. `item.number as i64` (`src/rescribe/read.rs:185`) wraps for numbers above `i64::MAX`; the writer then drops them.
13. COVERAGE.md has every box ticked, but its list omits much of the grammar. No fixture has `#let`, `#import`, `#if`,
    `#for`, `#while`, `#context`, `#{..}`, `#[..]`, `rowspan`, `table.footer`, `@ref[supplement]`, or the shorthands
    `...`, `~` and `-?`.

## Checked and fine

- Reader: syntax errors get a diagnostic and their source stays as text. Apart from item 9, the only thing I found
  discarded silently is the `;` that ends an expression (item 3).
- Escaping in plain text matches the lexer for `\ * _ $ # [ ] < @ ~ - / = + .`, backticks, quotes, enum markers,
  in-word `*`/`_`, and what may follow a bare link or a reference.
- Fixtures: `superscript` moved from `/0/2` to `/0/1` because "mc " is now one text; the old index depended on how the
  text was split. `figure` only gained an assertion. Neither bends to the parser.
- The `rescribe` module doesn't parse or emit markup.

## Verdict

Commit after fixes. The walker and the escaping follow typst-syntax's grammar, so this is no rewrite. Items 1-4 abort
the process or write wrong Typst, 5 leaves the test suite red, and 6 breaks the rule against silent loss.
