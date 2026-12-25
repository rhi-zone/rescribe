# vimwiki-fmt review

Read at the state of 2026-12-25 21:22 (source mtimes). Paths are relative to `crates/formats/vimwiki-fmt/` unless they
start with `fixtures/` or `crates/`. "Converter" is vimwiki's `autoload/vimwiki/html.vim`. Nothing was compiled or run
except pandoc; findings come from reading and tracing the code.

## Findings

### Silent loss when writing a `Document` (`rescribe` module)

1. **A table caption disappears, and an empty header row takes its place.** `src/rescribe.rs:833-839`: every table child
   that isn't `table_head`/`body`/`foot` is taken as a row. For a `caption` child, `table_cells` (912-917) then treats
   each inline of the caption as a cell and calls `flat(cell)`, which reads only `cell.children`; a `text` node has none.
   A MediaWiki or Textile table with a caption (both readers put `caption` first in the table) comes out with a leading
   `|  |` row, no caption text and no warning.

2. **Markup that vimwiki can't express is written anyway, with no warning.** vimwiki has no escapes, and `emit.rs:9`
   says so, but the module returns no `FidelityWarning` for it. The repo's rule is that such a loss must be reported.
   - `foo**bar**baz` from Markdown → `foo*bar*baz`, which reads back as plain text (`rescribe.rs:952`; flanking rule in
     `inline.rs:426-447`).
   - Text `*x*`, or a paragraph starting `1. ` or `= x =`, reads back as bold, a list, a heading (`rescribe.rs:951`).
   - Code `a|b` in a table cell → `` `a|b` `` splits the cell. `writer.rs:315-323` doesn't go through `cell_text`, and
     `cells()` (`block.rs:915`) protects only `[[` and `{{`.
   - Two adjacent lists of the same type are separated by a blank line, which doesn't end a list, so they merge.
   - A code block with a `}}}` line ends early; a link target with `|` or `]` is cut or not a link.

3. **A row that starts with a header cell counts as a header row.** `rescribe.rs:834-838` tests only the first cell. An
   HTML table with row headings (`<tr><th>Name</th><td>Ann</td></tr>` on each row) gets its separator after the last
   row, so every cell becomes a header. No warning.

4. **Trailing blank lines in a math block are lost.** `rescribe.rs:136-146` uses `body()` but doesn't set
   `vimwiki:blank-line` as the code block arm does (127-129). `{{$`, `x`, blank, `}}$` comes back without the blank line.

5. **Placeholders lose their position and order.** `rescribe.rs:44-66` and `472-492`: `%title` after the text, or
   `%date` before `%title`, is rewritten to the top in a fixed order, without a warning.

### Parser against the reference

6. **An inline comment stops its line from being recognized as a block.** The converter removes `%%+ … +%%` first and then
   classifies the line (`s:parse_line`). Here the line is classified with the comment in it, so
   `= Title = %%+ note +%%` is a paragraph (`heading`, `block.rs:800`), `| a | b | %%+ note +%%` isn't a table row
   (`block.rs:601`), and `%%+ c +%% * item` isn't a list item. pandoc also gives paragraphs for the first two, but the
   crate says it follows the converter.

7. **Placeholders and `%plainhtml` split the block around them.** `directive` calls `close_all` (`block.rs:566`). The
   converter leaves all state alone for `%title`/`%date`/`%template`, and for `%plainhtml` closes tables, quotes,
   definitions and paragraphs but not lists. `1. a`, `%title T`, `2. b` becomes two lists instead of one, and a
   paragraph with `%title T` between its lines becomes two paragraphs.

8. **Inline HTML tags aren't recognized.** `b,i,s,u,sub,sup,kbd,br,hr,div,center,strong,em` pass through to the
   converter's output (`valid_html_tags`, documented in the help). `x <br> y` is plain text here, so another format's
   writer shows a literal `<br>`. There is no diagnostic, and `COVERAGE.md` doesn't list the construct. The same goes for
   the `TODO`/`DONE`/`FIXME`… words (help section 5.1), where only the highlighting is lost.

9. **`lib.rs:7-9` claims one departure from the converter; there are more.** Each needs a decision or a mention:
   - markup inside a link description (the converter leaves it as text; pandoc parses it, and `link-inline` asserts it);
   - bold, italic, strikeout, super- and subscript around code (the converter's patterns exclude a backtick);
   - `,,a, b,,` and `~~a ~ b~~` (its patterns exclude any `,` or `~`);
   - text indented by 4 or more blanks, and at least 2 beyond the item's text, inside a list item: preformatted in the
     converter, a paragraph here (`continue_item`, `block.rs:698`);
   - an indented heading after a blank line in a list, which ends the list here (`block.rs:385`).

### Streaming and API

10. **A multi-line comment is held whole, which the format doesn't force.** `LineScanner` (`block.rs:43-74`) joins its
    lines into one logical line, so an unclosed `%%+` near the top makes `StreamingParser` buffer the rest of the input.
    The converter needs one flag. A block comment could stream line by line as `CodeLine` does. One that opens
    mid-paragraph is harder, because the inline parser needs the text on both sides. `batch.rs:4` states the behavior.

11. **Diagnostics grow with the input.** One is stored per unclosed `[[` or `{{` (`inline.rs:392-402`).
    `StreamingParser` keeps them until `take_diagnostics` is called; `EventIter` offers no way to take them.

12. **`StreamingParser` drops spans.** `HandlerSink` ignores `_span` (`batch.rs:55`), while `EventIter::span()` has them.

### Tests and fixtures

13. **`fixtures/writers/vimwiki/definition-list/expected.json` asserts the wrong syntax** (`; Term`, `: Definition`). The
    crate now writes `Term:: Definition`, which is right, so the `vimwiki_writer` test in
    `crates/rescribe-fixtures/tests/run.rs` must fail until the file is corrected.

14. **Already on the author's round 2 list, still open in what I read:**
    `crates/rescribe-fixtures/tests/streaming_apis/vimwiki.rs` uses the old AST and events (`Event::CodeBlock`,
    `item.inlines`, `Link.label`) and can't compile; the fuzz targets call `rescribe_read_vimwiki` and
    `rescribe_write_vimwiki`, which no longer exist; the `reader-*`/`writer-*` features gate nothing outside
    `rescribe.rs`; there is no centered-table fixture.

15. **`tests/pandoc_harness.rs` can't fail on a difference.** The oracle test is ignored and only prints a percentage, so
    about 200 lines check nothing beyond "no panic".

The changed expectations don't bend to the parser. `adv-table-missing-pipe` matches the converter's `s:is_table`, and
`definition-list` replaces MediaWiki syntax with the help's `term::`. The new fixtures assert content and structure.

## The `rescribe` module's size

It is mostly real translation: about 435 lines reading and 580 writing. It has no tokenizer and no re-parsing. Getting to
300 per direction would mean compressing legitimate match arms. These parts do belong in the crate's core:

- **Resolving a table's grid** (`rescribe.rs:248-288`, `308-332`): which rows are headers, and what `>` and `\/` span.
  An HTML renderer built on this crate would have to write the same code. The AST should offer it as a view.
- **Telling a language from attributes** after `{{{` (`rescribe.rs:130-134`): a method on the code block.
- **vimwiki source built by hand**: comments (`89-100`), `|---|` (295), `%name value` (234). This repeats `writer.rs`, and
  is emitting inside the module, which `CLAUDE.md` forbids. The comment is also stored twice, as `content` and
  `vimwiki:comment`.
- **`flat` (776-785)** emits a nested block to source and puts that back as text. It warns, but the result is markup in a
  text node; writing the block's text would be simpler.

Moving these saves roughly 100 lines.

## What holds up

The parser is one line-driven block state machine with a real delimiter stack. `parse`, `events` and both chunked readers
drive the same code, none through another's output. Closer searches are cached, so runs of unclosed openers stay linear.
The writer keeps only its container stack.

`parse()` does build the tree from `Event` values passed one at a time (`parse.rs:182`). `BRIEF.md` allows shared
functions, but `CLAUDE.md` says "no events" for `parse()`, so whether this pattern is acceptable is a call to make for all
crates, not a defect of this one.

## Verdict

**Commit after fixes.** The parser is sound and a rewrite would gain nothing. Before the commit: 1, 3, 4 and 13, which are
small; a warning for each case in 2 and 5; and 14, since the workspace's tests don't build without it. 6 and 7 are
contained parser fixes that change output, so they are better done now. 8 to 12, 15 and the moves out of `rescribe` can
follow.
