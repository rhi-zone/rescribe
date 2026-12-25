# MediaWiki Fixture Coverage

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

MediaWiki markup reference: https://www.mediawiki.org/wiki/Help:Formatting

## Block constructs

- [x] paragraph -- `paragraph`
- [x] heading h1 (`=`) -- `heading`
- [x] heading h2 (`==`) -- `heading-h2`
- [x] heading h3 (`===`) -- `heading-h3`
- [x] heading h4 (`====`) -- `heading-h4`
- [x] heading h5 (`=====`) -- `heading-h5`
- [x] heading h6 (`======`) -- `heading-h6`
- [x] horizontal rule (`----`) -- `horizontal-rule`
- [x] unordered list (`*`) -- `list-unordered`
- [x] ordered list (`#`) -- `list-ordered`
- [x] nested list (mixed `*` and `#`, 2+ levels) -- `nested-list`
- [x] definition list (`;term :definition`) -- `definition-list`
- [x] preformatted / code block (`<pre>`) -- `code-block`, `pre-block`
- [x] table (wiki table syntax `{| ... |}`) -- `table`
- [x] table with caption (`|+`) -- `table-caption`
- [x] caption after a row -- `rare-table-late-caption`
- [x] table header row (`!`) -- `table-header`
- [x] `<blockquote>` -- `blockquote`
- [x] `<syntaxhighlight>`/`<source>` code blocks -- `syntaxhighlight`
- [x] magic words (`__TOC__`, `__NOTOC__`, etc.) -- `magic-words`
- [x] paragraph continued over lines -- `paragraph-lines`
- [x] `<pre>` with attributes and character references -- `pre-attrs-entities`
- [x] space-indented text with inline markup -- `preformatted-markup`
- [x] indentation (`:`) -- `indent`
- [x] definition on the term's line (`; t : d`) -- `definition-same-line`
- [x] colon inside bold in a term -- `definition-colon-in-bold`
- [x] mixed nested lists (`#*`, `#:`) -- `nested-list-mixed`
- [x] text after a rule -- `rule-with-text`
- [x] `<hr>` -- `html-hr`
- [x] HTML block elements -- `html-div`, `html-list`
- [x] comment on its own lines -- `comment-block`
- [x] redirect -- `redirect`

## Inline constructs

- [x] bold (`'''text'''`) -- `bold`
- [x] italic (`''text''`) -- `italic`
- [x] underline (`<u>text</u>`) -- `underline`
- [x] strikethrough (`<s>text</s>` / `<del>`) -- `strikeout`
- [x] subscript (`<sub>text</sub>`) -- `subscript`
- [x] superscript (`<sup>text</sup>`) -- `superscript`
- [x] inline code (`<code>text</code>`) -- `code-inline`
- [x] external link (`[url text]`) -- `link-external`
- [x] internal link (`[[Page]]`) -- `link-internal`
- [x] link with display text (`[[Page|display]]`) -- `rare-link-display`
- [x] image (`[[File:name.png]]`) -- `image`
- [x] forced line break (`<br>`) -- `line-break`
- [x] nowiki (`<nowiki>text</nowiki>`) -- `nowiki`
- [x] template transclusion (`{{Template}}`) -- `template-inline`, `adv-template`
- [x] reference / footnote (`<ref>`) -- `footnote-ref`
- [x] inline math (`<math>`) -- `math-inline`
- [x] bold and italic together -- `bold-italic`, `rare-apostrophe-italic`
- [x] runs of four and six apostrophes -- `rare-apostrophe-four`, `rare-apostrophe-six`
- [x] apostrophes across tags and lines -- `rare-apostrophe-across-tag`, `rare-apostrophe-line-in-tag`
- [x] one-letter word after a list marker -- `rare-apostrophe-list-word`
- [x] `<b>`, `<i>` -- `html-bold-italic`
- [x] `<del>`, `<ins>` -- `del-ins`
- [x] other inline HTML -- `html-span`
- [x] markup inside `<code>` -- `code-markup`
- [x] link trail -- `link-trail`
- [x] bare URL -- `link-bare`
- [x] external link without text -- `link-external-bare-brackets`
- [x] link to a category or file page (`[[:...]]`) -- `link-category`
- [x] character references -- `entities`
- [x] inline comment -- `comment-inline`
- [x] named reference -- `ref-name`
- [x] inline `<syntaxhighlight>` -- `syntaxhighlight-inline`
- [x] other extension tags -- `extension-tag`
- [x] multi-line template -- `template-multiline`

## Properties

- [x] heading levels h4-h6 -- `heading-h4`, `heading-h5`, `heading-h6`
- [x] link display text (internal) -- covered by `rare-link-display`
- [x] image options and caption -- `image-options`
- [x] table, row and cell attributes -- `table-attrs`
- [x] heading with uneven `=` runs -- `heading-uneven`

## Composition (integration)

- [x] nested lists (2+ levels) -- `nested-list`
- [x] inline markup inside table cells -- `inline-in-table`
- [x] inline markup inside list items -- `inline-in-list`
- [x] table inside a cell -- `table-nested`
- [x] blocks inside a cell -- `table-cell-blocks`

## Adversarial

- [x] empty document -- `adv-empty`
- [x] template / transclusion (parser must not crash or infinitely recurse) -- `adv-template`
- [x] unclosed bold/italic -- `adv-unclosed-bold`
- [x] unclosed bold and italic together -- `adv-unclosed-bold-italic`
- [x] unclosed `<ref>` -- `adv-unclosed-ref`
- [x] table with missing `|}` close -- `adv-table-unclosed`
- [x] unclosed `{{` -- `adv-unclosed-template`
- [x] unclosed comment -- `adv-unclosed-comment`
- [x] misnested tags -- `adv-misnested-tags`

## Pathological

- [x] deeply nested lists (5+ levels) -- `nested-list-deep`
- [x] very wide table (20+ columns) -- `wide-table`
- [x] heading containing inline markup -- `heading-inline-markup`
- [x] heading levels beyond h2 (stress test) -- `rare-heading-deep`
- [x] paragraph with many consecutive inline spans -- `many-inline-spans`

## Oracle

- [x] comprehensive sample -- `oracle`
