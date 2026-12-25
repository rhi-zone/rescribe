//! AST types for TEI (and generic XML) documents.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// The XML declaration (`<?xml version="1.0" encoding="UTF-8"?>`).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct XmlDecl {
    pub version: String,
    /// UTF-8, UTF-16, US-ASCII and the single-byte encodings of the WHATWG Encoding Standard are
    /// read, and written if named here. With any other name, a document is read and written as
    /// UTF-8, and the writer names UTF-8.
    pub encoding: Option<String>,
    pub standalone: Option<String>,
    pub span: Span,
}

/// An attribute's value: its text, with all references replaced, and which parts of the text came
/// from entity references, so that these can be written back.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct AttrValue<'a> {
    text: Cow<'a, str>,
    /// In order, without overlap.
    refs: Vec<AttrRef>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AttrRef {
    name: String,
    /// What the entity stands for, or `&name;` if that isn't known.
    range: Range<usize>,
    resolved: bool,
}

/// A part of an attribute's value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttrPart<'v> {
    Text(&'v str),
    /// See [`Node::EntityRef`].
    EntityRef {
        name: &'v str,
        replacement: Option<&'v str>,
    },
}

impl<'a> AttrValue<'a> {
    /// The value, with references replaced. One that can't be is there as `&name;`; use
    /// [`AttrValue::parts`] to tell it from text that looks the same.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn has_entity_refs(&self) -> bool {
        !self.refs.is_empty()
    }

    pub fn push_str(&mut self, text: &str) {
        self.text.to_mut().push_str(text);
    }

    /// Append a reference to the entity `name`, which stands for `replacement` if that is known.
    pub fn push_entity_ref(&mut self, name: &str, replacement: Option<&str>) {
        let text = self.text.to_mut();
        let start = text.len();
        match replacement {
            Some(replacement) => text.push_str(replacement),
            None => text.extend(["&", name, ";"]),
        }
        self.refs.push(AttrRef {
            name: name.to_string(),
            range: start..text.len(),
            resolved: replacement.is_some(),
        });
    }

    /// The text and the entity references, in order. No text part is empty.
    pub fn parts(&self) -> impl Iterator<Item = AttrPart<'_>> {
        let ends = self.refs.iter().map(|r| r.range.end);
        let rest = std::iter::once(0).chain(ends);
        let starts = self.refs.iter().map(|r| r.range.start);
        let texts = rest
            .zip(starts.chain([self.text.len()]))
            .map(|(from, to)| AttrPart::Text(&self.text[from..to]));
        let refs = self.refs.iter().map(|r| {
            Some(AttrPart::EntityRef {
                name: &r.name,
                replacement: r.resolved.then(|| &self.text[r.range.clone()]),
            })
        });
        texts
            .zip(refs.chain([None]))
            .flat_map(|(text, reference)| [Some(text), reference])
            .flatten()
            .filter(|part| *part != AttrPart::Text(""))
    }

    #[cfg(any(
        feature = "reader-ast",
        feature = "reader-streaming",
        feature = "reader-batch"
    ))]
    pub(crate) fn into_text(self) -> Cow<'a, str> {
        self.text
    }

    pub fn into_owned(self) -> AttrValue<'static> {
        AttrValue {
            text: Cow::Owned(self.text.into_owned()),
            refs: self.refs,
        }
    }

    pub(crate) fn borrowed(&self) -> AttrValue<'_> {
        AttrValue {
            text: Cow::Borrowed(&self.text),
            refs: self.refs.clone(),
        }
    }
}

impl<'a> From<&'a str> for AttrValue<'a> {
    fn from(text: &'a str) -> Self {
        Cow::Borrowed(text).into()
    }
}

impl From<String> for AttrValue<'_> {
    fn from(text: String) -> Self {
        Cow::<str>::Owned(text).into()
    }
}

impl<'a> From<Cow<'a, str>> for AttrValue<'a> {
    fn from(text: Cow<'a, str>) -> Self {
        AttrValue {
            text,
            refs: Vec::new(),
        }
    }
}

/// How much text of entities [`Node::text_content`] copies.
const MAX_ENTITY_TEXT: usize = 1 << 24;

/// A TEI (or generic XML) document.
///
/// The tree is generic XML. What the element names mean (`<div>`, `<hi rend="…">`, `<teiHeader>`)
/// is up to the consumer, such as this crate's `rescribe` feature.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TeiDoc {
    pub xml_decl: Option<XmlDecl>,
    /// Top-level nodes: normally one root `Element` (`<TEI>`), and the comments, processing
    /// instructions, doctype and white space around it.
    pub nodes: Vec<Node>,
}

impl TeiDoc {
    pub fn strip_spans(&self) -> TeiDoc {
        TeiDoc {
            xml_decl: self.xml_decl.clone().map(|decl| XmlDecl {
                span: Span::NONE,
                ..decl
            }),
            nodes: copy_nodes(&self.nodes, false),
        }
    }

    /// The root element, if the document has one.
    pub fn root(&self) -> Option<&Node> {
        self.nodes
            .iter()
            .find(|n| matches!(n, Node::Element { .. }))
    }
}

/// A node in the XML document tree.
///
/// Cloning, comparing and dropping don't recurse, so they are safe at any nesting depth.
/// `Debug` does recurse.
#[derive(Debug)]
pub enum Node {
    Element {
        /// The name as written, including any namespace prefix.
        name: String,
        /// In source order. Names are as written (`xml:id`).
        attrs: Vec<(String, AttrValue<'static>)>,
        children: Vec<Node>,
        /// Whether an element without children is written `<lb/>` rather than `<lb></lb>`.
        /// Without meaning if there are children.
        self_closing: bool,
        span: Span,
    },
    /// Character data, with character references and the five predefined entities resolved.
    Text { content: String, span: Span },
    /// `<![CDATA[ ... ]]>` section.
    Cdata { content: String, span: Span },
    /// `<!-- comment -->`.
    Comment { content: String, span: Span },
    /// `<?target data?>` processing instruction.
    ProcessingInstruction {
        target: String,
        data: String,
        span: Span,
    },
    /// What stands between `<!DOCTYPE ` and its `>`, verbatim, internal subset included.
    Doctype { content: String, span: Span },
    /// A reference (`&eacute;`) to an entity other than the five predefined ones.
    EntityRef {
        name: String,
        /// The text the entity stands for, if the document's internal subset declares it or it is
        /// in the standard table of character entities. `None` for an undeclared or external
        /// entity, and for one that contains markup or refers to such an entity; the reader gives
        /// a diagnostic for each.
        replacement: Option<Arc<str>>,
        span: Span,
    },
    /// XML written verbatim. The parser never produces it; it is for splicing in the output of
    /// [`emit_fragment`](crate::emit_fragment).
    Raw { content: String, span: Span },
}

impl Node {
    pub fn strip_spans(&self) -> Node {
        let mut copy = copy_nodes(std::slice::from_ref(self), false);
        copy.pop().expect("one node was copied")
    }

    pub fn span(&self) -> Span {
        match self {
            Node::Element { span, .. }
            | Node::Text { span, .. }
            | Node::Cdata { span, .. }
            | Node::Comment { span, .. }
            | Node::ProcessingInstruction { span, .. }
            | Node::Doctype { span, .. }
            | Node::EntityRef { span, .. }
            | Node::Raw { span, .. } => *span,
        }
    }

    /// The element name, if this is an `Element`.
    pub fn name(&self) -> Option<&str> {
        match self {
            Node::Element { name, .. } => Some(name),
            _ => None,
        }
    }

    /// The children, if this is an `Element`.
    pub fn children(&self) -> Option<&[Node]> {
        match self {
            Node::Element { children, .. } => Some(children),
            _ => None,
        }
    }

    /// The attributes, if this is an `Element`.
    pub fn attrs(&self) -> Option<&[(String, AttrValue<'static>)]> {
        match self {
            Node::Element { attrs, .. } => Some(attrs),
            _ => None,
        }
    }

    /// An attribute's value by its name as written, prefix included (`xml:id`).
    pub fn get_attr(&self, name: &str) -> Option<&str> {
        self.attrs().and_then(|attrs| {
            attrs
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.as_str())
        })
    }

    /// The text of this node and its descendants, with entity references that have a replacement
    /// replaced. After 16 MiB of replacements the remaining references are kept as `&name;`, since
    /// many references to one long entity could stand for more text than fits in memory.
    pub fn text_content(&self) -> String {
        let mut out = String::new();
        let mut budget = MAX_ENTITY_TEXT;
        let mut open = vec![std::slice::from_ref(self).iter()];
        while let Some(nodes) = open.last_mut() {
            match nodes.next() {
                None => {
                    open.pop();
                }
                Some(Node::Element { children, .. }) => open.push(children.iter()),
                Some(Node::Text { content, .. } | Node::Cdata { content, .. }) => {
                    out.push_str(content);
                }
                Some(Node::EntityRef {
                    name,
                    replacement: Some(text),
                    ..
                }) => match budget.checked_sub(text.len()) {
                    Some(left) => {
                        budget = left;
                        out.push_str(text);
                    }
                    None => out.extend(["&", name, ";"]),
                },
                Some(_) => {}
            }
        }
        out
    }

    /// A copy of this node alone, given its children.
    fn copy_with(&self, new_children: Vec<Node>, keep_span: bool) -> Node {
        let span = if keep_span { self.span() } else { Span::NONE };
        match self {
            Node::Element {
                name,
                attrs,
                self_closing,
                ..
            } => Node::Element {
                name: name.clone(),
                attrs: attrs.clone(),
                children: new_children,
                self_closing: *self_closing,
                span,
            },
            Node::Text { content, .. } => Node::Text {
                content: content.clone(),
                span,
            },
            Node::Cdata { content, .. } => Node::Cdata {
                content: content.clone(),
                span,
            },
            Node::Comment { content, .. } => Node::Comment {
                content: content.clone(),
                span,
            },
            Node::ProcessingInstruction { target, data, .. } => Node::ProcessingInstruction {
                target: target.clone(),
                data: data.clone(),
                span,
            },
            Node::Doctype { content, .. } => Node::Doctype {
                content: content.clone(),
                span,
            },
            Node::EntityRef {
                name, replacement, ..
            } => Node::EntityRef {
                name: name.clone(),
                replacement: replacement.clone(),
                span,
            },
            Node::Raw { content, .. } => Node::Raw {
                content: content.clone(),
                span,
            },
        }
    }

    /// Whether two nodes are equal apart from their children.
    fn eq_alone(&self, other: &Node) -> bool {
        self.span() == other.span()
            && match (self, other) {
                (
                    Node::Element {
                        name,
                        attrs,
                        self_closing,
                        ..
                    },
                    Node::Element {
                        name: other_name,
                        attrs: other_attrs,
                        self_closing: other_self_closing,
                        ..
                    },
                ) => {
                    name == other_name && attrs == other_attrs && self_closing == other_self_closing
                }
                (Node::Text { content: a, .. }, Node::Text { content: b, .. })
                | (Node::Cdata { content: a, .. }, Node::Cdata { content: b, .. })
                | (Node::Comment { content: a, .. }, Node::Comment { content: b, .. })
                | (Node::Doctype { content: a, .. }, Node::Doctype { content: b, .. })
                | (Node::Raw { content: a, .. }, Node::Raw { content: b, .. }) => a == b,
                (
                    Node::ProcessingInstruction { target, data, .. },
                    Node::ProcessingInstruction {
                        target: other_target,
                        data: other_data,
                        ..
                    },
                ) => target == other_target && data == other_data,
                (
                    Node::EntityRef {
                        name, replacement, ..
                    },
                    Node::EntityRef {
                        name: other_name,
                        replacement: other_replacement,
                        ..
                    },
                ) => name == other_name && replacement == other_replacement,
                _ => false,
            }
    }
}

fn copy_nodes(nodes: &[Node], keep_spans: bool) -> Vec<Node> {
    let mut open: Vec<(&Node, std::slice::Iter<'_, Node>, Vec<Node>)> = Vec::new();
    let mut rest = nodes.iter();
    let mut out = Vec::with_capacity(nodes.len());
    loop {
        match rest.next() {
            Some(node @ Node::Element { children, .. }) if !children.is_empty() => {
                let outer_rest = std::mem::replace(&mut rest, children.iter());
                let outer_out = std::mem::replace(&mut out, Vec::with_capacity(children.len()));
                open.push((node, outer_rest, outer_out));
            }
            Some(node) => out.push(node.copy_with(Vec::new(), keep_spans)),
            None => {
                let Some((parent, outer_rest, outer_out)) = open.pop() else {
                    return out;
                };
                let children = std::mem::replace(&mut out, outer_out);
                out.push(parent.copy_with(children, keep_spans));
                rest = outer_rest;
            }
        }
    }
}

impl Clone for Node {
    fn clone(&self) -> Node {
        let mut copy = copy_nodes(std::slice::from_ref(self), true);
        copy.pop().expect("one node was copied")
    }
}

impl PartialEq for Node {
    fn eq(&self, other: &Node) -> bool {
        let mut pending = vec![(self, other)];
        while let Some((a, b)) = pending.pop() {
            let (a_children, b_children) = (
                a.children().unwrap_or_default(),
                b.children().unwrap_or_default(),
            );
            if a_children.len() != b_children.len() || !a.eq_alone(b) {
                return false;
            }
            pending.extend(a_children.iter().zip(b_children));
        }
        true
    }
}

/// Unlinks descendants iteratively: the default would recurse once per nesting level.
impl Drop for Node {
    fn drop(&mut self) {
        let Node::Element { children, .. } = self else {
            return;
        };
        let mut pending = std::mem::take(children);
        while let Some(mut node) = pending.pop() {
            if let Node::Element { children, .. } = &mut node {
                pending.append(children);
            }
        }
    }
}
