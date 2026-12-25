# OPML Fixture Coverage

A fixture suite is complete when all items below are checked.
See `fixtures/spec.md` for category definitions.

The head fields and outline attributes below are all those that the OPML 2.0 specification
defines.

OPML (Outline Processor Markup Language) version 2.0 is defined at
http://dev.opml.org/spec2.html. An OPML document has a `<head>` with metadata and a
`<body>` containing a tree of `<outline>` elements.

## Document structure

- [x] basic flat outline (multiple top-level items) — `basic`
- [x] single item — `single-item`
- [x] empty body — `adv-empty`
- [x] minimal (no head) — `adv-minimal`
- [x] nested outline (parent with children) — `nested`
- [x] OPML root `version` attribute preserved (1.0 vs 2.0) — `opml-1-0-version`

## Head / metadata elements

- [x] title — `metadata`
- [x] dateCreated — `head-date-fields`
- [x] dateModified — `head-date-fields`
- [x] ownerName — `head-owner-and-window`
- [x] ownerEmail — `head-owner-and-window`
- [x] ownerId — `head-owner-and-window`
- [x] docs — `head-owner-and-window`
- [x] expansionState — `head-owner-and-window`
- [x] vertScrollState — `head-owner-and-window`
- [x] windowTop / windowLeft / windowBottom / windowRight — `head-owner-and-window`
- [x] unrecognized head child element (future/extension field) — `head-unknown-elements`

## Outline element attributes

- [x] text (required) — `basic`
- [x] xmlUrl — `with-url`
- [x] htmlUrl — `rare-two-url-attrs`
- [x] type — `type-rss`
- [x] type="rss" — `type-rss`
- [x] type="atom" — `type-atom`
- [x] type="link", and its value in upper case — `type-link`, `type-link-uppercase`
- [x] type="include" (reference to external OPML, not fetched) — `type-include`
- [x] isComment — `is-comment`
- [x] isBreakpoint — `is-breakpoint`
- [x] created — `created-and-category`
- [x] category — `created-and-category`
- [x] description — `subscription-attributes`
- [x] language — `subscription-attributes`
- [x] title (different from text) — `outline-all-attributes`
- [x] version (e.g. "RSS2" for an RSS outline) — `subscription-attributes`
- [x] url (general URL, distinct from xmlUrl) — `type-link`
- [x] outline with no text attribute (spec-required but omittable) — `adv-outline-no-text`
- [x] unknown/application-specific/namespace-prefixed attribute — `unknown-outline-attribute`

## XML constructs

- [x] character and entity references, CDATA, attribute whitespace — `character-references`
- [x] comments, elements from other namespaces — `comment-and-foreign-element`
- [x] entities declared in the document, reference to an undeclared one — `entity-declarations`
- [x] encodings other than UTF-8 — unit tests in `crates/formats/opml-fmt/src/parse.rs`,
      `batch.rs` and `emit.rs`, since a fixture's input has to be UTF-8
- [x] document type declaration, processing instructions — `rare-doctype-and-pi`

## Nesting

- [x] two-level nesting (parent + children) — `nested`
- [x] three-level nesting — `three-level-nesting`
- [x] sibling items at the same level — `basic`, `nested`
- [x] mixed flat and nested items interleaved — `mixed-flat-and-nested`

## Special outline types

- [x] subscription list (xmlUrl present) — `with-url`
- [x] item with both xmlUrl and htmlUrl — `rare-two-url-attrs`
- [x] type="link" outline — `type-link`
- [x] type="include" outline (reference to external OPML) — `type-include`
- [x] outline with isComment="true" — `is-comment`

## Composition (integration)

- [x] head metadata + nested outline + url items — `head-owner-and-window` (metadata) +
      `nested`/`mixed-flat-and-nested` (structure) + `with-url` (url); no single fixture
      currently exercises all three at once
- [x] mixed flat and nested items — `mixed-flat-and-nested`
- [x] outline with all attributes — `outline-all-attributes`

## Adversarial

- [x] empty body — `adv-empty`
- [x] no head element — `adv-minimal`
- [x] outline with no text attribute — `adv-outline-no-text`
- [x] malformed XML (unclosed tag) — `adv-malformed-xml`
- [x] OPML 1.0 version attribute — `opml-1-0-version`
- [x] unknown attributes on outline — `unknown-outline-attribute`
- [x] unknown elements in head — `head-unknown-elements`
- [x] element nested in a head field — `adv-nested-head-field`
- [x] tag that isn't well-formed — `adv-malformed-tag`

## Pathological

- [x] 1000 top-level items — `path-many-top-items`
- [x] 100-level deep nesting — `path-deep-nesting`
- [x] item with very long text attribute (>64 KB) — `path-long-text`
