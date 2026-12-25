# rtf-fmt review

Reference: the official Microsoft RTF 1.9.1 specification (19 March 2008, 278 pages), from the link in [MS-OXRTFCP]
(`https://officeprotocoldoc.z19.web.core.windows.net/files/Archive_References/[MSFT-RTF].pdf`). It is saved as
`rtf-spec/ms.pdf`, with text in `rtf-spec/ms.txt`; "spec:N" below is a line of `ms.txt`. `rtf-spec/scopes.tsv` lists
the index words (Appendix B) that my script could read, with the scope `words.rs` gives them.

Method: read all of `src/` and the fixture diffs, compared `words.rs` with Appendix B by script, and ran pandoc on one
sample (finding 7). The crate was not run (no cargo), so its behavior is derived from the code.
Paths are relative to `crates/formats/rtf-fmt/src/`.

## Wrong or lost content

1. **Run type changes in ordinary Word files.** In `\loch \hich \dbch` and `\ltrch \rtlch`, the word that comes *last*
   says what the text is (spec:8036-8045, 11521). `Props::put` (`props.rs:100`, used by `begin` from `machine.rs:949`)
   replaces a repeated word at its old position. Word writes
   `\pard\plain…\loch\f31506\hich\af31506\dbch\af31505 {…\hich\af4\dbch\af31505\loch\f4 text}` (pandoc's
   `test/rtf/formatting.rtf`). The run comes out as `\loch\hich\af4\dbch\af31505`, so Latin text is now a double-byte
   run. `\ltrch a\rtlch b\ltrch c` gives `c` the same properties as `b`: its direction is lost. No diagnostic. `begin`
   has to move the entry to the end.

2. **East Asian font names and titles are destroyed.** `tables.rs:154-158` reads bytes it cannot decode as
   Windows-1252. `{\f1\fcharset134 \'cb\'ce\'cc\'e5;}` (SimSun's Chinese name) becomes the font name `ËÎÌå` and is
   written back as `\u203?\u206?…`, so RTF to RTF names a font that doesn't exist. `{\info{\title …}}` under
   `\ansicpg936` or `\ansicpg65001` becomes mojibake metadata. No diagnostic in either case.

3. **Undecoded double-byte text can change into other text.** Body text in code pages 932/936/949/950/1361 is kept as
   raw `\'hh`, which is only right under the same font *number*. Fonts are identified by name, though
   (`machine.rs:743`, `tables.rs:280`). With `\deff0{\fonttbl{\f0\fcharset0 SimSun;}{\f1\fcharset134 SimSun;}}`,
   `\f1\'c4\'e3` is written without `\f1`, and the next reader sees `Äã`. The font test in `parse.rs`
   (`font_charset_selects_code_page`) uses two fonts of one name and expects the font to vanish.

4. **Chinese, Japanese and Korean text written as `\'hh` never becomes text.** `codepage.rs:20-25` leaves out the
   tables because of their size. The bytes are kept and reported, but a document that uses them converts to nothing in
   every other format. Reports also stop at 1000 (`machine.rs:35`) without saying so. An encoding library would fix 2-4.

5. **Nested tables lose their paragraph properties.** `\nestcell` ends a paragraph (spec:5237-5240), but it is a mark
   inside one (`words.rs:107`, `machine.rs:977`). In
   `\pard\intbl\itap2\qr a\nestcell\pard\intbl\itap2\ql b\nestcell{\*\nesttableprops…}\pard\intbl\itap1\cell`,
   everything is one paragraph with the properties of the last `\pard`. `\qr`, tab stops and `\itap2` are gone, so the
   output is no longer a nested table by `\itap`. The IR gets `a` and `b` in one paragraph. No diagnostic. The fixture
   `rare-table-nested` has `\itap2` in its input, and its expected output records the loss without saying so.

6. **Page borders are lost.** `\pgbrdrt` and its siblings take the same border words as paragraphs (spec:4260-4261). They
   match the `pg` prefix (`words.rs:126`) and don't set the border owner, so in
   `\pgbrdrt\brdrs\brdrw15\pard x\par` the prolog keeps a bare `\pgbrdrt`; `\brdrs\brdrw15` goes to the paragraph and
   the next `\pard` deletes it. Without a `\pard` the paragraph gets them. No diagnostic.

7. **Notes inherit the formatting at their anchor.** The spec says footnote groups don't (spec:386-392).
   `push_flow` (`machine.rs:1529`) resets paragraph properties but not character properties:
   `{\b T{\footnote \pard note}}` gives a bold note. Pandoc gives a plain one. The writer puts `\plain` into every note
   because it assumes this inheritance.

8. **Groups around unknown words dissolve.** `Scope::Unknown` (`machine.rs:983`) keeps the word but not its braces, so
   `{\foo a} b` is written as `\foo a b`, and `\foo` now applies to `b`. This reaches constructs the spec defines:
   `{\shpgrp…}`, which can stand for `{\shp…}` (spec:9413), and the absolute tab `{\ptabldot\pindtabqr}` (spec:4659).
   The only diagnostic is "unknown control word", at Info level.

9. **`\notabind` is lost.** It is a document property (spec:2755) but is listed as a paragraph property
   (`words.rs:91`), so the first `\pard` deletes it.

10. **Code pages differ from the spec.** `codepage.rs:59-78`:
    - `\fcharset0` is 1252 (spec:987). Here it means the document's code page, so `\'e9` in such a font under
      `\ansicpg1251` is read as Cyrillic.
    - `\fcharset2` (Symbol) is code page 42. Here Wingdings `\'fc`, a check mark, becomes the text `ü`.
    - The Mac charsets 78-89 are missing and fall back silently, as does an unsupported `\cpgN`.
    - 708-720, 819, 852, 860-866, the 100xx pages except 10000, and 57002-57011 have no table. `\ansicpg` reports that.
    - `document_codepage` (`tables.rs:659`) ignores `\mac`, `\pc` and `\pca`, so titles there are decoded as 1252.
      Field instructions are always read as 1252 (`tables.rs:671`).

11. **Titles in `\upr` are missed.** `{\info{\upr{\title x}{\*\ud{\title y}}}}` is the form the spec gives for Unicode
    destinations (spec:755-763). `parse_info` (`tables.rs:629`) finds no title. The source stays in the prolog.

12. **Control words in `\uN` fallback are not counted.** The spec counts any control word or symbol as one character
    (spec:704-715). `skip_fallback` (`machine.rs:465`) stops at words that are not characters and applies them. This may be
    the safer reading, but nothing says it is deliberate.

## IR conversion: losses without a warning

13. **Writer** (`rescribe/write.rs`):
    - A footnote definition that nothing refers to disappears (`:242`). A second reference to the same label gets an
      empty note, because the first one removes the definition (`:446`).
    - Header rows become ordinary rows; `\trhdr` exists (spec:5387) (`:316`).
    - Link titles (`:414`), image sizes, unknown span properties (`:533`) and all metadata except four fields (`:53`)
      are ignored.
    - Backgrounds are written only as `\cb`, which Word for Windows has never supported; the spec gives
      `\chshdng0\chcbpatN` instead (spec:1226, 7516).
    - `picture_rtf` leaves out `\picw` and `\pich`, which the grammar requires (spec:8487).

14. **Reader** (`rescribe/read.rs`): merged cells (`\clmgf`, `\clvmgf`), header rows (`\trhdr`), `\highlight`,
    `\chcbpat` and `\page` have IR counterparts or cross-format meaning but stay in `rtf:` properties or raw nodes.
    `\deleted` text becomes ordinary text, so a conversion to another format brings deleted text back. None of these
    warns.

15. **Prefix tests on property strings.** `contains("\\brdrb")` (`read.rs:92`) also matches `\brdrbar` and `\brdrbtw`,
    which makes an empty paragraph a rule. `contains("\\li")` (`write.rs:623`, `sem_writer.rs:53`) also matches `\lin`
    and `\lisb`, so the indent is left out.

## Code

16. `incremental.rs` (424 lines) is not in `lib.rs` and imports functions `parse.rs` no longer has. It is dead;
    deleting it needs the user's go-ahead.
17. The unit test `batch::tests::chunks_do_not_matter` fails in `out-r3/rtf/test.log`: the span of the
    `trailing-content` diagnostic depends on how the input is divided.
18. `words.rs` says it covers RTF 1.9.1, but body words from the spec are missing and reported as unknown: `\hresN`,
    `\tscfirstrow` and the other `\tsc…` words Word puts on table paragraphs, `\pnrstart` and most other `\pnr…` words,
    `\srauth`, `\srdate`, `\horzsect`. They are kept.
19. `rescribe.rs:19` and COVERAGE.md say the spec gives no unit for `\shpleft`. It does: twips (spec:9350). The value
    used is right.

## What holds up

- It is a real parser: one tokenizer and one state machine with an explicit group stack. `parse`, `events` and
  `StreamingParser` share it, and `parse` does not go through `Event`. Streaming holds a paragraph, a row or a captured
  group. RTF forces the first two: paragraph properties count at `\par`, and a row's definition may follow its cells
  (spec:5244).
- `\ucN` scoping, surrogate pairs, `\bin`, `\'hh` and `\` before a line end follow the spec. So do rows defined at
  their end or inherited from the row before.
- Tab stops with their alignment and leaders survive RTF to IR to RTF in ordinary paragraphs. The exceptions are
  finding 5 and properties set in a group that closes before `\par`, which is reported.
- No parsing or emitting of RTF bytes in the `rescribe` module.
- The five changed `expected.json` files are corrections, not bent to the parser. `adv-truncated` asserts nothing, as
  before.

## Unconfirmed

- Whether Word shows pictures without `\picw` and `\pich`, and how Word itself treats finding 12.

## Verdict: commit after fixes

The structure is sound and the fixes are local, so a rewrite isn't needed. Before the commit: 1, 2, 3, 5, 6, 7, 8 and 9,
which change or drop content silently, and the failing test (17). 10 and 13 should follow soon. Whether to take on an
encoding library for 4 is the user's decision; it would also settle 2 and 3.
