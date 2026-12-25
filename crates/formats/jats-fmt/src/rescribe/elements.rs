//! What kinds of content JATS elements have, from the content models of the Archiving Tag Set 1.3.

/// Elements that can't contain text: white space in them is indentation. Sorted.
const ELEMENT_ONLY: &[&str] = &[
    "abstract",
    "ack",
    "address",
    "aff-alternatives",
    "alternatives",
    "annotation",
    "answer",
    "answer-set",
    "app",
    "app-group",
    "array",
    "article",
    "article-categories",
    "article-meta",
    "article-version-alternatives",
    "author-comment",
    "author-notes",
    "award-group",
    "back",
    "bio",
    "block-alternatives",
    "body",
    "boxed-text",
    "caption",
    "chem-struct-wrap",
    "citation-alternatives",
    "colgroup",
    "collab-alternatives",
    "compound-kwd",
    "compound-subject",
    "conference",
    "contrib",
    "contrib-group",
    "contributed-resource-group",
    "counts",
    "custom-meta",
    "custom-meta-group",
    "date",
    "def",
    "def-item",
    "def-list",
    "disp-formula-group",
    "disp-quote",
    "element-citation",
    "event",
    "explanation",
    "fig",
    "fig-group",
    "floats-group",
    "fn",
    "fn-group",
    "front",
    "front-stub",
    "funding-group",
    "glossary",
    "graphic",
    "index-term",
    "inline-graphic",
    "institution-wrap",
    "issue-title-group",
    "journal-meta",
    "journal-title-group",
    "kwd-group",
    "license",
    "list",
    "list-item",
    "media",
    "name",
    "name-alternatives",
    "nested-kwd",
    "nlm-citation",
    "note",
    "notes",
    "open-access",
    "option",
    "permissions",
    "private-char",
    "processing-meta",
    "pub-date",
    "pub-history",
    "publisher",
    "question",
    "question-preamble",
    "question-wrap",
    "question-wrap-group",
    "ref",
    "ref-list",
    "resource-group",
    "resource-wrap",
    "response",
    "ruby",
    "sec",
    "sec-meta",
    "speech",
    "statement",
    "sub-article",
    "subj-group",
    "supplementary-material",
    "support-description",
    "support-group",
    "table",
    "table-wrap",
    "table-wrap-foot",
    "table-wrap-group",
    "tbody",
    "tfoot",
    "thead",
    "title-group",
    "tr",
    "trans-abstract",
    "trans-title-group",
    "verse-group",
    "volume-issue-group",
];

pub(super) fn is_element_only(name: &str) -> bool {
    ELEMENT_ONLY.binary_search(&name).is_ok()
}

/// Elements whose content is text with inline markup.
pub(super) fn has_inline_content(name: &str) -> bool {
    matches!(
        name,
        "abbrev"
            | "article-title"
            | "attrib"
            | "bold"
            | "email"
            | "ext-link"
            | "fixed-case"
            | "italic"
            | "label"
            | "monospace"
            | "named-content"
            | "overline"
            | "roman"
            | "sans-serif"
            | "sc"
            | "speaker"
            | "strike"
            | "styled-content"
            | "sub"
            | "subtitle"
            | "sup"
            | "term"
            | "title"
            | "underline"
            | "uri"
            | "verse-line"
            | "xref"
    )
}

/// Elements that stand on their own rather than in running text. Elements in neither list are
/// blocks if they contain one; `<alternatives>` is among them because the tag library leaves its
/// nature to the context.
pub(super) fn is_block(name: &str) -> bool {
    matches!(
        name,
        "abstract"
            | "ack"
            | "address"
            | "aff"
            | "answer"
            | "answer-set"
            | "app"
            | "app-group"
            | "array"
            | "article"
            | "article-meta"
            | "article-title"
            | "author-notes"
            | "back"
            | "bio"
            | "block-alternatives"
            | "body"
            | "boxed-text"
            | "caption"
            | "chem-struct-wrap"
            | "col"
            | "colgroup"
            | "contrib"
            | "contrib-group"
            | "custom-meta"
            | "custom-meta-group"
            | "def"
            | "def-item"
            | "def-list"
            | "disp-formula"
            | "disp-formula-group"
            | "disp-quote"
            | "explanation"
            | "fig"
            | "fig-group"
            | "floats-group"
            | "fn"
            | "fn-group"
            | "front"
            | "front-stub"
            | "funding-group"
            | "glossary"
            | "history"
            | "hr"
            | "journal-meta"
            | "kwd-group"
            | "list"
            | "list-item"
            | "media"
            | "notes"
            | "option"
            | "p"
            | "permissions"
            | "processing-meta"
            | "product"
            | "pub-date"
            | "question"
            | "question-preamble"
            | "question-wrap"
            | "question-wrap-group"
            | "ref"
            | "ref-list"
            | "response"
            | "sec"
            | "sec-meta"
            | "sig"
            | "sig-block"
            | "speaker"
            | "speech"
            | "statement"
            | "sub-article"
            | "subtitle"
            | "supplementary-material"
            | "table"
            | "table-wrap"
            | "table-wrap-foot"
            | "table-wrap-group"
            | "tbody"
            | "td"
            | "textual-form"
            | "tfoot"
            | "th"
            | "thead"
            | "title"
            | "title-group"
            | "tr"
            | "trans-abstract"
            | "verse-group"
            | "verse-line"
    )
}

#[cfg(all(test, feature = "registry"))]
mod tests {
    use super::*;

    #[test]
    fn element_only_list_matches_the_schema() {
        assert!(ELEMENT_ONLY.is_sorted());
        let mut expected: Vec<&str> = crate::registry::registry()
            .elements()
            .filter(|element| {
                !element.name.starts_with("mml:")
                    && element
                        .content_model
                        .is_some_and(|model| !model.mixed && !model.children.is_empty())
            })
            .map(|element| element.name)
            .collect();
        expected.sort_unstable();
        expected.dedup();
        assert_eq!(ELEMENT_ONLY, expected);
    }
}
