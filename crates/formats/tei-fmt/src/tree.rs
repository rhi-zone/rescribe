//! Building a tree from its parts in document order.

use std::borrow::Cow;
use std::sync::Arc;

use crate::ast::{AttrValue, Node, Span, TeiDoc, XmlDecl};
use crate::events::Attrs;

/// Receives a document's parts in document order. Offsets are into the whole input.
pub(crate) trait Sink<'a> {
    fn start(&mut self, name: Cow<'a, str>, attrs: Attrs<'a>, start: usize);
    /// The innermost open element ends.
    fn end(&mut self, name: Cow<'a, str>, end: usize);
    /// A self-closing element.
    fn empty(&mut self, name: Cow<'a, str>, attrs: Attrs<'a>, span: Span);
    fn declaration(
        &mut self,
        version: Cow<'a, str>,
        encoding: Option<Cow<'a, str>>,
        standalone: Option<Cow<'a, str>>,
        span: Span,
    );
    fn doctype(&mut self, content: Cow<'a, str>, span: Span);
    fn instruction(&mut self, target: Cow<'a, str>, data: Cow<'a, str>, span: Span);
    fn text(&mut self, content: Cow<'a, str>, span: Span);
    fn cdata(&mut self, content: Cow<'a, str>, span: Span);
    fn comment(&mut self, content: Cow<'a, str>, span: Span);
    fn entity_ref(&mut self, name: Cow<'a, str>, replacement: Option<Arc<str>>, span: Span);
}

/// An element still open: its fields, and the children so far.
struct Frame {
    name: String,
    attrs: Vec<(String, AttrValue<'static>)>,
    children: Vec<Node>,
    start: usize,
}

#[derive(Default)]
pub(crate) struct TreeBuilder {
    xml_decl: Option<XmlDecl>,
    roots: Vec<Node>,
    open: Vec<Frame>,
}

impl TreeBuilder {
    pub(crate) fn push(&mut self, node: Node) {
        match self.open.last_mut() {
            Some(parent) => parent.children.push(node),
            None => self.roots.push(node),
        }
    }

    /// The document, with elements still open closed at offset `end`.
    pub(crate) fn finish(mut self, end: usize) -> TeiDoc {
        while !self.open.is_empty() {
            self.end(Cow::Borrowed(""), end);
        }
        TeiDoc {
            xml_decl: self.xml_decl,
            nodes: self.roots,
        }
    }
}

fn node_attrs(attrs: Attrs<'_>) -> Vec<(String, AttrValue<'static>)> {
    attrs
        .into_iter()
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect()
}

impl<'a> Sink<'a> for TreeBuilder {
    fn start(&mut self, name: Cow<'a, str>, attrs: Attrs<'a>, start: usize) {
        self.open.push(Frame {
            name: name.into_owned(),
            attrs: node_attrs(attrs),
            children: Vec::new(),
            start,
        });
    }

    fn end(&mut self, _name: Cow<'a, str>, end: usize) {
        if let Some(frame) = self.open.pop() {
            self.push(Node::Element {
                name: frame.name,
                attrs: frame.attrs,
                children: frame.children,
                self_closing: false,
                span: Span::new(frame.start, end),
            });
        }
    }

    fn empty(&mut self, name: Cow<'a, str>, attrs: Attrs<'a>, span: Span) {
        self.push(Node::Element {
            name: name.into_owned(),
            attrs: node_attrs(attrs),
            children: Vec::new(),
            self_closing: true,
            span,
        });
    }

    fn declaration(
        &mut self,
        version: Cow<'a, str>,
        encoding: Option<Cow<'a, str>>,
        standalone: Option<Cow<'a, str>>,
        span: Span,
    ) {
        self.xml_decl = Some(XmlDecl {
            version: version.into_owned(),
            encoding: encoding.map(Cow::into_owned),
            standalone: standalone.map(Cow::into_owned),
            span,
        });
    }

    fn doctype(&mut self, content: Cow<'a, str>, span: Span) {
        self.push(Node::Doctype {
            content: content.into_owned(),
            span,
        });
    }

    fn instruction(&mut self, target: Cow<'a, str>, data: Cow<'a, str>, span: Span) {
        self.push(Node::ProcessingInstruction {
            target: target.into_owned(),
            data: data.into_owned(),
            span,
        });
    }

    fn text(&mut self, content: Cow<'a, str>, span: Span) {
        self.push(Node::Text {
            content: content.into_owned(),
            span,
        });
    }

    fn cdata(&mut self, content: Cow<'a, str>, span: Span) {
        self.push(Node::Cdata {
            content: content.into_owned(),
            span,
        });
    }

    fn comment(&mut self, content: Cow<'a, str>, span: Span) {
        self.push(Node::Comment {
            content: content.into_owned(),
            span,
        });
    }

    fn entity_ref(&mut self, name: Cow<'a, str>, replacement: Option<Arc<str>>, span: Span) {
        self.push(Node::EntityRef {
            name: name.into_owned(),
            replacement,
            span,
        });
    }
}
