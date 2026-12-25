# html

Paths are relative to `crates/formats/html-fmt/`; html5ever is 0.36.1. Findings come from reading the code. Those marked
"run" were also reproduced with the prebuilt `vtarget/release/probe-html` (built 21:30, after the last source change at
21:25). No cargo command was run.

## Findings

1. **`Writer` loses attributes when `<body>` or `<html>` is repeated twice** (run). `src/writer.rs`, `add_attrs`: the id of
   the inserted tag is `u64::MAX - node.0`, the same for every repeat of one element. If the first inserted tag is still
   waiting, the second replaces its content. `<p>x<body class=a><body id=c>y` writes
   `<body><p>xy</p><body id="c"></body>`: `class` is gone, while `emit()` has both. The test
   `late_body_attributes_survive_the_writer` has only one late tag. Each call needs its own id.

2. **HTML integration point in MathML is missing, so the tree is wrong** (run). `src/sink.rs`, `create_element` ignores
   `ElementFlags`, and `is_mathml_annotation_xml_integration_point` is not implemented; html5ever's default returns
   `false`. In `<math><annotation-xml encoding="text/html"><p>x</p></annotation-xml></math>` the `p` ends up after the
   `math` instead of inside `annotation-xml`. The standard makes `annotation-xml` with encoding `text/html` or
   `application/xhtml+xml` an integration point. Fix: keep the flag in `NodeState` and return it. The serializer needs the
   same rule: `src/markup.rs`, `start`, does not list `annotation-xml` where it resets `foreign`.

3. **An SVG title replaces the document title** (run). `src/rescribe/read.rs`, `extract_metadata` visits every element,
   whatever its parent. `<title>Page</title><p>x <svg><title>Icon</title></svg>` gives the title `Icon`. Any page with
   titled inline icons is affected. Predates the rewrite.

4. **Loss during error recovery is not reported.** `src/rescribe/read.rs`, `parse_with_options` discards the parser's
   diagnostics because recovery "loses no content". It does (run): `<frameset>lost text<frame></frameset>` loses the text,
   `<div><tr><td>x</td></tr></div>` the row and cell tags, `<select><div>a</div></select>` the `div`, and
   `<form a=1>x<form b=2>` the second form. None of these gives a fidelity warning.

5. **More silent loss in the `rescribe` module** (from the code):
   - `write.rs` never reads `doc.metadata`: title, language, description and stylesheet read from HTML are not written back,
     even by `emit_full_document`, and there is no warning. Predates the rewrite.
   - `convert_raw` drops raw content of any other format, and `convert_image` a missing resource, without a warning.
   - The reader drops the doctype, including public and system ids. Its comment says the writer generates one, but only
     `emit_full_document` does, and always `<!DOCTYPE html>`.
   - `rowspan="0"` (span to the end of the group) is stored, `keep_attrs` therefore skips it, and `convert_table_cell` writes
     only values above 1.

6. **`events()` and `StreamingParser` discard diagnostics.** `src/events.rs`, `EventBackend::diagnostic` is empty, and the
   module documentation does not say so. Only `parse()` and `BatchParser` report parse errors.

7. Minor:
   - `markup5ever_rcdom` in `Cargo.toml` is unused.
   - `fuzz/fuzz_targets/html_roundtrip.rs` compares only text, through `rescribe`; nothing fuzzes the crate's own tree.
   - `<caption>` is read as an unknown element (a span inside the table, with a warning) although `node::CAPTION` exists.
   - Unconfirmed: `convert_node` and `extract_metadata` recurse, so nesting that the parser itself handles (100,000 deep in
     its tests) may overflow the stack in `rescribe::parse`.
   - html5ever's own deviations show through. Its "special" list has only HTML elements, so in
     `<ul><li><svg><foreignObject><li>a</ul>` the inner `li` closes the outer one (run); the standard stops at
     `foreignObject`. It also still drops most tags inside `<select>`. The documentation says the crate follows the standard.

## Reporting containers as `button`

It cannot change the tree, as far as I can establish.

- `hides` acts only during the start tags listed in `block_search`. For these, html5ever compares open-element names in the
  `p` search (button scope), the `li`/`dd`/`dt` search, heading and `option`/`optgroup` checks on the current node,
  `template`/table checks for the insertion place, table scope, and `reset_insertion_mode`. Apart from the two searches,
  none treats `button` differently from the 25 plain containers. Foreign-content checks look at the namespace, which stays
  HTML.
- In the two searches `button` stops and finds nothing. The name is replaced only if nothing can be found further out.
- That knowledge comes from the DOM parent, not the stack. They differ for foster-parented nodes, where the real search stops
  at the table, so "nothing" is right. The adoption agency takes only non-special elements and the formatting element off the
  middle of the stack, and gives up if a scope boundary lies between. Every name that ends a search in `Searches::at` is
  special, so none disappears. `</form>` can remove a `form` from the middle, but `at` does not count `form` as a boundary.
- When a `p` or item is found, the elements popped above it have `true` for that search and keep their names.
- Test: I wrote a separate small tree builder (blocks, items, buttons, `object`, headings, formatting with adoption agency,
  tables with foster parenting) using html5ever's tag sets. It gave the same tree as `parse()` on 6,000 random documents
  that start with `<body>`. In earlier runs without that prefix it differed on some; every difference I looked at was a
  `</p>` before the body exists, which my builder does not model.

The argument depends on html5ever's internals, and `Cargo.toml` accepts any 0.36.x. A comparison of trees with and without
`hides` on random input would guard an upgrade.

## Agreement of the reader APIs

No difference found. All readers share one sink, and only the backend differs. I applied the events of `events()` and of
`StreamingParser` (chunks of 1 byte, 7 bytes, whole input) with my own code and compared with `parse()`: the 6,000 documents
above, plus 3,000 with forms, templates, `select`, SVG, framesets, captions, `applet` and `nobr`, half of them with
attributes on repeated `<body>` and `<html>`. Spans were not compared. `Writer` equalled `emit()` wherever no late `<body>` or
`<html>` attributes were involved.

## Checked, no problem found

- `parse()` builds its tree directly, not from `Event` values.
- No existing `expected.json` changed. The ten new fixtures assert results that match the standard, and `COVERAGE.md` lists
  what is still missing (ruby, forms, embedded content, comments).
- No HTML tokenizing or serializing in the `rescribe` module.
- Reader memory is bounded as documented; the writer holds back whole tables, which foster parenting forces.

## Verdict

Commit after fixes: 1 to 4, and the silent drops in 5. The parser is sound and the `button` substitution can stay; the
problems are local, in the writer, one missing sink method and the `rescribe` module.
