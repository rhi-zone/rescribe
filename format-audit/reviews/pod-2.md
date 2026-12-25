# pod-fmt, second review

Paths are relative to `crates/formats/pod-fmt/` unless they start with `fixtures/` or `crates/`. pod-fmt itself was read, not
run (no cargo). "Checked" means run against Pod::Simple 3.45, Encode 3.21 or unicode.org's mapping files. "Modeled" means
a Perl model of the id/link code (`podrev2/sim.pl`) over the 1017 `.pm`/`.pod` files of the installed perl 5.42.3, using
Pod::Simple's tree.

## Must change before commit

1. **Links still go to the wrong section when the heading has an index entry** (finding 8, not fixed for its main case).
   `src/rescribe/read.rs`, `assign_ids` and `url`: a link finds its section by exact text, but the section's text keeps the
   space before `X<...>`. For `=item $/` + newline + `X<$/>`, the usual form in Perl's own documentation, the key is
   `"$/ "`, the link asks for `"$/"`, and the URL falls back to the bare slug, `#section`: the first item whose name is all
   punctuation. Modeled: 22 links go to the wrong place, e.g. perlvar `L</$!>` to `$"`, perlrun `L</-T>` to `-t` and
   `L</-S>` to `-s`.
   Fix: trim and collapse the text before using it as a key, as `plain_text` in `write.rs` does. Test with `X<>`; neither
   the unit test nor `rare-link-targets` has one.

2. **POD to IR to POD silently changes link targets** (new). `src/rescribe/write.rs`, `Context::target`: when the URL's
   id belongs to a known section, the original `pod:target` is kept only if its text equals that section's. If the reader
   used the slug fallback, it doesn't, and the link is rewritten: `=head2 Prebuilt methods:` with `L</Prebuilt methods>`
   comes out as `L<"Prebuilt methods"|/Prebuilt methods:>`. Together with 1, perlvar's `L</$!>` becomes a link to `$"`.
   Modeled: 29 links rewritten; 7 of them remain once 1 is fixed. No warning.
   Fix: keep `pod:target` if the reader's own rule (section with that text, else slug) gives this URL.
   `section_links_name_the_heading` covers only exact matches.

3. **A Latin-1 Perl file comes out in two encodings** (new, from the fix for finding 1). `src/writer.rs`, `encoding`,
   switches charset at the `=encoding` line, but text before it is already written as UTF-8. `# José` in Latin-1, then
   `=encoding latin1` and Latin-1 POD: the comment's `E9` becomes `C3 A9`, the POD stays Latin-1. That changes the bytes of
   Perl source (string literals too). `declared_encodings_are_applied_both_ways` has this input (`caf\xE9;`) but skips
   its byte check for it. `emit` can look ahead for the first declaration. The streaming writer can't, so there it has to
   be documented or reported through `error()`.

4. **A byte order mark doesn't settle the encoding** (new). `src/parse.rs`, `Encoding::declare`, last arm: it overwrites
   `pod` unless non-ASCII text was seen, so BOM + `=encoding latin1` + `C3 A9` reads as `Ã©`. Pod::Simple gives `é`
   (checked), and the comment on `Encoding` says the mark comes first. No test.

## Should change

5. **Root-relative URLs are corrupted** (rest of finding 6). `LinkTarget::escape` (`src/link.rs`) leaves a leading `/`, so
   the IR URL `/docs/x.html` is written `L<t|/docs/x.html>` and read as a section: `#docsx.html`, no warning. The same goes
   for `//host/x`. `E<sol>` for the slashes of such a URL works, since `find_slash` skips codes; `target` passes real
   sections with the same leading `/`, so the two cases need separating. `urls_survive` has no such URL.

6. **rescribe's users don't get the encoding fix** (outside the crate). `crates/rescribe/src/lib.rs`, `mod pod`, doesn't
   re-export `parse_bytes`, and `crates/rescribe-cli/src/main.rs` reads pod with `read_to_string`, so a Latin-1 file is an
   I/O error. The CLI needs `rb!(pod, parse_bytes)`, as for docx.

## Minor

7. Bytes an encoding leaves undefined (`A5` in ISO-8859-3) become private-use characters `U+F7xx` without a diagnostic,
   and other writers will emit them. Encode gives `U+FFFD` (checked). Keeping them reversible is fine; say so to the user.
8. Encode also knows `WinLatin1`, `ibm-1252`, `MS-1252`, `iso-latin-1`, `macintosh`, `greek`, `cyrillic`, `tis620` (checked)
   for tables the crate has. `canonical` doesn't, so they get "can't decode" and are read as Latin-1.
9. The writer drops an `=encoding` it considers false without a warning. From the parser that can't happen, but an IR or
   tree with an `encoding` node after non-ASCII text, or a second one, loses it silently (`write.rs`, `"encoding"` arm).
10. `=encoding cp1252` after text that was already guessed to be CP-1252 is dropped as "late", though it agrees with how the
    text was read. Harmless, since the output is then UTF-8, but the comment on `declare` says "contradicts".
11. No fixture states that an id with nothing left is `section`, or that headings get their ids before terms. "Punctuation"
    in the descriptions doesn't cover `+` and `$`, which are symbols. Say "only letters, digits, - _ and . are kept".
12. A link to a section that doesn't exist can hit another one: `L</C++>` with only `=head2 C` gives `#c`. Pandoc does the
    same (checked).

## The first review's findings

| # | Cause fixed | Would a test catch it |
|---|---|---|
| 1 false `=encoding` on output | yes for POD; code before it, see 3 | yes, except 3 |
| 2 `=encoding` ignored | yes, except with a BOM, see 4 | yes, except 4 |
| 3 COVERAGE.md garbled | yes | n/a |
| 4 non-POD buffered whole | yes, also data regions and verbatim | yes, `long_runs_are_not_held` |
| 5 quadratic `push_text` | yes, `Output` appends to one string | no test for it |
| 6 silent drops in the IR writer | `start`, metadata, blank lines, `my file.html`: yes; see 5 | yes, except 5 |
| 7 raw data leaving its region | yes: indented, and warned about | yes, `raw_data_stays_in_its_region` |
| 8 ambiguous ids | ids unique and terms have them; links not, see 1 | only without `X<>` |
| 9 markers lost from the text | yes; matches Pod::Simple (checked) | yes, unit test and `adv-item-wrong-kind` |
| 10 `C<< >> x` | yes; matches Pod::Simple (checked) | yes, unit test and `rare-brackets-empty` |
| 11 `Z<>` contents | yes, warns and escapes | yes |
| 12 harness without pandoc | yes, it now compares text | it is `#[ignore]`d, so only when run by hand |
| 13 stale comment | yes | n/a |

The fixture gap for non-UTF-8 input is recorded as two open boxes in COVERAGE.md. That is accurate: the fixture runner
takes only UTF-8. Unit tests cover those cases.

## The added parts

- **Tables: correct.** All 28 tables have 128 entries. Every byte that unicode.org's files define maps the same there and in
  Encode (checked by script, `podrev2/tab.pl`). The only differences are undefined bytes, see 7.
- **Dropping `=encoding`: right in substance.** Pod::Simple also ignores a declaration that follows non-ASCII text or a
  different declaration (checked), and keeping the line would make the UTF-8 output false. Parsing reports it. As for all
  diagnostics, the event APIs have no way to.
- **Id and link rule: right idea, wrong in practice**, see 1 and 2.
- **`for_block` to `raw_block`: correct.** `raw_block` is the standard kind and `for_block` isn't one, so no other writer knew
  it. Format and content are unchanged in `for-block`; `rare-for-multiline` is untracked, so its old version couldn't be
  compared. Neither asserts `pod:for`, which now alone distinguishes `=for` from `=begin`; add it.

## Verdict

**Commit after fixes 1 to 4.** 1 and 2 misdirect links in Perl's own documentation, 3 changes the bytes of source code,
and 4 garbles text. All are local changes. 5 and 6 are small and worth doing at the same time.
