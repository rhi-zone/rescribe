# fountain review

References: fountain.io/syntax ("the page"). Where it is silent: FastFountainParser.m by the format's authors
("Obj-C"), jonnygreenwald/fountain-js, screenplain, and betterfountain's afterwriting parser. Copies are in
`rv-fountain/` in this scratchpad. Everything below comes from reading code; I ran none of it. Paths are relative to
`crates/formats/fountain-fmt/` unless they start with `fixtures/`.

## Must fix

1. **A line with text directly below it becomes a scene heading.** `src/block.rs:391-397`.
   Input `Int. monologue, he thinks.\nThen he sits.\n`, or `INT. HOUSE - DAY\nHe sits.\n`: scene heading, then action.
   The page: "A Scene Heading is any line that has a blank line following it, and either begins with INT or EXT or
   similar". Obj-C turns such a heading back into action (its comment: "Scene Heading must be surrounded by blank
   lines"), and fountain-js and screenplain accept only one-line paragraphs. betterfountain is the exception. The rule
   isn't mentioned in the crate or COVERAGE.md, and no fixture covers it. `Cue` already waits a line for transitions and
   can do the same here; `resolve_held` in the writer (`src/writer.rs:419`) must match. The three implementations also
   apply this to forced (`.`) headings; the page doesn't say whether forcing overrides it.

2. **Some scene headings are written as something that reads back as action.** `src/writer.rs:355-357`.
   If the text has no INT/EXT prefix, the writer inserts `.`. The reader takes `.` as a marker only before an
   alphanumeric (`src/scan.rs:326`, correct per the page). So a level-2 heading from another format whose content is bold
   gives `.**Foo**`, which reads back as action with the text `.Foo`; `"Foo"`, `(Foo)` and an empty heading do the same.
   Fountain has no spelling for these, so the `rescribe` module has to choose another element or warn. It does
   neither. Generated inputs can't show this, because the parser never produces such a heading.

3. **Metadata from other formats is dropped without a warning.** `src/rescribe.rs:269-332`.
   Without the `fountain:` prefix, only string `title`, `author` and `date` are written. `lang` and `keywords`
   (fb2-fmt sets both), any other key, and a non-string `title` or `author` vanish. `emit` returns only the warnings
   from body nodes. Fountain title pages accept any key, so most of these could be written instead.
   In the same module, a `span` that isn't a note is unwrapped with its properties (`:586`), and paragraph properties
   such as `style:align` are ignored (`:490`), also silently.

## Should fix

4. **Streaming holds a whole paragraph, which the format doesn't force.** `src/block.rs:337-339, 518-530`,
   `src/events.rs:344-345`, `src/writer.rs:304, 395`.
   Emphasis doesn't cross line breaks; only notes and boneyards do. Yet action and dialogue stay in the buffer until the
   block ends, and then all their inline pieces are collected in one `Vec`. A script with no empty lines is held whole.
   `Writer` also keeps an unforced action until the next block starts, although its prefix is decided once the first
   line and the existence of a second are known. Blocks could be opened and fed line by line.

5. **The lexical rules exist four times.** `LineScan::next_line` (`src/scan.rs:169`), `visible_ranges` (`:346`),
   `inline::parse` (`src/inline.rs:107`), and `shape` with `push_boneyards` (`src/scan.rs:286`, `src/block.rs:484`).
   The first three each handle escapes, `/*`, `[[` and "never closed" flags separately, and must agree exactly or block
   and inline structure diverge. A possible cue is scanned by `LineScan`, by `is_transition` and `is_character` (each
   calls `visible`), then by the inline parser. One tokenizer whose tokens the line classifier reads would remove this.

6. **A note after an element is handled for centered text only.** `src/scan.rs:399, 432, 461`.
   `INT. X #1# [[check]]` gets no scene number, and `#1#` stays in the heading text. `CUT TO: [[why?]]` is action,
   because removing the note leaves a trailing space, which counts as the writer's opt-out. The page doesn't cover
   either. screenplain removes notes first and does find the scene number; Obj-C and fountain-js don't.

7. **Intraword underscores become underlining.** `src/inline.rs:174-175`.
   `mail john_doe_smith@x.com` underlines `doe` and drops both underscores from the text. The page says to follow
   Markdown. CommonMark and fountain-js don't allow this; the original Markdown did. The crate states its own rule
   without mentioning the difference.

8. **An empty line before the title page turns all of it into action.** `src/block.rs:237-275`; asserted in `src/lib.rs`
   by the sample `"\n\n\nTitle: not a title page\n"`. The page only says the title page is "the first thing". Obj-C,
   fountain-js and betterfountain skip leading empty lines; screenplain doesn't.

9. **A title page without a known key doesn't survive `build`.** `src/writer.rs:250`, `src/scan.rs:491`.
   `FountainDoc { title_page: [Revision: 2] }` is written as `Revision: 2`, which reads back as action. Requiring a known
   key is a fair reading (fountain-js does too, but its list also has `Date` and `Revision`). The limit should be
   documented on `TitleField`.

## Minor

10. `events()` and `StreamingParser` discard the unclosed-note, unclosed-boneyard and nesting diagnostics
    (`src/events.rs:242, 345`). The text is kept, but only `parse()` reports the problem, and no doc comment says so.
11. In dialogue, `/*x*/~la` becomes dialogue with a literal `~` (`src/block.rs:317`), while outside dialogue the same line
    is a lyric. `/*x*/(beat)` likewise isn't a parenthetical.
12. Whether a lyric belongs to the dialogue is decided in four places: `src/block.rs:317`, `src/events.rs:195`,
    `src/writer.rs:274`, `src/rescribe.rs:78`.

## Fixtures

- I found no changed `expected.json` that bends to the parser. The old note fixtures lost the action around the note.
  The unclosed boneyard as text follows the page ("Better to show the writer what they wrote ... than skip over malformed
  text"), and fountain-js and screenplain do the same.
- The new fixtures assert content and structure, and those based on the page's examples match it.
- Missing: a scene heading with text directly below; `EST`, `INT/EXT`, `INT./EXT` and `I/E`; a lowercase heading.
- `inline-in-dialogue`, `inline-in-action` and `path-long-action` still assert only the block kind.
- Eight fixtures keep the category `composition`; `note-inside-action` was changed to `integration`, spec.md's name.

## Checked and fine

- It is a real parser: a line state machine with one line of lookahead, and a delimiter stack for emphasis. `parse()`
  builds from `RawBlock`, not from `Event`. The `rescribe` module doesn't tokenize or emit.
- Boneyard-only lines act like an empty line, so one below a cue ends the cue. fountain-js and screenplain do that for a
  one-line boneyard; Obj-C keeps the dialogue going. The page is silent.
- Holding an open boneyard until `*/` follows from keeping an unclosed one as text, and is documented.
- The page's rules for the space after `TO:`, `...`, `^`, two-space lines, escapes and `*69 ... *23` are followed.

## Verdict

Commit after fixes: 1 to 3. The first contradicts the page, and the other two lose or change content without a warning.
The structure is sound, so no rewrite is needed. 4 and 5 are the larger pieces of work and can follow. 7 and 8 are
choices for the maintainer, since the page doesn't settle them.
