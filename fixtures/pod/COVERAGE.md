# POD (Plain Old Documentation) Fixture Coverage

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

Reference: perlpod(1) — https://perldoc.perl.org/perlpod

## Block constructs (=command paragraphs)

- [x] paragraph (plain text block) — `paragraph`
- [x] heading level 1 (=head1) — `heading`
- [x] heading level 2 (=head2) — `heading-h2`
- [x] heading level 3 (=head3) — `heading-h3`
- [x] heading level 4 (=head4) — `heading-h4`
- [x] heading level 5 (=head5) — `heading-h5`
- [x] heading level 6 (=head6) — `heading-h6`
- [x] block quotation (=over without =item) — `blockquote`
- [x] text item starting with a number (=item 1. Text) — `rare-item-number-text`
- [x] first item number other than 1 — `rare-item-number-not-one`
- [x] item number without a period — `rare-item-number-no-period`
- [x] bare =item — `rare-item-bare`
- [x] =item that doesn't fit its list — `adv-item-wrong-kind`
- [x] multi-line command paragraph — `rare-heading-multiline`
- [x] consecutive verbatim paragraphs — `rare-verbatim-paragraphs`
- [x] verbatim / code block (indented paragraph) — `code-block`
- [x] unordered list (=over / =item *) — `list-unordered`
- [x] ordered list (=over / =item 1.) — `list-ordered`
- [x] definition list (=over / =item Term) — `rare-definition-list`
- [x] nested list — `nested-list`
- [x] =begin / =end region (format block) — `begin-end`
- [x] =begin parameter — `begin-parameter`
- [x] =begin :format region (POD content) — `begin-colon`
- [x] region nested in a data region — `rare-nested-begin`
- [x] nested region left open by a mismatched =end — `adv-nested-begin-mismatched-end`
- [x] =for paragraph (format hint) — `for-block`
- [x] multi-line =for paragraph — `rare-for-multiline`
- [x] =for :format paragraph (POD content) — `for-colon`
- [x] =encoding declaration — `encoding`
- [x] =cut (end of POD) — `pod-cut`
- [x] =pod (begin of POD) — `pod-cut`
- [x] text outside POD blocks — `rare-perl-source`
- [x] whitespace collapsing and blank lines with spaces — `rare-whitespace`
- [x] CR, LF and CRLF line endings — `rare-line-endings`
- [x] =cut inside a data region — `rare-cut-in-region`
- [x] CP-1252 input without =encoding — `rare-encoding-undeclared`
- [x] =encoding naming another encoding — `rare-encoding-latin1`
- [x] =encoding after a UTF-8 byte order mark — `rare-encoding-bom`

## Inline formatting codes

- [x] B<> (bold) — `bold`
- [x] I<> (italic) — `italic`
- [x] C<> (code / monospace) — `code-inline`
- [x] U<> (underline) — `underline`
- [x] L<> (hyperlink) — `link`
- [x] E<> entity / escape (E<lt>, E<gt>, E<amp>, E<0x263A>, etc.) — `entities`
- [x] F<> (filename) — `filename`, `rare-formatting-codes`
- [x] S<> (non-breaking spaces) — `non-breaking`
- [x] X<> (index entry) — `index-entry`
- [x] codes inside X<> — `index-entry-nested`
- [x] Z<> (zero-width) — `zero-width`
- [x] nested formatting codes (B<I<...>>) — `nested-formatting`
- [x] doubled angle brackets (B<< text >>) — `double-brackets`
- [x] empty code with multiple brackets — `rare-brackets-empty`
- [x] three or more brackets, multiple-bracket code inside a single-bracket one — `rare-brackets`

## Link types (L<>)

- [x] L<URL> (bare URL) — `link`
- [x] L<text|URL> — `link-with-label`
- [x] L<manpage> (man page reference) — `link-manpage`
- [x] L<manpage/section> — `link-manpage-section`
- [x] L<"section"> (internal section link) — `link-section`
- [x] L<text|"section"> — `link-text-section`
- [x] codes and escapes in link text, L<name(section)> — `rare-link-parts`
- [x] links to headings that differ in punctuation, and to an =item — `rare-link-targets`
- [x] link to a heading with an index entry, and an id with nothing left — `rare-section-index`
- [x] ids of headings before those of terms — `rare-section-ids`

## Properties

- [x] heading level — `heading-levels`
- [x] link target URL — `link-url-property`
- [x] encoding from =encoding — `encoding-property`

## Composition (integration)

- [x] bold inside list item — `comp-bold-in-list`
- [x] code inside paragraph — `comp-code-in-para`
- [x] link inside bold — `comp-link-in-bold`
- [x] definition list with inline markup in description — `comp-deflist-markup`
- [x] nested lists — `comp-nested-lists`

## Adversarial

- [x] empty document — `adv-empty`
- [x] unclosed formatting code (B< with no >) — `adv-unclosed-format`
- [x] unknown formatting code letter — `adv-unknown-format-code`
- [x] =over without =back — `adv-over-no-back`
- [x] =back without =over — `adv-back-no-over`
- [x] =item outside =over — `adv-item-no-over`
- [x] malformed =begin / =end — `adv-malformed-begin-end`
- [x] `>` of an arrow closing C< — `adv-code-arrow`
- [x] unknown escape — `adv-unknown-entity`
- [x] unknown command — `adv-unknown-command`
- [x] =end that matches no open region — `adv-mismatched-end`
- [x] heading inside an open =over — `adv-heading-in-list`
- [x] =item in a block quotation — `adv-item-in-quote`
- [x] command without a blank line before it — `adv-command-without-blank`

## Pathological

- [x] very long paragraph (>64 KB) — `path-long-para`
- [x] deeply nested lists — `path-deep-nested-lists`
- [x] large number of items in a list — `path-many-items`
- [x] deeply nested formatting codes — `path-deep-nested-formatting`
