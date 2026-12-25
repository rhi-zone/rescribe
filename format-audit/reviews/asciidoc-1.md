# asciidoc

Read-only review by code reading; nothing was compiled or run. "Asciidoctor" is v2.0.26 `rx.rb`, `substitutors.rb`,
`parser.rb`, `asciidoctor.rb`; "docs" is docs.asciidoctor.org. Paths are under `crates/formats/asciidoc/src/`.

## Must fix

1. **Any line starting with a non-ASCII character can panic.** `block.rs:1522`, `is_rule` slices `text[1..]` before
   checking that the first byte is `-`, `*` or `_`. `É\n` or any CJK paragraph panics in every reader, and in the writer
   through `starts_block`. The harness already has this (`out-r3/asciidoc`, 42 crashes); it is also why
   `spans_refer_to_invalid_input` fails. Move the slice after the mark check.

2. **The crate's own test overflows the stack.** `deep_nesting_is_limited` aborts in a debug build (`out-r3` test.log).
   `MAX_DEPTH` is 256 and walking the tree is recursive, so the limit is too high for a debug build on a 2 MB thread, or
   the frames are too large. Which one was not determined.

3. **Attribute references are never parsed further, so the documented URL-attribute idiom is lost.** `inline.rs:757`
   makes an `AttributeRef` holding the value as text. Asciidoctor applies `attributes` before `replacements` and `macros`
   (`NORMAL_SUBS`), so values can form macros. The docs page "Reference attributes" shows exactly this:

       :url-repo: https://github.com/asciidoctor/asciidoctor

       Asciidoctor is {url-repo}[open source].

   Here that is the text `https://…`, then the text `[open source]`: no link, no diagnostic. The same goes for
   `{url-repo}/issues[tracker]` (same page) and for an attribute whose value is `https://x.org[X]`.
   `fixtures/attribute-ref` tests only a plain word and COVERAGE.md doesn't list the gap.

4. **The writer corrupts text in `[%hardbreaks]` paragraphs.** `markup.rs:523`: for each `LineBreak` it searches the
   whole rest of the text for `+`. With the hardbreaks option the break is a bare newline, so it finds an unrelated plus:

       [%hardbreaks]
       First
       a+b

   is emitted with `a{plus}b`, which parses to Text, AttributeRef, Text instead of Text. Up to 8 pluses are replaced, one
   per round. Without any `+` in the paragraph the search is O(lines x length). Look only inside the event's span.

5. **`pass:c[…]`, `pass:q[…]` etc. become raw HTML in the IR.** `rescribe.rs:604` maps every `PassForm::Macro(subs)` to
   `raw_inline` with format `html`. `pass:c[<b>]` means the literal text `<b>` (special characters are escaped), and
   `pass:q[*w*]` means bold. Converted to HTML, the first becomes live markup and the second shows asterisks. No warning.
   Only `pass:[]` is raw.

## The writer's re-scan

The idea is sound: the parser decides what is markup, so the escaping rules can't drift from it, and a parsed document
gets no needless escapes. As implemented it is neither fully correct nor linear.

6. **It gives up silently.** `MAX_ROUNDS = 8` (`markup.rs:15,467`). Escaping an outer link exposes the next one, because
   URLs aren't recognized inside link text, so literal text `http://a[http://b[http://c[…]]]` needs one round per level.
   From 9 levels on, the rest is written as live links. Contrived, but there is no diagnostic or fallback; wrapping what
   remains in `pass:c[]` or using character references would always terminate.
7. **Some early closes have no fix.** `markup.rs:566` is `_ => continue` for `_`, `#` and quote marks. Emphasis
   containing the text `a__ b` is written `__a__ b__` and parses to emphasis `a` plus the text ` b__`. Likewise a
   highlight containing `C## x`. Character references (`&#95;`, `&#35;`) would do.
8. **It only checks literal text that became markup, never that intended markup survived.** Targets are written
   unchecked: `markup.rs:337` `{url}[` and `:236`, `writer.rs:521` for images. An IR link to `https://e.org/a[1]`
   (`rescribe.rs:1723` picks `LinkForm::Url`) is written `https://e.org/a[1][text]` and parses as a link to
   `https://e.org/a` with the text `1`. An image `pic[1].png` breaks the same way. Only `LinkForm::Macro` guards this.
9. **Quadratic in the number of escapes.** `Markup::apply` (`markup.rs:602`, `:610`) uses `split_off` and `remove(0)` on
   the remaining text for every fix, copying the tail each time. The parser joins escaped text into one `Text`, so one
   long paragraph of `\*a* \*a* …` hits it on parse then emit. The scan itself is bounded at 8 passes, so slicing the
   piece once per fix list makes this linear.

## Parser

A real parser: a line-fed block machine with a container stack, and an inline scanner with a delimiter stack, cached
forward searches and precomputed bracket matches. The list, delimiter, table and quote rules match Asciidoctor's regular
expressions where I compared them. Problems:

10. **Quadratic text joining.** `inline.rs:348` re-runs `normalize_newlines` over the whole joined range for every
    adjacent token. Openers for `^` and `~` are reset at each space (`:505`), so `^a ^a ^a …` in one paragraph makes a
    token per mark. Normalize once at the end of a run.
11. **`parse()` builds the tree from `Event` values** (`parse.rs:40`, `:61`; `tree.rs` `Builder`). CLAUDE.md forbids it:
    `parse()` is to be direct construction, not a fold over events.
12. **`StreamingParser::finish` throws the diagnostics away** (`batch.rs:191-196`). They are also collected until the end,
    so malformed input costs memory and reports nothing. `EventIter` and `BatchParser` expose them; the docbook, epub,
    odf, typst and vimwiki crates return them from the streaming side.
13. **Lists nested past the depth limit turn into paragraphs without a diagnostic** (`block.rs:1117`); only delimiters
    warn, though the comment on `MAX_DEPTH` promises one. Repeat counts over 1000 are also cut silently (`table.rs:79`).
14. **`\**text**` differs from Asciidoctor.** There one backslash blocks only the unconstrained match, and the constrained
    one then gives bold `*text` followed by `*`; that is why the docs ask for two backslashes. Here one backslash makes
    all of it text. No fixture covers it.
15. **Not parsed, kept as text without a diagnostic:** Markdown quotes (`> text`), quoted paragraphs with a `-- ` credit
    line, and typographic apostrophes. COVERAGE.md leaves these unchecked, which is honest, but it doesn't list
    `{counter:…}`, `{set:…}`, `subs=` or attribute references in block attribute lines, which also have no effect.

## `rescribe.rs`

About 660 lines read and 1,050 write, against CLAUDE.md's 300 per direction. Most is genuine AST/IR mapping. What
belongs in the core:

16. **Attribute resolution of link targets** (`:84`, `:668`). It is language semantics, so other users of the crate never
    get a resolved URL. It is also wrong here: it uses the values at the end of the document, so `:v: 1`, a link with
    `{v}`, then `:v: 2` resolves to `2`, while text references use the right value. Image URLs aren't resolved at all
    (`:711`). The parser has the correct values when it meets the link.
17. **Building and re-parsing AsciiDoc source:** `{name}::{target}[{text}]` (`:143`, `:307`), `(({terms}))` and
    `((({terms})))` (`:634-636`), `{name}:{target}[{text}]` (`:644`), and `directive_text` (`:1766`), which parses a
    directive back out. These duplicate format strings in `markup.rs` and `writer.rs`. A `source()` on the AST nodes would
    remove them.
18. **Reading and writing the `[#id.role]` shorthand by hand** (`:488`, `:1650-1662`), though `attrs.rs` has a parser. It
    gets it wrong: `[#i.r]#x#` becomes class `#i r` with no id.

Also, `is_inline` (`:847`) omits comments, so a description containing `text`, `// c`, `more` comes back from the IR as a
paragraph, a block comment and another paragraph. Lists marked `a.` or `i)` lose their numbering style for other formats:
only `asciidoc:marker` records it, `list:style` is set only from an attribute (`:411`), and there is no warning.

## Fixtures

I checked each changed one against Asciidoctor. The old versions mostly recorded parser failures ("not recognized, no
panic") and the new ones are corrections: `attribute-ref`, `bibliography-list`, `block-option`, `callout-code`,
`callout-list`, `indexterm`, `inline-literal-pass`, `ordered-list-start`, `rare-description-list` (a space is required
after `::`), `integration-example-code`, `table-col-spec`, `section-numbering`, and the `adv-*` ones that asserted nothing.
None bends to a parser bug. Reservations:

- `integration-admonition-list`: the input was changed, not only the expectation. The new input is the right test for its
  title, but `[NOTE]` directly on a list is no longer covered anywhere.
- `comment-block`, `conditional`: they now assert this IR's choices (a `comment` node, which isn't a `rescribe-std` kind;
  unevaluated directives as raw). Defensible for losslessness, but not something another implementation could derive from
  the language.
- `attribute-ref` asserts three separate text nodes, which is also an artifact of this parser.

New fixtures are mostly meaningful. Weak ones:

- `adv-overlapping-marks` presents "the formatting that closes first wins" as the rule. Asciidoctor does something else for
  `*a _b* c_`: it formats both and emits interleaved tags. The rule is the author's (`inline.rs:10`), so the fixture should
  say the case is undefined, or go.
- `header-author-revision` never asserts the author or revision; a parser that dropped both would pass.
- `list-numbered-markers` doesn't assert the alphabetic or roman style, which hides the loss noted above.
- Missing: `{url}[text]`, `pass:c[]`/`pass:q[]`, `\**x**`, non-ASCII text at the start of a line, hardbreaks with a `+`.

## Verdict

**Commit after fixes.** The parser's structure is right and shouldn't be rewritten. Items 1 to 5 block: a panic on
ordinary non-English text, a failing test, a documented construct lost silently, and two silent corruptions. Items 7 to 10
are small and should go in the same pass. Items 11 and 16 to 18 are structural and break CLAUDE.md rules.
