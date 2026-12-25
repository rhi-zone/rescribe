# twiki review

References: Foswiki's `Render.pm` and TWiki's TextFormattingRules (both in `twiki-ref/`), and pandoc's twiki reader on
small samples. Everything about the crate comes from reading the code; I ran none of it. Paths are relative to
`crates/formats/twiki/` unless they start with `fixtures/`.

## The question: is reading back sound, and what does it cost?

**Not sound, and expensive in output quality. Decide escaping from the grammar; keep the read-back as a fuzz property.**

Why it is not sound:

- **Units are checked alone but written next to each other** (`src/writer.rs:386-566`). Variables and comments join
  lines and cross cell bars, so two units can each pass and still combine:
  - Cells `%A{` and `}%`: written `| %A{ | }% |`, read back as one cell holding a variable (`src/block.rs:714-723`).
  - List items `%A{ x` and `y }% z`: `logical_line` (`src/block.rs:264-273`) joins the lines, giving one item.
  - List items `a <!-- b` and `c --> d`: the text between becomes a comment and disappears from the page.
  - Heading `a <!-- b` before a paragraph `c --> d`: the check puts a blank line after the heading (`:436`), but the
    writer puts only a line end (`:369`).
- **The oracle is this parser, not TWiki.** Wherever the parser is more lenient, the check approves wrong output. Inline
  code is opaque here, but TWiki expands variables first and renders links and emphasis inside `=...=`. So code
  `%TOC%`, `[[a]]` or `see MyPage` passes as `=%TOC%=`, `=[[a]]=`, `=see MyPage=`; TWiki shows a table of contents or
  links. `encode_entities` (`src/entities.rs`) only covers `&<>`. The same holds for comment delimiters in two
  paragraphs: this parser stops at the blank line, TWiki doesn't.
- **The fallback is never checked** (`:338-340`), and it isn't always right: see 1 and 3.
- **A heading in a list skips the check** (`:431-433`) for a character list that omits WikiWords and URLs: `See MyPage`
  as heading text is written `<h2>See MyPage</h2>`, which links.

What it costs:

- **One awkward spot rewrites the whole unit.** The text `I use JavaScript. It's good - really.` is a WikiWord
  problem, so it becomes `I use Java&#83;cript&#46; It's good &#45; really&#46;`. All real `*bold*`, `=code=` and
  WikiWords in the same paragraph turn into HTML tags and `[[...]]`. GitHub, LaTeX, PostgreSQL, YouTube, or bold inside
  a word (`f**oo**bar`) all do this, so converted prose will often hit it.
- **The idiomatic escape is ruled out by design.** `!JavaScript` parses to `Escape`, not `Text`, and the check requires
  equal events, so the writer can never use it.
- **It fails for harmless differences.** A soft break in a heading, term or cell is written as a space (`:320`), which
  never reads back as a soft break, so every such unit goes to the fallback. So does text with a space at its edge.
- Every unit's events are copied to owned ones, rendered, copied into a probe document, parsed and compared; up to three
  parses and three renders when it fails. Still linear, but `emit` costs at least a parse. I measured nothing.
- About 180 lines restate what each construct parses to, and the writer can't be built without the reader.

The grammar allows a local decision. Every trigger is visible from the byte before and a short look ahead: `*_=` and
WikiWords, URLs and e-mail only after whitespace or `(`; `!` likewise or before `%`; `%NAME`, `&name;`, `<x`, `<!--`,
`[[`; `#Name`, dashes, bars and list markers at a line start; `|` in a cell. The parser already has these predicates
(`starts_word`, `ends_word`, `wiki_word_len`, `url_len`, `email_len`, `match_entity`, `parse_tag`); share them. Then
escape one character or one word at a time, always escape `%`+letter, `<!--` and `-->` in text and code, and choose
`*` or `<b>` per span from its neighbors and content. That fixes the cross-unit cases too, since no opener is left.

## Must fix

1. **The writer panics on inline code starting with a non-ASCII character.** `src/writer.rs:809`.
   `rest[1..]` slices a `&str` inside a multi-byte character. It runs only in the fallback: a paragraph with the text
   `JavaScript ` and the code `é` panics. Code `&é` does too, once encoded as `&amp;é`. A round trip from TWiki source
   hardly ever reaches the fallback, so the harness won't see it; converting Markdown will.

2. **`<verbatim>` and `<pre>` only work at the start of a line.** `src/block.rs:254, 258-262, 352`, `src/scan.rs:102`.
   Render.pm takes these blocks out of the whole text before anything else, wherever they start. Here:
   `   * Example: <verbatim>`, `int *a* b;`, blank line, `| x |`, `</verbatim>`. The blank line makes `split` give up on
   the opener, so the code is parsed as markup: a bold `a`, a table, a stray closing tag, no diagnostic. Without a blank
   line the code becomes a `raw_inline` of format `twiki` (`src/inline.rs:338-344`), which other formats can't show,
   instead of code. A mid-line `<pre>` isn't protected at all. (pandoc mangles the same input; it isn't the reference.)

3. **Comments and variables containing a blank line are broken up, silently.** `src/block.rs:258-262, 281-298`.
   `text <!-- a`, blank line, `b --> c`: hidden text becomes visible (pandoc keeps the comment whole).
   `%SEARCH{"x"`, blank line, `format="| y |"`, `}%`: TWiki expands variables before formatting, and pandoc reads one
   macro; here it is several paragraphs. No diagnostic, not under Limitations in `src/lib.rs`, and an unclosed variable
   gets no diagnostic either, though BRIEF.md asks for one. If bounded memory is the reason, the limit has to be a
   stated size with a diagnostic, not the first blank line.

4. **`<pre>` content reaches the document as undecoded HTML.** `src/rescribe.rs:90-95`; `src/ast.rs` says it is HTML
   source. `<pre>a &lt; b</pre>` gives a code block whose text is `a &lt; b`, and `<b>` tags inside become code text.

5. **The rescribe writer drops things without a warning.** `src/rescribe.rs:328-331, 402-406, 469-472, 751-756, 783-786,
   828-832`. Metadata and resources are never looked at. Every property on `span`, `div`, `figure` and paragraph is
   dropped (`style:color`, classes, alignment, ids), as are link and image titles. Warn about each property not consumed.

6. **Row spans are lost in both directions though TWiki has them.** `src/rescribe.rs:155-157, 631-633`. Reading leaves an
   empty cell marked `twiki:continues-above` rather than setting the row span, so other formats get an extra empty cell.
   Writing drops the span with a warning, when the AST can express it as `|^|`. `fixtures/twiki/table-rowspan` fixes the
   format-specific form as the expected result.

## Should fix

7. **Arbitrary ASTs change text.** `src/writer.rs:650`: `Text("a"), Escape("!Foo")` is written `a!Foo` in both modes and
   the `!` becomes visible. A link with an empty URL is written `[[][x]]`, which is plain text (`src/inline.rs:455`).
   A `Sandbox.WebHome` WikiWord in the fallback becomes `[[Sandbox.WebHome]]`, whose shown text differs.
8. **Markup inside `=...=` is reported as code text.** `src/inline.rs:409-416`. TWiki renders `=[[Foo][bar]]=` as a link in
   monospace; here it is code reading `[[Foo][bar]]`. pandoc agrees with the crate, but Render.pm doesn't. If the choice
   stays, state it under Limitations.
9. **`<script>`, `<style>` and `<textarea>` content is parsed as TWiki.** Render.pm protects all three. A script's text
   becomes paragraphs, with its indentation and blank lines lost.
10. **`!!` after a space, and `%NOTOC%`, are not recognized in headings.** `src/block.rs:665`. `---+ !! Foo` gives the
    heading text `!! Foo`; Render.pm strips the marker anywhere in the heading (`_makeAnchorHeading`).
11. **A heading or rule in a list item turns into inline HTML** (`src/writer.rs:274-280, 359-365`) and reads back as a
    paragraph. `<h2>Title</h2>` at the start of a line is a heading in Render.pm, but a paragraph with a span here.
12. `   1 item` (no dot) is a list item in Render.pm and text here. TWiki's page requires the dot, so this is
    defensible; `src/lib.rs` should say so.

## Fixtures

- No changed `expected.json` bends to the parser. `definition-list`, `strikethrough` and `wikiword` replaced kinds that
  aren't in rescribe-std, and the new values match the format.
- `COVERAGE.md` ticks "verbatim block inside table cell", but `verbatim-in-table` contains no verbatim, only `=code=`.
  A real one, and a mid-line `<verbatim>` with a blank line, would have shown 2.
- `escapes` and `html-entity` assert how text is split into nodes (`[[` then `WikiSyntax]] `; `<` as its own node).
  Another correct implementation would merge them, and `fixtures/spec.md` doesn't say it may not.
- Still unticked though implemented: `<pre>`, tag attributes, `<nop>`, `%VBAR%`, `%CARET%`, `<sticky>`, HTML elements.
- `tests/pandoc_harness.rs` compares nothing with pandoc; it only checks that pandoc runs.

## What is good

The block parser is a real state machine shared by the three readers, not special cases. Emphasis boundaries, link
rules, list nesting, table spans and the trailing punctuation of URLs match Render.pm. Closers and tag partners are
found in one pass. Memory in the streaming readers is bounded by the open construct.

## Verdict

**Commit after fixes.** The parser's structure is sound, and 2 and 3 are changes to how opaque blocks are delimited.
The writer's text path (`end_unit`, `reads_back`, `render`, the escaping functions) should be replaced by escaping
decided from the grammar, not patched; the event handling around it can stay. Items 1 to 6 before committing.
