# man-fmt, second review

Paths are relative to `crates/formats/man-fmt/src/` unless they start with `fixtures/`. "Checked" means run: groff 1.24.2,
and the harness's existing `vtarget/release/probe-man` (built 21:53, after the last source change at 21:52) for parse and
emit. No cargo was run. The IR writer can't be fed directly that way, so points about it are from reading the code, except
where noted. Scripts and inputs are in `manrev2/`.

## Must change before commit

1. **The writer joins a heading to the macro after it** (new, from the fix for finding 6). `writer.rs:367`,
   `end_one_line_leaf`: a heading written as an argument leaves `line` at `Fresh`, so it takes the branch for a heading
   without text. No newline is written and `unfinished` is set. Checked:
   - `.SH Head\n.PP\nx` is emitted as `.SH Head.PP\nx`; groff prints the heading "Head.PP". The same happens with `.TP`,
     `.IP`, `.RS` and `.SS`. The macro is lost and its name becomes text.
   - Before text, `\fR` is appended: harmless in `.SH Head\fR`, but `.SS "x  y"\nfoo` gives `.SS "x  y"\fR`, which reads
     back as `x  y"`, and `.SH A \" c` gives the comment `c\fR`.
   - From the IR nearly every document is hit, since paragraphs are written as `.PP`. The harness shows it:
     `out-r6/man/man-ir.md` has "shapes not held even for plain text: heading"; `out-r3` had "none".

   No test catches it. In `SAMPLES` a heading with an argument is never followed by a block macro, and
   `fixtures/writers/man/heading` has nothing after the heading. Add both. The harness's round-trip count is also 0,
   so its inputs don't cover this either.

2. **The crate's own test suite fails.** `tests::truncated_samples_round_trip` (`out-r6/man/test.log`: 26 pass, 1 fails).
   It is a real fault, from the fix for finding 5: `release_traps` (`parse.rs:1276`) puts an unused `.B` inside the display
   or inset that is open. `.nf\na\n.I` is emitted as `.nf\na\n.I\n.fi`, and there the `.fi` no longer releases it, so it
   lands outside on the next read. Checked also for `.B\n.RS`, `.B\n.nf`, and in mid-page for `.B\n.nf\n.SY x`. Nothing
   printed is lost, only the tree differs. The test stops at its first failure; I ran all prefixes of all samples, and this
   is the only cause of tree differences among them. One prefix, `.UR u\nx\n.UE \` at the end of input, makes the
   streaming writer differ from `emit` (`.UE ""` against `.UE`): an empty trailing part is sent as events
   (`parse.rs:1791`), but the tree can't hold one. Tiny, but worth fixing along with it.

3. **A horizontal rule gains a `.sp` on every man -> IR -> man pass** (new, with the changed fixture). The writer puts a
   `VerticalSpace` before each rule (`rescribe.rs:891`), and the reader returns `.sp` as a `raw_block` of its own (`:255`;
   checked). So `.sp` + rule comes back as `.sp`, `.sp`, rule, then three, and so on. A page whose rule has no space
   gets one. Write it only if the block before isn't already a `.sp`, and mark rules read without one. No test.

4. **IR content and properties dropped without a warning** (`rescribe.rs`, writer; by reading):
   - `:1024`: a link to `man:ls(1)` in a heading or tag becomes plain text. Other links there warn. `.TP\n.MR ls 1` is
     ordinary input, so man -> IR -> man loses the reference (this is finding 8 again).
   - A comment after text in a heading: `Inline::Comment` is written with `own_line: true` (`:1116`), and `writer.rs:958`
     skips it in an argument. `.SH A \" c` loses `c`.
   - Never looked at: `title` of links, `id`, `classes`, `style:*` (alignment, color, size), `list_style`, properties of a
     `span` or `div` without `man:macro`, metadata other than the five `.TH` fields (e.g. `author`), and `resources`.
     Only `language` on code blocks warns.

## Should change

5. **A blank line in a link still ends it** (same cause as finding 6, not covered by its fix). `blank_line`
   (`parse.rs:990`) closes the leaf and with it the link. `.UR u\n\nx\n.UE\ny` prints `x y` in groff. Here the link is
   empty, so its URL counts as its text: the emitted page prints `u`, then `x y` (checked). `.MT` and `.TP\n.UR` do the
   same. The only diagnostic is a misleading "end of a link that wasn't started".

6. **`\fP` after a paragraph or heading macro** (rest of finding 12). `reset_font` (`parse.rs:658`) also resets the
   previous font. In groff `\fBone\n.PP\ntwo \fPthree` has `three` in bold, and so has `.SH` (checked); here it is roman.
   `.TP` and tagged `.IP` do come out roman in groff, so the two groups need separating.

7. **The rule is too long.** `\l'\n(.lu'` ignores the indentation: under `.SH` it runs 5n past the right margin and groff
   warns by default, "cannot adjust line; overset by 5n" (checked); in an inset, 12n. `\l'\n(.lu-\n(.iu'` fits (checked).
   The parser would have to know that form too. The fixture's "as long as the text" is wrong as it stands.

8. **Tag and display on separate lines.** `.nf\na\n.IP foo 4\nbar` prints `foo bar` on one line; the output has `.nf`
   after `.IP`, which breaks the line after the tag (checked). Only layout, but new with the fix for finding 7.

## The first review's findings

| Finding | Cause fixed | Caught if it returns |
|---|---|---|
| 1 `. .` | yes, also named ends and trailing comments (checked) | yes, `definition-end-spaced` and unit tests |
| 2 nested escapes | yes, and bounded (checked) | yes, `nested-escape`, unit and cost tests |
| 3 `\Z`, `\o`, `\b` | yes; a font change inside is only in the source | yes for `\Z` and `\o`; `\b` has no test |
| 4 tbl hint, `.TH` position | yes | yes, fixture and `a_page_keeps_its_structure` |
| 5 `.SM` before `.B` | yes, 13 combinations match groff; but see 2 | yes |
| 6 blank line after `.SH`, `.TP` | yes in the parser; broke the writer, see 1, and links, see 5 | parser yes, writer no |
| 7 macros in `.nf` | yes; see 8 for layout | yes, two fixtures and a unit test |
| 8 `.SM`, `.SB`, `.SY`, `.MR` | yes, except `.MR` in a tag or heading, see 4 | yes, except that |
| 9 diagnostics | yes, in rescribe and `StreamingParser` | yes, both |
| 10 `'` | yes (checked); `'nf` and `'fi` are reported | yes |
| 11 `\E` | yes (checked) | yes |
| 12 fonts around blocks | `.RS`, `.EX` and `.B x` yes (checked); `.PP`, `.SH` no, see 6 | yes for the fixed part |
| accents, `radicalex` | yes | yes; `sqrtex` has no test |
| missing requests | yes: none of groff's is missing, and the added ones I tried exist (checked) | no test |
| `RULE` spelled `\n[.l]` | yes | yes |
| `parse()` built from events | yes, `TreeBuilder` implements `Sink` directly | n/a |
| quadratic `push_text` | yes, `Out` appends to one string | no test |

**Rejecting the accent name `"` is right.** `composite.tmac` defines it, but groff can't reach it: `\[a "]` gives "missing
']'", and `\[a ""]` and `\[a \[dq]]` give "invalid component" (checked).

## Changed fixtures in fixtures/writers/man

`blockquote` (`.RS`/`.RE`), `heading` (level 2 is `.SS`, case kept) and `link` (`.UR`/`.UE`) are right, and groff prints
them as described. `horizontal-rule`: see 3 and 7. `heading` is too weak to notice 1.

## Looked for and not found

- Growth with nesting: the harness reports nothing slow, and its IR nesting run is clean. By reading, escape nesting is
  capped at 16, unterminated escapes at 64 a line, `.RS` at 100, and at most four font macros can wait.
- Rowspans: the crate has no tables of its own. `.TS` is kept verbatim; an IR table becomes paragraphs with a major
  warning per node, so there are no cells to shift.

## Verdict

**Not ready: commit after 1 to 4.** 1 corrupts most pages it writes and 2 is a failing test. 3 and 4 are losslessness
faults of the kind CLAUDE.md rules out. All four are local. 5 to 8 can follow.
