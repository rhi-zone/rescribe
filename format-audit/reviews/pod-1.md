# pod-fmt review

Paths are relative to `crates/formats/pod-fmt/` unless they start with `fixtures/`. "Checked" means I ran Pod::Simple 3.45
(DumpAsXML) or pandoc 3.7 on the input. pod-fmt itself was only read, never run.

## Must fix

1. **Emitted files declare the wrong encoding.** `src/writer.rs:241-242` writes the `=encoding` line back as it was
   parsed, but the output is always UTF-8. A Latin-1 file with `=encoding latin1` and `café` is emitted as
   `=encoding latin1` plus the bytes `C3 A9`; Pod::Simple reads that as `cafÃ©` (checked). Any non-UTF-8 document is
   corrupted for every other POD reader. The harness can't see it, because our parser ignores `=encoding`.
   `writer.rs:15-16` documents the behavior as if it were fine.

2. **`=encoding` is ignored when parsing.** `src/parse.rs:453-482` only checks the name; decoding uses the
   first-non-ASCII-character heuristic, which perlpodspec gives for files that don't say.
   - `=encoding latin1` with bytes `C3 A9` is `Ã©` in Pod::Simple (checked), `é` here, with no diagnostic, since
     `latin1` is in the `DECODED` list.
   - `=encoding cp1251` with `CF F0` is `Пр` in Pod::Simple (checked), `Ïð` here. That gets a diagnostic, and the spec
     allows giving up, but the emitted file then holds the wrong text under a `cp1251` label.
   A declared UTF-8, Latin-1 or CP-1252 should set `charset`; fix together with 1.

3. **`fixtures/pod/COVERAGE.md:40-43` is garbled.** An insertion split the `=for` entry: line 40 reads
   `- [x] - [x] =begin parameter`, and line 43 is `=for paragraph (format hint)` with no checkbox.

## Should fix

4. **Non-POD text is buffered whole.** `parse.rs:252-256` extends one `NonPod` paragraph until the next command, and
   `consumed()` (159) holds the buffer at its start. A Perl file with no POD, or with its POD at the end, is held in full
   by StreamingParser and delivered as one event. The format doesn't force this: outside POD nothing past the current
   line matters. `=begin html` data (`DataRegion::content`) and long verbatim runs have the same cause: the content is a
   single leaf event. `batch.rs:3-7` documents it, but it isn't O(largest token).

5. **Quadratic time in the reader adapter.** `src/rescribe/read.rs:218-227`: `push_text` copies the accumulated text for
   every `Text` or `Entity` that follows text. A paragraph of n escapes (`E<lt>E<gt>...`) copies O(n^2) bytes.

6. **The IR writer drops things without a warning** (`src/rescribe/write.rs`).
   - Line 129: an ordered list's `start` is never read, so a list starting at 5 comes out as 1, 2, 3.
   - Line 28: `Document.metadata` (title, author) is never read.
   - Line 279: a URL with a space and no slash, `my file.html`, becomes `L<text|my file.html>`, which
     `LinkTarget::parse` reads as a section; the URL comes back as `#my-file.html`.
   - Line 106: leading blank lines of a code block are lost on reparse, and an empty code block vanishes.

7. **Raw blocks from the IR can break out of their region.** `writer.rs:267-279` writes the content unchecked. Content
   with a paragraph `=end html` closes the region early and the rest is read as POD; a `=cut` line has a similar effect.
   A `raw_block` without a format gives `=begin ` with no name, which the parser discards, so the data becomes ordinary
   paragraphs. Neither case warns. A parsed document can't produce this, so round-trip tests miss it.

8. **Same-page links can point to the wrong heading.** `src/rescribe/mod.rs:43`: `anchor` drops punctuation and nothing
   makes ids unique. `=head2 C` and `=head2 C++` both get the id `c`; `=head2 $/` gets an empty id and `L</$E<sol>>` the
   URL `#`. Headings like these are normal in Perl documentation. Pandoc also gives `#c` for `L</C++>` (checked).
   perlpodspec also lets a section name an `=item`, but definition terms get no id, so those links dangle.

9. **Unexpected list markers disappear from the text.** `parse.rs:561-565`: in `=item * foo`, `=item 404`, the second
   item's `404` becomes its marker, and the IR has it only in `pod:marker`, which other writers don't know. Pod::Simple
   keeps `404` as the item's text (checked). The same happens to `* bar` in a numbered list, which loses its `*`. The
   parser does emit `pod::unexpected-item`, but that says nothing about lost text.

## Minor

10. `inline.rs:135`: `C<< >> x` closes after one space. Pod::Simple wants two when the code is empty and treats this one
    as unclosed (checked). perlpodspec doesn't settle it.
11. `read.rs:286-293`: codes inside `Z<...>` are flattened without a warning, though the same loss in `C<>` and `X<>`
    does warn. Content with a `>`, as in `Z<< a > b >>`, is stored as `Z<a > b>`, which the writer rereads as `Z<a >`
    followed by the visible text ` b>`.
12. `tests/pandoc_harness.rs`: the "oracle harness" never runs pandoc on anything; it prints word counts. The only
    assertion in the file is that a sample yields at least one block. Make it compare or delete it.
13. Outside the crate: the comment at the top of `crates/rescribe-fixtures/tests/streaming_apis/pod.rs` still describes
    the old fake-streaming reader and writer.

## Fixtures

I compared the new fixtures with Pod::Simple's output. Where it renders the construct they agree; the differences are
source it discards and this crate keeps (unknown commands, code, data regions, stray `=end`), which is right for a
lossless reader.

Changed `expected.json` files:
- `adv-item-no-over`, `adv-unclosed-format`: the new expectations match Pod::Simple (checked); the old ones were wrong.
- `link-manpage-section`: now perlpodspec's inferred text. Correct.
- `link-section`, `link-text-section`: the text is right, but the URL `#description` comes from this crate's own slug rule,
  which neither the POD spec nor the fixture states. Another implementation can't derive it. State the rule in the
  description, or in `fixtures/spec.md`.

`list-ordered` and `comp-nested-lists` had their *input* changed from `=item 1. First` to `=item 1.` plus a paragraph. That
is legitimate: Pod::Simple and pandoc both read the old form as a text list (checked), and `rare-item-number-text` now
covers it.

Missing: anything with a declared non-UTF-8 encoding and non-ASCII text, which would have exposed 1 and 2.

## Structure

This is a real parser. One line-driven state machine with a region stack feeds `parse`, `events` and `StreamingParser`
through a sink; the inline parser has a tokenizer and an explicit stack. List classification, heading-closes-list, bracket
matching, `=begin` nesting and `=cut` handling follow Pod::Simple. Links are scanned once for their extent and then parsed,
and nested `L<>` isn't rescanned, so that stays linear. `emit` drives the streaming writer from a tree walk. The `rescribe`
module calls the crate's parser and emitter and does no parsing of its own beyond splitting a raw `=command` into name and
text (`write.rs`, `RAW_BLOCK`). Comments state contracts. I found no dead code in `src/`.

## Verdict

**Commit after fixes.** The parser is sound and needs no rewrite. 1 and 2 corrupt text in non-UTF-8 documents, and 3 is a
one-line repair; do those first. 4 to 9 are contained and can follow, but 5 and 6 are small enough to do now.
