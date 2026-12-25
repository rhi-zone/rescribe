# Org-mode Fixture Coverage

A fixture suite is complete when all items below are checked.
See `fixtures/spec.md` for category definitions.

**Coverage-completeness caveat (2026-07-28):** the checklist below is a hand-curated list of
constructs, not yet verified against a spec-derived, machine-readable construct index. An
audit of `fixtures/docbook/COVERAGE.md` and `fixtures/jats/COVERAGE.md` against authoritative
element indexes found hundreds of element names enumerated nowhere, moving denominators
mid-session purely from incidentally-noticed gaps -- a ratio over a hand-written list like this
one is not a coverage measurement. See `docs/format-audit.md`'s "Construct Coverage (CC)"
section for the full evidence; this format's `CC` status there is `U` (unverified) until a
construct registry (in design, see `docs/adr/`) checks this list against the format's own
spec.

## Properties for what only Org has

`expected.json` asserts these encodings. An implementation needs them to pass.

| Property | On | Value |
|----------|----|-------|
| `org:cookies` | `table` | One line for each row that holds only alignment and width cookies, such as `<l>` or `<r10>`. Such a row is not in the table's children. A line is the row's 0-based index among the source's cell rows (rules don't count, cookie rows do), then `\|` and the text of each cell: `1\|<l>\|<r>\|<10>`. |
| `org:rules` | `table` | For each rule (`\|---+---\|`), the number of the source's cell rows above it, cookie rows included, separated by blanks: `0 1 3`. Absent if there are no cookie rows and the only rule, if any, is the one that makes the header. |
| `org:tblfm` | `table` | The values of the `#+TBLFM:` lines, joined by line ends. |
| `org:indent` | `list`, `definition_list` | Columns that the bullets are further in than those of the item around the list, or than the margin. Absent if it is the default: the length of that item's bullet plus one, and 0 outside items. |
| `org:bullet` | `list_item`, `definition_list`, `definition_term` | On a `definition_list` or unordered `list`, the first item's bullet if it is not `-`; on an ordered `list`, `)` if its numbers end in that. On an item or term, its bullet if it is not the one that follows from the first item (the same one or the next number). |
| `org:metadata` | `raw_block` | `true` for a keyword that is also in the document's metadata, but is not at the top of the document. |
| `org:keywords` | document metadata | The keys of the keywords at the top as they are spelled, separated by blanks. Absent if they are in capitals and alphabetical order. |

## Block constructs
- [x] paragraph — `paragraph`
- [x] heading h1 (* Heading) — `heading-h1`
- [x] heading h2 (** Heading) — `heading-h2`
- [x] heading h3 (*** Heading) — `heading-h3`
- [x] unordered list (- or + or *) — `list-unordered`
- [x] ordered list (1. or 1)) — `list-ordered`
- [x] definition list (- term :: desc) — `definition-list`
- [x] blockquote (#+BEGIN_QUOTE … #+END_QUOTE) — `blockquote`
- [x] center block (#+BEGIN_CENTER … #+END_CENTER) — `center-block`
- [x] code block (#+BEGIN_SRC … #+END_SRC) — `code-block`
- [x] source block without language — `src-block-no-language`
- [x] example block (#+BEGIN_EXAMPLE … #+END_EXAMPLE) — `code-block-no-lang`
- [x] horizontal rule (-----) — `horizontal-rule`
- [x] table — `table`
- [x] figure / caption block (#+CAPTION: before image, table, or code block; optional #+NAME:) — `figure`
- [x] footnote definition ([fn:1] def) — `footnote-def`
- [x] footnote reference ([fn:1]) — `footnote-ref`
- [x] metadata / document keywords (#+TITLE:, #+AUTHOR:, etc.) — `metadata`
- [x] keywords after a comment or other blocks — `metadata-after-comment`, `metadata-late`
- [x] keyword spelling and order — `metadata-order`
- [x] verse block (#+BEGIN_VERSE … #+END_VERSE) — `verse-block`
- [x] comment block (#+BEGIN_COMMENT … #+END_COMMENT) — `comment-block`
- [x] export block (#+BEGIN_EXPORT … #+END_EXPORT) — `export-block`
- [x] special block (#+BEGIN_{NAME}) — `special-block`
- [x] drawer (:LOGBOOK: … :END:) — `drawer`
- [x] property drawer (:PROPERTIES: … :END: under heading) — `property-drawer`
- [x] dynamic block (#+BEGIN: name … #+END:) — `dynamic-block`
- [x] fixed-width area (: line) — `fixed-width`
- [x] comment line (# comment) — `comment-line`
- [x] keyword line (#+KEY: value) — `keyword-line`
- [x] horizontal rule (distinct from comment) — (covered by `horizontal-rule`)
- [x] list item with checkbox (- [ ] / - [X] / - [-]) — `checkbox-list`
- [x] list item with tag — `definition-list`
- [x] other bullets (+, indented *, 1)) — `list-bullets`
- [x] ordered list with counter ([@3]) — `ordered-list-counter`
- [x] nested list — `nested-list`
- [x] items at uneven indentation — `list-uneven-indent`
- [x] bullets of a definition list — `definition-list-bullets`
- [x] table with alignment row (|---|) — `table-alignment`
- [x] affiliated keyword (#+CAPTION: before table) — `affiliated-keyword`
- [x] other affiliated keywords, short caption, orphaned keyword — `affiliated-attributes`
- [x] table formula — `table-formula`
- [x] Babel call (#+CALL:) — `call-line`
- [x] table.el table — `table-el`
- [x] LaTeX environment — `latex-environment`
- [x] clock — `clock`
- [x] diary sexp — `diary-sexp`
- [x] footnote definition with several elements — `footnote-def-blocks`
- [x] affiliated keyword above a second footnote definition — `footnote-def-affiliated`
- [x] property drawer of the document — `property-drawer-document`
- [x] protective commas in blocks — `code-block-escape`
- [x] 15 or more stars (inlinetask only with org-inlinetask) — `heading-inlinetask`
- [x] list with mixed bullets — `list-mixed-bullets`

## Inline constructs
- [x] emphasis (/text/) — `emphasis`
- [x] strong (*text*) — `strong`
- [x] strikethrough (+text+) — `strikeout`
- [x] underline (_text_) — `underline`
- [x] subscript (_{text} or _char) — `subscript`
- [x] superscript (^{text} or ^char) — `superscript`
- [x] inline code (~text~) — `code-inline`
- [x] verbatim (=text=) — `rare-code-inline-equals`
- [x] link ([[url][description]]) — `link`
- [x] link without description — `link-bare`
- [x] plain and angle links — `link-plain-angle`
- [x] image (inline [[file:img.png]]) — `image`
- [x] footnote inline ([fn:: text]) — `footnote-variants`
- [x] line break (\ at end of line) — `line-break`
- [x] timestamp (<YYYY-MM-DD>) — `timestamp-active`
- [x] inactive timestamp ([YYYY-MM-DD]) — `timestamp-inactive`
- [x] date range (<date1>--<date2>) — `date-range`
- [x] macro ({{{macro(arg)}}}) — `macro`
- [x] citation ([cite:@key]) — `citation`
- [x] target (<<target>>) — `target`
- [x] radio target (<<<target>>>) — `radio-target`
- [x] entity (\alpha, \nbsp, etc.) — `entity`
- [x] LaTeX fragment \(...\) — `latex-fragment`
- [x] export snippet (@@backend:raw@@) — `export-snippet`
- [x] display math (\[…\], $$…$$) — `math-display`
- [x] LaTeX command — `latex-macro`
- [x] inline source block — `inline-src`
- [x] inline babel call — `babel-call`
- [x] statistics cookie — `statistics-cookie`
- [x] subscript and superscript without braces — `script-bare`
- [x] diary timestamp (<%%(sexp)>) — `timestamp-diary`
- [x] citation style, prefixes and suffixes — `citation-full`
- [x] \_ space entities — `entity-space`
- [x] radio link — `radio-link`, `radio-target-markup`
- [x] objects allowed in table cells — `table-cell-objects`
- [x] math and plain links before non-ASCII punctuation — `unicode-punctuation`
- [x] no line break in a link description — `link-description-backslashes`
- [x] plain links in descriptions, angle link over two lines — `link-in-description`

## Properties
- [x] heading TODO keyword — `rare-heading-todo`
- [x] heading DONE keyword — `heading-done`
- [x] heading priority ([#A]) — `heading-priority`
- [x] heading tags (:tag1:tag2:) — `heading-tags`
- [x] heading comment keyword — `heading-comment`
- [x] heading archived — `heading-archived` (ARCHIVE tag extracted into org:tags)
- [x] code block language — `code-block`
- [x] code block header arguments (:results, :exports, :var) — `code-block-header`
- [x] code block name (#+NAME:) — `code-block-name`
- [x] table column alignment cookies — `table-cookies`
- [x] link type (file:, http:, id:, custom-id:, fuzzy) — `link-types`
- [x] footnote labeled vs inline vs anonymous — `footnote-variants`
- [x] property drawer key/value pairs — `property-drawer`
- [x] planning (SCHEDULED, DEADLINE, CLOSED on one line) — `planning`
- [x] planning keyword on a second line — `scheduled-deadline`
- [x] custom TODO keywords (#+TODO:) — `heading-todo-custom`
- [x] #+TODO: below the headings it applies to — `heading-todo-late`
- [x] document metadata (#+TITLE, #+AUTHOR, #+DATE, #+EMAIL, #+LANGUAGE, #+OPTIONS) — `metadata`

## Composition (integration)
- [x] nested markup — `rare-nested-markup`
- [x] heading with inline formatting — `integration-heading-inline`
- [x] table cell with inline formatting — `integration-table-inline`
- [x] list item containing a code block — `integration-list-code`
- [x] blockquote containing a list — `integration-blockquote-list`
- [x] footnote containing inline markup — `integration-footnote-markup`
- [x] nested lists (unordered inside ordered) — `integration-nested-lists`
- [x] definition list inside a blockquote — `definition-in-blockquote`
- [x] nested blockquote (#+BEGIN_QUOTE inside #+BEGIN_QUOTE) — `blockquote-nested`
- [x] affiliated keyword before a table — `integration-caption-table`

## Adversarial
- [x] empty document — `adv-empty`
- [x] unknown block type — `adv-unknown-block`
- [x] unmatched markup delimiter — `adv-unmatched-markup`
- [x] malformed table (missing closing |) — `adv-malformed-table`
- [x] heading at max depth then deeper — `adv-deep-headings`
- [x] link with no description — `adv-link-no-desc`
- [x] footnote reference to undefined label — `adv-undef-footnote`
- [x] drawer without closing :END: — `adv-unclosed-drawer`
- [x] block without closing line — `adv-unclosed-block`
- [x] dynamic block without closing line — `adv-unclosed-dynamic-block`
- [x] emphasis markers without valid borders — `emphasis-borders`

## Pathological
- [x] document with hundreds of headings — `path-many-headings`
- [x] very large table — `path-large-table`
- [x] deeply nested lists — `path-deep-list`
- [x] many footnotes — `path-many-footnotes`
- [x] very long paragraph — `path-long-paragraph`
