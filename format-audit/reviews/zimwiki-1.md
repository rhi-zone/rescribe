# zimwiki review

References: Zim's `zim/formats/wiki.py`, `zim/parse/links.py`, `zim/parse/regexparser.py`, `zim/formats/__init__.py`
(copies in `zimref/`), plus `zim/parse/encode.py` and `zim/parse/__init__.py` from Zim's `develop` branch. Findings come
from reading the code; I ran none of the crate's code. For 3, 4, 5 and the heading and alt text cases of 9 I also ran Zim's own pattern on the written
form in Perl. Paths are relative to `crates/formats/zimwiki/`.

The parser is faithful to the source. The problems are in the writers. The harness only starts from `emit(parse(x))`,
and everything below needs an AST or a rescribe `Document` that didn't come from ZimWiki, which is what conversion is.

## Must fix

1. **No warning when written text or markup changes meaning.** `src/writer.rs:6-7`, `src/rescribe.rs:329-338`.
   The writer's module comment says text that reads as markup "will be read as markup". Zim has no escapes, so some of
   that is unavoidable, but `rescribe::emit` returns no fidelity warning for any of it, and CLAUDE.md counts silent
   changes as failures. Plain paragraphs that change:
   - `A. Smith wrote this` and `1. ...` become an ordered list, `* ...` a bullet list, `== x` a heading.
   - `-----` becomes a rule; two lines of `|...|` become a table; `@home` becomes a tag.
   - `a ** b ** c`, `'' x ''` and `[[x]]` in text become markup.
   Findings 2-6 are cases of this class that are common, or that the writer could avoid.

2. **A code block is cut off by its own content.** `src/writer.rs:342-358`.
   The content is never checked for a line that closes the block. `CodeBlock { indent: 0, content: "'''\nDoc.\n'''\nx = 1" }`
   (any Python module docstring, when no language is set) is written with the content's first `'''` right after the opener.
   It reads back as an empty code block, a paragraph `Doc.`, a code block `x = 1`. An `Object` with a `}}}` line has the
   same problem. It is avoidable: an object without a language (`{{{code:`) can hold `'''` lines and a `'''` block can hold
   `}}}` lines. In an indented block the line can be written without the indentation, since a closer must match it and the
   reader keeps lines that lack it. Warn if a block has both.

3. **Italics that end in a colon are lost.** `src/writer.rs:232`; the reader's rule is `src/inline.rs:164`.
   `Italic[Text("Note:")]` is written `//Note://`. Zim's closer is `(?<!:)//`, so this doesn't close: the slashes become
   text, or the italics run on to the next `//` in the line (`//Note:// read //this//` italicizes `Note:// read `).
   Followed directly by a word, as in `//Note://this`, `Note://this` becomes a link. Writing `//Note//:` avoids it.

4. **Styles across a line break are lost.** `src/writer.rs:393-422`.
   Inline markup can't span lines, but `Bold[Text a, LineBreak, Text b]` (HTML `<b>a<br>b</b>`) is written `**a\nb**`,
   which is two lines with literal asterisks. The same goes for links and every other style. The styles need closing before
   the newline and reopening after it. `fixtures/zimwiki/adv-markup-across-lines` shows the reader's side.

5. **Nested styles that Zim can't nest are written anyway.** `src/writer.rs`, `src/rescribe.rs:658-663`.
   `src/inline.rs:3-7` says an element can't contain its own kind; the writer doesn't act on that.
   - Bold in bold: `**a **b** c**` reads as bold `a `, text `b`, bold ` c`.
   - Subscript and superscript share the closer `}`: `Superscript[a, Superscript[b]]` is written `^{a^{b}}` and reads as
     superscript `a^{b` followed by `}`. `x^{y_{i}}` breaks the same way.
   - An empty style (`Bold[]`) becomes the text `****`; empty code becomes `''''`.
   Same-kind nesting and empty styles can be flattened without loss; the scripts need a warning.

6. **An image in a link becomes text.** `src/rescribe.rs:666-679`, `src/writer.rs:257-269`.
   A linked image, such as a Markdown badge, is written `[[url|{{img.png}}]]`. Zim's label parser
   (`nested_inline_parser_below_link`) has no image rule, and neither has `src/inline.rs:129`, so the label reads back as
   the text `{{img.png}}`. No warning. Anchors and links in a label fail alike. Zim's `href` image option
   (`{{img.png?href=url}}`) expresses a linked image.

7. **The rescribe writer drops properties and structure silently.** `src/rescribe.rs`.
   - `colspan` and `rowspan` on cells (591-604): the following cells shift into the wrong columns.
   - `title` on links (666-679); images do warn. `style:align` on paragraphs, `id` on headings (404-414).
   - An image with a `resource` and no `url` is written `{{}}` (686-691). `Document::resources` is never looked at.
   - A line break in a heading or list item becomes a space in the writer's `inline`; `text_only` (512-519) doesn't notice.
   - Two line breaks in a row in a paragraph leave a blank line, so the paragraph splits in two.
   - A checked item in an ordered list (521-526) becomes a checkbox item, so the list reads back as unordered.
   Warning about every property that isn't consumed would cover most of these.

## Should fix

8. **A header cell that ends in `<` loses it.** `src/writer.rs:213-227`, `src/block.rs:435-441`.
   `Text("a <")` in a header is written `| a < |`, which reads as `a` with wrapping on. Escaping doesn't help, since Zim
   tests the raw cell, so this needs a warning.

9. **Delimiters at the edges of other constructs.** `src/writer.rs`; the text survives but the structure moves.
   - An empty heading is written `======  ======` and reads back as a heading titled `=` (`src/block.rs:560-563`, as in Zim).
   - Bold text ending in `*`, italic in `/`, code in `'`: `**a***` reads as bold `a`, then text `*`. A bare URL ending in `/`
     inside italics (`//http://a.b///`) loses its last slash.
   - Image alt text containing or ending in `}`: `{{a.png|set {x}}}` reads as alt `set {x`, then `}`.
   - Link targets or labels containing `]]`, targets containing `|` or starting with `[`, labels starting or ending in `|`.

10. **`'''` with one blank line reads like an empty block.** `src/block.rs:602`, `src/writer.rs:342-358`.
    The body `\n` and the empty body both give content `""`, and the writer writes no line for `""`. So `'''\n\n'''` comes
    back as `'''\n'''`. Zim keeps the newline. This is the only loss I found that starts from ZimWiki input.

11. **A fixture asserts a deviation from Zim.** `fixtures/zimwiki/list-after-nested/expected.json`.
    For `1. a\n\t* b\n* c`, Zim's `parse_list_lines` pops the nested list and doesn't check the kind, so `c` is the second
    item of the numbered list. The fixture expects a new bullet list. `lib.rs` documents the choice, and it does keep the
    author's bullet, but the suite is meant for any implementation and the description doesn't mention the difference.
    `adv-empty-link` also differs from Zim (which drops `[[]]`), justified by losslessness; it should say so too.

## Minor

12. No fixture covers any writer case above, and `src/tests.rs` only round-trips parsed samples. A test over hand-built
    ASTs would have found 2-6 and 8.
13. Weak assertions: `list-unicode-bullet` and `list-letters` don't check `zimwiki:marker`, and `code-object` doesn't check
    `zimwiki:object-params`, which are the source details those constructs add.
14. `src/rescribe.rs:465-467`: if a transform changes `language` on a code block read from `{{{code:`, the old
    `zimwiki:object-params` wins and the change is lost.
15. `reader-ast`, `reader-streaming`, `reader-batch` and `writer-*` in `Cargo.toml` gate nothing outside `rescribe.rs`. This
    predates the rewrite, and many sibling crates do the same.
16. `src/block.rs:227-242`: a page header waiting for its next line is re-read from its start at every feed that completes
    a line, so a header with very many continuation lines takes quadratic time in `StreamingParser`.

## Checked and fine

- Inline rules: order of alternatives, first-closer matching, `(?!x)` after openers, `.+?` against `.*?`, tags after
  whitespace only, no links, images or anchors in labels, `[[...]]]` bracket return, pipe stripping, image options.
- `url_link_re` and `match_url_link`: `\b` applying to URLs only, `__` exclusion, domain underscore rule, trailing
  punctuation, parentheses and entities, the email suffix rules, and retrying after a rejected match.
- Blocks: heading closing signs, five-dash rule after a newline, fence matching by indentation, tables with blank lines
  between their first rows, pipe runs at row ends, escapes against `encode.py`, list nesting with uneven indentation.
- The deviations listed in `lib.rs` are real and correctly described. I found no undocumented one in the parser that
  matters, apart from 10.
- `parse()` builds the tree from block units, not `Event`s. `events()` pulls one unit at a time. `StreamingParser` holds
  only the open construct; an unclosed fence holds the rest, which the format forces and the docs say.
- No tokenizing in the `rescribe` module. The code is compact, without dead code that I found.
- The other changed `expected.json` files are right against Zim's source. None bends to a parser bug.

## Verdict

**Commit after fixes.** The parser is a sound implementation of Zim's grammar and needs no rewrite. The writer needs 1-7
first: ordinary documents converted to ZimWiki lose styles, code and table structure without a warning.
