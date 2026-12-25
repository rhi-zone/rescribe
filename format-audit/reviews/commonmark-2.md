# commonmark-fmt, second review

Method: read the changed crate against pulldown-cmark 0.13.4's source and traced writer output by hand; the crate was
not run. "pandoc" means the source and the emitted text were compared with `pandoc -f commonmark`. Paths are in
`crates/formats/commonmark-fmt/src/`.

## Must change

1. **Letters are not protected between two adjacent spans, so markup is lost** (writer.rs:703-709 `start_span`,
   :735-739 `end_span`). First review's finding 1, half fixed: entities are only used where Text meets a delimiter.
   When a closing run meets an opening run of the same character, they merge, and the letter inside the span matters.
   - `*&#97;***(b)**` is Emphasis[a], Strong[(b)]. It emits `*a***(b)**`: pandoc reads Emphasis[a] and the text `**(b)**`.
   - `*(b)***&#97;**` emits `*(b)***a**`: the emphasis is lost. `**(a)**` before `*b*` loses the strong.
   All can be written, with the letter as an entity (as in the sources above) or with `_`, as `start_span` already does
   for two spans with the same delimiter. Adjacent spans like these are likely in documents converted from other formats.

2. **A span directly inside one with the same delimiter closes it** (same functions; `text`, :801).
   - `*&#120;*a**` is Emphasis[x, Emphasis[a]]. It emits `*x*a**`: Emphasis[x] and the text `a**`.
   - `**a*&#120;*` is Emphasis[Emphasis[a], x]. It emits `**a*x*`: the text `**a` and Emphasis[x].
   - `**&#120;**a****` (strong in strong) emits `**x**a****`, broken the same way.
   - Built trees only: Emphasis[Emphasis[a]] emits `**a**`, which is Strong; Strong[Emphasis[a]] emits `***a***`, which
     is Emphasis[Strong[a]]. `*_a_*` and `**_a_**` keep the structure.

3. **A repeated definition still changes the document** (source.rs:110 `ignored_defs`; emit.rs:15-16). pulldown-cmark
   drops the second definition of a label, so `link_defs` lacks it and nothing marks where it was. All of the first
   review's finding 3 comes back when the label is already defined:
   - `[r]: /1\n\np\n\n[r]: /2\n<b>\nx\n`: the last paragraph becomes an HTML block (pandoc agrees on both sides).
   - `[r]: /1\n\n- [r]: /2\n\n  b\n`: the loose list becomes tight.
   - `[r]: /1\n\n- > # a\n  [r]: /2\n  > # b\n`: the tight list becomes loose.
   The diagnostic says the definition was ignored, not that the structure will change. emit's "The parser makes no such
   documents" is false for these. Keeping repeats in the AST, marked as such, would fix this and remove a loss.

4. **A quote that ends in a definition takes in the next paragraph** (writer.rs:1137 `LinkDef`, :332). Finding 2 again:
   a definition can be continued lazily like a paragraph, but writing one leaves `open_paragraph` false.
   `- > [r]: /u\n  >\n  b\n` is a tight item with an empty quote, then b. It emits `- > [r]: /u\n  b`, and b moves into
   the quote (pandoc agrees; so does pulldown's refdef loop, firstpass.rs:369-400). Setting `open_paragraph` after a
   definition should fix it.

5. **`fixtures/commonmark/rare-tab-nested-list` expects the wrong tree.** It says two tabs make `code` a code block in the
   nested item. That item's content starts at column 6 and two tabs reach column 8, so `code` is indented by 2 and is a
   paragraph: pandoc says so, and so does pulldown's `scan_containers` (its parse.rs:1440). The `commonmark` fixture
   test should therefore fail as it stands; I didn't run it. Two tabs and two spaces give the intended block; the
   description needs to match.

## Needs a decision: `commonmark::item-number` (parse.rs:264)

It fires once for every list numbered `1. 1. 1.`, with Severity::Warning. The CommonMark, Markdown and MultiMarkdown readers turn diagnostics into fidelity
warnings and the CLI prints them, so an ordinary document gives, per list and without a location,
`warning: not kept: this item's number is 2, as numbers count up`. The loss is real (`1. 1. 1.` is emitted as
`1. 2. 3.`), so CLAUDE.md rules out saying nothing. Options:
- Keep the numbers in the AST and events, as is done for bullets, fences and break characters. Nothing is lost and the
  diagnostic goes. Cost: another field on items, and the writer must handle built documents that leave it out.
- Keep the diagnostic as Severity::Info. Cheap, but the numbering is still lost, and the readers map every severity to
  Minor, so they need a change too or the CLI output stays the same.
- Leave it. The cost is noise that can hide warnings about real losses.

Leading zeros are lost without a diagnostic either way: `01. a` parses to 1 and matches.

## Smaller

6. `- - > a\n    >\n  b\n`: the outer list is tight, but emits `- - > a\n\n  b`, which is loose (writer.rs:343 only
   handles a quote directly before the block, not one at the end of a nested list). Structure survives.
7. `- [a]: /1\n\n  [b]: /2\n`: read as loose, emitted without the blank line, so tight (writer.rs:339).
8. `[R&amp;D]` with that label defined: the label has the entity and the text doesn't, so `end_link` (writer.rs:999-1010)
   emits `[R&D][R&amp;D]`, and Shortcut or Collapsed becomes Full. The target is unchanged.
9. Definitions in a definition list move after it, as documented. `a\n:   [r]: /u\n    <b>\n    x\n` then has an HTML
   block for its paragraph, another exception to emit's claim.
10. fuzz/fuzz_targets/commonmark_roundtrip.rs now has markup characters in text, but puts an `x` between adjacent spans,
   never nests spans, and has no link definitions, so it can't find 1 to 4.

## First review's findings

| # | Cause fixed? | Would a test catch it? |
|---|---|---|
| 1 letters next to delimiters | For Text next to a span; not for span next to span or nested (1, 2) | Yes for the fixed part: unit tests, `rare-emphasis-after-entity` |
| 2 quote then paragraph or code | Yes for the reported inputs; not after a definition (4) or in a nested list (6) | Yes, unit tests |
| 3 definitions moved | Yes, unless the label is a repeat (3) or in a definition list (9) | Yes, all five inputs in `round_trips`, one fixture; no test repeats a label |
| 4 nested empty items | Yes, `split_bullets` | Yes, unit tests |
| 5 shortcut before image or autolink | Yes | Yes, unit test |
| 6 markers and spans after tabs | Yes, `marker_start` | Yes, unit tests for marker and span; the fixture is wrong (5) |
| 7 tightness after tabs | Yes, same function | Yes, unit test and `rare-tab-list-tightness` |
| 8 blank line in unclosed fence | Yes, `gap_start` | Yes, unit test and `rare-list-unclosed-fence` |
| 9 tightness and definitions | Yes | Yes, unit test |
| 10 setext read as ATX | Yes, by line count | Yes, unit test |
| 11 label whitespace | Yes | Yes, unit test |
| 12 item numbers | Reported, not kept; see the decision above | Yes, unit test |
| 13 fuzz text, tab fixtures, emit's promise | Fuzz partly (10); fixtures yes, but one is wrong (5); promise restated, but see below | n/a |

## Trees emit's docs call inexpressible (emit.rs:12-16)

- **Two code spans side by side**: correct. The closing and opening backticks always join into one run.
- **A loose list of one short item**, and **a paragraph starting with a line of only an HTML tag**: correct for a
  document without link definitions. With one, both can be written, by putting a repeat of it (`[r]: /2`) before the
  content. It adds nothing to the tree, only a diagnostic. That is also how the parser comes to make such trees (3).
- Missing, and more likely in converted documents: a paragraph starting with a block-level tag or a comment
  (`<div>x`, `<!-- a --> b`), which can't be written, and breaks in an ATX heading, which silently become spaces
  (writer.rs:898, :915). At levels 1 and 2 a setext heading would keep those.

## Checked and fine

- Definitions by span: `emit` and `events` use the same limits, so they place definitions alike. Definitions without a
  span, or with blocks that have none, go to the end. Stale spans after moving blocks only move the definition.
- Entities for a letter in Text before or after a delimiter run, including runs of several delimiters.
- The other eleven new fixtures agree with pandoc.

## Verdict

Commit after fixing 1 to 5 and deciding on the item-number diagnostic. The design holds; 1, 2 and 4 are local to
writer.rs, 3 needs repeats in the AST. 1 to 4 need their inputs in `round_trips`.
