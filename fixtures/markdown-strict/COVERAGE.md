# Markdown (strict) Fixture Coverage

A fixture suite is complete when all items below are checked.
See `fixtures/spec.md` for category definitions.

The reader takes CommonMark without extensions, so `fixtures/commonmark` covers
the syntax in more detail. No machine-readable index of constructs backs this list.

## Block constructs
- [x] paragraph — `paragraph`
- [x] heading (ATX and setext) — `heading`
- [x] indented code block — `code`
- [x] blockquote — `blockquote`
- [x] unordered list — `list-unordered`
- [x] ordered list — `list-start`
- [x] thematic break — `horizontal-rule`
- [x] HTML block — `raw-html`
- [x] link reference definition — `link-reference`

## Inline constructs
- [x] emphasis and strong — `emphasis`
- [x] code span — `code`
- [x] link — `link`
- [x] reference link — `link-reference`
- [x] autolink — `autolink`
- [x] image — `image`
- [x] inline HTML — `raw-html`
- [x] hard and soft line break — `line-break`, `paragraph`
- [x] punctuation unchanged — `punctuation`

## Properties
- [x] ordered list start — `list-start`
- [x] link and image titles — `link`, `image`

## Rare
- [x] extension syntax is text — `rare-no-extensions`

## Composition (integration)
- [ ] nested lists — (missing)

## End-to-end
- [ ] whole document — (missing)

## Adversarial
- [ ] empty document — (missing)

## Pathological
- [ ] deep nesting — (missing)
