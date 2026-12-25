# tei-fmt review

Read against XML 1.0 (5th ed.), TEI P5, quick-xml 0.39.4 source and `git show HEAD:`. Nothing was compiled or run except
one pandoc sample. All findings are confirmed by following the code by hand, unless marked. Section numbers are XML
1.0's. The spec was cited from memory, not re-fetched. Paths are relative to `crates/formats/tei-fmt/src/` unless they
start with `crates/` or `fixtures/`.

## The two design questions

### XML conformance: a real tokenizer, but not a conforming processor

Right, by reading: the `Name` production (machine.rs:988), character references and the characters they may denote
(:1008), line-end normalization (2.11), attribute white space from literals versus references (3.3.3, one gap below),
CDATA, comments, `]>` inside subset literals/comments/PIs (:502), declaration order, `>` inside attribute values.
Scanning is resumable and linear, with no per-construct special cases or substring re-parsing.

Wrong or missing:

| Rule | Behavior | Severity |
|---|---|---|
| 2.2, 4.3.3: UTF-16 must be accepted | read as UTF-8, whole document becomes text; diagnosed | finding 1 |
| 4.3.3: output must match its declared encoding | not for US-ASCII or any unsupported label | finding 1 |
| 4.4, 4.5: replacement text is parsed | `&lt;` and `&#38;#38;` in entity values handled wrongly | finding 2 |
| 4.1 WFC Entity Declared | undeclared entity: no diagnostic | finding 5 |
| 5.1, 3.3.2, 3.3.3: use ATTLIST in the internal subset | defaults and token normalization ignored, silently | finding 6 |
| 2.2 Char, 2.4 `]]>` in text, 2.8 document structure | accepted without a diagnostic | finding 7 |

The lenient recovery (malformed markup becomes text) is the BRIEF's requirement, not a conformance fault, provided it is
always diagnosed. Finding 7 lists where it isn't.

### How much of machine.rs is generic XML: all of it

- The only TEI in its 1027 lines is the `"tei::"` prefix of 17 diagnostic codes. No element name appears.
- The same holds for encoding.rs, tree.rs, events.rs, ast.rs, parse.rs, batch.rs, emit.rs and writer.rs. TEI starts at
  rescribe.rs. lib.rs:1-2 says so itself. The core is a general XML crate named tei-fmt.
- Copies now in the tree:
  - `jats-fmt/src/scan.rs` (969 lines) and `fb2-fmt/src/machine.rs` (957) are the same design as this file. Of its 784
    nontrivial lines, 380 and 340 occur verbatim in them.
  - `opml-fmt/src/xml.rs` and `endnotexml-fmt/src/xml.rs` (1045 each) are byte-identical to each other, a second design,
    with a printer.
  - `docbook-fmt/src/scan.rs` (1063) is a third design.
  - That is about 6,100 lines for one job. epub, odf and ooxml-* still use quick-xml; I did not check whether they would
    benefit.
- The copies already disagree, so the same bytes read differently by format:
  - windows-1252 works in jats, opml and endnotexml, not in tei. ISO-8859-1 bytes 0x80-0x9F are C1 controls in tei and
    windows-1252 characters in those three.
  - UTF-16 works only in fb2.
  - Diagnostics are capped only in docbook. Text entity expansion is capped in docbook and not in tei.
- What a shared crate would need as parameters: the diagnostic prefix, and the two real differences between consumers.
  tei/jats keep entity references as nodes, where fb2 expands them to text. fb2 also maps names to a `Tag` enum, which
  can sit in its `Sink`. The `Sink` trait here is already the right seam. `xml-entities` is the natural neighbor.
- Cost of extracting: five crates' diagnostic codes and tests move at once, and the three designs must be reconciled.
  Cost of not: findings 1, 2, 5, 6 and 7 have to be checked and fixed per copy. Whether to do it before or after these
  commits is the user's call.

The reason given for dropping quick-xml is half right. It does stop for good after a `Syntax` error, and cannot resume
inside a token (HEAD's batch.rs built a new `Reader` over the pending bytes on every try). But it continues after
`IllFormed` errors such as mismatched end tags (quick-xml `reader/mod.rs:373-376`); HEAD's stop there was its own
`failed = true`. Resumability and syntax recovery are enough to justify the tokenizer.

## Findings, most severe first

1. **`emit` writes documents whose declared encoding is false.** encoding.rs:14, writer.rs:34-35, ast.rs:11-12.
   - `<?xml version="1.0" encoding="US-ASCII"?><p>&#233;</p>` is well-formed. The reference becomes `é`, `US-ASCII` maps
     to `Utf8`, and the output has bytes C3 A9 under a US-ASCII declaration: a fatal error in other parsers. No
     diagnostic. Character references are exactly how ASCII documents write such characters.
   - Any other label is kept over UTF-8 bytes. `parse_str` on a correctly decoded document labeled `windows-1252`
     containing `é` gives no diagnostic (machine.rs:636 skips the check), and the output reads as `Ã©` elsewhere.
     The ast.rs comment documents this, which doesn't make the output right.
   - From bytes, every non-ASCII run in windows-1252, ISO-8859-15 and the like becomes U+FFFD, and UTF-16 becomes one
     text node of debris. Both are diagnosed, but emitting makes the loss permanent.
   - With ISO-8859-1, `Encoding::encode` also runs on comments, CDATA, PIs and names (`raw`, writer.rs), where a
     reference is not a reference: `€` in CDATA comes back as the literal `&#8364;`. Reachable through `parse_str`, or a
     UTF-8 byte order mark with an ISO-8859-1 label. encoding.rs's own comment says references are right only in text and
     attributes.

2. **Entities declared in the document get the wrong text.** machine.rs:434-456 and
   `crates/formats/xml-entities/src/resolve.rs:158-190`.
   - `<!ENTITY c "a &lt; b">`: `&lt;` is expanded first, then `text.contains('<')` calls it markup. The reference is
     left unexpanded with the false diagnostic "contains markup". pandoc reads `a < b`.
   - `<!ENTITY d "R&#38;#38;D">`, the spec's own escaping idiom (4.6, appendix D): gives `R&#38;D`, not `R&D`, silently.
     `resolve.rs:171` skips references starting with `#`. pandoc has the same fault.
   - `<!ENTITY z "Z"><!ENTITY x "&z;"><!ENTITY y "&x;&x;">`: `&y;` gives `Z&z;`, silently. `seen` (resolve.rs:121) is
     never popped, so a second use counts as a cycle. pandoc reads `ZZ`.
   The last two need a fix in xml-entities, so they affect jats and docbook where those use the resolver.

3. **A reference in an attribute that can't be resolved changes meaning on emit.** machine.rs:868-893. A document whose
   external DTD declares `base` is well-formed; `<ref target="&base;/x"/>` comes back as `target="&amp;base;/x"`, a
   literal. It is diagnosed, but breaks the round trip against any other reader. The AST stores attribute values as plain
   strings, so it cannot represent the reference; text has `Node::EntityRef` for this. Resolved references in attributes
   lose their name without a diagnostic.

4. **The IR adapter loses content without a warning.** rescribe.rs.
   - :173-187 White space that is an element's only, first or last child is dropped. `<w>a</w><c> </c><w>b</w>` is TEI's
     usual encoding of the space between words in tokenized corpora; it becomes `ab`. So does
     `a<hi rend="italic"> </hi>b`.
   - :1383 Two titles in `titleStmt`, `<title>Main</title><title type="sub">Sub</title>`: the second overwrites the
     first. Same for a second `publisher` or `idno` (:1392-1393).
   - :1442 Raw header parts are keyed by element name, so of two `<respStmt>`, common in real headers, only the last
     survives.
   - Attributes of modeled header fields (`<idno type="DOI">`, `<author ref="…">`) are attached to a node that
     `extract_metadata` then ignores.
   - :313, :1833 `xmlns:*` on `<TEI>` is dropped and exempted from the warning. With `xmlns:m` on the root,
     `<formula><m:mi>x</m:mi></formula>` is emitted as raw `<m:mi>` with no binding, which namespace-aware parsers reject.
   - :1774, :1809 Writing splits strings: the keyword `Paris, France` becomes two terms, and
     `<change>Fixed: typo</change>` becomes `<change when="Fixed">typo</change>`.
   - Raw header parts are written as children of `<teiHeader>` wherever they came from. For
     `<author><persName>Jane</persName></author>` that adds a stray `<teiHeader><persName>` besides the author, which is
     not valid TEI.
   Most of this predates the change, but the module was rewritten here and is what the fixtures exercise.

5. **Undeclared and external entities are reported as clean.** machine.rs:441. `<p>&undeclared;</p>` with no DTD is not
   well-formed, yet yields no diagnostic; tests.rs:98 asserts that. The same goes for `&eacute;` with no DTD, resolved
   from the HTML table, and for `&chap1;` declared `SYSTEM "chap1.xml"`, where a chapter is missing. rescribe.rs:283
   adds no fidelity warning either.

6. **ATTLIST declarations are ignored without a diagnostic.** `<!ATTLIST p rend CDATA "italic">` in the internal subset
   must supply the default even in a non-validating processor (5.1), and `NMTOKENS` values must have spaces collapsed.
   Neither happens. Related: an entity with a literal line end used in an attribute keeps the newline (machine.rs:882),
   where 3.3.3 makes it a space. Rare in TEI practice; a diagnostic would be enough to be honest about it.

7. **Malformed input accepted without a diagnostic.** U+0001 or U+FFFE written literally; `]]>` in text; CDATA, an entity
   reference or a second doctype outside the root; a doctype after the root; no root element; `version="banana"` and
   `standalone="maybe"` (machine.rs:683). rescribe.rs:47 relies on the opposite: "the parser has already diagnosed it" is
   false for CDATA and entity references. docbook's scanner has an `is_xml_char`; this one has no such check on text.

8. **Memory not bounded by the unfinished token.**
   - machine.rs:164 Diagnostics accumulate without limit in `StreamingParser`: a large file full of `AT&T` keeps one
     per ampersand. docbook caps them at 1000.
   - rescribe.rs:217 and `Node::text_content` (ast.rs) copy an entity's text per reference with no limit: a 1 MB entity
     referenced 100,000 times asks for 100 GB. `MAX_ATTRIBUTE_EXPANSION` guards only attributes, for this very reason.

9. **The writer can produce ill-formed XML with no error.** writer.rs. A comment `a--b` or ending in `-`, control
   characters in text, and any element or attribute name are written as they are. The comment cases can come from parsed
   input; names only from a built tree. `write_event` returns `io::Result`, so it has a channel.

10. **Smaller points.**
    - `Leaf` (machine.rs:22) repeats seven `Event` variants, with a third copy of the match in tree building
      (parse.rs:46, events.rs `collect_doc`). `parse()` itself does not go through `Event`.
    - rescribe.rs is 2950 lines: about 1470 reading and 1110 writing without tests, against 300 per direction in
      CLAUDE.md. No tokenizing or emitting in it. Its doc comments are long and narrate history ("the two historically
      hardcoded", "the original task brief", "explicit human-approved fork resolution").
    - `rescribe::parse` takes `&str`, so ISO-8859-1 files can't be read through the adapter at all.
    - Invalid UTF-8 in an internal subset is diagnosed twice (machine.rs:611 and the doctype's own decode).

## Fixtures

- Neither changed `expected.json` was bent: both assert more than before. `adv-malformed-xml` now checks the text.
- `adv-unmatched-end-tag` says the stray `</p>` is "kept as text" but asserts only that a second paragraph exists. It
  should assert the content.
- `adv-malformed-tag` and `adv-malformed-reference` fix this repo's recovery rules, which XML does not define: a
  conforming parser must stop. Another implementer needs that rule stated in the fixture spec, or `expect_error`.
- The new `rare-*` and `table-cell-role-label` fixtures follow from the specs and assert content.
- Nothing covers entity values with references, encodings, repeated header elements, prefixed namespaces, or `<c> </c>`.

## Verdict

**Commit after fixes.** The tokenizer is real, resumable and mostly right, and far better than HEAD; a rewrite would gain
nothing. Before the commit: 1, 2, 4 (at least the lost spaces, titles, `respStmt` and namespace bindings) and 5. 3 needs
an AST decision. 6-10 can follow. Moving the core to a shared XML crate is the user's decision; doing it first means
fixing the rest once rather than in up to six places.
