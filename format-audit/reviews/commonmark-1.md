# commonmark-fmt review

Method: read the crate against pulldown-cmark 0.13.4's source, and checked what the spec says with
`pandoc -f commonmark`. The crate itself was not run. Line numbers are in `crates/formats/commonmark-fmt/src/`.
"Emits" means traced through writer.rs by hand.

## Writer output that parses to a different document

1. **Text glued to a delimiter run after an entity is resolved** (writer.rs:528 `start_span`, 535 `end_span`).
   `&ouml;_b_` is Text "ö" + Emphasis(_)[b]; it emits `ö_b_`, which is plain text. `_a_&ouml;` fails the same way at the
   closer, and `&#97;**(b)**&#99;` emits `a**(b)**c`, also plain text. The writer never checks whether a delimiter will
   be left- or right-flanking next to its neighbors. Built documents hit this more than parsed ones: "a", Strong["(b)"],
   "c" from any other format loses its strong. Writing the adjacent character as an entity fixes both sides.

2. **Block quote followed by a paragraph or indented code in a tight item** (writer.rs:240 `open_block`).
   `- > a\n  >\n  b\n` is a tight item with [Quote[a], Para b]. No separator is written, so it emits `- > a\n  b`, and `b`
   becomes a lazy continuation inside the quote. `- > a\n  >\n      code\n` loses its code block likewise. Needs a `>`
   line when the previous block ends in an open paragraph.

3. **Link definitions are moved to the end, but what they separated is not kept apart** (emit.rs:22-29; `open_block`).
   - `    a\n\n[r]: /u\n\n    b\n`: two code blocks become one (writer.rs:352, `absorbed` ignores a preceding code block).
   - `- > # a\n  [r]: /u\n  > # b\n`: two block quotes become one.
   - `[r]: /u\n<b>\nx\n`: a paragraph starting with inline HTML becomes an HTML block.
   - `- [a]: /u\n\n  b\n`: a loose one-item list emits `- b`, which is tight. Loose is only written between items
     (writer.rs:458).
   - `- a\n\n[r]: /u\n\n- b\n`: the second list's marker changes from `-` to `*`; the structure survives.

4. **Nested empty items become a thematic break** (writer.rs:452 `start_item`). `-\n  -\n    -\n` emits `- - -`.
   `thematic_break` guards against this collision, `start_item` doesn't.

5. **A shortcut reference before an image or autolink changes kind** (writer.rs:710 `before_bracket`).
   `[a]![b](c)` and `[a]<http://x>` (with `[a]` defined) emit `[a][]![b](c)` and `[a][]<http://x>`, so Shortcut becomes
   Collapsed. `[]` is only needed when the next character is `[`, but `start_link` calls this for `![` and `<` too.

## source.rs disagreeing with pulldown-cmark

6. **Tab-indented nested lists get the wrong marker and span** (source.rs:190 `list_kind`). pulldown sets a list's start to
   `container_start - outer_indent`, counting columns, not bytes. In `* a\n\t* b\n` the item uses 2 of the tab's 4
   columns, the other 2 are subtracted from a 1-byte tab, and the start lands on the previous line's `\n`. `list_kind`
   doesn't skip `\n`, so it falls back to its default: `*` and `+` become `-`, and `- a\n\t1) b` becomes `1.`. The list
   and item spans start on the previous line too. This is ordinary Markdown, and round trips can't show it, because the
   wrong value is stable.

7. **The same offset makes tightness wrong** (source.rs:504 `follows_blank_line`), as it then looks one line too early.
   `x\n\n- # a\n\t- b\n- c\n`: the outer list is reported loose; pulldown and the spec say tight.
   `- # a\n\n\t- # b\n`: reported tight; it is loose.

8. **A blank line inside an unclosed fence counts as one between items** (source.rs:422 `Nesting::step`).
   `` - ```\n  code\n\n- b\n `` is reported loose; pulldown and the spec say tight. An unclosed `<!--` in an item also
   disagrees with pulldown, though there cmark's rule makes the list loose. The check looks at the raw line, not at
   which block owned it. Counting a blank line
   only if it starts at or after the end of the last leaf block would fix both, since pulldown's range for the unclosed
   block includes it.

9. **Tightness misses link definitions** (same place). `- # a\n\n  [r]: /u\n- # d\n` is loose in pulldown, but the line
   before `- # d` is the definition, so it is reported tight. Only matters for lists without paragraphs.

10. **Setext reported as ATX** (source.rs:215 `heading_style`). `[r]: /u\n    # x\n===\n` is a setext heading with the text
    `# x`; one hash and a space at level 1 pass for ATX. Rare; the text survives.

11. **Duplicate-definition check normalizes labels differently** (source.rs:162 `ignored_defs`). `split_whitespace` also
    splits at U+00A0, pulldown only at ASCII whitespace. With `[a b]: /1` and `[a<U+00A0>b]: /2`, pulldown keeps both,
    but the second is reported as ignored.

## Smaller points

12. Item numbers after the first are lost without a diagnostic: `1. a\n7. b` emits `1.`, `2.`. The spec gives them no
    meaning, but CLAUDE.md asks for loss to be modeled or reported, and lib.rs's "Limits" doesn't mention it.
13. `fuzz/fuzz_targets/commonmark_roundtrip.rs` builds text from a-z only (`safe_str`), so it can't test escaping, and
    emit.rs:11 promises a round trip only for parsed documents, where CLAUDE.md asks for any AST. No commonmark fixture
    input contains a tab, which is why 6 and 7 went unseen.

## Checked and fine

- Character escaping otherwise follows the spec: block starts, closing `#`s, code span fences and padding, destinations,
  titles, entities, table pipes.
- `parse` builds from pulldown's events, not the crate's own `Event`; `events()` doesn't call `parse()`.
- Emphasis, thematic break, fence and hard break markers: pulldown's offsets point at the marker itself.
- No existing `expected.json` changed; the seven new fixtures match the spec. They don't assert markers or tightness
  across tabs.

## Verdict

Commit after fixes: 1-8. The design is sound and the wrapper is thin; these are local faults. For 6 and 7, one function
that turns pulldown's list start into the marker's real position fixes both, and the spans.
