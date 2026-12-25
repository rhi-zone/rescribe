# html, second review

Paths are relative to `crates/formats/html-fmt/`. "Run" means reproduced with a copy of `vtarget/release/probe-html` built
at 21:50:23, after the last source change (21:47:37). Everything else comes from reading the code. No cargo command was
run; the author's log `out-r6/html/test.log` shows 66 passing tests, but I did not repeat that. The probe has no output for
fidelity warnings, so statements about missing warnings rest on the code.

## Must change before commit

1. **The writer ignores most IR properties without a warning.** `src/rescribe/write.rs`, `convert_node` and
   `convert_node_content`: nothing compares a node's properties with those that were written. Full list below. Other
   crates do this generically, e.g. `lost_props` in `crates/formats/creole/src/rescribe.rs:321`. The same approach, a list
   of written properties per kind and a warning for the rest, covers the whole list, including future properties.

2. **Input that ends inside a tag disappears without a fidelity warning** (run). html5ever discards the unfinished tag and
   sends only the parse error "Saw EOF in state …". `src/sink.rs:1151` treats only "Duplicate attribute" as a loss, so the
   code is `html::parse-error`, which `src/rescribe/read.rs:28` skips. One missing quote is enough:
   `<p>keep</p><a href="u>the rest of the document</a><p>gone</p>` gives a document with only "keep" and no warning.
   This is what is left of finding 4, and the case that can lose the most.

3. **A `<frameset>` that replaces the body discards its content unreported** (run). `src/sink.rs:1107`,
   `remove_from_parent`, detaches the body without a diagnostic.
   `<div id=a><title>T</title><!--note--><svg></svg><frameset><frame src=u></frameset>` loses the div, title, comment and
   drawing. `src/lib.rs:40-43` promises a diagnostic for each missing tag, so that text is wrong too.

4. **`Writer` puts text in the wrong place after a late `<body>` tag** (run).
   `x<body class=a><table>y</table>z`: `emit()` gives `xy<table></table>z`, `Writer` gives
   `x<body class="a"><table></table>yz`. The inserted tag settles the text node `x`, which is then forgotten. When `y`
   arrives as `TextAppended`, `src/writer.rs:192-195` adds it at the end of the innermost element, after the waiting
   table, though the parser put it before.

5. **`Writer` writes late attributes into `<plaintext>`** (run). `<p>x<html lang=en><plaintext>y` ends in
   `<plaintext>y<html lang="en">`: `lang` is lost and the tag becomes visible text. `src/markup.rs`, `raw`, does not look at
   `plaintext`. Rare, but `emit()` gets it right.

6. **Open Graph names change silently on writing.** The reader stores `og:image` as `image` (`src/rescribe/read.rs:171`), and the
   writer turns that into `<meta name="image">` (`src/rescribe/write.rs:147-155`), which no Open Graph consumer reads. Only
   keys that still start with `og:` get `property`; others, such as `article:author`, become `name` too. A lone `og:title`
   becomes `<title>`. `metadata_survives_a_full_document` misses this because its only Open Graph entry is an `og:title`
   next to a `<title>`, the one case that keeps its prefix.

## Should change

7. **White space that is an element's only content is dropped without a warning** (run). `src/rescribe/read.rs:1007`,
   `tidy_text`, looks only at siblings within the same parent. `<p><em>a</em><span> </span><em>b</em></p>` and
   `<p>a<b> </b>b</p>` both become "ab". The version in HEAD dropped more white space, so this is not a regression.

8. **The cut at 500 levels joins words.** Below it every element is replaced by its content, paragraphs and cells too.
   600 nested `div` around `<p>one</p><p>two</p><table><tr><td>c<td>d</table><a href=u>l</a>` gives one text node
   "onetwocdl" (run). There is one warning for the whole document, without a count or position. The test uses only
   `x<br>` and cannot show this. The options: keep the subtree as raw HTML, which is lossless for HTML but opaque to other
   writers, or keep flattening but separate blocks. That is a design decision for the author.

9. **The position of a dropped construct is only in the message text.** `src/rescribe/read.rs:30-34` formats "(at byte N)",
   although `FidelityWarning` has a `span` field and `at()`.

10. **Comments are dropped with a warning although they could be kept** as raw HTML, as is done for `<svg>`.
    `src/rescribe/read.rs:313`. CLAUDE.md asks for verbatim preservation where it is possible. COVERAGE.md lists comments as
    missing.

11. Small:
    - Attributes on an end tag (`</p x=1>`, run) and NUL characters (`a\0b`, run) are dropped with a parse error only.
      The documentation in `src/lib.rs` claims that every missing attribute is reported as dropped.
    - `http-equiv` on a `<meta>` that also has `name` and `content` is lost: `keep_or_report_attrs` counts it as read.
    - An unknown node kind passes its `id`, `classes` and `html:attr:*` to its child if the child is a single element
      (`write.rs:272`), and loses them otherwise.
    - The root `Cargo.toml:138` still lists `markup5ever_rcdom`, and `fuzz/Cargo.lock:544` still has it under `html-fmt`.

## Properties the HTML writer ignores without a warning

Written today, on nodes that become one element: `id`; `classes`, `html:lang`, `html:dir`, `html:style` and `html:attr:*`
if they are strings; and per kind `level`, `language`, `content`, `ordered`, `start`, `colspan`, `rowspan`, `format`, `url`,
`resource`, `alt`, `title`, `label`, `math:source`, `math:format`, `html:tag`. All others are ignored.

Standard properties (`rescribe-std`, `rescribe-math`):

| Property | Where | Effect |
|---|---|---|
| `style:font`, `style:size`, `style:color`, `style:bg_color`, `style:weight`, `style:align` | every kind | a colored span becomes a bare `<span>` |
| `align` | table cells, blocks | alignment lost |
| `layout:page_break`, `layout:column`, `layout:float` | every kind | a page break becomes a plain `<hr>` or `<div>` |
| `quote_type` | `quoted` | single quotes become `<q>`, read back as double |
| `checked` | `list_item` | a task list becomes a plain list; the state is lost |
| `list_style`, `tight` | `list` | numbering style and spacing lost |
| `start` | `list` with `ordered` false or absent | ignored |
| `level` above 6 or below 1 | `heading` | written as `h6`; level 0 too |
| `title` | every kind but `link`, `image` and `abbr` spans | ignored |
| `url` | `image` that also has an embedded `resource` | the original address is lost |
| `md:*` constants | every kind | source formatting lost |
| `math:*` other than `math:source` and `math:format` | `math_inline`, `math_display` | ignored |
| `field:*`, `date`, `value:*`, `position:*`, `chart:*`, `ooxml:chart-xml`, `odf:chart-xml` | kinds the writer does not know | the warning names only the node kind, not the lost values |

Not in the standard list, but set by readers in this repository:

- Styles: `style:background`, `style:border`, `style:variant`, `style:line-height`, `style:text-indent`,
  `style:margin-top`, `-right`, `-bottom`, `-left`, `style:keep-together`, `style:keep-with-next`.
- HTML's own namespace, under names this writer does not know: `html:class` (docbook, fb2, djot, biblatex),
  `html:attrs` (mediawiki, twiki).
- `html:tag` on every kind but `div` and `span`, except `i`, `b`, `s` and `strike` on their own kinds.
- Tables: `column_alignments` (markdown, commonmark, multimarkdown), `columns` (typst).
- Images: `width`, `height` (jira) and `src` (odf). With `src` alone the result is an `<img>` without an address.
- Others: `checkbox` (org), `class`, `role`, `target`, `attribution`, `list:style` (asciidoc), `lang` (rtf),
  `math:flavor` (asciidoc, markua), `notes`, `slide` (pptx).
- Every format namespace: `docx:*`, `rtf:*`, `odf:*`, `tei:*`, `docbook:*`, `jats:*`, `org:*`, `rst:*` and so on.

This second group comes from a search for literal names, so it may be incomplete.

Ignored because of the node, whatever the property:

- `id`, `classes` and all other attributes on `text`, `soft_break`, `raw_block`, `raw_inline` and MathML nodes, because these
  do not become an element.
- `classes` on LaTeX math, `footnote_ref` and `footnote_def`, and `id` on `footnote_def`: the writer's own value wins.
- Known string properties with another type, such as `classes` as a list, which is how `rescribe-std` documents it.
- All properties of the root node, and resources in `doc.resources` that no node refers to.
- Metadata `charset` and `content-type`. This is deliberate and commented; the output is always UTF-8.

## The first review's findings

| Finding | Cause fixed | Would a test or fixture catch it |
|---|---|---|
| 1 repeated `<body>`/`<html>` | yes, `next_own_id` | yes: `late_body_attributes_survive_the_writer`, fixture `adv-repeated-body`. Not items 4 and 5 above |
| 2 MathML integration point | yes, in parser and serializer | yes: `html_inside_foreign_elements`, fixture `mathml-html-annotation` |
| 3 SVG title | yes | yes: `svg_title_is_not_the_document_title`, fixture `metadata-title-svg` |
| 4 unreported recovery loss | the four reported cases; not items 2 and 3 above | those four: `dropped_input_is_reported`, `loss_in_error_recovery_is_reported` |
| 5 metadata not written | yes, except item 6 | yes, except item 6: `metadata_survives_a_full_document` |
| 5 raw content, missing resource | yes, warned | yes: `unwritable_content_is_reported` |
| 5 doctype identifiers | yes | yes: same metadata test, fixture `metadata-doctype` |
| 5 `rowspan="0"` | yes | yes: `attributes_survive_a_round_trip`, fixture `table-caption` |
| 6 diagnostics in `events()` and `StreamingParser` | yes, `on_diagnostic`, documented | yes: `dropped_input_is_reported` compares all three readers |
| 7 unused dependency | in the crate; see item 11 | not applicable |
| 7 fuzzing the crate's own tree | partly: `html_reader` compares the reader APIs. Nothing fuzzes `parse(emit(tree))`, which CLAUDE.md requires | no |
| 7 `<caption>` | yes | yes: fixture `table-caption` and the round-trip test |
| 7 recursion | yes, both directions | reader: `deep_nesting_does_not_overflow_the_stack`. Writer: no test |
| 7 `li` in `foreignObject` | yes | yes: `html_inside_foreign_elements` |
| 7 tags inside `<select>` | documented and reported | yes: `dropped_input_is_reported` |
| `button` substitution guard | added | yes: `hiding_changes_nothing`, 4,000 random documents |

The fuzz target `html_reader` skips the `Writer` comparison whenever there are late attributes, so it cannot find items 4 and
5. It could compare the parsed trees instead, as the fixture test in `rescribe-fixtures` does.

## What the fixes added

- **Late attributes:** correct for one or several tags, before or after a table, and with misnested formatting (run), apart
  from items 4 and 5.
- **MathML integration point:** no problem found. html5ever computes the flag, `shown_name` covers the scope that html5ever
  leaves out, and the serializer resets `foreign` for the same two encodings, ignoring case. Nested tables, misnested
  formatting and `mglyph` inside `annotation-xml` gave the same output from `Writer` and `emit()` (run).
- **Iterative conversion:** the traversal is right in both directions. The problem is what the cut does, item 8.
- **`html::dropped` as warnings:** the mapping works and tags without effect are not reported. The gaps are in what the parser
  marks as dropped, items 2 and 3.

## Verdict

Commit after fixes: items 1 to 6. Parser, tree and MathML handling are sound. What remains is unreported loss at the edges
and two placement errors in `Writer` that came with the late attributes. Each fix needs a test; the inputs above can be used
directly.
