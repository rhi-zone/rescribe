# Fountain Fixture Coverage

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

Fountain is a plain-text screenplay format. The reference is the Fountain spec
(https://fountain.io/syntax).

## Block constructs
- [x] scene heading (INT./EXT. or forced .) — `scene-heading`, `scene-heading-prefixes`
- [x] action (plain paragraph) — `action`
- [x] dialogue — `dialogue`
- [x] parenthetical inside dialogue — `parenthetical-in-dialogue`
- [x] transition (TO: suffix or forced >) — `transition`, `rare-transition-trailing-space`
- [x] centered text (> text <) — `centered`, `centered-note`
- [x] page break (===) — `page-break`
- [x] section heading (# / ## / ###) — `section-heading`
- [x] synopsis (= text) — `rare-synopsis`
- [x] note ([[ text ]]) — `note`
- [x] lyric (~ text) — `rare-lyric`
- [x] forced scene heading — `rare-forced-scene`, `rare-forced-scene-text-below`, `rare-ellipsis`
- [x] forced action (! prefix) — `forced-action`
- [x] forced character name (@ prefix) — `forced-character`
- [x] forced transition (> prefix without trailing <) — `forced-transition`
- [x] dual dialogue (^ character) — `dual-dialogue`
- [x] boneyard / block comment (/* … */) — `boneyard`, `boneyard-multiline`, `boneyard-inline`
- [x] title page (key: value block before first scene) — `title-page`, `rare-title-multiline`, `rare-title-after-empty-lines`

## Inline constructs
- [x] bold (**text**) — `bold`
- [x] italic (*text*) — `italic`
- [x] bold-italic (***text***) — `bold-italic`
- [x] underline (_text_) — `underline`
- [x] note inline ([[ text ]]) — `note-inline`, `note-multiline`
- [x] line break (explicit newline within action) — `line-break`
- [x] backslash escape — `escape`
- [x] whitespace around emphasis markers — `emphasis-spaces`
- [x] nested emphasis — `nested-emphasis`
- [x] non-ASCII text — `non-ascii`
- [x] two-space empty line in dialogue — `dialogue-empty-line`
- [x] indentation ignored outside action — `rare-indented`
- [x] empty lines between blocks — `blank-lines`

## Properties
- [x] title page key/value pairs (Title, Credit, Author, Source, Draft date, Contact) — `metadata`
- [x] scene heading location type (INT, EXT, EST, INT/EXT, INT./EXT, I/E, in any case) — `scene-heading-location`, `scene-heading-prefixes`
- [x] scene heading time of day (DAY/NIGHT/etc.) — `scene-heading-time`
- [x] scene number (#number#) — `scene-number`
- [x] section heading level (# / ## / ### / #### / #####) — `section-level`
- [x] character extension (V.O., O.S., O.C., CONT'D) — `character-extension`
- [x] dual dialogue flag (^) — `dual-dialogue-flag`
- [x] synopsis text — `synopsis-text`

## Composition (integration)
- [x] multiple dialogues in sequence — `multi-dialogue`
- [x] action followed immediately by scene heading — `action-then-scene`
- [x] dual dialogue block — `dual-dialogue-block`
- [x] note inside action — `note-inside-action`
- [x] note after a scene number, transition or dual dialogue mark — `notes-after-elements`
- [x] boneyard before a parenthetical or lyric in dialogue — `boneyard-before-dialogue-marker`
- [x] section hierarchy (h1 containing h2 sections) — `section-hierarchy`
- [x] inline formatting inside action — `inline-in-action`
- [x] inline formatting inside dialogue — `inline-in-dialogue`
- [x] title page followed by first scene — `title-then-scene`
- [x] parenthetical then more dialogue then another parenthetical — `paren-dialogue-paren`

## Adversarial
- [x] empty document — `adv-empty`
- [x] scene heading with no following action — `adv-scene-no-action`
- [x] scene heading with text directly below — `adv-scene-text-below`
- [x] dialogue with no character name above — `adv-dialogue-no-character`
- [x] unclosed boneyard comment — `adv-unclosed-boneyard`
- [x] note with missing closing bracket — `adv-unclosed-note`
- [x] emphasis markers on different lines — `adv-emphasis-across-lines`
- [x] title page key with no value — `adv-title-key-no-value`
- [x] transition not at end of line — `adv-transition-not-eol`
- [x] a non-first body line shaped like a title-page `key: value` field must not be misread as metadata — `adv-body-line-looks-like-title-field`

## Pathological
- [x] screenplay with hundreds of scenes — `path-hundreds-scenes`
- [x] very long action block — `path-long-action`
- [x] deeply nested sections — `path-deep-sections`
- [x] many characters in rapid dialogue interchange — `path-rapid-dialogue`
- [x] many notes — `path-many-notes`
