# muse-fmt review

Method: read all of src/, the fixtures, `muse.texi`, `muse-publish.el`, `muse-regexps.el` (Emacs Muse) and
`manual.muse`, `Document.pm`, `Output.pm`, `Element.pm` (Text::Amuse, "T::A"). No crate code was run. Outcomes for the
crate are traced by hand; pandoc was run where it is quoted. Paths are relative to `crates/formats/muse-fmt/src/`.

## Must fix

1. **An anchor on the line below a heading becomes heading text.** `machine.rs:776` appends the line to the open heading
   and `machine.rs:1168` parses headings with `anchors = false`. The T::A manual has this very example (manual.muse:1508):
   `*** Next section with an anchor` / `#nextsection`. We give a heading reading "Next section with an anchor
   #nextsection", no anchor, and a dangling `[[#nextsection]]`, without a diagnostic. T::A moves the anchor to the
   heading, the Emacs rule (2700) makes an anchor of any such line, and pandoc yields a span with that id.

2. **Item numbers are thrown away and rewritten.** `continues` (`machine.rs:986`) accepts any number of the same style,
   and the writer counts up from the first. ` b. one` / ` d. two` is written back as `b.`, `c.`; ` 1. x` / ` 5. y` as 1, 2.
   No diagnostic. `ast.rs:107` justifies it with "Muse ignores those of later items", which is true of Emacs Muse only.
   The T::A manual ("List continuation") says "Indexes provided are so respected, unless they are the number 1", with
   ` b.` / ` d.` as its example, and `_list_element_is_a_progression` starts a new list there. lib.rs doesn't mention it.

3. **`<literal style="latex" exact="t">` isn't recognized.** The Emacs manual documents it (muse.texi:1022).
   `only_attr("style")` fails on the second attribute (`machine.rs:675`, and `scan.rs` `Closers::raw` inline), so both tags
   become text, and the raw LaTeX between them is parsed as Muse: `*x*` turns italic, blank lines split it. No diagnostic.
   pandoc reads a raw block.

4. **parse() builds its tree from `MuseEvent`.** `Sink::event(MuseEvent, Span)` (`machine.rs:26`) is the only interface,
   `TreeBuilder` matches on events (`parse.rs:209`), and each open frame stores an owned `MuseEvent<'static>`
   (`parse.rs:39`) with an `unreachable!` for mismatches. CLAUDE.md forbids a common primitive type, and WAVE2.md asked for
   a sink with a method per construct. `BatchParser` shares the builder.

5. **The `rescribe` writer drops properties without a warning** (`rescribe/write.rs`):
   - `div` (375): only id, classes and html:style are collected. `<div title="x">` is read as `html:title` (`read.rs:156`)
     and the whole div then vanishes on writing. This is Muse -> IR -> Muse. With `dir` or `lang`, the id, class and style
     are lost, as those arms ignore `attrs`.
   - `style:align` on a paragraph (244) is ignored, though Muse has `<center>` and `<right>`. rtf-fmt's reader sets it.
   - `style:align` on table cells (553) is ignored unless `muse:alignment` is present, though Muse has alignment rows.
   - `span` (763): with only style properties (color, size, font) it dissolves silently (796); with both a language and a
     class, the class is lost.
   - A heading id from another format is dropped by choice (264-266), with no warning. Image titles likewise (740).
   - Inline raw, math and ruby content containing its own closing tag (or `|` in a ruby base) gets no warning; only
     blocks are checked (356).

## Which reference is followed

6. **lib.rs lists five differences and presents them as the list; the code decides many more without saying so.**
   | Input | Emacs Muse | Text::Amuse | Crate |
   |---|---|---|---|
   | `<ruby>` | runs Ruby code | annotation | annotation; without a `\|`, text and no diagnostic |
   | later list numbers | ignored | respected | ignored (finding 2) |
   | `#title T` then `Body` on the next line | body text | continues the value | T::A |
   | one-column indentation | quote | paragraph | T::A |
   | table bars | need spaces around them, no indentation | need indentation or a leading bar, no spaces | Emacs |
   | anchor names | any non-blank text | letters, digits, `-` | T::A; `#a_1 x` is text |
   | `<quote>a</quote>` on one line | a quote | tags need their own line | T::A, no diagnostic |
   | `x</example>` | closes | needs its own line | Emacs |
   | `#disable-tables t` | turns tables off | n/a | ignored |
   Each is defensible except finding 2, but the list in lib.rs needs to be complete, and COVERAGE.md refers readers to it.

7. **Two rules follow neither reference.**
   - A far-indented letter or Roman marker starts a list. `                    A. Smith` (20 columns, the signature the
     T::A manual recommends right alignment for) becomes an ordered list holding "Smith" (`machine.rs:714-728`). T::A
     refuses a first item indented this far (`_list_element_can_be_first`), giving right-aligned text; Emacs Muse only
     has numeric markers, giving a centered paragraph. pandoc makes the same mistake as the crate.
   - Two blank lines end a list (`machine.rs:987`, `618`). The comment cites pandoc's writer. T::A's list code skips blank
     lines, and its manual says to break a list with `<br>` or a comment. I found no such rule in the Emacs manual;
     `muse.el`, which holds `muse-forward-list-item`, isn't in the scratchpad, so the Emacs side is unconfirmed. Keeping
     it may be right for round trips, but lib.rs should say it is pandoc's rule.

8. **Evaluated tags aren't "kept as text" as lib.rs says.** `inline.rs` `tag` skips only the opening tag, and the content is
   parsed: in `<lisp>(* 2 *b*)</lisp>` the `*b*` becomes italic, and multi-line code is split into lists, headings and
   comments (`; x` in Lisp). The fixture uses `(+ 1 1)`, which can't show it.

9. **T::A's column-width row is read as data.** `| --- 30 --- | --- 70 --- |` (`Output.pm`, `_table_row_specification`)
   becomes a body row, since `column_align` (`scan.rs:421`) doesn't know it. It is in the source, not the manual.

## Fixtures

- The replaced markup holds up. Neither manual, nor either parser's source, defines `<anchor name>`, `~~x~~` as
  strikethrough, `^x^` or `;;`. `~~` is a no-break space in both, and both require a space (or nothing) after `;`.
  anchor, comment and superscript-subscript keep the old markup as a negative case; strikethrough doesn't, but `nbsp`
  covers `~~`.
- The other changed expectations are corrections, not bent to the parser: two-column indentation is a quote in both
  manuals, and lists and definition lists inside `<quote>` were previously asserted to be plain paragraphs.
- `code-block` now asserts a blockquote, so its name misleads.
- Missing: findings 1, 2, 3 and 7, and an evaluated tag whose content has markup in it.

## Minor

- `#desc a` with `#description b`: both map to `description` (`read.rs:24`), one is lost, and the repeated-directive
  warning compares the original names (`read.rs:34`), so it doesn't fire.
- `tests.rs:46` has a line reading "* not a heading", which the parser does read as a heading.

## What is sound

One line-fed block machine with a container stack and one inline pass with a delimiter stack; no re-parsing. All reader
APIs drive the same machine. StreamingParser keeps only the unfinished leaf, events() advances a line at a time, and the
writer flushes per block. The `rescribe` module does no parsing or emitting. The `==` escaping bug is already in
out-r3/muse/muse-ir.md.

## Verdict: commit after fixes

The parser's design is right, so no rewrite. Fix 1-5 first: 1 and 2 break the T::A manual's own examples, 3 breaks a
documented Emacs tag, and 4 and 5 break CLAUDE.md rules. 6-9 need a complete list in lib.rs and small parser changes.
