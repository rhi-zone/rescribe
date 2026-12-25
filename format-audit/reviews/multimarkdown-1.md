# multimarkdown-fmt review (with the markdown adapters)

Method: read the crate against pulldown-cmark 0.13.4's source and MultiMarkdown 6's own source and tests (fetched into
`mmd-ref/`: parser.y, lexer.re, scanners.re, mmd.c, tests). Neither the crate nor its tests were run; "becomes" and
"emits" mean traced by hand. Paths without a directory are in `crates/formats/multimarkdown-fmt/src/`.

## A. The questions asked

**Is the `unsafe` in events.rs sound? Yes.**
- The `Arc<str>` allocation doesn't move when the iterator does, and is never mutated or replaced.
- `text` is the last field, so it drops after `inner` and `recognizer`. The fields are private.
- Every event leaves through `next()`. In the `Changed` case that goes through `own_or_rebase`, which returns either a
  slice of the real input or an owned value; `into_owned` covers all variants.
- Nit: the comment at mask.rs:213 ("lets `EventIter` rely on every borrowed string having gone through `f`") describes
  a mechanism that is no longer what makes this safe.

**Can masking change what pulldown parses? Yes, through the colon (B4).** The escape stand-ins are fine for ordinary
text: all 24 are in pulldown's punctuation table, so flanking is the same, and lengths match.

**Can stand-ins leak? Yes, in two places (B5, B6).** Document strings are otherwise all restored.

## B. Parser and writer, most severe first

1. **Escaped or entity-encoded syntax is still taken as syntax** (mask.rs:17 `ESCAPED`, recognize.rs:338 `sigil`,
   :153 `tokenize`).
   - `[\#a]`, `[\?a]`, `[\>a]`, `[\%a]`: only `[ ] ^ ~ :` are masked, so pulldown's text `[#a]` becomes a citation.
     `[p][\#a]` likewise. MMD lexes `\#` as an escaped character.
   - `&#91;a&#93;` becomes a cross-reference and `x&#94;2` a superscript, because the resolved entity is in the text.
     The writer then emits `[a]`. The test at writer.rs `round_trips` includes this input, but only checks stability.
   This is the problem mask.rs exists to solve, and it is only solved for five characters.

2. **`\\[ … \\]` math becomes a cross-reference** (recognize.rs:624). `\\[ e=mc^2 \\]` is MMD's documented display math.
   Here it is Text `\`, then CrossReference[` e=mc`, superscript, ` \`]. lib.rs:36-38 says unsupported syntax is "kept as
   text", which is also untrue for:
   - `{~~old~>new~~}`: strikethrough of `old~>new`.
   - a `[caption]` line after a table: an extra body row holding a cross-reference.
   - `| a ||` (a cell spanning two columns): an extra empty cell, so the span is lost.
   None gives a diagnostic. CLAUDE.md wants each modeled, preserved raw, or reported.

3. **Metadata is rejected if a value continues on an unindented line** (metadata.rs:77-79). `foo: bar\nfoo bar\n` is in
   MMD's own tests/Metadata.text, and parser.y:330 (`meta_line ::= LINE_FALLBACK`) accepts any line. Here one such line
   turns the whole block into a paragraph, title and author included. The test `not_metadata` asserts this for
   `"Note: this\nis prose\n"`, which MMD reads as metadata. Also rejected: `.` in keys (scanners.re:194), and a leading
   `---` that is not closed (parser.y:326).

4. **Masking the colon stops emphasis right after it** (mask.rs:114). The stand-in is a control character, which is
   neither space nor punctuation. In `[#a]:_Title_ x` the `_` can no longer open, so the underscores stay as text; pandoc
   confirms that CommonMark opens emphasis there. `[#a]:*"T"*` fails the same way. The comment on `STAND_INS` gives the
   reason for using punctuation, but the colon doesn't follow it.
   A control character also breaks an autolink: `[#<http://x]:y>`.

5. **Stand-ins leak into diagnostics** (parse.rs:47). Only the span is adjusted. `[a\]b]: /1` followed by `[a\]b]: /2`
   reports "ignored: [a<U+070C>b] is already defined", which rescribe.rs passes on as a fidelity warning.

6. **An entity can produce a stand-in** (mask.rs `mask`, `restore`). "Characters the document doesn't contain" is checked
   on the source, not on resolved entities. In a document that also has an escape, `&#x70d;` comes out as `[`; with a
   masked colon, `&#1;` comes out as `:`. Rare, but it is silent corruption.

7. **If fewer than five stand-ins are free, escapes are silently ignored** (mask.rs:106). `\[a\]` is then a
   cross-reference, with no diagnostic. Very unlikely in practice.

8. **Definitions hold one paragraph only.** parser.y:196-203 gives citation and glossary definitions a `tail` of indented
   chunks. Here `[#a]: x\n\n    more\n` is a definition followed by a code block.

9. **Inline footnotes `[^some text]` stay text**, and lib.rs's list of unsupported syntax doesn't mention them. A script
   at the start of a paragraph (`^test`, in MMD's Superscript test) also stays text (recognize.rs:570, `i > from`).

1-2 and 4-7 share a cause: MMD syntax is recovered from text whose origin is gone. pulldown's offset iterator gives a
range for every piece of text, and an escaped or entity-made character starts a new piece. `commonmark-fmt` merges the
pieces. If it exposed where a character was escaped or came from an entity, the escape half of mask.rs could go, along
with 1, 5 (for escapes), 6 (for escapes) and 7. The colon would still need a stand-in, or a hook for definitions.

## C. Structure

10. **`parse()` builds the tree from `Event` values** (parse.rs:52-64, `walk` → `Recognizer` → `Builder`). CLAUDE.md rules
    this out ("No events, no intermediate representation"). It builds commonmark-fmt's whole tree, flattens it to
    events, and builds a second tree. emit.rs likewise walks the tree into the streaming writer; that direction isn't
    covered by the rule.

11. **The round-trip fuzz target can't compile** (`fuzz/fuzz_targets/multimarkdown_fmt_roundtrip.rs`). It uses
    `MmdBlock::CitationDefinition`, `CrossReference { target }`, `Emphasis` without `marker` and an optional locator,
    none of which exist now. It also refers to `crate::transform`.

12. **The subscript and superscript fixtures are checked in COVERAGE.md but skipped** by
    `crates/rescribe-fixtures/tests/run.rs:632-655`, whose comment says they are unsupported.

## D. The `rescribe` module

13. **Plain citations and cross-references vanish in every other format** (rescribe.rs `unless_plain`). `[Overview]`
    becomes `mmd:cross_reference` with only a `target` property and no children. A writer that doesn't know the node
    falls back to its children and finds none, so the word disappears from the sentence. `[p. 3][#Doe]` too. Always
    keeping the children fixes it. cross_reference is the worst case, as any bracketed word is one.
14. **Display math is `math_block`**, while rescribe-math defines `math_display` and most crates, including both readers
    here, use it. rescribe-write-markdown doesn't know `math_block`, and loses the formula.
15. **Superscripts with a space are written in a form that doesn't parse.** `<sup>a b</sup>` from HTML emits `^a b^`,
    which reads back as text (recognize.rs:285 resets the caret at a space). No warning.
16. **Generated footnote labels can collide.** The label is `fn{len+1}`, taken before the children are visited, so an
    unlabeled footnote inside another gets the same label. It isn't checked against labels already in the document.
17. **Silent loss when emitting:** all style, layout, class and id properties except a heading's id; several paragraphs
    in a table cell, joined by a soft break; blank lines in metadata values (metadata.rs:130);
    `md:front_matter` when there is also metadata.

No format parsing happens in the module.

## E. Fixtures

No existing `expected.json` changed. The 14 new ones assert something real and agree with MMD. Gaps that would have shown
the problems above: escapes of `# ? > %`, entities, `\\(` math, unindented metadata, captions, spanning cells.
`adv-empty-citation-label` says it parses as a citation, but asserts only a paragraph.

## F. Readers

- `rescribe-read-commonmark/src/lib.rs` and `rescribe-read-markdown/src/commonmark.rs` are the same ~570 lines: a diff
  shows only the header, imports and entry points. Every fix has to be made twice. One should call the other, or both
  should use a `rescribe` feature of commonmark-fmt, which is the architecture CLAUDE.md describes.
- They now preserve front matter, link definitions, link kinds and markers, and warn about YAML they can't hold. But
  no writer in crates/writers reads `md:front_matter`, `md:link_definitions` or `md:link_kind`, although the comment on
  `root_props` says they are kept "so that a Markdown writer can restore them".
- Still silent: null, non-string keys and tags nested inside a YAML list (`yaml_to_prop_value`), and empty lists.
- `rescribe-read-markdown/src/pulldown.rs` (868 lines, pulldown 0.12) is a legacy second backend used only by tests.

## G. What the writers in crates/writers lose

The author is right, and it is worse than described. None of the four is changed in this work. Their writer fixtures
cover only emphasis, heading, paragraph and strong, and markdown-strict has none.

**commonmark and gfm** (near copies)
- *Text of tight lists.* An item writes only its `paragraph` and `list` children. The readers put inlines directly in a
  tight item, so `- a` emits `- `. Code blocks, quotes and tables in items are dropped too.
- *Table header.* Only `table_row` children are written, and the readers wrap the header in `table_head`. gfm then makes
  the first body row the header. `table_body` and `table_foot` drop as well.
- *Inlines where a block is expected*: definition terms, captions, inlines directly in a div.
- *All math*, footnote references, and footnote labels (the note's text becomes an ordinary paragraph).
- `mmd:citation` and `mmd:cross_reference` without markup.
- Link and image titles, list start numbers, tightness, and list, emphasis, fence and heading markers.
- gfm: metadata, column alignment, colspan and rowspan.
- commonmark: strikeout and underline marks, table structure. Metadata is written as YAML front matter, which CommonMark
  itself reads as a thematic break and a heading.
- Subscript, superscript and span marks.
- *Nothing is escaped*: text, URLs, alt text, backticks in code, fences inside code blocks, pipes in gfm cells.
  `*a*` as text becomes emphasis.
- Structure: consecutive paragraphs in a quote become separate quotes. Raw HTML has no blank line after it, so an HTML
  block can swallow the next paragraph. Nested lists are indented 2, too little under `1.`.
  `"#".repeat(level as usize)` isn't clamped: level 7 is text, a negative level panics.
- Raw LaTeX and other raw formats are written as if they were Markdown.
- *Warnings*: gfm never gives any. commonmark warns only about list and map metadata.

**markdown-strict**
- *Every ordered list becomes a bullet list*: `emit_list_item` reads `ordered` from the item, not the list.
- Items that hold several inlines get four spaces between them: `a *b*` emits `- a     *b*`.
- Metadata, code block language, checkboxes, table structure (cell texts run together), strikeout, math, footnote
  references and labels, and definition list structure are lost. Titles are kept, but unescaped.
- Nothing is escaped except that code with a backtick gets a double fence. Raw formats as above.
- It has a `warnings` list that nothing is ever added to.

**markdown** (the best of the four; it escapes text and warns about unknown nodes)
- *Paragraphs in a loose item merge*: no blank line is written between them. Loose lists come out tight, because
  `newline()` does nothing after a newline.
- *Code blocks and quotes in items break out of the list*: only their first line is indented.
- Nested lists under `1.` are indented too little from the second item on, and become a separate list.
- The second paragraph of a footnote isn't indented, so it leaves the footnote.
- `table_foot`, captions, colspan and rowspan: dropped without a warning.
- For unknown nodes it warns, but writes only children, so a node whose text is a property loses it (`math_block`,
  `mmd:cross_reference`).
- Not escaped: URLs, titles, alt text, `$` (becomes math), `&amp;`, a single `~`, pipes in code in cells, fences inside
  code blocks, code with two backticks in a row, `---` or `===` after a soft break (becomes a heading), and `!` before a
  link (becomes an image).
- Silently rewritten: reference links and autolinks become inline links, link definitions are dropped, TOML front matter
  becomes YAML. Front matter strings use Rust's `{:?}`, whose `\u{…}` isn't valid YAML, and multi-line strings aren't
  quoted.
- Raw formats as above.

commonmark-fmt's own writer already handles nearly all of this correctly. Translating `Document` to its tree and calling
its emitter, as rescribe.rs does here, would replace all four; patching them would not be worth it.

## Verdict

**multimarkdown-fmt: commit after fixes.** Must fix: 1, 2 (at least no misparse, plus a diagnostic), 3, 4, 5, 11, 12, 13,
14. 10 breaks a written rule, so either it is changed or the user accepts it. The recognizer is a real one-pass matcher
over pulldown's output rather than line scanning, and the writer escapes properly, so no rewrite.

**Readers: commit as is**, with the duplication recorded.

**The four writers in crates/writers: rewrite** on commonmark-fmt's emitter, as separate work. They aren't part of this
change, so they don't block it.
