# Texinfo Fixture Coverage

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

Reference: GNU Texinfo manual — https://www.gnu.org/software/texinfo/manual/texinfo/

## Block constructs

- [x] paragraph — `paragraph`
- [x] chapter heading (@chapter) — `heading`
- [x] section heading (@section) — `heading-h2`
- [x] @subsection — `heading-h3`
- [x] @subsubsection — `heading-h4`
- [x] @unnumbered / @appendix variants — `heading-unnumbered`, `heading-appendix`
- [x] unordered list (@itemize) — `list-unordered`
- [x] ordered list (@enumerate) — `list-ordered`
- [x] definition list (@table) — `definition-list`
- [x] code / verbatim block (@example) — `code-block`
- [x] verbatim block (@verbatim) — `rare-verbatim`
- [x] @smallexample — `smallexample`
- [x] @lisp block — `lisp-block`
- [x] @display block — `display-block`
- [x] @format block — `format-block`
- [x] quotation block (@quotation) — `rare-blockquote`
- [x] @float (figure/table with caption) — `float`, `caption-list`
- [x] @shortcaption — `caption-short`
- [x] @multitable (multi-column table) — `multitable`
- [x] @menu — `menu`
- [x] @direntry, @detailmenu, menu entries with a separate entry name — `menu-entry-name`
- [x] @noindent — `noindent`
- [x] commands and blank lines inside @example — `example-markup`
- [x] several paragraphs in a list item — `list-item-paragraphs`
- [x] @itemx — `itemx`
- [x] @multitable cells over several lines, prototype row — `multitable-lines`
- [x] @headitemfont{} — `headitemfont`
- [x] definition commands (@deffn; the others share its handling) — `definition-command`
- [x] @deffnx, @defline, @defblock, definition lines continued with @ — `definition-lines`
- [x] @deftypefn, which words of a definition line are code — `definition-typed`
- [x] raw formatter blocks (@html; @tex, @latex, @docbook, @xml alike) — `raw-html`
- [x] @displaymath — `math-display`
- [x] @ignore — `ignore`
- [x] @macro and its use — `rare-macro`
- [x] @rmacro, @linemacro, @unmacro, @alias, @definfoenclose — `macro-commands`
- [x] @center — `center`
- [x] @exdent, @group, @cartouche, @flushleft, @flushright, @raggedright — `layout-blocks`, `example-exdent`
- [x] @indentedblock, @small... variants of the display blocks — `small-blocks`
- [x] @ftable, @vtable — `index-tables`
- [x] @heading, @subheading, @chapheading, @majorheading, @centerchap, @part — `heading-commands`
- [x] @sp, @page, @vskip, @need — `page-commands`
- [x] @everyheading, @evenheading, @oddheading and the footings — `page-headings`

## Inline constructs

- [x] bold (@strong{}) — `bold`
- [x] italic / emphasis (@emph{}) — `italic`
- [x] inline code (@code{}) — `code-inline`
- [x] hyperlink / @uref{} — `link`
- [x] line break (@* or @sp) — `line-break`
- [x] subscript (@sub{}) — `subscript`
- [x] superscript (@sup{}) — `superscript`
- [x] footnote (@footnote{}) — `footnote-def`
- [x] @file{} — `file-inline`
- [x] @kbd{} — `kbd-inline`
- [x] @key{} — `key-inline`
- [x] @samp{} — `samp-inline`
- [x] @var{} — `var-inline`
- [x] @acronym{} — `acronym-inline`
- [x] @abbr{} — `abbr-inline`
- [x] @cite{} — `cite-inline`
- [x] @env{} — `env-inline`
- [x] @command{} — `command-inline`
- [x] @dfn{} — `dfn-inline`
- [x] @option{} — `option-inline`
- [x] @r{} (Roman font) — `roman-inline`
- [x] @sc{} (small caps) — `smallcaps-inline`
- [x] @i{} / @b{} / @t{} direct font commands — `direct-font`
- [x] @tie{} (non-breaking space) — `tie-symbol`
- [x] @dots{} / @enddots{} — `dots-symbol`
- [x] @xref{} / @ref{} / @pxref{} (cross-reference) — `xref-crossref`
- [x] @anchor{} — `anchor-inline`
- [x] @w{} (no-break) — `nobreak-inline`
- [x] @image{} — `image-inline`
- [x] @email{} — `email-inline`
- [x] @copyright{} / @registeredsymbol{} / @minus{} — `copyright-symbol`
- [x] @@, @{, @} — `escapes`
- [x] accents (@', @") — `accents`
- [x] alphabetic accents (@v{}, @ringaccent{}, ...), @dotless{}, other letters and glyphs — `accents-word`, `letters-glyphs`
- [x] @verb{} — `verb-inline`
- [x] @math{} — `math-inline`
- [x] @\ and @{ in mathematics — `math-escapes`
- [x] @comma{} in an argument — `comma-argument`
- [x] comment at the end of a line — `comment-inline`, `comment-argument`
- [x] ASCII quotation marks and dashes — `quotes-dashes`
- [x] index entry inside a paragraph — `index-entry`
- [x] @subentry, @sortas{}, @seealso{}, @seeentry{} — `index-entry-parts`
- [x] @clicksequence{}, @click{}, @refill — `click-sequence`
- [x] @hyphenation{}, @errormsg{}, @nodedescription, @documentdescription — `hidden-commands`
- [x] @url{} with three arguments, @inforef{}, @link{}, @namedanchor{} — `reference-commands`
- [x] @value{}, @U{}, @inlinefmt{} and the other inline conditionals, @inlineraw{} — `inline-conditionals`, `raw-inline`
- [x] @:, @., @!, @?, @-, @/, @&, @ and a space — `punctuation-commands`
- [x] @slanted{}, @sansserif{}, @titlefont{}, @indicateurl{}, @dmn{}, @asis{} — `font-commands`

## Structuring / Header commands

- [x] @setfilename — `title-page`
- [x] @settitle — `settitle-header`
- [x] @author — `title-page`
- [x] @copying / @end copying — `title-page`
- [x] @titlepage — `title-page`
- [x] @node — `node-header`
- [x] @top — `conditional-ifnot`
- [x] @ifinfo / @end ifinfo — `iftex-conditional` (all conditional blocks handled same)
- [x] @ifhtml / @end ifhtml — (same as @iftex)
- [x] @iftex / @end iftex — `iftex-conditional`
- [x] conditional within a paragraph — `conditional-in-paragraph`
- [x] conditional around items — `conditional-items`
- [x] @set / @value{} — `inline-conditionals`
- [x] @include — `title-page`

## Properties

- [x] heading level — `heading`, `heading-h2`, `heading-h3`, `heading-h4`
- [x] ordered list start — `list-ordered-start`
- [x] link URL vs display text — `link`
- [x] footnote content — `footnote-def`, `rare-footnote-paragraphs`, `footnote-blocks`, `example-footnote`
- [x] conditional within @example — `example-conditional`

## Composition (integration)

- [x] bold inside list item — `comp-bold-in-list`
- [x] code block inside quotation — `comp-code-in-quote`
- [x] footnote inside heading — `comp-footnote-in-heading`
- [x] nested lists — `comp-nested-lists`
- [x] inline markup inside definition list — `comp-inline-in-deflist`

## Adversarial

- [x] empty document — `adv-empty`
- [x] unknown @-command — `adv-unknown-command`
- [x] unclosed @{} group — `adv-unclosed-group`
- [x] unterminated inline command (@samp{ with no }) — `adv-unterminated-inline`
- [x] @end for unknown environment — `adv-unknown-end`
- [x] mismatched @end — `adv-mismatched-end`, `adv-end-within-line`, `adv-raw-end-within-line`

## Pathological

- [x] very long paragraph (>64 KB) — `path-long-paragraph`
- [x] deeply nested @itemize — `path-deep-nesting`
- [x] @multitable with many columns — `path-many-columns`
- [x] deeply nested @quotation blocks — `path-deep-quotation`
