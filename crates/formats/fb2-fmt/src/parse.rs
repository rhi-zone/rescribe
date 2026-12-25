//! The tree reader.

use std::borrow::Cow;

use rescribe_format_api::{Diagnostic, Severity, Span};

use crate::ast::{Attribute, Element, FictionBook, Node, Tag};
use crate::machine::{Leaf, Machine, Sink};

pub(crate) fn parse(input: &[u8]) -> (FictionBook, Vec<Diagnostic>) {
    let (machine, buffer) = Machine::for_input(input);
    build(&buffer, machine)
}

/// Parse a document that is already decoded: the encoding its XML declaration names is ignored.
pub fn parse_str(input: &str) -> (FictionBook, Vec<Diagnostic>) {
    build(input.as_bytes(), Machine::for_utf8())
}

fn build(input: &[u8], mut machine: Machine) -> (FictionBook, Vec<Diagnostic>) {
    let mut builder = Builder::default();
    while machine.step(input, true, &mut builder) {}
    let book = FictionBook {
        prolog: builder.prolog,
        root: builder
            .root
            .unwrap_or_else(|| Element::new(Tag::FictionBook)),
        epilog: builder.epilog,
    };
    let mut diagnostics = machine.diagnostics;
    for binary in book.binaries() {
        if let Err(error) = binary.data() {
            diagnostics.push(
                Diagnostic::new(Severity::Warning, format!("invalid base64 data: {error}"))
                    .with_span(binary.element.span)
                    .with_code("fb2::invalid-base64"),
            );
        }
    }
    (book, diagnostics)
}

#[derive(Default)]
struct Builder {
    open: Vec<Element>,
    prolog: Vec<Node>,
    root: Option<Element>,
    epilog: Vec<Node>,
}

impl Builder {
    fn push(&mut self, node: Node) {
        match self.open.last_mut() {
            Some(parent) => parent.children.push(node),
            None if self.root.is_none() => self.prolog.push(node),
            None => self.epilog.push(node),
        }
    }
}

impl<'a> Sink<'a> for Builder {
    fn start(&mut self, tag: &Tag, attributes: Vec<Attribute<'a>>, start: usize) {
        self.open.push(Element {
            tag: tag.clone(),
            attributes: attributes.into_iter().map(Attribute::into_owned).collect(),
            children: Vec::new(),
            span: Span::new(start, start),
        });
    }

    fn end(&mut self, _tag: Tag, end: usize) {
        let Some(mut element) = self.open.pop() else {
            return;
        };
        element.span.end = end;
        if self.open.is_empty() && self.root.is_none() {
            self.root = Some(element);
        } else {
            self.push(Node::Element(element));
        }
    }

    fn leaf(&mut self, kind: Leaf, text: Cow<'a, str>, span: Span) {
        let text = text.into_owned();
        self.push(match kind {
            Leaf::Text => Node::Text { text, span },
            Leaf::Comment => Node::Comment { text, span },
            Leaf::ProcessingInstruction => Node::ProcessingInstruction { text, span },
            Leaf::Doctype => Node::Doctype { text, span },
        });
    }
}
