//! Streaming events, and the pull iterator over an in-memory document.

use std::borrow::Cow;

use crate::ast::{
    Attribute, Diagnostic, DocBookDoc, Node, Span, Visit, XmlDecl, is_empty_tag, walk,
};
use crate::parse::TreeBuilder;
use crate::scan::Scanner;
use crate::sink::Sink;
use crate::utf16::Utf16;

/// A streaming event from a DocBook/XML document.
///
/// Every `StartElement` has its `EndElement`, including for elements whose
/// end tag is missing in the source. Adjacent character data, character
/// references and predefined entities form one `Text`.
#[derive(Clone, Debug, PartialEq)]
pub enum Event<'a> {
    /// See [`XmlDecl`].
    Decl(XmlDecl),
    Doctype(Cow<'a, str>),
    ProcessingInstruction {
        target: Cow<'a, str>,
        data: Cow<'a, str>,
    },
    StartElement {
        name: Cow<'a, str>,
        attrs: Vec<Attribute>,
    },
    EndElement {
        name: Cow<'a, str>,
    },
    /// A self-closing element (`<foo/>`). It has no `EndElement`.
    EmptyElement {
        name: Cow<'a, str>,
        attrs: Vec<Attribute>,
    },
    Text(Cow<'a, str>),
    Cdata(Cow<'a, str>),
    Comment(Cow<'a, str>),
    /// See [`Node::EntityRef`].
    EntityRef {
        name: Cow<'a, str>,
        expansion: Option<Cow<'a, str>>,
    },
    /// See [`Node::Raw`]. The readers never produce it.
    Raw(Cow<'a, str>),
}

/// Owned event (all `Cow` fields are `Cow::Owned`).
pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        fn own(text: Cow<'_, str>) -> Cow<'static, str> {
            Cow::Owned(text.into_owned())
        }
        match self {
            Event::Decl(decl) => Event::Decl(decl),
            Event::Doctype(content) => Event::Doctype(own(content)),
            Event::ProcessingInstruction { target, data } => Event::ProcessingInstruction {
                target: own(target),
                data: own(data),
            },
            Event::StartElement { name, attrs } => Event::StartElement {
                name: own(name),
                attrs,
            },
            Event::EndElement { name } => Event::EndElement { name: own(name) },
            Event::EmptyElement { name, attrs } => Event::EmptyElement {
                name: own(name),
                attrs,
            },
            Event::Text(content) => Event::Text(own(content)),
            Event::Cdata(content) => Event::Cdata(own(content)),
            Event::Comment(content) => Event::Comment(own(content)),
            Event::EntityRef { name, expansion } => Event::EntityRef {
                name: own(name),
                expansion: expansion.map(own),
            },
            Event::Raw(content) => Event::Raw(own(content)),
        }
    }
}

/// Holds the one event that a step of the tokenizer makes.
#[derive(Default)]
pub(crate) struct EventSink<'a>(pub Option<(Event<'a>, Span)>);

impl<'a> Sink<'a> for EventSink<'a> {
    fn decl(&mut self, decl: XmlDecl, span: Span) {
        self.0 = Some((Event::Decl(decl), span));
    }

    fn doctype(&mut self, content: Cow<'a, str>, span: Span) {
        self.0 = Some((Event::Doctype(content), span));
    }

    fn instruction(&mut self, target: Cow<'a, str>, data: Cow<'a, str>, span: Span) {
        self.0 = Some((Event::ProcessingInstruction { target, data }, span));
    }

    fn start(&mut self, name: Cow<'a, str>, attrs: Vec<Attribute>, span: Span) {
        self.0 = Some((Event::StartElement { name, attrs }, span));
    }

    fn empty(&mut self, name: Cow<'a, str>, attrs: Vec<Attribute>, span: Span) {
        self.0 = Some((Event::EmptyElement { name, attrs }, span));
    }

    fn end(&mut self, name: Cow<'a, str>, span: Span) {
        self.0 = Some((Event::EndElement { name }, span));
    }

    fn text(&mut self, content: Cow<'a, str>, span: Span) {
        self.0 = Some((Event::Text(content), span));
    }

    fn cdata(&mut self, content: Cow<'a, str>, span: Span) {
        self.0 = Some((Event::Cdata(content), span));
    }

    fn comment(&mut self, content: Cow<'a, str>, span: Span) {
        self.0 = Some((Event::Comment(content), span));
    }

    fn entity(&mut self, name: Cow<'a, str>, expansion: Option<Cow<'a, str>>, span: Span) {
        self.0 = Some((Event::EntityRef { name, expansion }, span));
    }
}

/// Pull iterator over a document's events.
///
/// Each `next()` reads just far enough for one event. It holds the names of
/// the open elements, and no tree. Text borrows from the input unless it has
/// references or carriage returns, or the input isn't in UTF-8.
pub struct EventIter<'a> {
    /// The input, from what is still to be converted if it is UTF-16.
    input: &'a [u8],
    /// The converted part that isn't read yet, if it is UTF-16.
    converted: Option<Vec<u8>>,
    scanner: Scanner,
    span: Span,
}

impl<'a> EventIter<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        let (scanner, mark) = match Utf16::detect(input) {
            Some((converter, mark)) => (Scanner::for_utf16(converter), Some(mark)),
            None => (Scanner::new(), None),
        };
        EventIter {
            input: &input[mark.unwrap_or(0)..],
            converted: mark.map(|_| Vec::new()),
            scanner,
            span: Span::NONE,
        }
    }

    /// The source bytes of the event returned last. Empty for the
    /// `EndElement` of an element without an end tag.
    pub fn span(&self) -> Span {
        self.span
    }

    /// Diagnostics for the input read so far.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        self.scanner.diagnostics()
    }
}

impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        const CHUNK: usize = 4096;
        let Some(window) = &mut self.converted else {
            let mut sink = EventSink::default();
            self.scanner.next(self.input, true, &mut sink);
            let (event, span) = sink.0?;
            self.span = span;
            return Some(event);
        };
        loop {
            let last = self.input.is_empty();
            let mut sink = EventSink::default();
            self.scanner.next(window, last, &mut sink);
            if let Some((event, span)) = sink.0 {
                self.span = span;
                return Some(event.into_owned());
            }
            if last {
                return None;
            }
            window.drain(..self.scanner.compact());
            let (chunk, rest) = self.input.split_at(self.input.len().min(CHUNK));
            self.input = rest;
            self.scanner.receive(chunk, window);
            if rest.is_empty() {
                self.scanner.receive_end(window);
            }
        }
    }
}

/// The events that a document stands for. They equal what [`EventIter`]
/// yields for the source the document was parsed from.
pub fn events_from_doc(doc: &DocBookDoc) -> Vec<OwnedEvent> {
    let own = |text: &String| Cow::Owned(text.clone());
    let mut events = Vec::new();
    if let Some(decl) = &doc.xml_decl {
        events.push(Event::Decl(decl.clone()));
    }
    walk(&doc.nodes, |visit| {
        events.push(match visit {
            Visit::Enter(node) => match node {
                Node::Element { name, attrs, .. } => {
                    let (name, attrs) = (own(name), attrs.clone());
                    if is_empty_tag(node) {
                        Event::EmptyElement { name, attrs }
                    } else {
                        Event::StartElement { name, attrs }
                    }
                }
                Node::Text { content, .. } => Event::Text(own(content)),
                Node::Cdata { content, .. } => Event::Cdata(own(content)),
                Node::Comment { content, .. } => Event::Comment(own(content)),
                Node::ProcessingInstruction { target, data, .. } => Event::ProcessingInstruction {
                    target: own(target),
                    data: own(data),
                },
                Node::Doctype { content, .. } => Event::Doctype(own(content)),
                Node::EntityRef {
                    name, expansion, ..
                } => Event::EntityRef {
                    name: own(name),
                    expansion: expansion.as_ref().map(own),
                },
                Node::Raw { content, .. } => Event::Raw(own(content)),
            },
            Visit::Leave(node) => Event::EndElement {
                name: Cow::Owned(node.name().unwrap_or_default().to_string()),
            },
        });
    });
    events
}

/// Reconstruct a `DocBookDoc`, without spans, from an event stream. Elements
/// still open at the end are closed.
pub fn collect_doc<'a>(events: impl IntoIterator<Item = Event<'a>>) -> DocBookDoc {
    let mut tree = TreeBuilder::default();
    for event in events {
        match event {
            Event::Decl(decl) => tree.decl(decl, Span::NONE),
            Event::Doctype(content) => tree.doctype(content, Span::NONE),
            Event::ProcessingInstruction { target, data } => {
                tree.instruction(target, data, Span::NONE);
            }
            Event::StartElement { name, attrs } => tree.start(name, attrs, Span::NONE),
            Event::EmptyElement { name, attrs } => tree.empty(name, attrs, Span::NONE),
            Event::EndElement { name } => tree.end(name, Span::NONE),
            Event::Text(content) => tree.text(content, Span::NONE),
            Event::Cdata(content) => tree.cdata(content, Span::NONE),
            Event::Comment(content) => tree.comment(content, Span::NONE),
            Event::EntityRef { name, expansion } => tree.entity(name, expansion, Span::NONE),
            Event::Raw(content) => tree.attach(Node::Raw {
                content: content.into_owned(),
                span: Span::NONE,
            }),
        }
    }
    tree.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrows_plain_text() {
        let events: Vec<_> = EventIter::new(b"<a>one<b/>t&amp;o</a>").collect();
        assert!(matches!(&events[1], Event::Text(Cow::Borrowed("one"))));
        assert!(matches!(&events[3], Event::Text(Cow::Owned(t)) if t == "t&o"));
    }

    #[test]
    fn spans_cover_the_source() {
        let input = "<!-- c --><a x='1'>t&e;</a>";
        let mut iter = EventIter::new(input.as_bytes());
        let mut covered = String::new();
        while iter.next().is_some() {
            covered.push_str(&input[iter.span().start..iter.span().end]);
        }
        assert_eq!(covered, input);
    }

    #[test]
    fn agrees_with_the_tree() {
        for input in [
            "<?xml version='1.0'?>\n<a><b/>x<c></c><!--y--><?p q?><![CDATA[<]]></a>\n",
            "<a><b>x</a></b>&",
        ] {
            let (doc, _) = crate::parse::parse(input.as_bytes());
            let events: Vec<_> = EventIter::new(input.as_bytes()).collect();
            assert_eq!(events_from_doc(&doc), events);
            assert_eq!(collect_doc(events), doc.strip_spans());
        }
    }
}
