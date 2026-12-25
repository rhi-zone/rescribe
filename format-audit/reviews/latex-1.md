# latex-fmt review

Read: all of `crates/formats/latex-fmt/src` except the unchanged parts of `resolve.rs`, all changed and new fixtures, and
the HEAD versions of the fixtures and adapter. Nothing was built or run. Traces below are from reading the code; pandoc
3.7 was run on the samples marked (pandoc). No TeX is installed here, so statements about TeX are from its rules.

`src/` paths are in `crates/formats/latex-fmt/`.

## Findings

### 1. High: `@` names after `\makeatletter` define the wrong command
`src/structure.rs:485-491` (target name), `:884-889`, `:894-901`; limit mentioned in `src/lib.rs:32`.

The lexer splits `\my@x` into `\my` and `@x`. The target name is the first control sequence, so the definition is stored
under `\my`, and later uses of the real `\my` are read with the wrong arity.

- `\newcommand{\my}{X}\makeatletter\newcommand{\my@x}[2]{q}\makeatother \my text`
  `\my` now takes two arguments, so `t` and `e` go into the raw command and the visible text is `xt`.
  (pandoc) gives `Xtext`.
- `\makeatletter\newcommand\foo@bar[1]{body}`: the target is `\foo`, `@` is taken as the whole definition body
  (single-token body), and `bar[1]` and `{body}` become document text.
- `\makeatletter\def\section@x#1{}`: `\section` counts as defined with no arguments, so later uses lose their
  "unresolved" diagnostic.

Nothing reports the wrong definition (a `#1` in the second body would give an unrelated "stray parameter" warning). `lib.rs` only says that `\foo@bar` reads as `\foo` and `@bar`, not that it corrupts
`\foo`. Such preambles are common. The lexer already has `at_is_letter`, used for `.sty` files; `\makeatletter` and
`\makeatother` change tokenization the way `\verb` does, so handling them isn't a table of known commands. The minimum is
to not define anything when the target is followed directly by `@`, with a diagnostic.

### 2. High: text in arguments of *defined* commands disappears from other formats, without a warning
`src/rescribe.rs:304` (`_ => raw(...)`), `:232-235`.

`\newcommand{\hl}[1]{\textbf{#1}}\hl{important} note` gives raw_inline `\hl{important}` and text ` note`. The parser emits
no diagnostic for a resolved use, and `html-fmt`'s `convert_raw` returns nothing for non-HTML raw, also without a warning.
"important" is lost silently. (pandoc) keeps it. If `\hl` is undefined, the same word survives as text in a span, so
defining a command makes the result worse. HEAD had no warning here either.

This is not covered by the ruling on undefined commands. Options: put the parsed arguments in the IR as children between
source properties, as environments already do; or expand; or at least emit a FidelityWarning for each such use.
`\verb`, `verbatim` with its body, and `&` are also raw with no warning that says so (`verbatim` gets a misleading
"no definition of environment" Info). The parser knows `\verb` and `verbatim` by name, and the writer writes `code_block`
as `verbatim`, but reading it back gives raw_block, not `code_block`.

### 3. Medium: the writer drops properties and metadata silently
`src/rescribe.rs:411-418`, `:549-678`, `:680-723`.

For documents from other formats, none of these are written or warned about:
- document metadata (title, author, date): never read, also not in `emit_full_document`
- `code_block` language, image alt text and title, link title, list start number
- table column alignment (always `l`) and header rows

The repo's CLAUDE.md requires a warning for each. HEAD handled far fewer kinds, so this is not a regression.

### 4. Medium: edits to some text nodes are ignored on output
`src/rescribe.rs:321-323`, `:550-553`.

Text with one of `\ { } $ & % # _ ^ ~`, or starting with `[`, also stores itself in `latex:source`, and `node()` prefers that
over `content`. A transformer that changes `content` of text `a_b` has no effect, but the same change to `ab` works.
On reading, `latex:source` always equals `content`, so the writer can ignore it when they differ.
The same property stops `end_paragraph` (`:211`) from trimming: before `\begin{x}`, the text `a_b ` keeps its trailing
space while `ab ` loses it.

### 5. Medium: three changed fixtures don't test what they say
`rare-gdef-global-escape`, `rare-nested-shadowed-def`, `rare-renewcommand-redefinition`.

All use commands without arguments. A resolved `\x` with no arguments and an undefined `\x` both become raw `\x`, so these
pass if `\gdef` is local, if shadowing is ignored, or if `\renewcommand` does nothing. HEAD had the same weakness, but its
gdef description said so; the new text drops that, and COVERAGE.md lists them as covering `\gdef`, shadowing and
`\renewcommand`. `global-prefix`, `begingroup-scope` and `environment-scope` do it right, by changing the arity. Use the
same here, e.g. `{\gdef\x#1{i}}\x{b}c` and `\newcommand{\g}{a}\renewcommand{\g}[1]{b}\g{c}d`.

### 6. Medium: `~` becomes a literal tilde
`src/tokenize.rs:17`, `src/rescribe.rs:316-325`.

`Dr.~Smith` gives text `Dr.~Smith`, with no diagnostic, so other formats show the tilde. (pandoc) gives U+00A0. `~` is an
active character (catcode 13), not an ordinary one; `ast.rs:15-18` says special characters appear in `Text` only where
they have lost their function, which is false for `~`, `^` and `_`. At least it needs its own node or a warning. Whether to
map it to U+00A0 depends on how far the "no known commands" ruling goes: ask the user.

### 7. Low: content below 64 levels turns raw without a warning
`src/rescribe.rs:58`, `:163`, `:182`, `:294`. The parser's nesting diagnostic only starts at 255. Between 64 and 255 the
text is in the IR only as raw source. The new `path-deep-nested-groups` uses 60 levels and doesn't reach this.

### 8. Low: StreamingParser holds whole `verbatim` bodies and whole lines
`src/structure.rs:343-356`, `src/tokenize.rs:261-273`. The format doesn't force this: a body can be passed on except for a
tail as long as `\end{verbatim}`. A large listing is buffered in full. `batch.rs:3-6` documents the verbatim case. Text is
held to the line end so that events don't depend on chunks; that matters only for very long lines.
Neither `events()` nor StreamingParser reports diagnostics, so their users don't learn of unmatched `}` or `\end`.

### 9. Low: `]` inside `$...$` doesn't end an optional argument
`src/structure.rs:391-411`. With `\newcommand{\cmd}[1][x]{(#1)}`, `\cmd[$a]b$]c` takes `$a]b$`; TeX and (pandoc) end at the
first `]` outside braces, which is also what fixture `optional-argument-end` says. Math is one token before the `]` search
sees it. Similarly `\f $x$` takes all of `$x$` (`:903`); TeX takes one `$`. Pandoc agrees with the crate there.

### 10. Low: coverage claims
- COVERAGE.md has every box checked, but there is no `e2e` fixture, one of the six dimensions `fixtures/spec.md` requires.
- Not in the list and without a fixture: `\edef`, `\xdef`, `\renewenvironment`, `\long`/`\outer`/`\protected`, `~`, `^`/`_`,
  space in `\begin {x}`.
- `\DeclareRobustCommand` is LaTeX's own definer but isn't recognized. `lib.rs:34` calls the unrecognized ones "other
  packages' definition commands".

## The 18 changed expected.json files

I found none bent to hide a parser bug. Compared with HEAD:

- Better and right by TeX's rules: `comment`, `int-comment-adjacent-to-command`, `undefined-command-raw-preserve`,
  `undefined-section-raw-preserve`, `math-inline-raw-preserve`, `math-display-raw-preserve` (HEAD split one sentence into
  several blocks); `adv-malformed-begin` (HEAD expected a space the input doesn't have); `adv-unterminated-group`,
  `adv-unknown-environment` (HEAD expected an invented closer).
- Fine, a design choice: `undefined-environment-raw-preserve` and `newenvironment-definition-and-use` (raw_block to div with
  a parsed body). Consequence: code-like bodies such as `tikzpicture` now show up as text in other formats.
- Coarser but still meaningful: `newcommand-definition-and-use`, `int-newcommand-nested-group-arg`,
  `rare-optional-arg-default`. Definition and use are now one raw_block. If the use weren't resolved there would be a span
  instead, so they still test arity. They also fix the behavior in finding 2, and would change with it.
- `path-deep-nested-groups`: stronger than HEAD, but checks two of 60 levels and not the `x`.
- Don't test their claim: the three in finding 5.

The new fixtures mostly assert something that a wrong parser would fail.

## Structure

It is a real parser: a TeX tokenizer with line states, one state machine with a save stack for definitions, shared by the
three reader APIs through a sink. No re-parsing of substrings. `events()` and StreamingParser do the work incrementally.
The `rescribe` module calls the core for parsing and emitting. No dead code found in the parts read.

## Verdict: commit after fixes

Fix 1 first: it changes visible text in ordinary documents. Finding 2 needs a decision on the IR shape, or at least a
warning. Finding 5 is a small fixture change. The rest can follow. No rewrite needed: the design is sound and the
fixes are local.
