# docbook-fmt review

Read against XML 1.0 (5th ed., from memory), the DocBook 5.2 reference (tdg.docbook.org pages for co, area, address,
publisher, preface, table, td), DocBook 4.5 (from memory), `git show HEAD:`, and pandoc 3.7 on small samples. The crate's
code was not run: findings come from following the code. Paths are relative to `crates/formats/docbook-fmt/src/` unless
they start with `crates/` or `fixtures/`. "Silent" means no diagnostic and no fidelity warning.

## The two questions asked

### Can the `extract_internal_subset` bypass go? Yes, but it saves little

- scan.rs:813 calls `DtdEntities::parse_subset` on a range the scanner found itself. `parse_doctype` now handles what it
  needs to: quotes before `[`, and quotes, brackets and `>` inside comments, PIs and literals of the subset
  (xml-entities `decl.rs:168-198`). Diagnostics' offsets are relative to the subset in both.
- Replacement: `DtdEntities::parse_doctype` on the content that already goes into `Event::Doctype`. Then `subset` goes
  from `Probe::Doctype`, `Stop::Doctype`, `compact` and `doctype()`.
- `DoctypeState` stays. The scanner must find the closing `>` across chunk boundaries, and that needs the same states. So
  the subset is recognized twice either way; only the range bookkeeping (about 15 lines) goes.
- The two differ only on input that is malformed anyway: conditional sections (not allowed in an internal subset), a
  second `[`, and `<` that starts no declaration.
- No comment in the crate mentions the bypass, so there is nothing else to clean up. tei-fmt and jats-fmt also call
  `parse_subset` with a range of their own.

### The tei-fmt bugs, by their number in review/tei.md

| tei | Here |
|---|---|
| 1 false encoding on output | US-ASCII text is right (references). Unsupported labels: **yes**. References inside CDATA, comments, PIs: **yes**. Finding 5 |
| 2 entity text | `a &lt; b` and `R&#38;#38;D` come out right, `&y;` = `ZZ` is fixed in xml-entities. But escaped markup becomes markup: **worse**. Finding 2 |
| 3 unresolved reference in an attribute | Fixed in the AST (`Attribute::source`). **Yes** through the IR. Finding 4 |
| 4 adapter losses | Space between inline elements, repeated fields and namespace bindings on the root are right. Others: findings 6, 7 |
| 5 undeclared and external entities clean | **Yes**. Finding 4 |
| 6 ATTLIST ignored; line end from an entity in an attribute | **Yes**, both (scan.rs:665). Finding 9 |
| 7 malformed input accepted | **Yes**, all of it. Finding 9 |
| 8 unbounded memory | Diagnostics capped at 1000, expansions at 16 MiB. But the time isn't bounded. Finding 3 |
| 9 ill-formed output | **Yes**. Finding 9 |
| 10 `parse()` and `Event`; `&str` adapter | `parse()` here **does** build from `Event`. The `&str` adapter is a live bug. Findings 1, 10 |

## Findings, most severe first

1. **A document labeled ISO-8859-1 is garbled by the adapter, silently.** rescribe/read.rs:40-41, scan.rs:857-859.
   `rescribe::parse` takes `&str`, so its bytes are always UTF-8, but the scanner obeys the label.
   `<?xml version="1.0" encoding="ISO-8859-1"?><article><para>é</para></article>` gives `Ã©`. The CLI reads files with
   `read_to_string`, so every labeled file it can open that has a non-ASCII character is hit. This is a regression: HEAD
   decoded as UTF-8 whatever the label. In the adapter the Latin-1 support can only do harm. tei-fmt has a
   `fixed_encoding` flag for this. The byte API has the same fault for a UTF-8 byte order mark followed by that label:
   the mark must win (scan.rs:241 only skips it).

2. **Escaped markup in an entity's value becomes real markup.** ast.rs:199, rescribe/read.rs:158-169.
   `<!ENTITY t "&lt;emphasis&gt;x&lt;/emphasis&gt;">` stands for the text `<emphasis>x</emphasis>` (XML 4.4, 4.6; pandoc
   agrees). The resolver returns the fully expanded string, in which an escaped `<` can't be told from a real one, and
   `expansion_nodes` parses that: the reader produces an EMPHASIS node, silently. Likewise `"&amp;lt;"` gives `<` where
   pandoc gives `&lt;`. `text_content` and the public `expansion` field have the same ambiguity. DocBook documents about
   markup do use such entities. The flattened string is right only for attribute values. Content needs the replacement
   text with its references left in (`EntityDeclKind::Internal` has it), parsed with the document's declarations.

3. **Entity references can take quadratic time.** scan.rs:362-379. `expand` calls `resolver.resolve(name)`, which builds
   the whole text, and only then checks `MAX_EXPANSION`. With `<!ENTITY a "…1 MB…"><!ENTITY b "&a;">` and 200,000 `&b;`,
   each reference copies 1 MB even after the limit is reached: about 200 GB of copying for a 2 MB file. If the nested
   entities are empty (`"&e;&e;…"`), the total never grows and the limit never applies. Checking first isn't enough for
   the second case; caching the expansion per name is.

4. **Missing content is reported as clean.**
   - scan.rs:363 uses `resolve`, which drops the reason. An undeclared entity, an external one and a recursive one all
     give `expansion: None` with no diagnostic. `<!ENTITY chap1 SYSTEM "chap1.xml"> … &chap1;` is how DocBook 4 books are
     assembled: every chapter is missing, and the adapter (read.rs:170) adds no warning either. It does keep a raw node.
     `try_resolve` gives the reason.
   - In an attribute, `<link xlink:href="&base;/x">` with `base` from an external DTD becomes the IR string `&base;/x`,
     which the writer emits as `&amp;base;/x`, a different value. Silent.
   - Bytes that aren't valid in the encoding become U+FFFD with no diagnostic (charset.rs:28). One Latin-1 `é` in an
     unlabeled file is lost for good on emit. tei-fmt diagnoses this.
   - `<?xml encoding="ISO-8859-1"?>`, without the version, is read as a PI (scan.rs:854), so its encoding is ignored, and
     every accented letter is lost as above, silently.

5. **`emit` writes a false encoding declaration.** charset.rs:13, writer.rs:98.
   - `<?xml version="1.0" encoding="windows-1252"?><a>&#233;</a>` is well-formed. The output keeps the label over UTF-8
     bytes and reads as `Ã©` elsewhere. The parse diagnoses the label, but the damage is done by the writer.
   - `Charset::encode` also runs on CDATA, comments, PIs, names and the doctype, where a reference isn't one: a `—` in
     CDATA under US-ASCII or ISO-8859-1 comes back as the literal text `&#x2014;`. Reachable with a built tree, and from
     bytes with raw UTF-8 in a document labeled US-ASCII, which is accepted without a diagnostic.

6. **The reader loses attributes silently.** rescribe/read.rs. All are collected into properties of a node that is then
   discarded, so `is_modeled_attr` doesn't notice.
   - :283 Attributes of the document's `<info>`: `<info xml:id="i">`. Also those of a plain `<title>` inside it
     (:1341), since only its text is kept.
   - :1409 Every attribute of `<co>` but the id and label. DocBook 4's `<co id="a" linkends="c1"/>` loses the link to its
     callout, the element's purpose. The same for `<area>`, `<areaset>` and `<areaspec>` (:939-967).
   - :1095 Attributes of a table's `<title>`.
   - :1070-1079 `<mediaobject xml:id="m"><imageobject><imagedata xml:id="d" …>`: one id overwrites the other. With only
     the first, it moves to `<imagedata>` on writing, as `role` does. Attributes of the alternative's `<phrase>`, and
     markup in it, are dropped.
   - `<co/>` in `<userinput>` or `<computeroutput>`, which the reference allows, vanishes: `is_markup` (:535) exempts
     `co` everywhere, but only `extract_verbatim_text` collects it.

7. **Structure lost or changed silently.**
   - HTML tables, which DocBook 5 includes: `colspan` and `rowspan` on `<td>` and `<th>` are kept only as
     `docbook:attr:colspan`, so no other format sees them, and the writer puts them on a CALS `<entry>`, where they mean
     nothing. `is_modeled_attr` (:641) lists CALS attributes for `td` instead.
   - `<tr><th>a</th><td>b</td></tr>` in a body: the writer emits `<entry>` for both (write.rs:713), so the row header is
     an ordinary cell after a round trip.
   - Two `<tgroup>`s, which the reference allows, become one: the second's `<thead>` rows join the first's.
   - `<publisher>` in a citation loses its grouping: publishername and address come back as separate siblings
     (read.rs:1221, write.rs:1143). The same for `<authorgroup>`.
   - `<pagenums>10–20</pagenums>` comes back as `10-20` (read.rs:1269, write.rs:1077).
   - `<imagedata>` without `fileref` (DocBook 4's `entityref`, or an SVG child): `<imageobject>` is dropped, so the output
     is `<mediaobject><imagedata>`, which is invalid.

8. **Structure lost with a warning, where raw preservation was available.** CLAUDE.md asks for raw preservation first,
   and `docbook:raw` exists for it.
   - read.rs:297 Markup in verbatim and code elements: `<screen>$ <userinput>ls <replaceable>dir</replaceable></userinput>`
     keeps only text. This is everyday DocBook.
   - The same path takes `<address><street>…</street><city>…`, the element's normal content, down to bare text.
   - :289 Attributes of `<tgroup>`, `<thead>`, `<varlistentry>`, `<imageobject>`: the reference's own table example has
     `<tgroup cols='5' align='left' colsep='1' rowsep='1'>`.
   - Comments and PIs in lists, tables and `<info>`.

9. **XML conformance gaps with no diagnostic.** scan.rs, writer.rs.
   - Accepted as clean: literal U+0001 or U+FFFE (`is_xml_char` is used only for references), `]]>` in text, `--` in
     comments, text or a second element outside the root, no root, a doctype after or inside the root, a second doctype,
     `version="banana"`, non-ASCII characters that names can't contain (`×`). read.rs:46 passes on only what the
     scanner diagnosed.
   - `<?xml version="1.0" foo="bar"?>`: `foo` is dropped, not just undiagnosed.
   - ATTLIST defaults and token normalization in the internal subset are ignored. A line end that comes from an entity
     stays in the attribute value, where 3.3.3 makes it a space.
   - The writer emits control characters, comments containing `--` or ending in `-`, and any name, with no error. The
     comments can come from parsed input. It rewrites `-->` and `?>` inside comments and PIs without saying so. IR ids
     go to `xml:id` unchecked (write.rs:503), so `1-intro` is invalid; `footnote_id` shows it was known.

10. **`parse()` builds its tree from `Event` values.** parse.rs:9-94. This breaks CLAUDE.md's rule ("`parse()` is NOT
    `events().collect()`"). parse.rs:1 says "builds the tree directly from the tokenizer", which isn't so. The cost is
    small, as the events borrow and attributes move, but the rule is explicit.

11. **DocBook meaning.**
    - Titles of `<preface>`, `<glossary>`, `<index>`, `<colophon>`, `<dedication>`, `<refsect1>` and
      `<refsection>` go through `heading_level` (read.rs:662), which knows none of them.
      A preface's title becomes a CAPTION, not a heading; pandoc gives Header 1. Predates the change.
    - `namest`/`nameend` aren't resolved to `colspan`, so spans are lost in conversion to any other format, silently.
      pandoc resolves them. The writer resolves columns itself, and the `colspec`s are at hand in the `table` arm, so the
      reason given (no context per entry) doesn't hold there.
    - A footnote has `id` but no `label`, while `<footnoteref>` has `label`, so writers that pair them by label can't:
      the HTML writer falls back to `?`.
    - XLink is matched by the literal prefix `xlink:`. With `xmlns:xl="http://www.w3.org/1999/xlink"`, a link has no URL.
    - `<blockinfo>` (DocBook 4) isn't in `is_info`, so its metadata shows as body text.
    - A DocBook 4 document is written with its own DTD's DOCTYPE and a DocBook 5 root (`xmlns`, `version="5.0"`), with
      elements that exist only in 4 left as they were (write.rs:54, :77). That is valid as neither.

12. **Smaller points.**
    - `quick-xml` in Cargo.toml is unused.
    - The adapter is about 1430 and 1380 lines without tests, against 300 per direction in CLAUDE.md. It contains no
      tokenizing or byte output. Its size comes from DocBook's vocabulary, not from duplication.
    - The core (scan.rs through writer.rs) is generic XML, another copy of what tei, jats, fb2, opml and endnotexml have.
      review/tei.md covers that choice; findings 1-5 and 9 are its cost here.

## What is right

- A real tokenizer: resumable inside every construct, linear except for finding 3, no re-parsing of substrings apart from
  entity text, no element names in it.
- Streaming holds the unfinished construct, open names and declared entities. Text is held up to the next markup, by
  documented design. `events()` is lazy.
- Attribute spelling, line ends, whitespace between inline elements, repeated front-matter fields, prefixes bound on the
  root and nesting depth are handled and tested. Comments mostly state contracts.

## Fixtures

- No changed `expected.json` was bent. `Ada Lovelace`, the `personname` spans and nested `<section>`s in the writer's
  `heading` are better than before; HEAD's `<sect1>` in `<section>` was invalid. `adv-unknown-inline-element` had to
  change its input, as `<quote>` is now mapped.
- The new fixtures assert content, and what they assert is right.
- `adv-malformed-xml` and `adv-unmatched-end-tag` still have empty `assertions`, so they check only that nothing panics.
- `table-spanning-cells` fixes the unresolved `namest` as expected output, over column names no `colspec` declares.
- Nothing covers: encodings, escaped markup in entities, external entities, attributes of `<info>` or `<co>`, HTML-table
  spans, two `<tgroup>`s, markup in `<screen>`, structured `<address>`.

## Verdict

**Commit after fixes.** The tokenizer is sound and far better than HEAD, so a rewrite would gain nothing. Before the
commit: 1 (a regression), 2, 3, 4, 5 and 6, and the table parts of 7. 10 is a rule the repo sets, so fix it or
have the user waive it. 8 and 11 mostly predate the change and can follow, as can 9 and 12.
