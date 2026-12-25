# man-fmt review

Method: read all of `src/` and the fixture changes; ran samples through groff 1.24.2 (`groff -man -Tutf8 -ww`, from the
Nix store) and pandoc, and read groff's `an.tmac`. The groff side of each finding was observed. The crate itself was not
run (no cargo), so its behavior is derived from the code. groff's man pages are not installed, so the reference is the
implementation, not the text of groff_man(7) or groff(7).

Paths are relative to `crates/formats/man-fmt/src/`.

## Findings: wrong or lost content

1. **`. .` does not end a macro definition or `.ig`; the rest of the page is swallowed.** `parse.rs:1261` and `:1278`
   compare the line with the literal `..`. groff allows spaces after the control character. `.ig\nfoo\n. .\nbar` prints
   `bar` in groff; here everything to the end of input becomes one `Raw`, with an "unterminated" diagnostic. The same
   applies to a named end macro (`. XX`). It also makes the streaming parser hold the rest of the input.

2. **Nested escapes in a delimited argument end it early, and the remainder is printed as text.** `escape.rs:103` takes
   the first matching delimiter. `a\h'\w'foo'u'bar` is `a`, a space, `bar` in groff; here the escape is `\h'\w'`, and
   `foo'u'bar` becomes text. `\l'\w'foo'u'` and `.IP "\h'\w'xx'u'tag"` go the same way. No diagnostic. The delimiter scan
   must skip nested escapes.

3. **Text in `\Z'...'`, `\o'...'` and `\b'...'` disappears if it contains an escape.** `escape.rs:114` falls through to
   `Print("")`. `\Z'\fBfoo\fR'` and `\o'o\(aa'` print in groff; here `text` is empty, which the AST documents as "no
   Unicode equivalent". The source is kept, but there is no diagnostic.

4. **The first line of a page that uses tbl is broken by the IR round trip, without a warning.** `'\" t` tells man(1) to
   run tbl. The reader ignores `hint` (`rescribe.rs:199`) and the writer always sets `hint: false` (`:683`), so it comes
   out as `.\" t`. `header_index` is lost too (`:486`), so comments before `.TH` move after it. The `.TS` block is
   re-emitted verbatim, but nothing asks for tbl any more.

5. **`.SM` or `.B` before another font macro loses its effect.** groff's `an.tmac` recommends `.SM\n.B whatever`, and
   `.B\n.SM whatever` prints bold in groff. `control_line` releases the trap on any control line (`parse.rs:995`), so
   the first macro becomes `Raw` with the warning "font macro without text", and `whatever` is not bold in the second case.

6. **A blank line after `.SH` or `.TP` ends the heading or tag.** `parse.rs:962`. In groff the input trap waits for a line
   that produces output: in `.SH\n\nHead\nbody`, `Head` is the heading; in `.TP\n\ntag\nbody`, `tag` is the tag. Here the
   heading or term is empty and the text goes into the body.

7. **Text in macros inside `.nf` is dropped by the rescribe module.** `.nf\na\n.IP foo 4\nbar\n.fi` prints `foo` in groff.
   The parser keeps `.IP foo 4` as `Raw` (`parse.rs:1073`), and `plain_text` drops it from the code block
   (`rescribe.rs:253`) with a minor "request in a code block". `.sp` in a display loses its blank line the same way.

8. **`.SM`, `.SB`, `.SY` and `.MR` lose their meaning in the IR without a warning.** `.SM`/`.SB` are flattened to their
   arguments (`rescribe.rs:313`). `.SY` is read as `man:macro = "SY"` (`:147`), but the writer has no case for it (the
   match that ends with `"HP"`, `:631`) and writes `.PP`, with no `.YS`. `.MR` becomes italic text plus `(1)`. CLAUDE.md
   requires a property or a fidelity warning for each.

9. **rescribe discards every parser diagnostic** (`rescribe.rs:30`, `let (man, _)`), so unterminated blocks, undefined
   strings and unknown characters produce no fidelity warning. `StreamingParser` discards them as well (`batch.rs:106`).

## Findings: semantics that differ from groff

10. **`'` is treated like `.`.** `'br` and `'sp 2` do not break the line in groff (`a b`). `control_line` ignores which
    character it was, so they become `LineBreak` and `VerticalSpace` and are emitted as `.br` and `.sp 2`, which do.

11. **`\E` is not a backslash** (`escape.rs:52`). It is an escape character, so `\EfBbold` is bold in groff; here it
    prints `\fBbold`.

12. **Font state around blocks.** `.RS` and `.RE` don't reset the font in groff, but do here (`parse.rs:1464`, `:1479`):
    `\fBone\n.RS\ntwo` has `two` in bold. `.EX` does switch to roman and `.EE` restores the font, but `display_start`
    (`:1503`) does neither, so a bold font leaks into the example. After `.B x`, `\fP` selects bold in groff and roman
    here.

## Escape list and character table

- All 341 names in `glyph()` were rendered with `groff -Tutf8` and compared. No wrong entry. The only differences are
  presentational: `ff fi fl Fi Fl` give ligature code points where groff's terminal output has letters, `em` is drawn as
  two dashes, and `\[-]` is U+2212 outside the man macros, which remap it.
- Missing from it: `radicalex` and `sqrtex`, which groff prints. They get the "unknown special character" diagnostic.
- `composite()` (`escape.rs:250`) lacks the accent names `-`, `.` and `"` from `composite.tmac`: `\[a -]` is `ā` in groff
  and unknown here.
- Escape letters: `\E` (11) and the delimiter scan (2, 3) are the errors I found. `\s` parsing matched groff on `\s40`,
  `\s12` and `\s-12`; unknown letters print themselves, as in groff.
- `is_request` (`parse.rs:1799`): no invented names, but it lacks real requests, among them `box`, `boxa`, `close`,
  `defcolor`, `device`, `do`, `fchar`, `fspecial`, `nroff`, `open`, `output`, `pev`, `psbb`, `pso`, `rj`, `trf` and
  `unformat`, which are reported as "unknown macro". They are still kept. Its entries `EE`, `fi` and `nf` are dead: the
  caller matches those names first.

## Fixtures

- Ten `expected.json` files changed. None is bent to hide a parser fault.
- Heading levels (`heading`, `heading-ss`, `comp-multi-section`): 1 for `.SH` and 2 for `.SS` is right. pandoc gives the
  same, and `an.tmac` tags them `DEVTAG-SH 1` and `DEVTAG-SH 2`.
- `th-header`, `adv-too-many-args`: no heading from `.TH`; pandoc agrees. The added metadata assertions are stronger.
- `adv-unknown-macro`: now requires the call to be preserved, as CLAUDE.md does.
- `path-deep-rs-re`, `path-many-defs`: stricter than before.
- `example-block`, `indented-para`: moved from private node kinds to standard kinds plus `man:macro`. A representation
  choice; pandoc makes the second a block quote.
- `horizontal-rule`: **`input.man` was replaced as well.** The old one claimed `.sp` is a rule, which is wrong; `.sp` has
  its own fixture now. The new input is the one exact string the parser knows (`RULE`, `parse.rs`). `\l'\n[.l]u'` draws a
  full-width line in groff too, but is only an escape here.
- The new fixtures assert meaningful things. None covers findings 1 to 8, `.SM`, accents or conditionals. COVERAGE.md
  lists `.SM`, `.ft`, equations and conditionals as open.

## Structure and cost

- It is a real parser: one state machine that takes logical lines, an explicit block stack, and an escape reader that
  works in place. No re-parsing. The three reader APIs share it. No parsing or emitting of man source in the `rescribe`
  module, apart from building the string `.sp N` (`VerticalSpace`).
- `parse()` builds the tree by matching on `ManEvent`s sent to `TreeBuilder` (`events.rs:473`). BRIEF.md allows shared
  functions, but `docs/format-library-design.md` and CLAUDE.md say `parse()` goes through no events. For the owner to
  decide; it is not a correctness problem.
- Streaming memory: open constructs plus one line. The exception is documented: a `.TS`, `.de`, `.ig` or `\{` block is
  buffered whole, and to the end of the input if it isn't closed.
- `push_text` (`rescribe.rs:378`) copies the whole text node for every piece added, so a line with many escapes takes
  quadratic time.

## Verdict

Commit after fixes. The design is sound and the character table and fixtures hold up. Fix 1 to 8 first: 1 to 3, 5 and 6
misread real input, 4, 7 and 8 lose content or meaning in the IR. They are local changes, not a reason to rewrite. 9 to
12 and the table gaps are smaller and can follow.
