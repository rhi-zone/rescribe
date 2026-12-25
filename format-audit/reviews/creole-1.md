# creole review

References: Creole 1.0 and Creole Additions (Wayback Machine, 2014 copies), and pandoc's creole reader on small samples.
Everything below comes from reading the code; I ran none of the crate's code. Paths are relative to
`crates/formats/creole/` unless they start with `fixtures/`.

## Must fix

1. **A preformatted block changes on every round trip.** `src/writer.rs:323` and `src/machine.rs:237`.
   Input `{{{\n\t}}}\n}}}`. The reader removes the guard space only if the rest of the line is spaces and `}}}`
   (`trim_start_matches(' ')`), so the content is `\t}}}`. The writer adds a guard if the line is `}}}` after trimming
   any blank, tab included, so it writes ` \t}}}`. That reads back as ` \t}}}`, one space longer. The next emit adds
   another. `\r`, `\x0b` and `\x0c` before the braces do the same. The two must share one predicate. The crate's garbage
   test needs four particular parts in a row to reach this, so passing it says nothing here.

2. **The Creole Additions markup that isn't parsed is not reported either.** `src/lib.rs:5-8`, `src/inline.rs:298-399`.
   `##mono##`, `^^sup^^`, `,,sub,,`, `__under__`, `<<plugin>>` and `[[text -> link]]` give no diagnostic, hence no
   fidelity warning; the crate doc and COVERAGE.md do admit the gap. The Additions are optional for engines, but the repo
   requires every construct to be modeled or raw-preserved, and rescribe-std has superscript, subscript and underline.
   Two of them come out wrong rather than plain:
   - `[[description -> link]]` becomes a link whose URL is `description -> link`.
   - A plug-in's body is parsed as markup: `<<p **q**>>` gets a bold node and a URL argument becomes a link.
   Consequences in the writer: superscript, subscript and underline nodes are flattened (with a warning) though Creole
   has syntax for them (`src/rescribe.rs:568-576`), and literal `^^`, `,,`, `__`, `##` in text are not escaped
   (`src/writer.rs:708-724`), so an engine that supports the Additions will format them.

3. **The rescribe writer loses things without a warning.** `src/rescribe.rs:236-244, 295-303, 388, 544-551, 569`.
   `lost_props` is called for a few hand-picked properties, and everything else on a node vanishes silently:
   - `span` and `div` are explicitly exempt from the warning, so `style:color`, `style:font`, `classes`, `title` or
     `html:tag` on them disappear.
   - An image with a `resource` property and no `url` becomes `{{}}`: the picture is gone, unreported.
   - `style:align` on a paragraph, `id` on a heading, `list_style` on a list.
   - `Document::metadata` and `Document::resources` are never looked at.
   Warning about every property that isn't consumed would cover the class.

## Should fix

4. **Preformatted blocks are buffered whole in both streaming readers.** `src/machine.rs:187-190, 238-239, 588-590`.
   The machine collects the content in a `String` and delivers one `CodeBlock` event. Nothing in the format forces
   this: each content line is final as soon as it is read. An unclosed `{{{` near the top of a file makes
   `StreamingParser` hold the rest of the file. `src/batch.rs:83-84` documents the bound but doesn't justify it. Start,
   text and end events for the block would fix it. It also means `events()` never borrows block content, even when the
   content is one contiguous slice of the input.

5. **The writer alters link targets silently.** `src/writer.rs:762-784, 611-613`. `|`, newline and some brackets in a
   URL are percent-encoded. Creole targets are often page names, not URLs, so `a|b` turns into the different page
   `a%7Cb`. Neither the writer docs (lines 3-6) nor a fidelity warning says so. Likewise a newline in image alt text
   becomes a space unreported (line 655).

6. **`tests/pandoc_harness.rs` is not an oracle.** It never runs pandoc. Its ignored "oracle test" reads a file and
   asserts that the result is non-empty, and it passes silently if the file is missing. Remove it or make it compare.

## Minor

7. `fixtures/creole/path-heading-inline/expected.json` was changed from parsed to literal markup. This is defensible:
   the spec's sample keeps `=== **not** //parsed// ===` literal and pandoc does too. But the spec also says "Markup
   parsing is optional within headings", so another correct implementation could fail the fixture. COVERAGE.md should
   name it as a choice. The cost is that a heading's bold and links are plain text for every converter, with no diagnostic.
8. `fixtures/creole/path-deep-emphasis` asserts only that a paragraph exists. Its description says "nested 120 deep",
   but the parser stops at 100 (`MAX_NESTING`), so it would pass whatever the nesting did.
9. `src/machine.rs:23-70` and `src/events.rs:144-201`: `Open`, `Kind` and `Leaf` mirror `Event` variant by variant, with
   about 60 lines only to map between them. `TreeBuilder::close` ignores its `Kind`. Every new construct has to be added
   to all of these.
10. `src/rescribe.rs:416-421`: two adjacent lists of the same type inside one list item count as fitting, but Creole
    merges them, so the structure changes without a warning.

## Checked and fine

- It is a real parser: a line-driven block state machine and a single-pass inline parser with a mark stack. It shares
  its code between the three readers without deriving one from another's output, and I found no re-parsing. Closer
  searches are bounded.
- Agrees with the spec on: `**` below an item versus bold, closing braces in nowiki, `~` before URLs, `//` after
  `http:`, trailing URL punctuation, pipes inside links and nowiki, optional last pipe, bold and italics across lines,
  block ends, both indent markers, and definitions on the title's line.
- Overlapping bold and italics, seven equal signs, five hyphens, `##` outside a list, and links that span lines match pandoc.
- The other changed expected.json files only got stricter, and correctly so. New fixtures other than item 8 assert real
  content.
- The `rescribe` module neither parses nor emits Creole. Its one format detail is stripping `<<<`/`>>>` from a raw node.

## Verdict

Commit after fixes. The parser is sound and follows the spec, so no rewrite. Item 1 is a small fix, item 3 is confined to
the `rescribe` module, and item 2 needs new inline constructs, or at the least a diagnostic for each. Item 4 changes the
event shape, so it is cheaper before the commit than after.
