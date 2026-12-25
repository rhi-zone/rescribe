//! The AST reader. Tokens go straight into the tree, with one frame per open
//! element.

use crate::ast::*;
use crate::encoding::{Window, read_all};
use crate::structure::Structure;
use crate::xml::{Cursor, Token, warn_unclosed};

pub(crate) fn parse(input: &[u8]) -> (EndNoteDoc, Vec<Diagnostic>) {
    let mut builder = Builder::default();
    read_all(input, |window| {
        builder.read(window);
    });
    builder.finish()
}

/// Parse text that has already been converted to UTF-8, so that the encoding
/// named in its XML declaration no longer applies.
#[cfg(feature = "rescribe")]
pub(crate) fn parse_str(input: &str) -> (EndNoteDoc, Vec<Diagnostic>) {
    run(Cursor::transcoded(), Window::whole(input.as_bytes()))
}

/// Parse a piece of XML that isn't a whole document.
#[cfg(feature = "rescribe")]
pub(crate) fn parse_fragment(input: &str) -> Vec<XmlNode> {
    run(Cursor::fragment(), Window::whole(input.as_bytes()))
        .0
        .nodes
}

#[cfg(feature = "rescribe")]
fn run(cursor: Cursor, window: Window<'_>) -> (EndNoteDoc, Vec<Diagnostic>) {
    let mut builder = Builder {
        cursor,
        ..Builder::default()
    };
    builder.read(window);
    builder.finish()
}

#[derive(Default)]
pub(crate) struct Builder {
    cursor: Cursor,
    structure: Structure,
    open: Vec<Element>,
    doc: EndNoteDoc,
    diagnostics: Vec<Diagnostic>,
}

impl Builder {
    /// Read all complete tokens in `window`. Returns how many bytes to drop
    /// from its front before the next call.
    pub(crate) fn read(&mut self, window: Window<'_>) -> usize {
        while let Some((token, span)) = self.cursor.next(
            window,
            self.structure.in_layout(),
            &self.structure.nesting,
            &mut self.diagnostics,
        ) {
            match token {
                Token::Decl {
                    version,
                    encoding,
                    standalone,
                } => {
                    self.doc.xml_decl = Some(XmlDecl {
                        version: version.into_owned(),
                        encoding: encoding.map(|e| e.into_owned()),
                        standalone: standalone.map(|s| s.into_owned()),
                        span,
                    });
                }
                Token::Start {
                    raw_name,
                    name,
                    attrs,
                    self_closing,
                } => {
                    self.structure.open(raw_name, &name);
                    self.open.push(Element {
                        name: name.into_owned(),
                        attrs: attrs
                            .into_iter()
                            .map(|(name, value)| (name.into_owned(), value.into_owned()))
                            .collect(),
                        children: Vec::new(),
                        self_closing,
                        span,
                    });
                    if self_closing {
                        self.close(span.end);
                    }
                }
                Token::End { raw_name } => {
                    for _ in 1..self.structure.nesting.closed_by(raw_name) {
                        warn_unclosed(&mut self.diagnostics, span.start);
                        self.close(span.start);
                    }
                    self.close(span.end);
                }
                Token::Leaf(kind, content) => self.attach(XmlNode::Leaf(Leaf {
                    kind,
                    content: content.into_owned(),
                    span,
                })),
            }
        }
        self.cursor.advance_window()
    }

    pub(crate) fn finish(mut self) -> (EndNoteDoc, Vec<Diagnostic>) {
        let end = self.cursor.pos();
        while !self.open.is_empty() {
            warn_unclosed(&mut self.diagnostics, end);
            self.close(end);
        }
        self.structure.check_complete(end, &mut self.diagnostics);
        self.doc.span = Span::new(0, end);
        (self.doc, self.diagnostics)
    }

    /// Close the innermost open element.
    fn close(&mut self, end: usize) {
        self.structure.nesting.pop();
        if let Some(mut element) = self.open.pop() {
            element.span.end = end;
            self.attach(XmlNode::Element(element));
        }
    }

    fn attach(&mut self, node: XmlNode) {
        match self.open.last_mut() {
            Some(parent) => parent.children.push(node),
            None => self.doc.nodes.push(node),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECORD: &str = "<xml>\n<records>\n <record>\n  \
        <ref-type name=\"Journal Article\">17</ref-type>\n  \
        <contributors>\n<authors>\n<author>Smith, J</author> <author>Doe, J</author></authors></contributors>\n  \
        <titles><title><style face=\"normal\" size=\"100%\">A </style><style face=\"italic\">B</style></title></titles>\n  \
        <foreign-keys><key app=\"EN\" timestamp=\"1\">3</key></foreign-keys></record></records></xml>";

    #[test]
    fn records_give_typed_access() {
        let (doc, diagnostics) = parse(RECORD.as_bytes());
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let records: Vec<_> = doc.records().collect();
        let [record] = records.as_slice() else {
            panic!("{doc:?}");
        };
        assert_eq!(record.ref_type().as_deref(), Some("17"));
        assert_eq!(record.ref_type_name(), Some("Journal Article"));
        assert_eq!(record.authors(AuthorRole::Authors).len(), 2);
        assert_eq!(record.title().as_deref(), Some("A B"));
        let key = record.fields("foreign-keys/key")[0];
        assert_eq!(key.attr("timestamp"), Some("1"));
        assert_eq!(
            &RECORD[key.span.start..key.span.end],
            "<key app=\"EN\" timestamp=\"1\">3</key>"
        );
    }

    #[test]
    fn whitespace_is_layout_only_in_containers() {
        let (doc, _) =
            parse(b"<xml>\n<records> <record> <notes>\n<x> </x> </notes></record></records></xml>");
        let record = doc.records().next().unwrap();
        assert_eq!(record.0.children.len(), 1);
        assert_eq!(record.text("notes").as_deref(), Some("\n  "));
    }

    #[test]
    fn finds_records_in_word_citations() {
        let (doc, diagnostics) = parse(
            b"<EndNote>\n<Cite>\n<Author>S</Author>\n<record>\n<titles>\n<title>T</title></titles>\
              </record></Cite></EndNote>",
        );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let record = doc.records().next().unwrap();
        assert_eq!(record.0.children.len(), 1);
        assert_eq!(record.title().as_deref(), Some("T"));
    }

    #[test]
    fn keeps_malformed_markup_as_text() {
        let input = "<xml><records><record><contribu#ors><authors><author>S</author></authors></contributors>\
                     <isbn>1</isbn>";
        let (doc, diagnostics) = parse(input.as_bytes());
        assert!(!diagnostics.is_empty());
        let record = doc.records().next().unwrap();
        assert_eq!(record.0.children[0], {
            let mut text = XmlNode::text("<contribu#ors>");
            if let XmlNode::Leaf(leaf) = &mut text {
                leaf.span = Span::new(22, 36);
            }
            text
        });
        assert_eq!(record.text("authors/author").as_deref(), Some("S"));
        assert_eq!(record.text("isbn").as_deref(), Some("1"));
    }

    #[test]
    fn deep_nesting_does_not_recurse() {
        let depth = 200_000;
        let input = format!("<xml>{}", "<style>".repeat(depth));
        let (doc, diagnostics) = parse(input.as_bytes());
        assert!(diagnostics.len() < depth);
        let copy = doc.clone();
        assert_eq!(doc.strip_spans(), copy.strip_spans());
        assert!(format!("{doc:?}").len() > depth);
        drop(doc);
    }
}
