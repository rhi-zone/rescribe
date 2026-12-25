//! AST types for HTML documents.

/// Byte offset span in the source input. Re-exported from
/// `rescribe-format-api` — see that crate for why `Span`/`Diagnostic`/
/// `Severity` are shared across every format crate.
pub use rescribe_format_api::Span;

/// An HTML document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HtmlDoc {
    /// Top-level nodes (typically: doctype, then the `<html>` element).
    pub nodes: Vec<Node>,
}

impl HtmlDoc {
    pub fn strip_spans(&self) -> HtmlDoc {
        HtmlDoc {
            nodes: self.nodes.iter().map(Node::strip_spans).collect(),
        }
    }
}

/// Takes the tree apart without recursion, so that nesting depth is not
/// limited by the stack.
impl Drop for HtmlDoc {
    fn drop(&mut self) {
        let mut rest = std::mem::take(&mut self.nodes);
        while let Some(mut node) = rest.pop() {
            if let Node::Element { children, .. } = &mut node {
                rest.append(children);
            }
        }
    }
}
/// A node in the HTML document tree.
#[derive(Debug)]
pub enum Node {
    /// `<!DOCTYPE html>` or similar.
    Doctype {
        name: String,
        public_id: String,
        system_id: String,
        span: Span,
    },
    /// An HTML element with tag name, attributes, and children.
    Element {
        tag: String,
        attrs: Vec<(String, String)>,
        children: Vec<Node>,
        /// True for void elements (br, hr, img, etc.) that have no closing tag.
        /// False for elements in SVG or MathML, whatever their name.
        self_closing: bool,
        span: Span,
    },
    /// Text content. The span also covers what the parser moved elsewhere or
    /// skipped between two parts of the text.
    Text { content: String, span: Span },
    /// `<!-- comment -->`.
    Comment { content: String, span: Span },
    /// Raw HTML content to be emitted verbatim without escaping.
    Raw { content: String, span: Span },
}

impl Node {
    pub fn strip_spans(&self) -> Node {
        self.copy(false)
    }

    /// Copy without recursion.
    fn copy(&self, keep_spans: bool) -> Node {
        let mut open: Vec<(&Node, std::slice::Iter<'_, Node>, Vec<Node>)> = Vec::new();
        let mut current = self;
        loop {
            if let Node::Element { children, .. } = current {
                let mut rest = children.iter();
                if let Some(first) = rest.next() {
                    open.push((current, rest, Vec::with_capacity(children.len())));
                    current = first;
                    continue;
                }
            }
            let mut done = current.copy_shallow(Vec::new(), keep_spans);
            loop {
                let Some((element, mut rest, mut copied)) = open.pop() else {
                    return done;
                };
                copied.push(done);
                if let Some(next) = rest.next() {
                    open.push((element, rest, copied));
                    current = next;
                    break;
                }
                done = element.copy_shallow(copied, keep_spans);
            }
        }
    }

    fn copy_shallow(&self, children: Vec<Node>, keep_spans: bool) -> Node {
        let kept = |span: &Span| if keep_spans { *span } else { Span::NONE };
        match self {
            Node::Doctype {
                name,
                public_id,
                system_id,
                span,
            } => Node::Doctype {
                name: name.clone(),
                public_id: public_id.clone(),
                system_id: system_id.clone(),
                span: kept(span),
            },
            Node::Element {
                tag,
                attrs,
                self_closing,
                span,
                ..
            } => Node::Element {
                tag: tag.clone(),
                attrs: attrs.clone(),
                children,
                self_closing: *self_closing,
                span: kept(span),
            },
            Node::Text { content, span } => Node::Text {
                content: content.clone(),
                span: kept(span),
            },
            Node::Comment { content, span } => Node::Comment {
                content: content.clone(),
                span: kept(span),
            },
            Node::Raw { content, span } => Node::Raw {
                content: content.clone(),
                span: kept(span),
            },
        }
    }
    /// Get the element tag name, if this is an `Element`.
    pub fn tag(&self) -> Option<&str> {
        match self {
            Node::Element { tag, .. } => Some(tag),
            _ => None,
        }
    }

    /// Get the children, if this is an `Element`.
    pub fn children(&self) -> Option<&[Node]> {
        match self {
            Node::Element { children, .. } => Some(children),
            _ => None,
        }
    }

    /// Get the attributes, if this is an `Element`.
    pub fn attrs(&self) -> Option<&[(String, String)]> {
        match self {
            Node::Element { attrs, .. } => Some(attrs),
            _ => None,
        }
    }

    /// Get a specific attribute value by name.
    pub fn get_attr(&self, name: &str) -> Option<&str> {
        self.attrs().and_then(|attrs| {
            attrs
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.as_str())
        })
    }
}

impl Clone for Node {
    fn clone(&self) -> Node {
        self.copy(true)
    }
}

/// Compares without recursion.
impl PartialEq for Node {
    fn eq(&self, other: &Node) -> bool {
        let mut pairs = vec![(self, other)];
        while let Some((left, right)) = pairs.pop() {
            let same = match (left, right) {
                (
                    Node::Doctype {
                        name,
                        public_id,
                        system_id,
                        span,
                    },
                    Node::Doctype {
                        name: name2,
                        public_id: public_id2,
                        system_id: system_id2,
                        span: span2,
                    },
                ) => (name, public_id, system_id, span) == (name2, public_id2, system_id2, span2),
                (
                    Node::Element {
                        tag,
                        attrs,
                        children,
                        self_closing,
                        span,
                    },
                    Node::Element {
                        tag: tag2,
                        attrs: attrs2,
                        children: children2,
                        self_closing: self_closing2,
                        span: span2,
                    },
                ) => {
                    pairs.extend(children.iter().zip(children2));
                    children.len() == children2.len()
                        && (tag, attrs, self_closing, span) == (tag2, attrs2, self_closing2, span2)
                }
                (
                    Node::Text {
                        content: a,
                        span: s,
                    },
                    Node::Text {
                        content: b,
                        span: t,
                    },
                )
                | (
                    Node::Comment {
                        content: a,
                        span: s,
                    },
                    Node::Comment {
                        content: b,
                        span: t,
                    },
                )
                | (
                    Node::Raw {
                        content: a,
                        span: s,
                    },
                    Node::Raw {
                        content: b,
                        span: t,
                    },
                ) => a == b && s == t,
                _ => false,
            };
            if !same {
                return false;
            }
        }
        true
    }
}

/// Diagnostic message from parsing. Re-exported from `rescribe-format-api`.
pub use rescribe_format_api::{Diagnostic, Severity};

/// Check if a tag name is written without a closing tag in HTML: the void
/// elements, plus the obsolete ones the serialization algorithm treats alike.
pub fn is_void_element(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "basefont"
            | "bgsound"
            | "br"
            | "col"
            | "embed"
            | "frame"
            | "hr"
            | "img"
            | "input"
            | "keygen"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}
