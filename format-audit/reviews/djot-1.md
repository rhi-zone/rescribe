# djot-fmt review

How it was checked: read all of `src/`. Ran the harness's already built `vtarget/release/probe-djot` (newer than every
source file) and djot.js `main` on the same inputs and compared the trees: the 318 cases of djot.js's test suite, the
114 fixtures, and about 85,000 generated snippets (53,940 of them also checked for round trips). Pandoc 3.7.0.2 was
consulted on the disputed cases. Paths are relative to `crates/formats/djot-fmt/src/`.

Result: 313 of 318 djot.js cases agree, and the other 5 are deliberate choices (section B). 113 of 114 fixtures agree.
StreamingParser matched `events()` on all 53,940 inputs, and none crashed. 29 repetitive 200 KB inputs parsed in at
most 106 ms.

## A. Bugs

1. **Emit corrupts code languages and raw formats containing `{` or `}`.** `writer.rs`, `word()`, used by
   `StartCodeBlock`, `StartRawBlock`, `StartDiv` and `RawInline`. The parser accepts any info string without blanks or
   backticks (`block.rs`, `open_block`), as djot.js does, but `word()` turns braces into `-`:
   "```{r}" is written "```-r-", and "```js{1,2}" is written "```js-1,2-". There is no diagnostic or warning. `{r}` and
   `{.python}` are the usual knitr/Quarto/Pandoc spellings. Braces only need replacing in an inline raw format.
   For values that really can't be written (a language with a space, from the IR), the `rescribe` module gives no
   fidelity warning either.

2. **Verbatim loses a newline before its closing backtick.** `inline.rs`, `pieces()`: `take_while(seg.start < end)`
   drops the last line when the closing run is the first thing on it, so `joined()` never adds the `\n`.
   - "$$`⏎x⏎`" gives "⏎x"; djot.js gives "⏎x⏎". This is a natural way to write display math.
   - "The `⏎` char and *more*." gives an empty verbatim, which item 3 then turns into corrupt output.

3. **Empty verbatim or math swallows the rest of the paragraph when written.** `writer.rs`, `put_verbatim`: for empty
   content it writes only the opening backtick, assuming nothing follows, and also drops the attributes and raw format.
   Seen: the second input of item 2 is emitted as "The ` char and *more*.", which reads back as code to the end of the
   paragraph. By reading, the same happens to any constructed AST or IR with an empty `code` node before other text
   (HTML `<code></code>`). Djot can't express an empty closed verbatim, so it has to be dropped or replaced, with a
   fidelity warning on the IR path.

4. **Attributes at the end of a div attach to the block after the div.** `block.rs`, `line()`: the closing-fence branch
   calls `close_to(matched + 1)` and then pops the div itself, so `flush_pending` never runs for it. That breaks
   `close_to`'s own contract ("pending attributes survive if their container does").
   "::: x⏎a⏎⏎{.k}⏎:::⏎next" gives `next` the class `k`, with no diagnostic; djot.js does not. The paragraph's span is
   then 9..22, overlapping the div's 0..17. A comment before the closing fence moves out of the div in the same way.
   37 of the 285 round-trip failures match this pattern.

5. **Attributes on a reference definition don't reach the link.** `rescribe/read.rs`, `with_target`: only `title` is
   copied. The syntax reference says "Attributes on reference definitions get transferred to the link", and djot.js and
   pandoc transfer all of them. "{.cls k=v #id}⏎[a]: /x⏎⏎[z][a]" gives a link without class, id or `k`, and no warning.
   They survive only in the raw `djot` block, so every other output format loses them. The fixture
   `reference-attributes` tests only `title`. The doc comment on the function claims the full behavior.

6. **Generated heading ids can collide with ids on other elements.** `refs.rs`, `References::new` collects explicit ids
   from headings only. "{#A}⏎para⏎⏎# A" gives both the id `A`, so `[A][]` points at the paragraph; djot.js and pandoc
   give the heading `A-1`. Separately, ids are reserved ahead of time: "# A⏎⏎# A⏎⏎{#A}⏎# B" gives A-1, A-2, A, where
   djot.js and pandoc give A, A-1, A. That avoids a duplicate id but changes the ids others generate; it needs a stated
   decision.

7. **The IR writer drops things without a warning.** `rescribe/write.rs`:
   - `check_props` looks only at `style:*`, `layout:*`, colspan and rowspan. Any other property the writer doesn't use
     (`html:attr`, `rtf:para-props`, a `resource` id) disappears silently.
   - `emit` never looks at `doc.resources`, so embedded images are lost silently.
   - A line break or several paragraphs in a table cell become a space, silently.
   - A term with several `definition_desc` nodes is merged into one definition, silently.

8. **An empty inline container is written as literal text.** `writer.rs`, `open_delimited`: an empty `strong` becomes
   `{**}`, which parses as the text "{**}" (parse side run, write side read). An IR from HTML `<b></b>` triggers it.

9. **`needs_braces` in `emit.rs` disagrees with the parser about blanks.** It uses `char::is_whitespace` and counts a
   leading hard break as blank; the parser only counts space, tab and line end. "_<U+00A0>a_" and "*\⏎x*" gain braces, so
   `braced` changes on the round trip and `emit` differs from `Writer`. The U+00A0 case is in the r3 report and still
   there.

10. Smaller round-trip changes:
    - A classless div in a list inside a div of equal length ("::::⏎    + - ::::") has the outer `colons` changed.
    - In a tight item, a quote ending in a paragraph or attribute line and followed by a code block or table gets a
      blank line, which makes the list loose.

## B. Points where djot.js, pandoc and the spec differ

`lib.rs` says the crate follows djot.js where the reference leaves something open. That isn't true of 1, 3, 4, 5 and 6
below, and none of 1 to 5 has a fixture or a comment recording the choice.

1. **A heading line of another level after a heading: reconsider.** "## Heading⏎### Next level" becomes one h2 containing
   the text "### Next level". The djot.js suite has this exact case (`headings.test:67`) with two headings, and pandoc
   agrees. The reference says a heading ends at a blank line, but also that continuation lines may carry "the same number
   of `#`", which gives no license for a different number. Both implementations agree, so consecutive headings without a
   blank line lose their structure only here.
2. **Other blocks directly after a heading** ("# T⏎- item"): text of the heading here. The reference says so and pandoc
   agrees; djot.js starts a list. Sound.
3. **`| --- |` with spaces is a separator**: pandoc agrees; djot.js has a test saying it is not (`tables.test:111`). The
   reference doesn't mention spaces. Defensible, and the more useful reading, but it contradicts the stated rule.
4. **Second caption** ("^ cap1", blank line, "^ cap2"): kept as a paragraph; djot.js and pandoc let the last one win.
   Keeping it loses nothing. Sound.
5. **Unindented `{%⏎text⏎%}`**: read as an inline comment, leaving a paragraph that holds only the comment. The djot.js
   suite wants literal text (`attributes.test:253`), and pandoc also shows it as text. The reference does allow inline
   comments to span lines. Either is defensible; the source is preserved.
6. **`mild. weather` is not a roman numeral list**: djot.js makes it item 1449; pandoc and common sense don't. Sound, and
   it has a fixture.
7. **Unindented second line of a caption** ends the caption: djot.js and pandoc continue it (`tables.test:35`), but the
   reference requires indentation explicitly. Sound; no fixture.
8. Nested brackets (`[foo [bar] baz](u)`), `^[^n]`, trailing blanks after a reference definition, and `^ x` without a
   table: djot.js misreads or drops these. The crate matches the reference, and pandoc on the brackets. Sound.

## C. Fixtures

- None of the changed `expected.json` files bends to the parser. The old inputs of `definition-list`, `math`,
  `math-display`, `math-in-blockquote`, `e2e-rich` and `table-caption` used syntax Djot doesn't have (`::`, a closing
  `$`, a caption above the table). The other changes add assertions.
- `table-alignment` lost its assertion on the cell text "Left"; put it back.
- `smart-punctuation/input.djot` was changed without need; the old input was valid.
- The new fixtures assert meaningful results and, apart from `list-invalid-roman`, match djot.js. Missing: a language with
  braces, a line break before a closing backtick, attributes at the end of a div, class or id on a reference definition,
  an id collision with a non-heading, and the choices B1 to B5 and B7.

## D. Structure

This is a real parser: a line-driven container stack and a one-pass inline tokenizer with typed opener stacks, shared by
the three reader APIs through a `Sink`. `parse()` does not build its tree from `Event` values. StreamingParser keeps only
the open leaf's lines. The `rescribe` module does no parsing or emitting of its own. No dead code or narrating comments
worth listing. The pre-commit hook runs rustfmt, which will reformat the one-line variants in `events.rs`.

## Verdict: commit after fixes

The design is sound and needs no rewrite. Fix A1 to A6 first: 1, 3 and 4 silently change documents, 2 loses content,
and 5 and 6 produce wrong links. A7 breaks the repository's rule on fidelity warnings and should go in the same pass.
B1 needs a decision, and the choices in B need fixtures and a corrected sentence in `lib.rs`.
