# opml-fmt review

Read against the OPML 2.0 specification (fetched, copy in `../opml-spec-dl/s.html`), XML 1.0 (cited from memory) and
`git show HEAD:`. Nothing was compiled or run except small pandoc samples. Findings are confirmed by following the code
by hand unless marked. Paths are relative to `crates/formats/opml-fmt/src/` unless they start with `crates/` or
`fixtures/`. Findings marked **[xml]** are in `xml.rs`, `node.rs` or `batch.rs` and apply equally to endnotexml-fmt.

## The parser

It is a real one: a resumable tokenizer, one stack of open elements, `parse`, `events` and `StreamingParser` each
driving it directly. `parse()` builds the tree from tokens, not from `Event`. No tokenizing or printing in `rescribe.rs`.
Nothing in `xml.rs` knows about OPML.

## tei-fmt's XML bugs, checked here [xml]

| tei.md | Here |
|---|---|
| 1 false declared encoding | **exists, in a worse form**: finding 1 |
| 1 UTF-16 unreadable | exists; the debris is diagnosed |
| 1 references written into comments and CDATA | different: unencodable characters there become `?`, no error (xml.rs:126). Only from built trees or events |
| 2 entity values resolved wrongly | not applicable: declared entities are never expanded, finding 2 |
| 3 unresolved reference in an attribute becomes a literal | exists, and in text too: finding 2 |
| 5 undeclared or external entity not diagnosed | **absent**: every unknown reference is diagnosed |
| 6 ATTLIST defaults ignored silently | exists |
| 7 malformed input accepted silently | exists: finding 6 |
| 8 diagnostics grow without limit | exists: finding 7. No entity expansion, so no blow-up there |
| 9 writer can produce ill-formed XML | exists: finding 8 |

## Findings, most severe first

1. **[xml] `emit` writes the wrong characters under the declared encoding, silently.** xml.rs:51, 65-71, 105-118, 910.
   ISO-8859-1, US-ASCII and windows-1252 are one `Encoding`, for writing as well as reading.
   - `<?xml version="1.0" encoding="ISO-8859-1"?>...<outline text="it&#8217;s"/>`: the reference becomes U+2019, which
     `can_encode` accepts, so the output has the raw byte 0x92. Under ISO-8859-1 an XML parser reads U+0092, a control
     character. References to curly quotes and dashes are exactly what such files use.
   - `encoding="US-ASCII"` with `&#233;`: the output has byte 0xE9, a fatal error in a conforming parser.
   - An unsupported label (`utf-16`, `iso-8859-15`, `windows-1251`) is kept over UTF-8 bytes. Diagnosed when reading,
     but the emitted file is still wrong.
   - A UTF-8 byte order mark followed by an ISO-8859-1 label: the label wins (xml.rs:710-714), so `é` reads as `Ã©` with
     no diagnostic.
   The test `writes_the_declared_encoding` uses U+2603, which is in none of these encodings, so it misses this.
   Reading 0x80-0x9F as windows-1252 is defensible leniency; writing must use the label's real repertoire.

2. **[xml] Entities declared in the document are turned into literal text.** xml.rs:748-755, documented in lib.rs:31-33.
   `<!DOCTYPE opml [<!ENTITY c "Acme">]>` with `text="&c; Inc"` is well-formed. Here the text is `&c; Inc`, and `emit`
   writes `&amp;c; Inc`, so the round trip changes what every other reader sees. pandoc reads `Acme Inc`. XML 1.0
   requires even non-validating processors to expand internal entities. It is diagnosed, as a reference that is "known"
   to nobody. The repo's `xml-entities` crate does this job (with the faults tei.md 2 lists).

3. **Editing an outline that was read from OPML has no effect.** rescribe.rs:471-496. `paragraph()` builds the outline
   only from the `opml:attr:` properties and ignores the paragraph's children. Read `<outline text="Old"/>`, change the
   text node or a link's URL, emit: `text="Old"` again, no warning. The head does this right (`build_head` compares with
   the metadata), and so does endnotexml-fmt. HEAD had the same fault, and the module doc states the precedence.

4. **`text` is HTML by the specification, and is treated as plain text both ways.** "Text attributes may contain encoded
   HTML markup." rescribe.rs:237, 510-526.
   - Reading `text="a &lt;b&gt;bold&lt;/b&gt;"` gives a text node with literal tags, no warning. Any other output format
     shows `<b>`. pandoc gives `Strong`. `fixtures/opml/character-references` asserts the literal tags.
   - Writing plain text `a <b> c` gives `text="a &lt;b&gt; c"`, which pandoc reads as bold `c`. pandoc writes
     `&amp;lt;b&amp;gt;`. `fixtures/writers/opml/code-block` asserts the single escaping.
   - Whether to interpret HTML is a design decision for the user, since plain-text producers exist too. A warning when
     the value has markup is the least the losslessness rule asks for.

5. **Content dropped in the adapter without a warning.** rescribe.rs.
   - :245-251 `type` values are not case-sensitive by the specification ("type="LINK" has the same meaning"), but the
     comparison is. `<outline type="LINK" url="..."/>` loses its link in every other output format.
   - :510-526 `see [this](u) for more` becomes an outline of type `link` whose whole text is the link; a link's `title`
     is dropped. Neither is reported.
   - :362, head::from_metadata: metadata that isn't one of the known keys (`date`, `keywords`, `description`), or a known
     one that isn't a string (a list of authors), is ignored.
   - :305-312 `<opml>` without `<body>`, or without `version`, gains them. `<body>` before `<head>` is reordered. The
     declaration's `standalone` is dropped (the module doc says so, no warning does).
   - The specification calls a missing `text` "an error", requires `<head>`, `<body>` and `version`, and forbids repeated
     head fields. None of these gets a diagnostic; only a missing `<opml>` does (structure.rs:64).

6. **[xml] Malformed input accepted without a diagnostic.** Literal U+0001; `]]>` in text; `--` in comments; a second root
   element, or text and CDATA outside the root; a doctype inside or after the root; `standalone="maybe"`,
   `version="banana"`; a later `<?xml ...?>`. A declaration that isn't valid (no `version`, or `standalone` before
   `encoding`) becomes an ordinary processing instruction and its encoding is ignored, also silently (xml.rs:701-706).
   Any non-ASCII byte counts as a name character (xml.rs:34).

7. **[xml] Memory and stack.**
   - batch.rs:64: diagnostics accumulate for the whole input, one per stray `&`. The set of element names in
     `Nesting::ids` never shrinks either, which only matters for input with endlessly new names.
   - `Element` and `Outline` have a loop for `Drop`, but `Clone`, `PartialEq` and `Debug` are derived and recursive.
     `strip_spans` clones first (ast.rs:138), then carefully avoids recursion. By reading, 200,000 nested outlines, the
     depth the tests use for `parse`, overflow the stack there. Same for `rescribe::parse` (`list`, :202), though
     `rescribe_core::Node` is recursive as well. The depth at which it fails wasn't measured.

8. **[xml] The writer can produce ill-formed XML and hides errors.** Control characters, names and `--` in comments are
   written as given; `-->` in a comment becomes `--&gt;`, changing it (xml.rs:989). `Writer::finish` consumes the writer
   and returns only the sink, so a failed final flush can never be seen (xml.rs:999-1005).

9. **[xml] A quote in a processing instruction inside the DTD swallows the document.** xml.rs:294-329 doesn't know PIs, so
   `<!DOCTYPE opml [<?note don't?>]>` opens a quote that never closes. At the end of the input everything from `<!DOCTYPE`
   on becomes text, and `StreamingParser` holds it all until then. Well-formed but very rare; pandoc fails on it too.

10. **Smaller points.**
    - `xml.rs` (1045 lines) and `node.rs` (184) are byte-identical in the two crates, and `batch.rs` differs in a type
      name and test data. Every [xml] fix has to be made twice. See tei.md for the wider duplication.
    - The mode features (`reader-streaming` and so on) gate nothing outside `rescribe.rs`. HEAD was the same.
    - `rescribe::parse` takes `&str`, so ISO-8859-1 files can't be read through the adapter.
    - `Outline` has no accessors for `description`, `language` and `version`, which the specification defines.

## Fixtures

- No `expected.json` was bent to the parser. `adv-malformed-xml` went from "an error is acceptable" to real assertions.
  `type-link` and `writers/opml/link` changed behavior, correctly: the specification gives `link` a `url`, and `xmlUrl`
  is for feeds.
- The new fixtures assert content, except that `character-references` and `writers/opml/code-block` settle finding 4
  without saying so.
- `adv-malformed-tag` and `adv-malformed-xml` fix this repo's recovery rule. A conforming XML parser must stop, so another
  implementer needs the rule in `fixtures/spec.md`.
- Missing: `type="LINK"`, declared entities, an edited document, any encoding but UTF-8 (the runner passes text).

## Verdict

**Commit after fixes.** The parser is sound and typed for OPML, and a rewrite would gain nothing. Before the commit: 1, 3
and the case-sensitive `type` in 5. 2 is a real conformance gap, but diagnosed and documented. 4 needs the user's
decision. 6-10 can follow.
