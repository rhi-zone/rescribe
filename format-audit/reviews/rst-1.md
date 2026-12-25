# rst review

References: the reStructuredText Markup Specification (docutils.sourceforge.io), docutils master `states.py`,
`directives/tables.py` and `directives/__init__.py` (copies in `rst-review-ref/`), and pandoc 3.7 on small samples. I could not
fetch the directives and roles documentation; statements about directives come from the docutils source.
Findings come from reading the code; I ran none of the crate's code. Paths are relative to `crates/formats/rst-fmt/`
unless they start with `fixtures/`.

The parser is a real one: a line-fed block machine with a frame stack and one pending leaf, and a single forward scan for
inlines. It is shared by all three reader APIs, and streaming is genuine. The problems are departures from the grammar
and losses in the IR translation.

## Must fix

1. **The spec's own block quote example parses wrongly.** `src/block.rs:848-860`, documented as a choice in
   `src/lib.rs:14-17`. Spec, "Indentation": "The least indented line of a block sets the reference indentation", with

       Another top-level paragraph.

               This paragraph belongs to a second-level block quote.

           This paragraph belongs to a first-level block quote.

   The result must be quote(quote(para), para). `fit` keeps the frame opened by the first line and lowers its indent, so
   both paragraphs become siblings in one quote. `parse()` gives a `rst::inconsistent-indent` diagnostic for valid input.
   The same applies to definition, field, footnote and directive bodies whose first line is indented more than a later one.
   Pandoc flattens this too, so the harness can't show it. The format needs lookahead to the end of the indented block;
   `events()` only has to look at the indentation of the lines ahead. No fixture covers it.

2. **A paragraph that starts with a role can become a field list.** `src/block.rs:306-323`.
   ``:sub:`x` is the value: three`` becomes a field named ``sub:`x` is the value`` with the body `three`. docutils'
   `field_marker` pattern forbids a colon before a backquote inside the name (`:(?!([ `]|$))`), so this is a paragraph;
   pandoc agrees. The comment on line 316 states the rule, but the code only declines to end the name there and goes on
   looking for a later colon.

3. **URLs that end in `_` are lost.** `src/inline.rs:180-184, 821-832`, `src/block.rs:1648-1660`.
   `` `a <https://e.org/Foo_>`_ `` becomes an alias to a target named `https://e.org/Foo`, which doesn't exist, so the IR
   gets an `rst:reference` span and no URL. docutils excludes anything that matches its URI pattern (`phrase_ref`), and
   pandoc gives the link. `.. _b: https://e.org/Bar_` likewise becomes an indirect target; docutils only treats a simple
   name or a backquoted phrase followed by `_` as indirect (`explicit.patterns.reference`). Pandoc has this second bug.
   In the same function (line 1646) a phrase that spans lines is joined without a space: `` `two⏎   words`_ `` names
   `twowords`.

4. **`csv-table` and `list-table` are written back as invalid RST.** `src/rescribe.rs:399-410, 1251-1262`.
   Both become a `table` node with the remaining options in `rst:options`, and the writer always emits `.. table::`. That
   directive accepts only `class`, `name`, `align`, `width` and `widths`; `stub-columns`, `delim`, `quote`, `escape`,
   `keepspace`, `encoding`, `file` and `url` are errors there, so docutils rejects the whole table. Worst case:
   `.. csv-table:: T` with `:file: data.csv` turns into `.. table:: T` with `:file:` and an empty comment as the body.
   There is no fidelity warning. Also in `csv-table`: the title is not parsed as inline markup (line 469; docutils
   `make_title` calls `inline_text`), and `:escape:` is ignored (`src/directives.rs:4`).

5. **The content of unknown directives is rewritten.** `src/block.rs:568-584, 1765-1798`, `src/writer.rs:1017-1034`.
   Whether a body is verbatim depends on a fixed list of names; every other body is parsed as RST, without a diagnostic.
   `.. plantuml::` with `a *-- b`, `if x`, `  y` comes back as `a \*-- b`, with `y` moved into a separate block quote.
   docutils reports an unknown directive and keeps its source as a literal block. Parsing the body is useful for
   containers such as Sphinx's `only`, but then the source must be kept too, or the loss reported.

6. **Things disappear in `src/rescribe.rs` without a fidelity warning.**
   - Line 68: all parse diagnostics are discarded.
   - Line 315: substitution definitions are dropped. An unused `.. |x| replace:: text` vanishes with its text; a used one
     is inlined and the definition is gone on the way back.
   - Lines 1218-1247: when a figure's image sits in a wrapper node, the whole wrapper is skipped. A link around the image,
     or text next to it, is lost.
   - Line 1290: table children that aren't rows or a caption.
   - Lines 732-751: `Document::metadata` and `Document::resources` are never read. An image with only a `resource`
     property becomes `.. image::` with no URI.

7. **Images don't survive RST → IR → RST inside links and unwrapped bodies.** `src/rescribe.rs`.
   - `|logo|_` reads as link(image). On writing, the image becomes a substitution reference inside a link, where
     `writer.rs:1100` writes its plain text. The output is `` `image-1 <url>`_ ``: a generated name shown as the link text.
     The only warning says markup was simplified. RST can express this as `|image-1|_`.
   - `body()` (line 146) unwraps a single paragraph in a cell, definition, field or footnote, but `is_inline` (line 775)
     doesn't include images. `See |logo| here.` in a table cell comes back as paragraph, image directive, paragraph.

## Should fix

8. **`parse()` builds its tree from `Event` values.** `src/parse.rs:66-285`: `TreeBuilder::push` matches on `Event`, `close` on
   `Tag`. CLAUDE.md forbids this. `into_owned` (line 345) goes tree → events → tree as well. The machine already takes a
   `Sink`, so a sink with typed methods would let the tree be built directly.
9. **`+` options are not recognized.** `src/block.rs:354-359, 397`. The spec lists "Old GNU-style 'plus' options" and docutils
   has `(-|\+)`. `+a         Output all.` becomes a paragraph.
10. **Roles derived from `code` or `raw` lose backslashes.** `src/inline.rs:188-190`. Only `code`, `math` and names starting with
    `raw-` are verbatim. After `.. role:: py(code)`, ``:py:`"\n"` `` yields `"n"`; pandoc keeps the backslash. A role must be
    declared before its use, so the machine can record the declarations; the `raw-` prefix is a guess about names. For the
    same reason the IR takes a raw role's format from its name (`rescribe.rs:548`) and not from `:format:`.
11. **`events()` and `StreamingParser` drop every diagnostic and span.** `src/batch.rs:42-46`, `src/events.rs` (`Queue`,
    `OwnedQueue`). The default `Sink::diagnostic` does nothing, and neither API's docs say so.
12. **An embedded alias defines no name.** `src/targets.rs:203-219` handles only `LinkKind::Embedded`. In
    `` `Click <x_>`_ and Click_ `` the second reference is unresolved, though docutils adds the name for both forms.
    `RefKind::Alias` also doesn't record `__`, so `` `Click <x_>`__ `` is written with `_` and starts defining a name.
13. **`parsed-literal` is a plain literal** (`src/block.rs:576`), so its inline markup and references stay as raw characters, with no
    diagnostic. COVERAGE.md leaves it unchecked, as it does docinfo, so the vertical isn't complete.
14. **Verbatim roles are written unescaped.** `src/writer.rs:263-265`. A `math_inline` or `code` role whose content has a
    backquote followed by a space or punctuation closes early and truncates the content, without a warning.
15. **A wrapped image URI gets a space.** `src/block.rs:1759-1762` joins argument lines with a space, but docutils' `uri()` removes
    unescaped whitespace: `.. image:: long/⏎   path.png` must give `long/path.png`.
16. **Skipped title levels are not reported.** `src/block.rs:1470-1477`. With styles `=`, `-`, `~` in use, a new style right
    after an `=` title gets level 4. docutils reports "Inconsistent title style: skip from level 1 to 4".

## Fixtures

I checked all 16 corrected files against the spec and docutils. **All 16 are right, and none bends to the parser**; the old
versions described the old parser's defects. That includes the less obvious ones: the default `alt` of a substituted image is
the substitution name (docutils passes `alt=self.parent['names'][0]`), and the title of a generic admonition is content.
The new fixtures are correct too. Remaining problems:

- `image-props` and `table-props` assert `rst:options` as one string, `"width: 200px\nheight: 80px"`. Neither
  `fixtures/spec.md` nor COVERAGE.md defines that encoding, so another implementation can't know it. A map would be
  unambiguous.
- `role-options` (unchanged) expects a plain span for a role derived from `code`; docutils and pandoc give code in
  that language. It asserts the behavior in finding 10.
- `topic` and `sidebar` (unchanged) assert only that `/0/0` is a paragraph. That is now the title; neither title nor
  body text is checked.
- `adv-heading-mismatch` (unchanged) has no assertions.
- Nothing covers findings 1, 2, 3, 5 or 9.

## Unconfirmed

- `rescribe::parse` and `rescribe::emit` recurse per nesting level (`Reader::blocks`, `Translator::blocks`), unlike the
  crate's own walk and drop, and may overflow the stack on `"- "` repeated 50,000 times.

## Verdict

**Commit after fixes.** The architecture is sound and the fixtures are a clear gain, so a rewrite isn't warranted. Fix 1-7
first: 1-3 misread valid input, and 4-7 lose or corrupt content without an adequate warning. Add a fixture for each reader
fix.
