# Muse Fixture Coverage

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

The authorities are the Emacs Muse manual and the Text::Amuse (Amusewiki) markup manual. Where
they differ, `crates/formats/muse-fmt/src/lib.rs` says which one applies.

## Block constructs
- [x] paragraph — `paragraph`
- [x] heading h1 (* Heading) — `heading`
- [x] heading h2 (** Heading) — `heading-h2`
- [x] heading h3–h4 (*** / ****) — `heading-h3-h4`
- [x] unordered list (- item) — `list-unordered`
- [x] ordered list (1. item) — `list-ordered`
- [x] definition list (term :: definition) — `definition-list`
- [x] quote block (<quote>) — `blockquote`
- [x] quote by indentation (2–5 columns) — `indent-quote-center-right`
- [x] example block (<example> … </example>) — `code-block`, `example-block`
- [x] example block ({{{ … }}}) — `example-braces`
- [x] verse block (<verse> … </verse>) — `verse-block`
- [x] horizontal rule (---- ) — `horizontal-rule`
- [x] centered block (<center> … </center>) — `center-right`
- [x] right-aligned block (<right> … </right>) — `center-right`
- [x] literal block (<literal> … </literal>) — `literal-block`
- [x] literal block for one exact style (exact="t") — `literal-exact`
- [x] src block (<src lang="…"> … </src>) — `src-block`
- [x] comment (; text or <comment> … </comment>) — `comment`
- [x] table (simple | | | syntax) — `table`
- [x] table header, footer and caption rows — `table-header-footer-caption`
- [x] table alignment row — `table-alignment`
- [x] table column widths (--- 30 ---) — `table-column-widths`
- [x] table rule (|---+---|) — `table-rule`
- [x] table.el grid table, kept as source — `table-grid`
- [x] footnote definition ([1] text) — `footnote`
- [x] secondary footnote ({1} text) — `footnote-secondary`
- [x] footnote with several paragraphs — `footnote-multi-paragraph`
- [x] centered and right-aligned by indentation (6 and 20 columns) — `indent-quote-center-right`
- [x] verse lines (> text) — `verse-marker`
- [x] page break (* * * * *) — `page-break`
- [x] alphabetic and Roman lists, start number — `list-ordered-styles`
- [x] list item with several blocks — `list-multi-paragraph`
- [x] item numbers: continuing and starting lists — `list-numbers`
- [x] blank lines between items — `list-blank-lines`
- [x] list marker too far indented to be one — `right-signature`
- [x] term with several descriptions — `definition-multiple`
- [x] term or first cell starting with an inline tag — `definition-tag-term`
- [x] language block (<[it]>) — `language`
- [x] right-to-left and left-to-right blocks (<<<, >>>) — `direction`
- [x] <biblio>, <play>, <div> — `block-regions`
- [x] tags Emacs Muse evaluates (<lisp>, <command>, <perl>, <php>, <python>, <include>, <markup>,
  <contents>), kept as source — `evaluated-tags`, `evaluated-block`

## Inline constructs
- [x] italic (*text*) — `italic`
- [x] bold (**text**) — `bold`
- [x] inline code (=text=) — `code-inline`
- [x] link ([[url][desc]] or [[url]]) — `link`
- [x] bare URL link — `rare-link-bare`
- [x] underline (_text_) — `underline`
- [x] superscript (<sup>text</sup>) — `superscript-subscript`
- [x] subscript (<sub>text</sub>) — `superscript-subscript`
- [x] strikethrough (<del>, <strike>) — `strikethrough`
- [x] footnote reference ([1]) — `footnote`
- [x] line break (<br>) — `line-break`
- [x] anchor (#name) — `anchor`
- [x] image ([[file.png]]) — `image`
- [x] <em>, <strong>, <code> — `inline-tags`
- [x] bold italic (***text***) — `bold-italic`
- [x] punctuation that is not markup — `emphasis-in-word`
- [x] no-break space (~~) — `nbsp`
- [x] <verbatim> — `verbatim`
- [x] <class>, <sc>, <sf> — `inline-class-smallcaps`
- [x] language, <<< and >>> spans — `language`, `direction`
- [x] <ruby> — `ruby`
- [x] <cite>, <math>, inline <literal> — `cite-math-literal`
- [x] image options and caption — `image-options`
- [x] image as link description — `image-link`
- [x] link to an image (URL:) — `link-to-image`

## Properties
- [x] heading anchor (#name above or below the heading) — `heading-anchor`, `heading-anchor-below`
- [x] link title — `link-title`
- [x] image alt text — `image` (via [[img][alt]] syntax)
- [x] code block language — `src-block`
- [x] document header directives (#title, #author, #date, #desc, #keywords) — `document-header`
- [x] table column alignment — `table-alignment`
- [x] tag attributes (<div id= style=>, <class name=>, <src lang=>, <literal style=>, <cite type=>) —
  `block-regions`, `inline-class-smallcaps`, `src-block`, `cite-math-literal`

## Composition (integration)
- [x] heading followed by list — `heading-followed-by-list`
- [x] nested lists — `nested-lists-two-columns`
- [x] list items one column apart stay in the same list — `nested-lists`
- [x] blockquote containing a list — `blockquote-list`
- [x] list item containing inline code — `list-inline-code`
- [x] verse block with multiple stanzas — `verse-multi-stanza`
- [x] link inside bold — `link-in-bold`
- [x] definition list inside blockquote — `deflist-in-blockquote`

## Adversarial
- [x] empty document — `adv-empty`
- [x] unmatched inline delimiter — `adv-unmatched`
- [x] overlapping markup — `adv-overlapping`
- [x] closing tag without an opener — `adv-stray-closer`
- [x] block tag inside a line — `adv-block-tag-inline`
- [x] ---- inside a paragraph — `horizontal-rule-in-paragraph`
- [x] unclosed tag block — `adv-unclosed-tag`
- [x] link with missing closing bracket — `adv-missing-bracket`
- [x] footnote reference to undefined label — `adv-undef-footnote`

## Pathological
- [x] document with many sections — `path-many-sections`
- [x] very large table — `path-large-table`
- [x] deeply nested lists — `path-deep-lists`
- [x] very long paragraph — `path-long-paragraph`
- [x] many footnotes — `path-many-footnotes`
