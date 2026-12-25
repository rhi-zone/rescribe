# fountain-fmt, second review

Paths are relative to `crates/formats/fountain-fmt/` unless they start with `fixtures/`, `crates/` or `docs/`. Everything
comes from reading; I ran nothing. "The page" is fountain.io/syntax (`dl-fountain/s.html`); the implementations are the
copies in `rv-fountain/`. `out-r6/fountain/` (made after the last edit) shows the crate's own tests and the harness clean.
I found no log of the `rescribe-fixtures` tests with the new fixtures.

## Must change before commit

1. **Metadata can end up as text in the screenplay** (new, from the fix for finding 3). `src/rescribe.rs`, `title_page`.
   All metadata is now written as title page fields, also when no key is one that identifies a title page. The result then
   isn't a title page, and the fields are action. `lang: en` plus a paragraph `Hello.` gives `lang: en\n\nHello.\n`, which
   reads back as two actions. odf-fmt sets `language`, `page-width` and `margin-*`
   (`crates/formats/odf-fmt/src/rescribe/read.rs:59-86`), so an ODT without title, author and date starts its script with
   lines like `margin-top: 2cm`. There is a warning, but the output is still wrong.
   `metadata_is_written_or_warned_about` checks only the warning, for a document without a body.
   Fix, either: write an empty `Title:` first, which the reader accepts as a title page (keeps the data, adds an empty
   title on the way back); or leave the fields out and warn (loses them). Test it with a body paragraph.

2. **The rule for forced scene headings is neither documented nor tested.** See "Forced scene headings" below. Whichever
   way it goes, `BlockKind::SceneHeading` should state the rule for both kinds of heading (the empty line below is only
   mentioned on the private `Cue` in `src/block.rs`), and a fixture should have `.X` with text directly below.
   At present no test would notice a change: the only `.x` + text cases are round trips, which pass either way.

## The first review's findings

| # | Cause fixed? | Would a test or fixture catch it? |
|---|---|---|
| 1 heading with text below | Yes: `Cue` waits for the next line; `reads_as_other` in the writer matches | Yes: `scene_heading_needs_an_empty_line_below`, `adv-scene-text-below` |
| 2 headings that read back as action | Yes: `Converter::scene` writes a section instead | Yes: `level_two_headings_stay_headings`, writer fixture `heading-emphasis`. The warning for a typed `scene_heading` has no test |
| 3 silent metadata and property loss | Yes, but see 1 above | Yes: `metadata_is_written_or_warned_about`, `properties_are_written_or_warned_about` |
| 4 streaming holds a paragraph | Yes, in parser and writer: line by line, at most one line waits. Opening lines that may be a title page also wait, which the format forces | Yes: `streaming_parser_delivers_lines_of_an_unfinished_block`, `writer_releases_lines_of_an_unfinished_block` |
| 5 lexical rules four times | Yes: `LineScan` finds escapes, notes and boneyards once; the rest reads `Line::marks` | Not testable as such |
| 6 notes after elements | Yes: scene number, `^`, `<` and `TO:` | Yes: `notes_may_follow_a_closer`, `notes-after-elements` |
| 7 intraword underscores | Kept on purpose, documented in `src/inline.rs`. That module is private, so users of the crate don't see it | No: only round trips contain one |
| 8 empty lines before the title page | Yes | Yes: `empty_lines_may_precede_the_title_page`, `rare-title-after-empty-lines` |
| 9 title page without a known key | Documented on `TitleField`, as asked | The `rescribe` warning is tested |
| 10 diagnostics only from `parse()` | Documented on `events`, `EventIter` and `StreamingParser`, as asked | Documentation only |
| 11 markers after a boneyard in dialogue | Yes | Yes: `markers_after_a_boneyard_work_in_dialogue`, `boneyard-before-dialogue-marker` |
| 12 lyric membership in four places | Yes: `DialogueGroup` decides for events, writer and `rescribe`. The parser's `in_dialogue` remains, as line state | Yes, indirectly: `readers_agree` and the round trips |
| Fixtures | The missing ones exist, and the three weak ones now assert content | - |

## Forced scene headings

Here `.X` with text directly below is a scene heading followed by action. The author's statement is right for the three
implementations: Obj-C turns the heading back into action (`fast.m:466-469`, without checking whether it was forced, and
the period is lost), and fountain-js and screenplain accept only one-line paragraphs. betterfountain, the fourth, needs no
empty line for any heading.

The page doesn't settle it. For the present behavior: "Anything can be a Scene Heading, just start it with a period", and a
period plus an alphanumeric "will force a Scene Heading". Against: "A Scene Heading is any line that has a blank line
following it". All its examples of forced headings have the empty line.

- Keep: a marker always means what it says, as `>` and `@` do here. Cost: the same file reads differently in those three
  tools, and an action paragraph such as `.45 rounds everywhere.\nHe kneels.` becomes a heading without its period.
- Require the line: agrees with the three. Cost: a heading that the writer marked explicitly becomes action, and the
  writer has to add an empty line below forced headings.

My judgment: the present behavior is a legitimate reading and no reason to hold the commit, provided it is documented and
tested (2 above). It is a choice for the user, since it departs from the format authors' own parser.

## `composition` or `integration`

`integration` is right. The table of category meanings in `fixtures/spec.md` lists happy, integration, e2e, rare,
adversarial and pathological; "Composition (integration)" is only a section title in its COVERAGE.md template, which
fountain's COVERAGE.md follows. Nothing in the harness depends on the value.
Outside this crate: 36 fixtures in creole, man, muse, odt, pod, twiki and vimwiki still say `composition`, and the field
table in spec.md and the comment in `crates/rescribe-fixtures/src/lib.rs` name only three of the six values.

## Minor

- `adv-scene-text-below` is legal Fountain, so by spec.md it is `rare`, not `adversarial`.
- The module comment in `src/batch.rs:3-6` has one overlong line.
- Outside the crate, now wrong: the comment on fountain in `crates/rescribe-fixtures/src/streaming_harness.rs:1520-1525` and
  the fountain row in `docs/format-audit.md:462` describe the old `events()` and `StreamingParser`.

## Checked and fine

- `Trailing` goes through AST, events, writer and `rescribe` consistently, and the closer is inserted before it.
- Offsets in `rebase`, including marks and a waiting cue; no repeated scanning of unclosed notes or boneyards.
- A heading directly above a section, synopsis, note, page break or boneyard stays a heading, as in Obj-C.
- `CUT TO: [[n]]` followed by a space is still action, which fits the page's opt-out.
- I traced `notes-after-elements`, `adv-scene-text-below`, `scene-heading-prefixes`, `boneyard-before-dialogue-marker` and
  `rare-title-after-empty-lines` through the code; the expected output matches both the code and the page.
- The `rescribe` module uses the core's predicates and doesn't parse or emit.

## Verdict

Commit after 1 and 2, both small. The causes of the first review's findings are fixed, and the structure is sound.
