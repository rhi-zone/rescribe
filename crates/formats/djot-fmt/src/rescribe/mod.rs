//! Conversion between [`DjotDoc`](crate::DjotDoc) and rescribe's `Document`.
//!
//! What Djot distinguishes and the document model does not is kept in
//! properties named `djot:*`. Link definitions and unattached attributes
//! become raw blocks and raw inlines of format `djot`.

mod read;
mod write;

pub use read::parse;
pub use write::emit;

const RAW_FORMAT: &str = "djot";

mod key {
    /// Class names, separated by spaces.
    pub(super) const CLASS: &str = "html:class";
    pub(super) const HTML_ID: &str = "html:id";
    pub(super) const MATH_INLINE: &str = "math_inline";
    pub(super) const MATH_DISPLAY: &str = "math_display";
    pub(super) const MATH_SOURCE: &str = "math:source";
    pub(super) const MATH_FORMAT: &str = "math:format";
    pub(super) const ROLE: &str = "role";
    /// Other attributes: a flat list of alternating names and values.
    pub(super) const ATTRIBUTES: &str = "djot:attributes";
    pub(super) const COMMENTS: &str = "djot:comments";
    /// The heading's id was generated, not written.
    pub(super) const AUTO_ID: &str = "djot:auto-id";
    /// List marker (`-`, `(a)`) or the character of a thematic break.
    pub(super) const MARKER: &str = "djot:marker";
    pub(super) const TASK: &str = "djot:task";
    /// The number on a list item, where it is not the next one.
    pub(super) const NUMBER: &str = "djot:number";
    pub(super) const BLANK_BEFORE: &str = "djot:blank-before";
    pub(super) const BLANK_LINES: &str = "djot:blank-lines";
    /// The opening fence of a code or raw block or a div.
    pub(super) const FENCE: &str = "djot:fence";
    /// The class on a div's opening fence.
    pub(super) const DIV_CLASS: &str = "djot:class";
    /// Column alignments of a separator line, one of `lrcd` each.
    pub(super) const SEPARATOR: &str = "djot:separator";
    pub(super) const BRACED: &str = "djot:braced";
    pub(super) const BARE: &str = "djot:bare";
    pub(super) const MARK: &str = "djot:mark";
    /// Source of text that Djot writes as something else, such as `---`.
    pub(super) const SOURCE: &str = "djot:source";
    pub(super) const SYMBOL: &str = "djot:symbol";
    pub(super) const AUTOLINK: &str = "djot:autolink";
    /// Label of a reference link; empty for `[text][]`.
    pub(super) const REFERENCE: &str = "djot:reference";
    /// Names of the attributes that come from the link definition, not the
    /// link.
    pub(super) const INHERITED: &str = "djot:inherited";
    /// Source of an image description that is more than plain text.
    pub(super) const DESCRIPTION: &str = "djot:description";
}

#[cfg(test)]
mod tests {
    use crate::{Emit, parse_str};
    use rescribe_core::{Document, Node, Resource, WarningKind};
    use rescribe_std::{node, prop};

    #[test]
    fn round_trips_through_the_document_model() {
        for input in [
            "# a *b*{.x k=v}\n\n- a\n\n  - b\n- c\n",
            "(a) x\n\n(b) y\n",
            "5) x\n8) y\n9) z\n",
            "{#i .c % note %}\n::: d\n:::\n\n* * *\n\n---\n",
            "|:-|\n| a |\n|--:|\n| b |\n\n^ cap _x_\n",
            ": t\n\n  d\n\n: u\n",
            "[a][b] [c][] ![_d_](e){title=f} <x@y.z> <http://a>\n\n[b]: u\n",
            "\"q\" it's --- a\\ b :s: {=m=} w{.k} $`x` `y`{=z} [^n]\n\n[^n]: note\n",
            "{% c %}\n\n~~~ =html\n<p>\n~~~\n\n```` rs\nx\n````\n",
            "{.cls #i k=v title=t}\n[a]: /x\n\n[z][a] ![z][a]{.own k=w} [a][]\n",
            "```{r}\nx\n```\n\n$$`\nx\n` a `\n",
            "::: d\na\n\n{.k}\n:::\n\nb\n",
        ] {
            let (doc, _) = parse_str(input);
            let ir = super::parse(input).unwrap().value;
            let output = super::emit(&ir).unwrap();
            assert!(output.warnings.is_empty(), "{:?}", output.warnings);
            assert_eq!(
                String::from_utf8(output.value).unwrap(),
                String::from_utf8(doc.emit()).unwrap()
            );
        }
    }

    fn text(content: &str) -> Node {
        Node::new(node::TEXT).prop(prop::CONTENT, content.to_string())
    }

    fn paragraph(children: Vec<Node>) -> Node {
        Node::new(node::PARAGRAPH).children(children)
    }

    fn table(cell: Vec<Node>) -> Node {
        let cell = Node::new(node::TABLE_CELL).children(cell);
        Node::new(node::TABLE).child(Node::new(node::TABLE_ROW).child(cell))
    }

    #[test]
    fn what_is_lost_is_reported() {
        let empty = |kind: &str| paragraph(vec![text("a"), Node::new(kind), text("b")]);
        let code = |language: &str| {
            Node::new(node::CODE_BLOCK)
                .prop(prop::CONTENT, "x\n")
                .prop(prop::LANGUAGE, language.to_string())
        };
        let description = || Node::new(node::DEFINITION_DESC).child(paragraph(vec![text("d")]));
        for (content, warning, output) in [
            (empty(node::CODE), "Simplified(\"code\")", "ab\n"),
            (empty(node::STRONG), "Simplified(\"strong\")", "ab\n"),
            (code("a b"), "Simplified(\"language\")", "```a-b\nx\n```\n"),
            (
                paragraph(vec![text("a")]).prop("html:attr", "x"),
                "UnsupportedProperty(\"html:attr\")",
                "a\n",
            ),
            (
                Node::new(node::LIST).child(
                    Node::new(node::LIST_ITEM)
                        .prop("html:class", "x")
                        .child(paragraph(vec![text("a")])),
                ),
                "UnsupportedProperty(\"html:class\")",
                "- a\n",
            ),
            (
                table(vec![text("a"), Node::new(node::LINE_BREAK), text("b")]),
                "Simplified(\"line_break\")",
                "| a b |\n",
            ),
            (
                table(vec![paragraph(vec![text("a")]), paragraph(vec![text("b")])]),
                "Simplified(\"paragraph\")",
                "| a b |\n",
            ),
            (
                Node::new(node::DEFINITION_LIST).children(vec![
                    Node::new(node::DEFINITION_TERM).child(text("t")),
                    description(),
                    description(),
                ]),
                "Simplified(\"definition_desc\")",
                ": t\n\n  d\n\n  d\n",
            ),
        ] {
            let result = super::emit(&Document::new().with_content(content)).unwrap();
            let kinds: Vec<String> = result
                .warnings
                .iter()
                .map(|warning| format!("{:?}", warning.kind))
                .collect();
            assert_eq!(kinds, [warning]);
            assert_eq!(String::from_utf8(result.value).unwrap(), output);
        }
    }

    #[test]
    fn resources_are_reported() {
        let mut doc = Document::new();
        doc.embed(Resource::png(Vec::new()));
        let warnings = super::emit(&doc).unwrap().warnings;
        assert!(matches!(
            &warnings[..],
            [warning] if matches!(warning.kind, WarningKind::ResourceFailed(_))
        ));
    }
}
