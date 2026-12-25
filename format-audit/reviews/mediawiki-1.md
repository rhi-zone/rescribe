# mediawiki review

References: MediaWiki REL1_43 `Parser.php`, `BlockLevelPass.php`, `Sanitizer.php` (copies in
`mediawiki-ref/` beside this directory) and pandoc on three small samples. Help:Formatting was not re-read.
Everything about the crate comes from reading the code and the harness results in `out-r3/mediawiki/`; I ran none of
the crate's code. Paths are relative to `crates/formats/mediawiki-fmt/` unless they start with `fixtures/`.

## Must fix

1. **The writer spells nested closing apostrophes one at a time. This is the cause of both failing tests.**
   `src/writer.rs:863-864`: `close()` calls `flush_quotes()` before looking at the frame, so when bold and italic close
   together, the inner closer is written before the outer one is queued. `spell()` never sees the pair, and its rows for
   `[CloseB, CloseI, ..]` and `[CloseI, CloseB, ..]` are unreachable for ordinary nested apostrophe markup.
   - `''a '''b'' c'''`: `'''` is flushed, then `[CloseI, OpenB]` is written as `'''''`. The output has eight
     apostrophes in a row, which doQuotes reads as three literal ones plus a run of five. Readers see stray
     apostrophes and wrong emphasis.
   - `Bold[Italic[a]]` alone: written `'''''a'''''`, which doQuotes and this parser read as `Italic[Bold[a]]`. The
     missing `<nowiki/>` in `adjacent_emphasis_is_separated` is this case, so the test's expectation is right.
   Fix: for `Frame::Quote`, queue the closer without flushing. The `spell` table itself matches doQuotes.
   The same line of `close()` also needs finding 2, because a break may then be pending with the closer.

2. **A soft break at the end of an inline disappears and joins two words.** `src/writer.rs:865`, with `467-468`.
   Inside apostrophe markup, headings, list items and external links a soft break is only remembered as
   `pending_break`. `close()` and `end_link()` (`:813`) clear it for every frame, not just for blocks.
   `Paragraph[Bold[Text "a", SoftBreak], Text "b"]` is written `'''a'''b`. The parser doesn't produce this tree, but
   other formats' readers can. Only the end of a block may discard the break; otherwise it must be written as a space.

3. **Apostrophes are paired per container, where MediaWiki pairs them per line, across tags and external links.**
   `src/inline.rs:505-545`. `internalParse` runs internal links, then `handleAllQuotes`, then external links. So
   separate pairing is right for `[[..|text]]` and image captions (`doQuotes( $text )`, T6598) and for `<ref>`. It is
   wrong for `<span>`, `<b>`, `<code>` and the other inline tags, and for `[url text]`.
   - `'''<span class="x">Note:''' text</span>`: MediaWiki makes only `Note:` bold (pandoc agrees). Here the outer run
     stays open to the end of the line and the inner one opens a second bold, so ` text` is bold twice.
   - `''a <span>b\nc</span> d''`: MediaWiki ends italic at the newline. Here the `Newline` arm (`:518-522`) resolves
     only the innermost container, so the outer italic spans both lines.
   The comment says a tree has no counterpart. It has one: close the emphasis at the container's edge and reopen it on
   the other side, which is what the HTML repair stage does. The cost is that such input is normalized on output.
   At the least, the parser must report it: neither case gets a diagnostic that says the pairing differs.

4. **The writer relies on that scoping, so MediaWiki misreads correct trees.** `src/writer.rs:726-730`, `739-751`.
   `enter_container()` resets `bold`/`italic` for every tag and external link.
   - `Bold[a, Strikeout[Bold[b]], c]` becomes `'''a <s>'''b'''</s> c'''`; in MediaWiki `b` is not bold.
   - `Italic[a, Html span[b, SoftBreak, c], d]` gets a real newline inside the span, which ends the italic there.
   The round-trip tests can't see this because the crate's parser has the same deviation. For tags and external links
   the open state must carry over (same kind nested: use `<b>`/`<i>`; soft break: a space). Resetting is right for
   internal links, images and `<ref>`.

5. **Markup split over several Text events is not escaped.** `src/writer.rs:374-450`. The lookahead (`next`,
   `entity_at`, `bare_url`, `magic_word`, `starts_with`) ends at the end of the event, and only the previous byte is
   remembered. Pairs decided by the second character are safe: `'`+`'`, `[`+`[`, `{`+`{`, `!`+`!`. These are not:
   - `&` + `amp;` reads back as `&`: text lost
   - `<` + `br>` becomes a line break
   - `http` + `://x.org` becomes a link
   - `__TO` + `C__` becomes a behavior switch
   - at the start of a line, `{` + `| x` opens a table and `-` + `---` makes a rule
   - `[` + `//x y]` becomes an external link
   - image caption `thu` + `mb` becomes an option (`:402` tests only the first event)
   - after a bare URL, `,` + `x` extends the URL (`:383-395`; the first `put` clears `after_url`)
   Adjacent `Inline::Text` nodes reach this through `emit` too, and `src/rescribe/write.rs` creates them (`QUOTED`,
   dissolved spans), so it isn't limited to callers of the streaming writer.
   **How to prevent it:** `text()` should append to a pending string together with the position flags from the start of
   the run, and escape only when a non-Text event or `finish` shows that the run is over. That fixes every case above.
   It costs memory for one run of consecutive Text events, which is what happens now anyway: `write_event` (`:965-966`)
   doesn't drain while `tail_is_text`, so a paragraph of Text events alone is buffered whole, contrary to the doc
   comment at `:187-188`. To keep the documented bound, process all but an undecided tail: a trailing `&` plus
   alphanumerics, `<`, `[`, `__` plus letters, letters that may begin a URL scheme, a `-` or `{` at the start of the
   line. Each has a small fixed maximum. A caption that may still be an option and punctuation after a URL have none;
   escape those early. Patching with more `escape_tail` calls won't do, since several cases need more than one byte.
   Add a test that splits each text of the ROUNDTRIP inputs at every position and expects the same tree.

6. **`; '''a: b''' : c` is split inside the bold.** `src/block.rs:619-660`. `findColonNoLinks` runs after doQuotes, so
   the colon in `<b>a: b</b>` is inside a tag and skipped. Here only HTML tags count, not apostrophes. The term becomes
   an unclosed bold `a` and the description `b''' : c`. pandoc gives the term `**a: b**` and description `c`.

## Should fix

7. **An unclosed run of five nests the wrong way.** `src/inline.rs:571, 627`. For `'''''open`, doQuotes ends with
   `<b><i>..</i></b>`; this gives `Italic[Bold]`. When the line ends in `Both`, the opener's ops must be swapped and the
   closers be `[CloseI, CloseB]`.

8. **The rule for one-letter words misses the start of list items and preformatted lines.** `src/inline.rs:669-681`.
   MediaWiki looks at the whole line, so in `* l'''a'' b c'''d'''` the space after `*` makes `l` a one-letter word and
   the first run gives up an apostrophe. Here the lookback stops at the leaf's start, `l` counts as a longer word, and
   the later `c'''` is chosen.

9. **A comment between table rows makes the streaming parser keep the rest of the table.** `src/block.rs:64-66, 132-140`.
   `needed_from()` includes the first deferred comment, and deferred comments wait for `|}`. With `<!-- c -->` before the
   first `|-`, all later input and its marks stay in memory until the table ends. The format doesn't force that; an
   owned copy of the comment would do. The comment also moves behind the table without a diagnostic.

10. **`parse()` builds the tree from `Event` values.** `src/parse.rs:12-17, 24-30, 237-349`. `TreeBuilder` stores the
    start event of each open node and matches on it again at the end. CLAUDE.md rules this out: `parse()` is to build
    nodes directly, sharing functions but not the event type.

11. **The rescribe writer loses properties silently.** `src/rescribe/write.rs`.
    - `:180` paragraph properties such as `style:align`; `:187-201` a list's `start`
    - `:234-237, 463-466` a `div` or `span` with only `style:*` properties is dissolved
    - `:519-522` `cite` loses its data, and `hidden` text becomes visible
    - `:15-27` `doc.resources` is never looked at
    None of these warns. `src/rescribe/read.rs:12` also discards the parser's diagnostics.

12. **`adv-misnested-tags` asserts the parser's choice, not MediaWiki's behavior.**
    `fixtures/mediawiki/adv-misnested-tags/expected.json` wants `<sub>` and `</sub>` as visible text for
    `<u>a <sub>b</u> c</sub>`. The sanitizer passes both tags through and the HTML repair stage nests them; a reader of
    the wiki never sees them. Another correct implementation would fail this fixture.

## Minor

13. A second `|+`, or one after a row, becomes a cell whose text starts with `+` (`src/block.rs:713, 729`). MediaWiki
    makes it a caption. No diagnostic.
14. An apostrophe run at the end of a line with nothing after it (`a '''`) is kept as text without a diagnostic
    (`src/inline.rs:594-624`). MediaWiki shows nothing there. Keeping it is fine, but it should be reported.
15. The mode features in `Cargo.toml` gate nothing in `src/lib.rs`; only `src/rescribe/mod.rs` checks any.
16. `Tok.lead` holds an apostrophe count for quotes but the offset of `]]` for a link (`src/inline.rs:73, 360, 790`).
17. No fixture covers apostrophes across tags, across lines inside a tag, an unclosed `'''''`, or runs of four and six,
    though COVERAGE.md has every box checked.

## What holds up

- The length rules (four, more than five), the odd/odd balancing order and all 18 state transitions in
  `resolve`/`balance` match doQuotes, apart from findings 3, 7 and 8.
- It is a real parser: a line state machine with a container stack, and a tokenizer with pair matching. `events()` and
  `StreamingParser` are incremental. The wait for an unclosed `{{` or extension tag is forced by the format.
- The other changed `expected.json` files are stricter than before, and none I compared bends to the parser. The new
  `Main_Page` URLs match pandoc.
- The `rescribe` module does no parsing or emitting of its own.

## Verdict

**Commit after fixes.** The structure is sound and needs no rewrite. Findings 1 to 6 change or lose content: 1, 2, 4 and 5 are
in the writer, 3 and 6 in the parser. 3 and 4 must be fixed together, because the round-trip tests pass while both are wrong.
