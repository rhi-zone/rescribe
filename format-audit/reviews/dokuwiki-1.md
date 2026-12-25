# dokuwiki review

Method: read all of `src/`, the tests and the fixtures, and compared them with DokuWiki stable in `scratchpad/dokuwiki-src`
(cited as DW). Nothing was run except pandoc on small samples (it agrees on 1 and the link case of 2). Findings are confirmed by
reading unless marked. Line numbers are in `crates/formats/dokuwiki/src/` unless a path is given.

The parser itself is real: one state machine, a delimiter stack, and DW's own closer rule with its memo. The serious
problems are in writing, and in one container that the parser leaves out.

## High

1. **Any footnote whose text ends in `)` or contains `))` is written broken.** `rescribe.rs:899-922`, `scan.rs:643-661`,
   `writer.rs:417-424`. `special_end` protects doubled `* / _ ' % [ { ( \ = ~` but not `)`, and neither `footnote()` nor the
   writer checks the content. A footnote "see Foo (2001)" becomes `((see Foo (2001)))`, which reads back as the footnote
   "see Foo (2001" followed by the text ")". With "f(g(x)) y", everything after the inner `))` leaves the footnote. No
   warning. Pandoc reads `((a (b)))` the same way. Any source format with parenthesized footnote text hits this.

2. **Text next to a delimiter changes the construct.** `Inline::literal` sees one text node at a time, so a single
   delimiter character at its edge is left plain (`scan.rs:648` needs two in the same node), and the writer doesn't look
   at what it joins.
   - text `[`, link, text `]` gives `[[[u|a]]]`: the target is now `[u` (pandoc agrees). A bracketed link is common.
   - text `(` before a footnote gives `(((note))`: the `(` moves into the note.
   - strong `*a` gives `***a**`: the `*` moves out of the bold. Same for emphasis starting with `/`, such as a path.
   No warning in any of these. `special_end`'s comment ("a delimiter counts even if nothing closes it here, since a later
   node might") shows the intent, but only for doubled characters.

3. **Lists, tables, quotes, rules and indented code inside footnotes are flattened to text, and emit then destroys them.**
   DW's `ParserMode/Footnote.php` allows CONTAINER and PROTECTED modes there. `machine.rs:775-880` only handles inlines
   and `<code>`-like atoms. For `((x\n  * one\n  * two\n))`, `machine.rs:818` drops the indentation, so emit writes
   `* one`, which is no longer a list in DW. For `((x\n| a | b |\n))`, `writer.rs:141` puts a blank before `|`, which stops
   it being a table. So reading and re-emitting a valid page changes it, with no diagnostic. The harness can't see this,
   because the changed text parses to the same AST. The author's report admits the text part; the crate doesn't:
   `lib.rs:3-7` says only two things differ from DW, and `COVERAGE.md` has no entry for it.

## Medium

4. **A format inside a footnote inside the same format is written broken.** `footnote()` clears `formats`
   (`rescribe.rs:907`), so strong > footnote > strong is written `**a((b **c** d))**`. The closer search doesn't skip
   footnotes (same in DW), so the outer bold ends at `c**`, and `((` is then text. No warning.

5. **Code starting with `>` in a quote is written broken.** `writer.rs:118-129` writes `> ` and then the line. A code
   line `> x` or `>>> x` (shell or Python prompt) becomes `> > x`, which `quote_prefix` (`machine.rs:691`) and DW read
   as depth 2, so the quote segment and the code block split there. No warning.

6. **Code containing `</code>` in a list item, table cell or footnote breaks.** `code_block()` turns it into
   `Preformatted` (`rescribe.rs:598-606`), and `flatten` turns that back into a `CodeBlock` with the same content
   (`rescribe.rs:687-696`). It ends at the inner `</code>` and the rest becomes text. The warning says it was indented.

7. **`TableRow::is_header` is wrong when the last separator differs from the last cell's.** DW counts every separator,
   including the final one (`Handler/Table.php`, `tableCell` and `isTableHeadRow`). `table_row` never reads the final
   separator's type and counts the last cell's again (`machine.rs:594-609, 667-675`).
   - `^ H |`: DW counts 1 header and 1 cell, so not a head row; here 2 and 0, so head.
   - `^ a | b ^`: DW counts 2 and 1, so head; here 1 and 2, so not.
   The writer always closes a row with the last cell's type (`writer.rs:330-336`), so the difference is normalized away
   and round trips can't show it. DW also has no head if every row qualifies; `ast.rs:93-95` doesn't say so.

8. **`:::` under the head row is merged into the header cell.** DW refuses a rowspan across the head/body boundary and
   makes the cell empty. `table_rows` (`rescribe.rs:181-216`) has no such check: `^ A ^ B ^\n| ::: | x |` gives A
   `rowspan: 2`. The `table-rowspan` fixture has a body row in between, so it doesn't cover this.

9. **Properties are dropped without a warning when writing.** `rescribe.rs:628-646, 975-1008, 1033-1051` never look at the
   list `start`, or at link and image `title`. An ordered list starting at 5 restarts at 1 and titles vanish. The sibling
   crate creole warns for these (`lost_props`). The repository's CLAUDE.md requires a warning.

10. **The native `emit` has no protection or documented contract for anything but `Text`.** `ast.rs:194` says text is
    written as is. Nothing says that a link URL or label with `]]`, an image title with `}}`, `Nowiki { tag: false }` with
    `%%`, code with its closing tag, or a footnote with `))` gives different markup. The partial escaping that exists is in
    the `rescribe` module (`rescribe.rs:1000-1003, 1047`), where other users of the crate don't get it. Fixing 1, 2, 5 and
    6 in the crate's core rather than in `rescribe.rs` would fix this too.

## Low

11. **Raw HTML/PHP fixtures assert plugin behavior as DokuWiki's.** The reference source has no html or php mode, so
    stock DW shows `<html>` as text. `rare-html-block`, `rare-php-block` and `raw-html-block` don't say that they need a
    plugin; `lib.rs:6` does. An implementation that follows the reference fails all three. The change from block to inline
    matches the older syntax as I know it, but the reference copy can't confirm that.
12. **Known round-trip gap that is only in the author's report:** `<code>x</code> == y ==` reads as code and then text,
    but is emitted with `== y ==` on its own line, which is a headline. `put_inline` (`writer.rs:141`) guards `> ^ | -`
    but not this.
13. **An indented line after a table row** is, in DW, preformatted content of the still open table, and is discarded with
    the unfinished last cell; a following `|` line continues the table. Here it becomes a paragraph and then a second
    table. Keeping the text is better, but it is undocumented and has no diagnostic.
14. `----` followed by blanks is a rule here (`machine.rs:412`); DW's pattern allows none. Not in `lib.rs`'s list of
    differences.
15. `Queue::diagnostic` (`events.rs:382`) discards diagnostics, so users of `events()` and `StreamingParser` never learn
    of the depth limits or unclosed rows. The docs don't say so.

## Fixtures

I checked all 15 changed files. Twelve are right against DW's source or are IR-shape changes that apply to the format
consistently (paragraphs in list items, `footnote_def`, `code_block` for `<file>`). None bends to a parser bug. The two raw
HTML/PHP ones are finding 11. `nowiki` moves from `raw_inline` to `text` with a `dokuwiki:nowiki` property, which is right,
since the content is literal text. The 26 new ones assert structure and content, not just absence of a crash. Missing:
blocks in a footnote, `:::` under a head row, a row closed by the other separator, and any writer case from 1, 2, 4, 5, 6.

## Checked and fine

- List depth and type switches, colspan, cell alignment, closer and paragraph-break rules, link, media and URL patterns,
  entity and smiley order all match DW, apart from the findings above.
- `events()` parses one construct per pull. `StreamingParser` holds the unfinished construct, up to about double, or
  everything after an opener that may close anywhere; the format forces the latter and the docs say so.
- No tokenizing in the `rescribe` module. The code is readable, without dead code that I found.

## Verdict

**Commit after fixes.** The parser is sound and doesn't need rewriting. Fix 1-6 first: they silently corrupt ordinary
documents. 7-9 are small and should go in the same pass. The rest can be documented.
