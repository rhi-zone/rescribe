# Changelog

All notable changes to `commonmark-fmt` are documented here.

## Unreleased

### Changed (breaking)

- The AST and events record how a construct was written: `Heading.style`,
  `CodeBlock.style`, `ThematicBreak.marker`, `HardBreak.style`, `marker` on
  `Emphasis`, `Strong` and `Strikethrough`, and `kind` on `Link` and `Image`,
  which holds a reference's label. List markers are the ones in the input.
- `Inline::Image` and `Event::StartImage` have no `alt`. The description is in
  `inlines`, or follows as events; `plain_text` gives the alt text.
- `Event::StartList { kind, tight }` replaces `{ ordered, start, tight }`, and
  its `tight` is final. `StartDefinitionList` has `tight` too.
- An HTML block is one `Event::HtmlBlock`, not one per line.
- `LinkDef` has a `span`. `Event::LinkDef` comes where the definition was in the
  input, no longer after all blocks, and `emit` puts definitions back there too.
  Definitions whose label is already defined are included; the first one counts.
- `ListItem` and `Event::StartItem` have the item's own `number`. `None` counts up
  from the list's start.
- `CmDoc` implements `Drop`, so its fields can't be moved out; use
  `std::mem::take`.
- Front matter is only recognized at the start of the document.
- Invalid UTF-8 becomes U+FFFD, with a diagnostic from `parse`.
- `reader-batch` enables `reader-streaming`.

### Added

- `Extensions` chooses the extensions to recognize at run time, with `parse_with`,
  `events_with`, `EventIter::with_extensions` and
  `StreamingParser::with_extensions`. `Extensions::missing` and `parse_with` report
  those that are not compiled in.
- `parse` and `parse_str` report table cells beyond the number of columns, which
  the spec says to ignore.

### Fixed

- The writer and `emit` write link definitions and reference links, escape text
  that would start a block, and no longer add blank lines or indentation that
  changes the document.
- Deep nesting no longer overflows the stack when parsing, emitting, or dropping
  a document.
