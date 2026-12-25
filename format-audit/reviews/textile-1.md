# Review: textile-fmt and fixtures/textile

Compared with `textile-ref/Parser.php` (php-textile 4.1.21-dev), by reading; there is no PHP here to run it. "pandoc"
means I ran the sample. No RedCloth source was available, so nothing below rests on RedCloth. Paths are relative to
`crates/formats/textile-fmt/src/` unless given in full; `Parser.php` lines are given as function names.

## The five corrected fixtures: all right

- `subscript`, `superscript`: in `H~2~.` the opener follows a letter, which `spans()` refuses (`before` class);
  `[~2~]` is its bracket form. pandoc agrees.
- `definition-list`: `textileLists()` requires `[ .]` after the marker, so `;Coffee` is text.
- `pre-block`: `blocks()` splits only at blank lines, so the second line belongs to `pre.`. pandoc agrees.
- `list-item-continuation`: `fBr()` makes no `<br>` of a newline followed by white space, so a soft break is right
  (pandoc gives a hard one).

## Findings

### High

1. **A new fixture asserts what the reference contradicts: `fixtures/textile/adv-unclosed-row`.** For `|a|b|\n|c` it
   expects a table and then a paragraph `|c`. `tables()` matches only if the rows run to the blank line and end in `|`
   (`\|.*\|)\s*\n\n`), so php-textile gives one paragraph with both lines. pandoc gives the same.
   The parser does this for any trailing line: `|a|b|\nfoo` becomes table + paragraph (parse.rs:563-573, and
   `end_block` at 879-894), one paragraph in both references. The unit test `an_unclosed_row_is_text` (parse.rs:1131)
   asserts it too. Doing it right means holding a table's rows until its block ends, which costs memory
   proportional to the table. If that is unwanted, it is a deliberate deviation to document, not a fixture for other
   implementations.

2. **Acronym text disappears in conversion.** rescribe/read.rs, `Inline::Acronym`: `HTML(HyperText Markup Language)`
   becomes a `span` with no children, its visible word only in `textile:abbr`. No other crate reads any `textile:`
   property, so another format's writer has no text to write, and the reader emits no fidelity warning. HEAD did the
   same, and `fixtures/textile/acronym` checks only `title`, so it hides this. The text should be a child node.

3. **RedCloth-style definition lists are missed unless the first line has `:=`.** `starts_redcloth_list`
   (syntax.rs:285) looks at one line. `- a\n- b := c` gives a paragraph `- a` and then a list. `redclothLists()` matches
   `:=` anywhere later in the block and yields `dt a, dt b, dd c`; pandoc also makes it one definition list. A term
   continued on a second line (`- long\nterm := x`) fails the same way.

4. **Class, language and label characters are removed without a warning.** `Writer::attrs` (writer.rs:218-227) filters
   out invalid characters. A `code_block` with language `c++` or `c#` is written `bc(c).`, i.e. as C.
   `Converter::check_props` (rescribe/write.rs:133) looks only at keys, so nothing is reported. `note_label`
   (write.rs:516) likewise turns `a.b` and `a-b` into the same label, silently merging two notes.

5. **Two more new fixtures disagree with php-textile.**
   - `fixtures/textile/rare-link-self`: for `"$":http://x.org/a` it expects the text `http://x.org/a`. `fLink()` builds
     the text from `authority,path,query,fragment`, so it is `x.org/a`; only an alias shows its whole URL. pandoc shows
     the whole URL, as rescribe/read.rs does (`Inline::Link`, the `$` case).
   - `fixtures/textile/list-attrs`: for `*(first) One` it expects the class on the `list_item`. `fTextileList()` puts a
     first item's attributes on the `<ul>` and none on the `<li>`. ast.rs says so too ("Attributes on a list's first
     item apply to the list"), but `item` in rescribe/read.rs ignores it.

### Medium

6. **A linked image loses its link in the IR.** `!a.png!:http://x.org/` becomes an `image` with `textile:href`. That is a
   link around an image, which the IR has; pandoc gives `Link [Image]`. Other writers will drop the link without
   warning. The new `image-attrs` fixture asserts this shape.

7. **Pipes in links, comments and images split cells.** `cell_boundaries` (inline.rs:29) skips only code and unparsed
   text. `graf()` shelves comments, links and images before `tables()`, so in php-textile `|"a|b":http://x.org|c|` and
   `|<!-- a | b -->|c|` have two cells; here they have three and the link is gone. (pandoc also splits them.)

8. **Signatures with an attribute this parser rejects stop being signatures.** `clas` and `lnge` accept anything up to
   the bracket, and `parseAttribsToArray()` discards an invalid value but keeps the block. `scan_attrs`
   (syntax.rs:50-93) stops instead, so `bc[c++]. *p = 1; *q` is a paragraph with its code parsed as markup, and
   `p(a, b). x` shows its signature. No diagnostic either way. (pandoc also reads `bc[c++].` as text.)

9. **Constructs of php-textile that are neither modeled nor listed as gaps**, though COVERAGE.md has every box checked:
   - Lists within table cells: `fTable()` runs `redclothLists` and `textileLists` on each cell. `TableCell` holds only
     inlines, so `|* a\n* b|c|` is text with a line break.
   - The source of a phrase, `??:http://x.org/ Title??` (`cite` in `spans()`): the URL becomes visible text.
   - Nested definition lists (`;;`, `::`): the marker pattern allows 32 levels; `definition_marker` (syntax.rs:259)
     takes one, and the line joins the item before it.
   - A block starting with a space, which `blocks()` leaves without `<p>`: `trim` in `end_paragraph` (parse.rs:991)
     drops the space with no trace in the AST and no diagnostic.
   - HTML blocks: `<div>\nfoo\n</div>` is a paragraph holding `raw_inline` nodes. `hasRawText()` leaves such a block
     without `<p>`, and pandoc gives `RawBlock`s. Converted to HTML, this puts a `div` inside a `p`.

10. **Link aliases count only on a paragraph line.** `getRefs()` runs over the whole block, any line. `link_alias` is
   consulted only in `body_line` (parse.rs:574), after the return for lists at 530 and headings at 525. In
   `* "x":hobix\n[hobix]http://hobix.com/` the alias is visible text in the item and the link stays unresolved.

11. **A code block's content is changed silently.** writer.rs:325 puts a space before a line that looks like a signature
    after a blank line (content `x\n\np. y`). The comment says it can't be escaped, but neither `emit` nor the rescribe
    module reports it.

### Low

12. **Phrases win over links; php-textile has it the other way round.** In `*a "b* c":http://x.org/`, `close_phrase`
    (inline.rs:353) discards the quote, so there is a strong and no link. `graf()` makes links before spans.
13. `**` or `##` at the start of a block: `fTextileList()` returns the whole run as text if the first level is above 1.
    Here `** a\n* b` is text and then a list, because `body_line` (parse.rs:584) tests each line alone.
14. `Node` and `Leaf` in sink.rs repeat `TextileEvent` almost variant for variant, with about 170 lines translating
    between them. It works; a new construct has to be added in four places.

## Checked and found sound

- The block parser is a single state machine shared by `parse`, `events` and `StreamingParser`; the inline parser is one
  tokenizing pass with a delimiter stack. No re-parsing of a finished construct, and no format bytes handled in the
  `rescribe` module.
- `StreamingParser` holds one paragraph, item, row or verbatim block. A long `bc..` is held whole, as one event.
- The remaining new fixtures I compared with the source agree with it, except those in 1 and 5, and `image-attrs` (6), which is about the IR.
- `*@x@*` as code within strong differs from `doSpecial()`, which wants white space or one of `|[({>` before `@`, but
  matches pandoc and is reasonable.

## Verdict: commit after fixes

The design is right and the five fixture corrections hold. Fix 1 to 5 first: three fixtures that contradict
php-textile, text lost in conversion, a missed construct, and silent changes to attributes. 6 to 11 can follow, if
COVERAGE.md lists the constructs in 9 as gaps instead of claiming completeness.
