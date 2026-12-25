# Open questions

Each needs a decision from the maintainer. None blocks the crates that are already on `master`.

1. **Unused files.** Can these be deleted? `muse-fmt/src/alloc_probe.rs`, `rtf-fmt/src/incremental.rs`,
   `multimarkdown-fmt/src/transform.rs`, `multimarkdown-fmt/src/citation.rs`. Possibly also
   `ansi-fmt/examples/divergence_check.rs` and `xwiki/tests/pandoc_harness.rs`. `bbcode-fmt/tests/pandoc_harness.rs` is only a smoke
   test and could be renamed.
2. **LaTeX escapes.** Should `\_ \& \% \# \$ \{ \}` count as plain characters? They now stay raw, because the crate has no
   table of known commands. The same goes for `~` as a no-break space, and for what a user-defined command becomes in the IR.
3. **One XML crate.** Should tei, jats, fb2, opml, endnotexml and docbook share one? About 6,100 lines are duplicated.
4. **Texinfo apostrophes.** An ASCII `'` is written as `@U{0027}`, so "it's" becomes `it@U{0027}s`. That is exact but ugly.
   A plain `'` reads better, but Texinfo turns it into a curly ’.
5. **HTML inside OPML `text`.** It is kept as plain text, with a warning. Should it be parsed?
6. **Org list bullets.** Should `a.` start a list item? It is off now, as in Org's default settings.
7. **Fountain.** `john_doe_smith` underlines `doe`. Keep that?
8. **Tikiwiki.** A container that is never closed runs to the end of the input, so the streaming parser has to handle it
   without holding everything. Is that reading right?
9. **ANSI.** Should there be an option to show a hyperlink's URL as text?
10. **CSV and native.** How should blank CSV lines be read? Should `native` include the data of resources? Should Pandoc's own
    native format get its own crate?
11. **300-line limit.** The `rescribe` modules of docbook, jats, org, ris, endnotexml, textile and t2t are longer than the 300
    lines per direction in CLAUDE.md, though they only translate. Split them, or change the limit?
