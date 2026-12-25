# Man (troff/groff) Fixture Coverage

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

Scope: troff/groff man macro set (man(7)) as used for Unix manual pages.

## Block constructs (man macros)

- [x] paragraph (.PP / .P) — `paragraph`
- [x] section heading (.SH) — `heading`
- [x] subsection heading (.SS) — `heading-ss`
- [x] definition list / tagged paragraph (.TP) — `definition-list`
- [x] code block / literal block (.nf / .fi) — `code-block`
- [x] horizontal rule (`\l'\n(.lu'`) — `horizontal-rule`
- [x] vertical space (.sp) — `vertical-space`
- [x] paragraph of several lines, ended by a blank line — `multi-line-paragraph`
- [x] heading on the line after .SH — `next-line-heading`
- [x] additional tag (.TQ) — `additional-tag`
- [x] hanging paragraph (.HP) — `hanging-paragraph`
- [x] bullet list (.IP with a bullet) — `bullet-list`
- [x] ordered list (.IP with a number) — `ordered-list`
- [x] tagged paragraph with .IP — `tagged-ip`
- [x] macro definition (.de) — `macro-definition` (kept verbatim)
- [x] table (.TS / .TE) — `table` (kept verbatim)
- [x] equation (.EQ / .EN) — `equation` (kept verbatim)
- [x] picture (.PS / .PE) — `picture` (kept verbatim)
- [x] preprocessor hint (`'\" t`) — `preprocessor-hint`
- [x] paragraph macros in a display — `display-with-paragraphs`
- [x] vertical space in a display — `display-vertical-space`
- [x] conditional (.if / .ie / .el) — `conditional` (kept verbatim)
- [x] indented paragraph (.IP) — `indented-para`
- [x] relative inset (.RS / .RE) — `relative-inset`
- [x] example block (.EX / .EE, groff extension) — `example-block`
- [x] synopsis block (.SY / .OP / .YS, groff extension) — `synopsis`
- [x] synopsis section convention (NAME, SYNOPSIS, etc.) — `section-names`

## Inline constructs (font/style requests and macros)

- [x] bold (.B standalone paragraph) — `bold`
- [x] italic (.I standalone paragraph) — `italic`
- [x] inline bold (.B inline via font escape \fB...\fR) — `inline-bold`
- [x] inline italic (.I inline via font escape \fI...\fR) — `inline-italic`
- [x] alternating bold/italic (.BI, .IB, .BR, .RB, .RI, .IR macros) — `rare-alternating`
- [x] hyperlink / URL (.UR / .UE) — `link`
- [x] inline code / monospace (\f(CW ... \fR) — `inline-code`
- [x] small text (.SM, .SB) — `small-text`
- [x] font macros applying to one another (.B, then .SM text) — `combined-font-macros`
- [x] font macro applying to the next line — `next-line-font`
- [x] quoted macro arguments — `quoted-arguments`
- [x] email link (.MT / .ME) — `email-link`
- [x] text after a link (.UE argument) — `link-trailing`
- [x] man page reference (.MR) — `man-reference`
- [x] line break (.br) — `line-break`
- [x] joined lines (escaped newline, \c) — `line-continuation`
- [x] superscript (\u ... \d) — `superscript`
- [x] subscript (\d ... \u) — `subscript`

## Font escapes

- [x] \fB (bold) / \fR (roman) — (covered via `inline-bold`)
- [x] \fI (italic) — (covered via `inline-italic`)
- [x] \f(CW (constant width) — `inline-code`
- [x] \fP (previous font) — `font-previous`
- [x] \f[fontname] (groff named font) — `font-bracketed`
- [x] font kept across lines — `font-persists`
- [x] .ft request — `font-request`
- [x] font across .RS / .RE — `font-in-inset`
- [x] font around .EX / .EE — `font-around-example`

## Special character escapes

- [x] \(em (em dash) — `special-chars`
- [x] \(en (en dash) — `special-chars`
- [x] \(co (copyright) — `special-chars`
- [x] \(rg (registered) — `special-chars`
- [x] \e (backslash) — `special-chars`
- [x] \~ (non-breaking space) — `nbsp`
- [x] \& (prints nothing) — `zero-width`
- [x] \o (overstrike) — `overstrike`
- [x] \E (escape character in copy mode) — `escape-copy-mode`
- [x] `'` as control character — `no-break-control`

## Metadata / comments

- [x] .TH (title header: name, section, date, source, manual) — `th-header`
- [x] .\" (comment line) — `comment-line`

## Composition (integration)

- [x] definition list with inline bold in term — `comp-deflist-bold`
- [x] code block inside indented paragraph — `comp-code-in-indented`
- [x] URL with descriptive text — `comp-url-text`
- [x] multiple sections in one document — `comp-multi-section`

## Adversarial

- [x] empty document — `adv-empty`
- [x] unknown macro (.foo) — `adv-unknown-macro`
- [x] unclosed font escape (\fB with no \fR) — `adv-unclosed-font`
- [x] macro with too many arguments — `adv-too-many-args`
- [x] bare troff request (.) — `adv-bare-troff`
- [x] space after the control character in the end of a definition — `definition-end-spaced`
- [x] blank line between a font macro and its text — `font-macro-blank-line`
- [x] blank line between a heading or tag macro and its text — `heading-blank-line`
- [x] escape sequence in the argument of another — `nested-escape`

## Pathological

- [x] very long line (>64 KB) — `path-long-line`
- [x] deeply nested .RS / .RE — `path-deep-rs-re`
- [x] definition list with hundreds of entries — `path-many-defs`
