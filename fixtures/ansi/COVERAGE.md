# ANSI Fixture Coverage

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

## SGR (Select Graphic Rendition) — text styling

- [x] bold (SGR 1) — `bold`
- [x] italic (SGR 3) — `italic`
- [x] underline (SGR 4) — `underline`
- [x] strikethrough (SGR 9) — `rare-strikeout`
- [x] dim / faint (SGR 2) — `dim`
- [x] blink (SGR 5) — `blink`
- [x] reverse video (SGR 7) — `reverse`
- [x] hidden / invisible (SGR 8) — `hidden`
- [x] double underline (SGR 21) — `double-underline`
- [x] overline (SGR 53) — `overline`
- [x] reset / SGR 0 — `reset`
- [x] bold + italic combined (SGR 1 + 3) — `rare-bold-italic`

## SGR — foreground color

- [x] standard foreground colors (SGR 30–37) — `fg-standard`
- [x] default foreground (SGR 39) — `fg-default`
- [x] bright foreground colors (SGR 90–97) — `fg-bright`
- [x] 256-color foreground (SGR 38;5;n) — `fg-256`
- [x] truecolor foreground (SGR 38;2;r;g;b) — `fg-truecolor`

## SGR — background color

- [x] standard background colors (SGR 40–47) — `bg-standard`
- [x] default background (SGR 49) — `bg-default`
- [x] bright background colors (SGR 100–107) — `bg-bright`
- [x] 256-color background (SGR 48;5;n) — `bg-256`
- [x] truecolor background (SGR 48;2;r;g;b) — `bg-truecolor`

## Text structure

- [x] plain paragraph — `paragraph`
- [x] inline markup interleaved with plain text — `rare-inline-in-text`
- [x] multiple paragraphs separated by newlines — `multi-paragraph`
- [x] line break (explicit newline mid-paragraph) — `line-break`

## Cursor movement (CSI sequences)

- [x] cursor up (CSI A) — `cursor-up`
- [x] cursor down (CSI B) — `cursor-down`
- [x] cursor forward (CSI C) — `cursor-forward`
- [x] cursor back (CSI D) — `cursor-back`
- [x] cursor position (CSI H / CSI f) — `cursor-position`
- [x] erase in display (CSI J) — `erase-display`
- [x] erase in line (CSI K) — `erase-line`

## Other escape sequences

- [x] OSC hyperlink (OSC 8) — `hyperlink`
- [x] hyperlink with URI and text — `rare-hyperlink-uri`

## Composition (integration)

- [x] bold + color on same span — `bold-color`
- [x] nested SGR resets correctly — `nested-sgr-reset`
- [x] styled text inside a paragraph alongside plain text — `styled-in-paragraph`

## Adversarial

- [x] empty document — `adv-empty`
- [x] incomplete escape sequence (truncated CSI) — `adv-truncated-csi`
- [x] unknown SGR parameter — `adv-unknown-sgr`
- [x] bare ESC without bracket — `adv-bare-esc`
- [x] ESC followed by end-of-input — `adv-esc-eof`

## Pathological

- [x] very long line (>64 KB) with no escape sequences — `path-long-line`
- [x] deeply nested SGR resets (many opens before reset) — `path-deep-sgr`
- [x] thousands of color changes on one line — `path-many-colors`

## Constructs beyond the lists above

- [x] CR LF line ending — `crlf`
- [x] other C0 controls — `rare-control-char`
- [x] rapid blink (SGR 6) — `rapid-blink`
- [x] underline color (SGR 58) — `underline-color`
- [x] colon-separated color (T.416) — `rare-fg-truecolor-colon`
- [x] curly underline (SGR 4:3) — `rare-curly-underline`
- [ ] dotted and dashed underline (SGR 4:4, 4:5)
- [x] superscript and subscript (SGR 73, 74) — `rare-superscript`, `rare-subscript`
- [x] alternative font (SGR 11–19) — `rare-font`
- [x] fraktur (SGR 20) — `rare-fraktur`
- [x] proportional spacing (SGR 26) — `rare-proportional`
- [x] framed and encircled (SGR 51, 52) — `rare-framed`, `rare-encircled`
- [x] ideogram attributes (SGR 60–64) — `rare-ideogram`
- [x] codes that clear one attribute (SGR 22, 23) — `attributes-off`
- [x] reset combined with other codes (SGR 0;1) — `reset-then-set`
- [x] cursor position via HVP, omitted parameter — `rare-cursor-position-hvp`
- [x] save and restore cursor (CSI s, CSI u) — `save-cursor`, `restore-cursor`
- [x] DECSC and DECRC — `save-restore-dec`
- [x] rendition saved by CSI s — `rare-save-cursor-style`
- [x] cursor visibility — `cursor-hide`, `cursor-show`
- [x] scroll region (CSI r) — `scroll-region`, `rare-scroll-region-default`
- [x] erase scrollback (CSI 3 J) — `rare-erase-scrollback`
- [x] control function inside a paragraph — `control-in-text`
- [x] hyperlink with parameters, ST and styled text — `styled-hyperlink`
- [x] other OSC, kept verbatim — `rare-osc-title`
- [x] DCS, kept verbatim — `rare-dcs`
- [x] SOS, PM and APC, kept verbatim — `rare-sos-pm-apc`
- [x] character set designation, kept verbatim — `rare-charset`
- [x] private mode, kept verbatim — `rare-private-mode`
- [x] control sequence with an intermediate byte, kept verbatim — `rare-csi-intermediate`
- [x] unterminated OSC — `adv-unterminated-osc`
- [x] interrupted control sequence — `adv-interrupted-csi`
- [x] C0 control inside a control sequence — `adv-control-in-csi`
- [x] unterminated hyperlink — `adv-unterminated-hyperlink`
- [ ] invalid UTF-8 (the fixture runner only accepts UTF-8 input for this format)
- [x] stray OSC introducer before more lines — `adv-stray-osc-introducer`
- [x] C1 control encoded as UTF-8 — `adv-c1-character`
- [x] erase under a background color — `erase-with-background`
- [x] hyperlink without text — `rare-hyperlink-empty`
- [x] rendition saved by the alternate screen (CSI ? 1049 h/l) — `rare-alternate-screen`
- [x] XTPUSHSGR and XTPOPSGR — `rare-push-sgr`
- [x] XTPUSHSGR with parameters — `rare-push-sgr-partial`
- [x] control string over 64 KiB — `rare-long-osc`
- [ ] CSI and other escape sequences over 64 KiB, cut there by this suite's policy

The `adv-` fixtures whose description says so fix a recovery policy that no specification defines.
