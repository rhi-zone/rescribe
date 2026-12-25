# bbcode-fmt review

Read-only review; the crate was not run. Inputs below were traced through the code. Line numbers are in
`crates/formats/bbcode-fmt/src/` unless a path is given.

## Primary sources

- s9e/TextFormatter, cloned to `../s9e-ref/`. "BP" is `src/Plugins/BBCodes/Parser.php`, "P" is `src/Parser.php`, "REPO"
  is `src/Plugins/BBCodes/Configurator/repository.xml`, "T" is `tests/Plugins/BBCodes/BBCodesTest.php`. No PHP here, so
  its behavior is read from code and from its own tests.
- phpBB 3.3's configuration of it, `../phpbb-ref/factory.php` ("PHPBB").

The harness can't see findings 1-6: reader and writer share the rule, so round trips agree.

The three problems the user first saw are gone: `[quote]x[/quote]` on one line keeps its text, same-kind nesting works,
and offsets are bytes next to ASCII delimiters, so non-ASCII text can't cause a slicing panic.

## Must fix

1. **Tag attributes are not parsed, except as one raw string on `quote` and `img`.** `syntax.rs:366-421` (`scan`),
   `syntax.rs:431` (`scan_arg`). BP `parseAttributes` accepts, on every tag, `=default`, then any number of `name=value`,
   whitespace anywhere between them and before `]`. An unquoted value ends before ` name=` and before trailing
   whitespace. The crate does this only for the author of a quote (`split_author`). Consequences:
   - `[code lang=php]$a[i] = 1;[/code]`: phpBB's own code tag (PHPBB:79). Becomes text, and the code is then parsed as
     markup: `[i]` starts italics.
   - `[list type=a][*]x[/list]` (PHPBB:85): the tag, `[*]` and `[/list]` all become text.
   - `[url=http://x title="t"]a[/url]` (T:687): link to `http://x title="t"`. With a quoted URL,
     `[url="http://x" title="t"]`, the link target even includes the quotes. **No diagnostic.**
   - `[url="http://x" ]`: target is `"http://x" ` with quotes and space. `[url=http://x ]` keeps the space.
   - `[list=1 start=3]` (REPO, LIST): style is `1 start=3`, which `list_node` (`machine.rs:874`) takes as unordered.
     `[list=1 ]` as well. No diagnostic.
   - `[b ]x[/b]`, `[td colspan=2]`, `[spoiler title=x]`, `[email=a@b subject=c]`: text, or a wrong address for the last.
   This is the tokenizer's grammar, so fix it there once: a default value plus a list of named attributes for every tag,
   instead of special cases for `quote`, `img` and `hr`. `split_author` and `image_size` then mostly go away.

2. **Merging repeated formatting changes which one wins.** `machine.rs:699-711` (`limit_carried_formats`).
   `[color=red]a[color=blue]b[color=red]c`, blank line, `d[/color][/color][/color]`: at the blank line the third tag is
   folded into the first, leaving red, blue. `d` comes out blue; it should be red. After the first `[/color]` it is red
   where it should be blue. Same for `size`, `font` and `url`. Folding is only safe for formats without an argument, or
   when nothing of the same kind lies between. No diagnostic.

3. **`[url=y]` inside `[url=x]` gives a link in a link.** `syntax.rs:196` (`nests_in_itself`) matches only the form
   without argument. T:691 is this very case: the inner start tag is text, the first `[/url]` closes the outer link, the
   second is text. lib.rs says only "`[url]` in a `url`", so the docs don't reveal it.

4. **Formatting started in a list item or quote stops there, and its end tag shows up as text.** `machine.rs:852-856`.
   - `[list][*][b]a[*]b[/b][/list]`: `b` is not bold and the text `[/b]` appears. In s9e the new item fosters the open
     tag (P `fosterParent`, `addFosterTag`; rule `BlockElementsFosterFormattingElements`), so both items are bold.
   - `[quote][b]a[/quote]c[/b]`: s9e reopens `[b]` after the quote (P `processEndTag`, `autoReopen`); here `c[/b]` is text.
   lib.rs documents the rule, but also claims to follow s9e on malformed input. It does follow it in the other direction
   (`[b]` before the quote), so half of the model is missing.

## Should fix

5. **`[url]`, `[email]`, `[img]` and media fail if the content holds a known tag or a line end.** `syntax.rs:506-536`.
   BP takes everything up to the end tag (`captureEndTag`, `contentAttributes`), and its URL filter trims whitespace.
   - `[img]` line end `http://x/a.png` line end `[/img]`: an image in s9e, text here.
   - `[url]http://x/?f[b]=1[/url]`: a link in s9e; here it is text with everything after `[b]` in bold.
   The early stop keeps repeated unclosed tags linear; `find_closer` with a remembered position, as for `[code]`, would
   too. These do get a diagnostic.

6. **Images are rewritten into a form phpBB rejects.** `machine.rs:890-914`, `writer.rs` `InlineImage`.
   `[img width=10 height=20]u[/img]` is written as `[img=10x20]u[/img]`. In s9e and phpBB the default argument of `img` is
   `src`, so that means the image `10x20`, which fails the URL filter, and the tag becomes text. The AST doesn't record
   which form was read.

7. **Other source forms are lost too.** `syntax.rs:112`, documented at the top of lib.rs. `[php]` becomes `[code=php]`,
   `[strike]` `[s]`, `[inlinecode]` `[icode]`, `[nobbc]`/`[plain]` `[noparse]`, `[h=2]` `[h2]`, `[hr][/hr]` `[hr]`, and
   `[url]x[/url]` `[url=x]x[/url]`. BRIEF.md asks for "which of two equivalent syntaxes" to be in the AST. Boards usually
   know only one of the names, so this can break a post.

8. **Whitespace is dropped without a diagnostic.** `machine.rs:249`, `machine.rs:300`. Spaces and tabs at the start of a
   line, and every blank line after the first. `a`, three blank lines, `b` becomes two plain paragraphs. lib.rs admits it
   ("all of this except dropped whitespace"), but CLAUDE.md has no exception for layout.

9. **Content containing its own end tag is corrupted silently.** `writer.rs` `CodeBlock`, `push_verbatim_inline`,
   `push_verbatim_block`. A code block holding `[/code]` ends early and the rest is read as markup. lib.rs says it can't be
   expressed; `rescribe::emit` returns warnings and gives none here.

10. **`rescribe::emit` ignores the properties of blocks.** `rescribe.rs:465-614`. Only spans report unknown properties.
    Dropped with no warning: `style:align` on a paragraph (rtf-fmt's reader sets it, and BBCode has `[center]`), `start`
    and `list_style` on a list (`[list=a]` exists), `colspan` and `rowspan` on a cell.

11. **Image `alt` is called impossible though the crate reads it.** `rescribe.rs:630-634` warns "BBCode images have no
    alternative text", while REPO has `alt=` and `title=` and the fixture `image-attributes` uses `alt="x"`. The reader
    leaves it inside `bbcode:attributes` instead of setting `alt`.

12. **`style:size` has no unit.** `rescribe.rs:306-313`, `rescribe.rs:714`. `[size=85]` is a percentage in phpBB and
    `[size=5]` a step in vBulletin; both become `style:size` as is. rtf-fmt expects `12pt` (`half_points` returns None
    without `pt`), and `12pt` from RTF is written as `[size=12pt]`. Neither direction warns in this crate.

13. **A fixture asserts a private choice.** `fixtures/bbcode/adv-unclosed-heading`: an unclosed `[h2]` ends at a blank
    line. s9e closes it at the end of the input. The rule also hits well-formed input: in `[h1]a`, blank line, `b[/h1]`
    the end tag becomes text. Either follow s9e or drop the fixture, since the suite is meant for other implementations.
    None of findings 1-4 has a fixture.

## Design and maintenance

14. `parse()` builds the tree from `Open`/`End`/`Leaf` calls on a `Sink` (`parse.rs:50`), not from `Event` values, so it
    doesn't break the letter of the rule. But those types mirror `Event` variant by variant, with about 100 lines
    translating them (`events.rs:279-376`), and CLAUDE.md asks for shared functions, "not a common primitive type".
    BRIEF.md allows sharing. The creole and textile reviews have the same point; decide it once for all crates.
15. `emit` does build `Event` values from the AST (`emit.rs`), cloning every URL, language, author and argument.
16. `events()` and `StreamingParser` discard diagnostics and spans (`Sink::problem` defaults to nothing, `HandlerSink`
    ignores offsets), undocumented.
17. Diagnostics for an unclosed block point at an empty range where it was closed, not at its start tag
    (`machine.rs:863`), because the block stack holds no offsets.
18. The features `reader-ast`, `reader-streaming`, `reader-batch`, `writer-*` gate nothing in lib.rs, only the `rescribe`
    module. creole, pod-fmt and others do gate. `tests/pandoc_harness.rs` is a no-panic test with a misleading name.

## Checked and fine

- It is a real parser: one pass, a block stack plus a list of active formatting, no re-parsing of substrings. The chunked
  parsers run the same machine over a window and keep only a text line, a tag or an open verbatim block, as documented.
- Changed `expected.json` files: none bent to the parser. They replace assertions that checked almost nothing, and agree
  with s9e. `adv-unclosed-tag` said "plain text" but asserted only a paragraph; s9e closes the tag at the end.
  `rare-code-inline` tested `[color]` by mistake. `comp-nested-lists` had no nested list.
- `[b]` running across paragraphs and into quotes, `[b]1[i]2[/b]3[/i]`, text before the first `[*]`, unclosed `[code]`:
  as in s9e.
- The `rescribe` module neither parses nor emits BBCode.

## Verdict: commit after fixes

The structure is sound and a rewrite isn't needed. 1-4 come first: they misread ordinary phpBB input or
apply the wrong formatting, in several cases without a diagnostic. 1 is a change to the tokenizer and the AST, not a patch.
