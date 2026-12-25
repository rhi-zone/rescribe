# org review

References: the Org syntax document, and `org-element.el`, `org-list.el`, `ol.el`, `org.el` from the Emacs 30 branch
(copies in `orgref/`), plus pandoc 3.7 on small samples. There is no Emacs here, so statements about org-element come
from reading its source. Findings come from reading the code; I ran none of the crate's code. Paths are relative to
`crates/formats/org-fmt/` unless they start with `fixtures/`.

The parser is a real one: a line-fed block machine with a frame stack, one bounded lookahead for closing lines, and a
single-pass inline parser with a region stack. All three reader APIs share it and streaming is genuine. The object
restrictions match `org-element-object-restrictions`, apart from the minor point in 12.

## Must fix

1. **Metadata is lost when the file starts with a comment (regression).** `src/rescribe/read.rs:59-73`. `metadata()`
   stops at the first block that is not a keyword or property drawer, and a comment is such a block.
   `# -*- mode: org -*-` followed by `#+TITLE: T` gives no `title`; both lines become `raw_block`s. That first line is
   very common. The parser at HEAD skipped comments and collected keywords wherever they were; pandoc gives title "T".
   The same happens to `#+TITLE:` after any other block. No fixture covers it.

2. **Uneven nested items are merged into one list.** `src/block.rs:1100-1117`.
   `- a` / `    - b` / `  - c`: the comment says `c` "is a sibling of `b` despite the uneven indentation". The syntax
   document defines a plain list as "consecutive items of the same indentation", and `org-element-plain-list-parser`
   continues a list only while `(= (nth 1 item) ind)`. The result is two lists inside `a`; pandoc agrees. The writer
   could not write that result as it stands: `begin_block` (`src/writer.rs:240`) separates adjacent lists only in a
   `Plain` container. A fix needs both sides. No fixture covers it.

3. **`parse()` builds the tree from `Event` values.** `src/parse.rs:144-604`, `TreeBuilder: Sink`. Each construct is
   made as an `Event`, start events are turned into owned ones and stored in `Open`, then matched again in `close`.
   CLAUDE.md rules this out ("No events, no intermediate representation"). The module comment, "builds the tree directly
   from what the block machine reports", hides it.

4. **Escaping lives in the `rescribe` module, so the library's own writer corrupts text.**
   `src/rescribe/write.rs:1092-1202` (`literal`, `separate`, `guard_title`) against `src/writer.rs:10-13`.
   `emit` of `Text("*x*")` reads back as bold, and the writer documents that as unavoidable because "Org has no escape
   character". The adapter escapes the same text with entities and zero-width spaces. That is emitter logic, and only
   rescribe gets it. It also breaks `parse(emit(ast)) == ast` for arbitrary trees. The adapter's production code is about
   1200 lines for writing; CLAUDE.md asks for at most 300 per direction.

5. **Code containing a bar breaks in a table cell.** `src/writer.rs:753-761`. Code `a|b` is written
   `=a=\vert{}=b=`. The second `=` follows `}`, which is not a character emphasis may open after (`src/inline.rs:487`),
   so it reads back as code `a`, a bar, and the literal text `=b=`. Org input can't produce this, but a Markdown table can.

## Should fix

6. **Too much nesting is reported wrongly or not at all.** `src/block.rs:623-626, 684-690`: a closed drawer or block
   beyond `MAX_DEPTH` gets the diagnostic "is never closed". List items beyond about 64 levels (`:661-664`), dynamic
   blocks (`:692-698`) and inline markup beyond 64 (`src/inline.rs:549, 579`) lose their structure with no diagnostic.

7. **Affiliated keywords above a second footnote definition go to the first.** `src/block.rs:741-743`.
   `[fn:1] a` / `#+NAME: x` / `[fn:2] b`: `leave_lists_and_footnotes` flushes the pending keywords as plain ones inside
   `fn:1` before `take_affiliated` runs. `org-element-footnote-definition-parser` ends the first definition above them.

8. **`$x$` before non-ASCII punctuation is not math.** `src/inline.rs:715-718` uses `is_ascii_punctuation`; the syntax
   document says "Any punctuation character". `$x$。` stays text. `plain_link` (`:1151`) has the converse: a link
   directly followed by `。` or `…` takes it into the URL, though a link must end in a non-punctuation character, `/`,
   or a parenthesized part.

9. **`#+TODO:` applies only below its line.** `src/block.rs:1260-1279`. Documented there, but Org applies it to the whole
   file and settings at the end of a file are common. `* WAIT x` above `#+TODO: WAIT | DONE` keeps WAIT in the title with
   no diagnostic, in `parse()` too, which has the whole input.

10. **The streaming writer holds a whole table.** `src/writer.rs:408-442, 664-688`, only to align columns. Org doesn't
    need aligned columns, so this memory is not forced by the format.

11. **Losses with no warning.**
    - `StreamingParser` drops every diagnostic (`src/batch.rs:113-114`), and `OrgDoc::events` replaces invalid UTF-8
      without one (`src/lib.rs:58-61`), although `EventIter` has a `diagnostics` field.
    - A definition list's bullets are not put in the IR (`src/rescribe/read.rs:290-301`): `+ a :: b` returns as
      `- a :: b`. Nor is `List.indented`.
    - Metadata is written sorted by key and uppercased (`src/rescribe/write.rs:194-213`), so keyword order is lost.

12. **Smaller points.**
    - An unclosed `#+BEGIN: name` becomes a keyword with no diagnostic (`src/block.rs:692-712`); org-element makes it a
      paragraph.
    - `\\` at the end of a link description is a line break (`src/inline.rs:769`), which that context excludes.
    - Citation keys, prefixes and suffixes, and timestamp dates, times and repeaters, are only raw strings in the AST, so
      any user has to parse them again.
    - The `reader-*` and `writer-*` features gate nothing except the `rescribe` module.

## Fixtures

20 existing `expected.json` files changed, not 19. I checked each against the references and **none bends to the
parser**. Most of the old ones recorded parser limitations:

- Now real constructs: nested-list, integration-nested-lists, integration-list-code, path-deep-list, drawer,
  dynamic-block, target, radio-target, date-range, citation, macro, verse-block, footnote-def, entity.
- Was dropped, now kept as raw Org: comment-block, comment-line.
- Correct though surprising: blockquote-nested (a block ends at the first matching `#+END_`), scheduled-deadline
  (planning is one line, so DEADLINE on a second line is text), adv-unclosed-drawer (a paragraph), heading-comment
  (COMMENT is not a TODO keyword).

Problems in the new ones:

- **citation-full** asserts `org:source` = `[cite/t/caps:see;...` for the input `[cite/t/caps: see;...`. The description
  says the citation "keeps its source", but the expected value is this writer's normalized output. A correct
  implementation that keeps the source verbatim would fail.
- **table-cookies, table-formula** assert private encodings (`org:cookies` = `1|<l>|<r>|<10>`, `org:rules` = `2`) that
  `fixtures/spec.md` does not mention, so another implementation could not derive them.
- Missing: a comment before `#+TITLE:`, uneven list indentation, and the `#+CALL:` element, which org-element has as
  `babel-call`. The parser treats it as a keyword, and `COVERAGE.md` lists only the inline form.

The remaining new fixtures agree with the references and assert something specific.

## Verdict

Commit after fixes. The parser and the fixtures are sound, so no rewrite is needed. Fix 1, 2, 5 and the citation-full
fixture first. 3 and 4 break CLAUDE.md rules and are larger; if they wait, record them in TODO.md.
