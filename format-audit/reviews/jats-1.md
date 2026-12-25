# jats-fmt review

Read against XML 1.0 (5th ed.), JATS 1.3 Archiving (content models and attributes taken from the crate's own
`registry/jats-1.3-archiving.json`, which was derived from the RELAX NG), and `git show HEAD:`. Nothing was compiled or
run except pandoc samples and a script over the registry. All findings are confirmed by following the code by hand,
unless marked. The XML spec was cited from memory. Paths are relative to `crates/formats/jats-fmt/src/`.

## The tokenizer

scan.rs is a real, resumable, linear XML tokenizer without per-construct special cases. `parse()` builds the tree directly
from the scanner, not from `Event`. No tokenizing or emitting of format bytes in the `rescribe` module: it calls
`parse_str` and `emit_fragment`. Only the registry and the `rescribe` module know JATS.

### The tei-fmt findings, checked here

| tei | Here |
|---|---|
| 1 false declared encoding | **Not present.** Output is UTF-8 and any other label is rewritten to `UTF-8` (writer.rs:57-60). Labels other than UTF-8, ASCII, ISO-8859-1 and windows-1252, and UTF-16, are still read as UTF-8 debris; diagnosed, but emitting makes it permanent |
| 2 entity values | **Not present.** entities.rs has its own expansion: `a &lt; b`, `R&#38;#38;D` and a nested entity used twice all come out right |
| 3 unresolved reference in an attribute | **Present**, finding 5 |
| 4 adapter losses | Lost spaces **present**, finding 2. Repeated titles and header elements are kept, but see finding 1. Namespace declarations on the root are kept |
| 5 undeclared and external entities silent | **Present**, finding 6 |
| 6 ATTLIST ignored; line end from an entity in an attribute | **Both present**, finding 7 |
| 7 malformed input without a diagnostic | **Partly present**, finding 7 |
| 8 unbounded diagnostics; entity expansion | Diagnostics **present** (scan.rs:180). Expansion is bounded, in text and attributes |
| 9 writer produces ill-formed XML | **Present**, finding 8 |
| 10 `Leaf`, adapter size, `&str` only, double diagnostic | **All present**, finding 10 |

## Findings, most severe first

1. **Header elements that occur in both metas are moved into `<journal-meta>`.** rescribe/read.rs:303-318,
   rescribe/write.rs:225-241. Metadata is keyed by element name only, so the `<contrib-group>` of `<journal-meta>` (the
   journal's editors) and that of `<article-meta>` (the authors) are concatenated under `contrib-group_raw`. The writer
   writes that key once, for the journal. The article loses its authors and the journal gains them, with no warning. Six
   elements are allowed in both: `aff`, `aff-alternatives`, `contrib-group`, `custom-meta-group`, `isbn`, `self-uri`.
   Within one section, same-named siblings are also regrouped: `contrib-group, aff, contrib-group, aff` comes back as
   `contrib-group, contrib-group, aff, aff`.

2. **White space that is content is dropped silently.** rescribe/read.rs:726-764.
   - `trim_blanks` drops a blank text node that is the first, last or only child of an *inline* element:
     `a<italic> </italic>b` becomes `ab`, and `<italic>x <sup>2</sup> </italic>c` becomes `x 2c`. pandoc keeps both
     spaces. The comment says "it is indentation", which holds only for `<p>`, cells and the like.
   - `has_mixed_content` treats elements that JATS defines as mixed as element-only: `aff`, `product`, `sig`,
     `sig-block`, `history`, `disp-formula`, `inline-formula`. In a sub-article,
     `<aff><institution>MIT</institution> <country>USA</country></aff>` becomes `MITUSA`.
   - The reverse too: some 60 element-only elements keep their indentation as text nodes, e.g. `contrib`, `media`,
     `award-group`, `trans-abstract`. The registry has a `mixed` flag that a test could check these lists against.

3. **Attributes and structure lost in the adapter without a warning.** rescribe/read.rs unless noted.
   - :143-155 All attributes of `<front>`, `<body>`, `<back>`, `<article-meta>`, `<journal-meta>`; :304 those of
     `<title-group>`. All allow `id`.
   - :202 All attributes of `<def-item>`. Its `id` is what an `<xref>` to a glossary entry points at. A `<def-item>` with
     two `<term>`s comes back as two items (write.rs:470), and its `<label>` lands outside it.
   - :237-275 All attributes of `<person-group>` except the type. A missing type is written back as `author`. Any other
     type, such as `translator`, gets the role `author`. Two adjacent groups of the same type are merged. Text between the
     names is dropped with a warning, though the element is mixed.
   - bibliography.rs:92-112 `<month>Nov</month>` comes back as `<month>11</month>`, and attributes such as `calendar` or
     `id` on `<year>`, `<month>`, `<day>` are lost: `says_only` compares the number, not the source text or attributes.
     `<year iso-8601-date="2001-05-03">2001</year>` gains `<month>` and `<day>` elements. The date moves to the front of
     the citation.
   - `<ref><citation-alternatives>…` and `<ref><nlm-citation>…`, both in the Archiving set, are not in `is_grouping`
     (bibliography.rs:16). They become one `misc` field, so no author, title or date is modeled, and are written back
     inside an invented `<element-citation>` (write.rs:673).
   - write.rs:624-631 Attributes of `<ref>` other than `id` and `xml:lang` move to the citation, replacing one of the same
     name there.

4. **Writing documents that come from other formats loses content without a warning.** rescribe/write.rs.
   - :196-268 `header` uses only `title`, `subtitle` and `*_raw`. `author`, `date`, `keywords`, `abstract` and all other
     metadata vanish silently.
   - :213-223 Any `*_raw` key is spliced into `<article-meta>` as XML. tei-fmt uses the same suffix for its own header
     (`tei-fmt/src/rescribe.rs:1442`), so TEI to JATS puts TEI elements into the article's metadata, silently.
   - Footnotes lose their link. `footnote_ref` and `footnote_def` are matched by `prop::LABEL` elsewhere (e.g.
     rescribe-read-commonmark, rescribe-write-markdown). This writer never writes the definition's label, so Markdown to
     JATS gives `<xref rid="1">` and an `<fn>` without `id`. The reader never sets it either, so JATS to Markdown gives
     `[^fn1]` and `[^?]:`.
   - List `start`, link and image `title`, table column alignment, and `doc.resources` are ignored; the writer warns about
     node kinds only.
   Most of this predates the change, but the module was rewritten.

5. **A reference in an attribute that can't be resolved changes meaning on emit.** scan.rs:837-853. With an external DTD
   that declares `base`, `xlink:href="&base;/x"` comes back as `&amp;base;/x`. Diagnosed, but the AST has no way to hold
   it. Needs the same AST decision as in tei.

6. **Undeclared and external entities are reported as clean.** scan.rs:416-427 diagnoses `NotText` only.
   `<p>&undeclared;</p>` without a DTD, and `&chap1;` declared `SYSTEM "chap1.xml"`, give no diagnostic, and
   rescribe/read.rs:94 adds no warning. parse.rs:186 and :225 assert this. Conversely, an entity whose value refers to an
   undeclared one is diagnosed as "contains markup or is too large", which is false.

7. **Malformed or unsupported input accepted without a diagnostic.** scan.rs.
   - U+0001 or U+FFFE written literally; `]]>` in text; an unknown entity reference outside the root; a second doctype
     before the root, whose entities replace the first's (:679); no root element; `version="banana"`,
     `standalone="maybe"`.
   - No white space between attributes, `<a b="1"c="2">` (:763-803).
   - Names: every non-ASCII character is accepted (entities.rs:126), so `<a×b>` passes. The comment says so, but tei
     implements the `Name` production.
   - A comment ending in `--->` (:629 checks for `--` only inside the content).
   - ATTLIST defaults in the internal subset are ignored. An entity containing a line end keeps it in an attribute
     (:840), where 3.3.3 makes it a space.

8. **The writer can produce ill-formed XML with no error.** writer.rs:89-91: a comment with `--`, or ending in `-`, is
   written as is; even the escape `--&gt;` leaves `--` in the comment. Control characters in text are written as they
   are. Both can come from parsed input.

9. **Comments and processing instructions are dropped with a warning although they could be kept.** rescribe/read.rs:100.
   The writer already emits `raw_inline`/`raw_block` with format `jats` verbatim, and CLAUDE.md asks for raw preservation
   where possible. `standalone` from the XML declaration is dropped without a warning. For `<code>` and `<monospace>` the
   children are converted and thrown away (:200), so a comment there is reported as dropped while `jats:content-raw`
   keeps it.

10. **Smaller points.**
    - `math:source` holds `<mml:math>` without its namespace binding when `xmlns:mml` is on `<article>`, the usual place.
      It round-trips in JATS, but other writers get an unbound prefix. The fixtures all declare it on `mml:math` itself.
    - Flattened header text runs words together: `LovelaceAda`, `rescribeJATS`. Existing fixtures fix this.
    - The reader/writer mode features gate nothing outside the `rescribe` module, as in HEAD.
    - `quick-xml` is still in Cargo.toml; nothing uses it.
    - rescribe is 1160 lines reading and 750 writing, against 300 per direction in CLAUDE.md.
    - `Leaf` repeats six `Event` variants, with the match copied in parse.rs and events.rs `collect_doc`.
    - `rescribe::parse` takes `&str`, so ISO-8859-1 files can't be read through the adapter.
    - Invalid UTF-8 in an internal subset is diagnosed twice (scan.rs:626, :670).
    - The adapter recurses without a limit, so nesting that the core handles overflows the stack there. rescribe-core's
      `Node` has no iterative drop either, so this isn't jats's alone.

## The 14 old adapter tests

Nine are covered as well or better by fixtures or the new tests: the six reader tests (simple article, sections, lists,
formatting, table, unresolvable entity; four of them asserted only "not empty"), `test_emit_paragraph`,
`test_emit_formatting` and `test_roundtrip_through_reader`.

Not covered now, or only in part:
- `test_roundtrip_mathml_disp_formula`: **nothing writes a bare `<mml:math>`.** The only MathML that is written is inside
  `<alternatives>`, another branch of write.rs:718. The fixtures `math-display-mathml` and `math-inline-mathml` test
  reading only.
- `test_roundtrip_mathml_inline_formula`: **nothing writes MathML in an `<inline-formula>`.**
- `test_emit_empty`: **nothing emits an empty document.**
- `test_roundtrip_mathml_tex_alternatives`: writing is covered; reading the result again is not.
- `test_emit_with_title`: covered only through a document read from JATS whose title was then changed; not a title in a
  document built elsewhere.

One `body_survives` line with a bare `mml:math`, display and inline, and one empty document restore the first three.

## Fixtures

- Neither changed `expected.json` was bent. `adv-mismatched-end-tag` asserted nothing and now checks the text.
  `citation-date` now keeps `<season>` as a field of its own, where HEAD lost the element's name.
- The new ones follow from the specs and assert content. `adv-stray-ampersand` and `adv-mismatched-end-tag` fix this
  repo's recovery rules, which XML doesn't define; the fixture spec should say so.
- `adv-unmatched-end-tag` still asserts nothing.
- COVERAGE.md ticks `<response>` on the strength of `sub-article`; no fixture contains one.
- Nothing covers: an element in both metas, attributes on `<body>` or `<def-item>`, a space inside an inline element,
  `<citation-alternatives>`, entity values with references, or encodings.

## Verdict

**Commit after fixes.** The tokenizer is sound and avoids the two worst tei bugs; a rewrite would gain nothing. The
problems are in the adapter. Before the commit: 1, 2, 3, 6, the metadata, `_raw` and footnote parts of 4, and the three
lost tests. 5 needs the AST decision that tei needs. 7-10 can follow. If the XML core moves to a shared crate, start from
this copy's encoding and entity handling, tei's `Name` check and docbook's `is_xml_char`.
