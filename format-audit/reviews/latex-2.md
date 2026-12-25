# latex-fmt, second review

Read: all of `src/` except the unchanged parts of `resolve.rs`, `tests/`, the changed and new fixtures that the findings
concern, and the decisions in `round2/latex.md`. Nothing was built or run, so the traces are from the code. Samples marked
(pandoc) were run with pandoc 3.7. `src/` paths are in `crates/formats/latex-fmt/`.

## New or remaining findings

### 1. High: an unbraced name that starts with `@` still defines the wrong command, and its text leaks
`src/structure.rs:939-947`. This is the rest of old finding 1.

`invalid_unbraced_name` is called only if `is_control_word(name)` and `@` follows. For `\@biblabel` the lexer gives `\@` and
the text `biblabel`. `@` isn't a control word, so the check is skipped.

- `\makeatletter\renewcommand\@biblabel[1]{#1.}\makeatother Hello`
  - Target is `\@`. `biblabel[1]` doesn't start with `[`, so there is no count and no default. `b` becomes the
    single-token body, and `\@` is defined with no arguments.
  - `iblabel[1]` and the group `{#1.}` become document text. (pandoc) gives `Hello`.
  - The only warning is "stray parameter", and only because the body has a `#1`. Without one, there is none.
- `\def\@foo#1{x}`: nothing leaks, but `\@` is defined, with an Info that its arguments are "delimited".

Names that start with `@` are the usual form of internal names in preambles, so this is the common case.
`lib.rs:32-34` promises that such a definition defines nothing and gives a diagnostic. The braced form
`{\@biblabel}` is right. Round trips are exact either way, so the harness can't see it.

Fix: also treat `\@` followed directly by a letter or `@` as an invalid name. Add this input to the unit test
`only_a_single_control_sequence_can_be_defined` and to `at-name-definition-unbraced`; both only use `\my@x`.

### 2. High: text in the arguments of a defined environment is lost without a warning
`src/rescribe.rs:194-203`. Old finding 2 was fixed for commands, but not here.

`\newenvironment{thm}[1]{\textbf{Theorem (#1).}}{}\begin{thm}{Pythagoras}Text\end{thm}`: the arguments go only into the
string property `latex:begin`. The parser has no diagnostic for a defined environment, and `read` adds none, so
"Pythagoras" disappears from other formats silently. (pandoc) gives `Theorem (Pythagoras).Text`. If `thm` is undefined, the
word survives as a span, so defining it makes the result worse, as it was with commands.

The module docs (`:20-21`) promise a warning only for raw nodes, which hides this case.
Fix: `warn_raw` when `args` isn't empty, and a case in `text_in_raw_nodes_is_reported`. The fixtures `environment-arguments`
and `e2e-article` contain the case, but `expected.json` can't assert warnings.

### 3. Medium: the fix for unbraced `@` names swallows document text when the body has no braces
`src/structure.rs:1036-1048`, new code.

Everything up to the next `{`, `}` or blank line becomes parameter text, then the next group becomes the body.
`\makeatletter\newcommand\my@x\relax\makeatother Hi \textbf{bold} there` gives one `\newcommand` node that holds
`\my@x\relax\makeatother Hi \textbf{bold}`. (pandoc) gives `Hi bold there`. With `\begin{document}` next instead, `\begin` is
swallowed too, `{document}` is the body, and `\end{document}` is unmatched.

The warning says only "nothing defined"; `warn_raw` skips definers, so the lost text isn't reported.
Fix: for `\newcommand` and relatives, end the name at the first character that isn't a letter or `@`, then read count,
default and body as usual. Only `\def` has parameter text. The same change fits finding 1.

### 4. Medium: two values are still dropped silently on writing
Both are left from old finding 3.
- `src/rescribe.rs:619`: every `false` is skipped. `checked: false` on a list item is an unchecked task
  (org, zimwiki, djot and others set it), and it is written as a plain item without a warning, while `checked: true` warns.
- `src/rescribe.rs:695`, `:875`: heading level 6 is written as `\subparagraph`, the same as level 5. `level` counts as
  written, so nothing is reported.

### 5. Low
- `src/rescribe.rs:626`: a property is reported once per kind and name. A document with ten code block languages gets one
  warning that doesn't say how many were left out. The comment gives the reason; mentioning it here in case the count matters.
- `src/rescribe.rs:20`: "Every other construct whose text is only in a raw node comes with a warning" isn't true of comments
  and definitions, which get none. Either is defensible, but the docs should name them.
- `src/rescribe.rs:759-762`, not from the fixes: `\\` and a line end before text that starts with `*` is read by LaTeX as `\\*`,
  so the `*` is lost. `[` is protected there, `*` isn't. From LaTeX's definition of `\\`; not run.

## The first review's findings

| # | Cause fixed | Caught if it comes back |
|---|---|---|
| 1 `@` names | Partly. `{\my@x}`, `\my@x`, `{\my\x}` define nothing and warn. `\@x` unbraced doesn't (1 above) | `\my@x` forms: unit test and two fixtures. `\@x`: no |
| 2 text in defined commands | As decided: raw node and a warning that names the command. Also `\verb`, `verbatim`, `&`. Not environment arguments (2 above) | Unit test for each that was fixed; environments: no |
| 3 dropped properties | Mostly: metadata, language, alt, titles, start and header cells warn; alignment is written. See 4 above | Unit tests, not for `checked` or level 6 |
| 4 edits ignored | Yes. Source is used only while it equals `content`; trimming also works | Two unit tests |
| 5 weak fixtures | Yes. All three now depend on arity, and fail if `\gdef` is local, shadowing is ignored or `\renewcommand` does nothing | They are the tests |
| 6 `~` | Yes: own token, node and event, and a warning. The IR text is still a literal tilde | Unit tests and fixture `tie` |
| 7 depth 64 | Yes, warns for groups and environments | Unit test at 64 and 65, fixture with 66 (groups only) |
| 8 streaming | Yes: `verbatim` is passed on by line. Missing diagnostics in the streaming APIs are documented | Unit test on window size; chunk tests |
| 9 `]` in math | Yes for `[...]`. `\f $x$` is documented as a limit | Unit test, fixture `optional-argument-end-in-math`, chunk test |
| 10 coverage | Yes: `e2e-article`, `edef`, `xdef`, `renewenvironment`, `definition-prefixes`, `tie`, `^`/`_`, marker space. `\DeclareRobustCommand` is documented | They are the tests |

The expected.json files of these fixtures follow from TeX's rules, except that they record `~` as a tilde, which is a
design choice and not TeX's meaning.

## The "no known commands" rule

I found no place where the reader breaks it. It knows by name only the definition commands and their prefixes, grouping,
`\begin`/`\end`, and `\verb`/`verbatim`, which change tokenization (`round2/latex.md` leaves those two to the user).
`resolve.rs` also knows the four package loaders. The writer uses `\textbf` and the like only for nodes from other formats.

## What the fixes added, otherwise

The `~` token goes through all three readers, both writers and `normalize()`. Line-wise `verbatim` restores its state on an
incomplete window and is one node in the tree. The bracket search skips escapes, braces and comments correctly. No parsing
in the `rescribe` module, no tree building from events, no dead code found.

## Verdict: commit after fixes

Fix 1 and 2 first, each with a test: both lose or invent visible text in ordinary documents. 3 is best done with 1, since
it is the same function. 4 is two small changes. The rest can follow.
