# texinfo review

Reference: `makeinfo` (texi2any 7.3), run on each input marked [ref]. Our crate was not run; its behavior is from
reading the code. Paths are under `crates/formats/texinfo/src/`.

## Must fix

1. **Block commands inside `@footnote`/`@caption` cut the note short.** `parse.rs:680` (`command_line`), `:1046`
   (`open_block`). Every block or line command calls `close_leaf`, which closes all open braces, including the frames that
   `allows_paragraphs`. Input: `A@footnote{Note:` / blank / `@example` / `code` / `@end example` / `end.} after.`
   The note ends at "Note:", the example and "end." become body text, and the `}` is stray. Even `@noindent` in a note
   does it. [ref] makeinfo accepts this without warnings and keeps it all in the note (example, itemize, noindent; also
   itemize in `@caption`). We report only "missing closing brace" on valid input. The AST cannot hold it either:
   `Styled.children` is `Vec<Inline>`, with `ParagraphBreak` as a stand-in for paragraphs. Needs an AST change.

2. **`@item` under a conditional inside a list or table loses its role.** `parse.rs:957` (`item_line`) looks only at the
   innermost block, which is then the `@ifset`. Input: `@table @asis` / `@ifset A` / `@item a` / `text` / `@end ifset` /
   `@item b` ... `a` becomes a stray `@item` text line with a "misplaced-item" diagnostic, and lands in the list's `lead`
   (or the previous item). [ref] valid in `@table`, `@itemize` and `@multitable`; makeinfo gives normal items.
   Related: a conditional in the middle of a paragraph splits it in three; makeinfo gives one paragraph [ref].
   Conditionals are line-level in Texinfo, not blocks, so modeling them as ordinary `Environment`s is the root cause.

3. **Raw content is not translated between Texinfo source and the target format, in either direction.**
   - Read (`rescribe/read.rs:201`): inside `@html`, `@tex` etc. commands are still expanded.
     `<a href="mailto:x@@y.z">` means `x@y.z` [ref], but the IR `raw_block` of format `html` gets `x@@y.z`, so any HTML
     writer outputs a wrong address. No warning.
   - Write (`rescribe/write.rs:315`, `:562`, `:617`): HTML from another format is written unescaped.
     `<a href="mailto:u@example.com">` in `@html` makes makeinfo open an `@example` and lose the end of the block [ref].
     In `@inlineraw`, a `}` in the content closes the command early [ref]. No warning.
   `fixtures/texinfo/raw-html` has no `@`, and its description, "kept verbatim", asserts the wrong rule.

4. **Images from other formats are written with a file name Texinfo cannot find.** `rescribe/write.rs:521` puts the whole
   URL in the first argument. `@image{foo.png}` makes makeinfo look for `foo.png.jpg` and so on, even if `foo.png`
   exists [ref]. The extension belongs in the fifth argument, as the reader itself assumes.

5. **The rescribe writer drops content without a warning.** `rescribe/write.rs`:
   - `:168` a labeled `footnote_def` that nothing refers to is skipped, text and all;
   - `:29-40` all metadata but the title (author, date, ...) is ignored;
   - `:512` a link's `title`, and `:431` cell properties such as spans and alignment, are not looked at.

## Should fix

6. **Typographic input conventions are ignored.** `rescribe/read.rs:381`. In running text ``` ``q'' ``` is a quoted q, `--`
   an en dash and `---` an em dash, but not in `@code` etc. [ref] The IR gets the ASCII characters, so conversion to
   HTML shows ``` ``q'' ```. The other way, a literal `---` or `''` in another format's text changes meaning.
   Neither the AST docs nor a warning mentions it.

7. **A comment after a line command's argument is kept as part of the argument.** `parse.rs:689`. `@enumerate 3 @c start`
   gives the marker `3 @c start`; `numbering` (`rescribe/read.rs:334`) then cannot parse it, and the IR loses the start
   number (makeinfo starts at 3 [ref]). The same goes for `@itemize`, `@table`, `@multitable`, `@node`, `@set`,
   and `@defindex au @c x`, which registers a command named `au @c xindex`, so `@auindex` is not recognized.

8. **Alphabetic accents without braces are not recognized.** `parse.rs:1528`. `@ringaccent a`, `@v c`, `@dotless i` are
   valid and give å č ı without a warning [ref]. We give an `Unknown` command, a diagnostic, and a separate letter.

9. **Commands missing from the tables** (compared with texi2any's `Commands.pm`): the index commands `@cpindex`,
   `@fnindex`, `@vrindex`, `@kyindex`, `@pgindex`, `@tpindex` (`parse.rs:77`), and `@everyheadingmarks`,
   `@everyfootingmarks`, and the `even`/`odd` forms (`parse.rs:80`). They become unknown commands, and their arguments
   show up as body text. For `@cpindex` and `@everyheadingmarks`, makeinfo prints nothing in the text [ref].

10. **`texinfo:source` overrides the node.** `rescribe/write.rs:193`, `:482`; also `texinfo:argument` for definition terms
    (`:271`). If a transformer changes the URL or text of a link with three arguments, an image, a cross-reference, an
    email or marked-up code, the writer silently writes the old source. Nothing detects that the two disagree.

11. **Invalid UTF-8 becomes U+FFFD without a diagnostic.** `parse.rs:29`, `events.rs:290`, `batch.rs:97`. Files with
    `@documentencoding ISO-8859-1` are legitimate Texinfo and lose every accented letter. At least report it.

12. **`@end` later in a line does not close its block.** `parse.rs:731`. After `in quote @end quotation`, the quotation runs
    on to the next section or the end of the file. makeinfo warns, but closes it [ref]. The module comment says
    malformed input follows texi2any. We do give a diagnostic.

## Tests and fixtures

13. The old `rescribe.rs` had 24 unit tests; the new module (about 1,400 lines) has none, and `tests/properties.rs`
    covers only the native API. Of the findings above, 3, 4, 5, 6 and 10 are in that untested code.
14. `COVERAGE.md` is now honest: boxes ticked as "skipped by parser, no fixture needed" were unticked. But some 15 lines
    of constructs the parser now handles have no fixture, against the repo rule "no new feature without a fixture".
15. No `expected.json` was bent to the parser. The one changed (`node-header`) adds a property the old parser dropped.
    The new fixtures assert content, except `raw-html` (finding 3).
16. `tests/streaming_parser_memory.rs:4-12`: the comment narrates history and describes the previous implementation
    ("splits the input into top-level units"), which is gone.

## Minor

17. A whole `@verbatim`, `@ignore`, `@html` or `@macro` block is buffered and delivered as one event (`parse.rs`,
    `OpenRawBlock`), so streaming memory grows with the largest such block. Line-wise content events would avoid it.
18. `Cargo.toml` offers `reader-streaming`, `reader-batch`, `writer-streaming`, but no code checks them; only the
    `rescribe` module checks `reader-ast` and `writer-builder`.

## What is good

One line-driven state machine with explicit block and brace stacks serves all three reader APIs through a sink; no
re-parsing, no search ahead for closers beyond the line, no recursion in the parser, walker, writer or drop. `events()` and
`StreamingParser` are really incremental. The `rescribe` module does no parsing or emitting of its own. The code is
readable, and its comments mostly state contracts.

## Verdict

**Commit after fixes.** The parser's design is sound and should stay. Findings 1 to 5 should be fixed first: 1 and 2
misread valid, ordinary Texinfo, and 3 to 5 corrupt or silently drop content. 1 and 2 change the AST, so they are cheaper
now than after the commit. No rewrite is needed.
