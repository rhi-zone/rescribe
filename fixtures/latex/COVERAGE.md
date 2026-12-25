# LaTeX Fixture Coverage

A fixture suite is complete when all items below are checked.
See `fixtures/spec.md` for category definitions.

## What the suite asserts

LaTeX's syntax depends on definitions. A command has arguments only if a definition in the
document gives it some; there is no list of standard commands, so `\section`, `\textbf`, or
`\item` without a definition is a raw command, and a group after it is an ordinary group.
Reading `.cls` and `.sty` files is optional and outside this suite.

In the IR:

- blank lines separate paragraphs; text is `text`; math is `math_inline` or `math_display`
- a group is a `span`, or a `div` if there is a paragraph break or environment in it
- an environment is a `div` with `latex:environment`
- everything else is `raw_inline`, or `raw_block` if its paragraph holds nothing but raw nodes
- a resolved command's raw node includes its arguments, which is how these fixtures show arity
- `latex:source`, `latex:begin`, `latex:end`, and `latex:before` are exact source text

`expected.json` can't assert warnings.

## Text and whitespace

- [x] text — `plain-text`, `path-many-top-level-nodes`
- [x] line ends and blank lines — `paragraph-break`
- [x] CRLF — `crlf-line-ends`
- [x] whitespace after control words and control space — `control-word-skips-space`
- [x] blank line after a control word — `control-word-before-blank-line`
- [x] comments — `comment`, `comment-line-ends`, `int-comment-adjacent-to-command`

## Tokens

- [x] control symbols — `control-symbols`
- [x] groups — `group`, `group-with-paragraphs`
- [x] `&` — `align-tab`
- [x] `~` — `tie`
- [x] `^` and `_` outside math — `superscript-subscript-outside-math`
- [x] `$...$`, `$$...$$` — `math-inline-raw-preserve`, `math-display-raw-preserve`
- [x] `$` inside braces in math, adjacent math — `math-nested-dollar`, `math-adjacent`
- [x] `\[`, `\(` as undefined commands — `math-delimiter-commands`
- [x] `\verb`, `\verb*` — `verb-raw-preserve`, `verb-star`
- [x] `verbatim`, `verbatim*` — `verbatim-environment-raw-preserve`, `verbatim-star`,
  `verbatim-lines`
- [x] `^^` notation in control sequences — `caret-notation`
- [x] `\verb` inside an argument — `verb-in-argument`

## Undefined commands and environments

- [x] commands — `undefined-command-raw-preserve`, `undefined-section-raw-preserve`
- [x] environments — `undefined-environment-raw-preserve`, `lstlisting-environment`
- [x] whole document — `document-environment`
- [x] whitespace after `\begin` and `\end` — `environment-marker-space`

## Definitions

- [x] `\newcommand`, `\newcommand*` — `newcommand-definition-and-use`, `newcommand-star`
- [x] optional argument — `rare-optional-arg-default`, `optional-argument-end`,
  `optional-argument-end-in-math`
- [x] definitions in effect inside an optional argument — `optional-argument-scope`
- [x] argument without braces — `argument-without-braces`
- [x] nested group in an argument — `int-newcommand-nested-group-arg`
- [x] `\renewcommand` — `rare-renewcommand-redefinition`
- [x] `\def` — `def-arity`, `def-delimited-parameters`
- [x] `\edef`, `\xdef` — `edef`, `xdef`
- [x] `\long`, `\outer`, `\protected` — `definition-prefixes`
- [x] `\newenvironment` — `newenvironment-definition-and-use`, `environment-arguments`
- [x] `\renewenvironment` — `renewenvironment`
- [x] names with `@`, which define nothing — `at-name-definition`,
  `at-name-definition-unbraced`
- [x] bodies that don't balance — `definition-body-unbalanced`
- [x] `\providecommand` when the name is defined — `providecommand-existing`
- [x] nested definitions with `##1` — `nested-definition`

## Scope

- [x] shadowing in a group — `rare-nested-shadowed-def`
- [x] `\gdef`, `\global` — `rare-gdef-global-escape`, `global-prefix`
- [x] `\begingroup` — `begingroup-scope`
- [x] definitions in an environment body — `environment-scope`

## End to end

- [x] article — `e2e-article`

## Adversarial

- [x] empty input — `adv-empty`
- [x] group, environment, math, `\verb` without a closer — `adv-unterminated-group`,
  `adv-unknown-environment`, `adv-unterminated-math`, `adv-unterminated-verb`
- [x] `}` and `\end` without an opener — `adv-unmatched-close`, `adv-mismatched-end`
- [x] `\end` with a group still open — `adv-end-inside-open-group`
- [x] `\begin` without a name — `adv-malformed-begin`
- [x] missing argument — `adv-missing-argument`

## Pathological

- [x] deep nesting — `path-deep-nested-groups`, `path-nesting-limit`,
  `path-groups-beyond-ir-depth`
- [x] many definitions — `path-many-definitions`
