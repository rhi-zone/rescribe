//! Translation between the txt2tags tree and rescribe's `Document`.
//!
//! What only txt2tags has is kept in `t2t:` properties:
//!
//! | Node | Property | Meaning |
//! |---|---|---|
//! | `text`, `paragraph` | `t2t:raw` | written as `""text""` or in a `"""` area |
//! | `raw_inline`, `raw_block` | `t2t:tagged` | written with `''` or `'''` |
//! | `raw_inline`, `raw_block` | `t2t:comment` | `line`, `area` or `setting` |
//! | `text`, `raw_inline` | `t2t:area` | an area of its own lines, between two lines of a paragraph |
//! | `raw_inline` | `t2t:macro` | the content is a macro, without `%%` |
//! | areas, as inlines or blocks | `t2t:one-line` | mark and text on one line |
//! | `link` | `t2t:bare`, `t2t:url` | no brackets; the address as written |
//! | `horizontal_rule` | `t2t:marks` | the characters of the line |
//! | `table` | `t2t:centered` | |
//! | `table_row` | `t2t:border`, `t2t:comments` | closing pipe; comments after the row |

const RAW: &str = "t2t:raw";
const TAGGED: &str = "t2t:tagged";
const AREA: &str = "t2t:area";
const COMMENT: &str = "t2t:comment";
const MACRO: &str = "t2t:macro";
const ONE_LINE: &str = "t2t:one-line";
const BARE: &str = "t2t:bare";
const SOURCE_URL: &str = "t2t:url";
const MARKS: &str = "t2t:marks";
const CENTERED: &str = "t2t:centered";
const BORDER: &str = "t2t:border";
const COMMENTS: &str = "t2t:comments";
const NUMBERED: &str = "numbered";

#[cfg(feature = "reader-ast")]
mod read;

#[cfg(feature = "writer-builder")]
mod write;

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};

#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};

#[cfg(all(test, feature = "reader-ast", feature = "writer-builder"))]
mod tests {
    use super::*;
    use rescribe_core::{Document, Node};
    use rescribe_std::builder::doc;
    use rescribe_std::{node, prop};

    #[test]
    fn document_round_trip() {
        let input = "T\nA\nD\n\n%!target: html\n= One =[id]\n\n\"\"a\"\" ''b'' %%date www.c.de x@y.zz\n\
            % c\nmore\n''' <i>\n\"\"\" r\nend\n\n\"\"\"\n<raw>\n\"\"\"\n''' <tag>\n\n: term\n  def\n\n\n| a ||  b |\n% d\n| e\n";
        let first = parse(input).unwrap().value;
        let written = emit(&first).unwrap();
        assert!(written.warnings.is_empty(), "{:?}", written.warnings);
        let written = String::from_utf8(written.value).unwrap();
        let strip = |s: &str| crate::parse_str(s).strip_spans();
        assert_eq!(strip(&written), strip(input), "{written}");
    }

    #[test]
    fn protocol_is_added() {
        let doc = parse("\nwww.a.com a@b.co\n").unwrap().value;
        let links = &doc.content.children[0].children;
        assert_eq!(links[0].props.get_str(prop::URL), Some("http://www.a.com"));
        assert_eq!(links[2].props.get_str(prop::URL), Some("mailto:a@b.co"));
    }

    #[test]
    fn raw_text_is_text() {
        let doc = parse("\n\"\"**x**\"\"\n").unwrap().value;
        let text = &doc.content.children[0].children[0];
        assert_eq!(text.kind.as_str(), node::TEXT);
        assert_eq!(text.props.get_str(prop::CONTENT), Some("**x**"));
    }

    #[test]
    fn emit_builder_document() {
        let doc = doc(|d| {
            d.heading(1, |h| h.text("Title"))
                .para(|p| p.strong(|s| s.text("bold")).text(" and - text"))
                .ordered_list(|l| l.item(|i| i.text("one")).item(|i| i.text("two")))
        });
        let written = String::from_utf8(emit(&doc).unwrap().value).unwrap();
        assert_eq!(
            written,
            "\n= Title =\n\n**bold** and - text\n\n+ one\n+ two\n\n\n"
        );
    }

    /// The features that `emit` reports as lost.
    fn lost(children: Vec<Node>) -> Vec<String> {
        let doc = Document::new().with_content(Node::new(node::DOCUMENT).children(children));
        let warnings = emit(&doc).unwrap().warnings;
        warnings.into_iter().map(|w| w.message).collect()
    }

    fn text(s: &str) -> Node {
        Node::new(node::TEXT).prop(prop::CONTENT, s)
    }

    fn para(s: &str) -> Node {
        Node::new(node::PARAGRAPH).child(text(s))
    }

    fn list(item: Node) -> Node {
        Node::new(node::LIST).child(Node::new(node::LIST_ITEM).child(item))
    }

    #[test]
    fn limits_of_quotes_are_reported() {
        let title = Node::new(node::HEADING).child(text("t"));
        let code = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, "c");
        for (children, message) in [
            (
                vec![list(para("a"))],
                "txt2tags can't express a list in a quote",
            ),
            (vec![title], "txt2tags can't express a title in a quote"),
            (
                vec![Node::new(node::TABLE)],
                "txt2tags can't express a table in a quote",
            ),
            (vec![code], "txt2tags can't express a code block in a quote"),
            (
                vec![para("a"), para("b")],
                "txt2tags can't express several paragraphs in a quote",
            ),
        ] {
            let quote = Node::new(node::BLOCKQUOTE).children(children);
            assert_eq!(lost(vec![quote]), [message]);
        }
        assert!(lost(vec![Node::new(node::BLOCKQUOTE).child(para("a"))]).is_empty());
    }

    #[test]
    fn limits_of_list_items_are_reported() {
        for (child, name) in [
            (Node::new(node::HEADING).child(text("t")), "a title"),
            (Node::new(node::TABLE), "a table"),
            (Node::new(node::BLOCKQUOTE).child(para("a")), "a quote"),
            (Node::new(node::HORIZONTAL_RULE), "a line"),
        ] {
            let message = format!("txt2tags can't express {name} in a list item");
            assert_eq!(lost(vec![list(child)]), [message]);
        }
        assert!(lost(vec![list(list(para("a")))]).is_empty());
    }

    #[test]
    fn markup_in_link_text_and_title_labels_are_reported() {
        let link = Node::new(node::LINK)
            .prop(prop::URL, "http://a.b")
            .child(Node::new(node::STRONG).child(text("x")));
        assert_eq!(
            lost(vec![Node::new(node::PARAGRAPH).child(link)]),
            ["txt2tags can't express markup in the text of a link"]
        );
        let title = |id: &str| Node::new(node::HEADING).prop(prop::ID, id).child(text("t"));
        assert_eq!(lost(vec![title("a:b")]).len(), 1);
        assert!(lost(vec![title("a-b_1")]).is_empty());
    }

    #[test]
    fn parser_diagnostics_become_warnings() {
        let warnings = parse("= Intro =\n\nBody\n").unwrap().warnings;
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].message.contains("blank line"));
    }
}
