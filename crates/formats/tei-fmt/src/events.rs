//! Document events, and the pull iterators over them.

use std::borrow::Cow;
use std::sync::Arc;

use crate::ast::{AttrValue, Node, Span, TeiDoc, XmlDecl};
use crate::tree::{Sink, TreeBuilder};

/// Attributes in source order, with their names as written.
pub type Attrs<'a> = Vec<(Cow<'a, str>, AttrValue<'a>)>;

/// One step through a document, in document order.
///
/// Every `StartElement` from the parser has its `EndElement`, whatever the input.
#[derive(Clone, Debug, PartialEq)]
pub enum Event<'a> {
    Decl {
        version: Cow<'a, str>,
        encoding: Option<Cow<'a, str>>,
        standalone: Option<Cow<'a, str>>,
    },
    /// See [`Node::Doctype`].
    Doctype(Cow<'a, str>),
    ProcessingInstruction {
        target: Cow<'a, str>,
        data: Cow<'a, str>,
    },
    StartElement {
        name: Cow<'a, str>,
        attrs: Attrs<'a>,
    },
    EndElement {
        name: Cow<'a, str>,
    },
    /// A self-closing element (`<lb/>`). It has no `EndElement`.
    EmptyElement {
        name: Cow<'a, str>,
        attrs: Attrs<'a>,
    },
    /// A whole run of character data, unescaped.
    Text(Cow<'a, str>),
    Cdata(Cow<'a, str>),
    Comment(Cow<'a, str>),
    /// See [`Node::EntityRef`].
    EntityRef {
        name: Cow<'a, str>,
        replacement: Option<Arc<str>>,
    },
    /// See [`Node::Raw`]. The parser never produces it.
    Raw(Cow<'a, str>),
}

/// An event that borrows nothing.
pub type OwnedEvent = Event<'static>;

fn owned(text: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(text.into_owned())
}

fn owned_attrs(attrs: Attrs<'_>) -> Attrs<'static> {
    attrs
        .into_iter()
        .map(|(name, value)| (owned(name), value.into_owned()))
        .collect()
}

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        match self {
            Event::Decl {
                version,
                encoding,
                standalone,
            } => Event::Decl {
                version: owned(version),
                encoding: encoding.map(owned),
                standalone: standalone.map(owned),
            },
            Event::Doctype(content) => Event::Doctype(owned(content)),
            Event::ProcessingInstruction { target, data } => Event::ProcessingInstruction {
                target: owned(target),
                data: owned(data),
            },
            Event::StartElement { name, attrs } => Event::StartElement {
                name: owned(name),
                attrs: owned_attrs(attrs),
            },
            Event::EndElement { name } => Event::EndElement { name: owned(name) },
            Event::EmptyElement { name, attrs } => Event::EmptyElement {
                name: owned(name),
                attrs: owned_attrs(attrs),
            },
            Event::Text(content) => Event::Text(owned(content)),
            Event::Cdata(content) => Event::Cdata(owned(content)),
            Event::Comment(content) => Event::Comment(owned(content)),
            Event::EntityRef { name, replacement } => Event::EntityRef {
                name: owned(name),
                replacement,
            },
            Event::Raw(content) => Event::Raw(owned(content)),
        }
    }
}

/// Calls a function with each part of a document as an event.
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
pub(crate) struct EventSink<F>(pub(crate) F);

#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
impl<'a, F: FnMut(Event<'a>)> Sink<'a> for EventSink<F> {
    fn start(&mut self, name: Cow<'a, str>, attrs: Attrs<'a>, _start: usize) {
        self.0(Event::StartElement { name, attrs });
    }

    fn end(&mut self, name: Cow<'a, str>, _end: usize) {
        self.0(Event::EndElement { name });
    }

    fn empty(&mut self, name: Cow<'a, str>, attrs: Attrs<'a>, _span: Span) {
        self.0(Event::EmptyElement { name, attrs });
    }

    fn declaration(
        &mut self,
        version: Cow<'a, str>,
        encoding: Option<Cow<'a, str>>,
        standalone: Option<Cow<'a, str>>,
        _span: Span,
    ) {
        self.0(Event::Decl {
            version,
            encoding,
            standalone,
        });
    }

    fn doctype(&mut self, content: Cow<'a, str>, _span: Span) {
        self.0(Event::Doctype(content));
    }

    fn instruction(&mut self, target: Cow<'a, str>, data: Cow<'a, str>, _span: Span) {
        self.0(Event::ProcessingInstruction { target, data });
    }

    fn text(&mut self, content: Cow<'a, str>, _span: Span) {
        self.0(Event::Text(content));
    }

    fn cdata(&mut self, content: Cow<'a, str>, _span: Span) {
        self.0(Event::Cdata(content));
    }

    fn comment(&mut self, content: Cow<'a, str>, _span: Span) {
        self.0(Event::Comment(content));
    }

    fn entity_ref(&mut self, name: Cow<'a, str>, replacement: Option<Arc<str>>, _span: Span) {
        self.0(Event::EntityRef { name, replacement });
    }
}

#[cfg(feature = "reader-streaming")]
mod iter {
    use std::collections::VecDeque;

    use super::{Event, EventSink};
    use crate::ast::Diagnostic;
    use crate::machine::Machine;
    use crate::utf16::Utf16;

    /// Iterator over the events of an input held in memory. Text borrows from the input where
    /// nothing had to be decoded.
    pub struct EventIter<'a> {
        input: Input<'a>,
        machine: Machine,
        /// Events of the last step: one token can close several elements.
        ready: VecDeque<Event<'a>>,
    }

    enum Input<'a> {
        Bytes(&'a [u8]),
        /// UTF-16, converted.
        Converted(Vec<u8>),
    }

    impl<'a> EventIter<'a> {
        pub fn new(input: &'a [u8]) -> Self {
            let (input, machine) = match Utf16::detect(input) {
                Some((converter, mark)) => {
                    let (machine, text) = Machine::for_utf16(converter, &input[mark..]);
                    (Input::Converted(text), machine)
                }
                None => (Input::Bytes(input), Machine::default()),
            };
            EventIter {
                input,
                machine,
                ready: VecDeque::new(),
            }
        }

        /// What was found wrong with the input so far; complete once the iterator is exhausted.
        pub fn diagnostics(&self) -> &[Diagnostic] {
            &self.machine.diagnostics
        }
    }

    impl<'a> Iterator for EventIter<'a> {
        type Item = Event<'a>;

        fn next(&mut self) -> Option<Event<'a>> {
            loop {
                if let Some(event) = self.ready.pop_front() {
                    return Some(event);
                }
                let ready = &mut self.ready;
                let more = match &self.input {
                    Input::Bytes(input) => {
                        let mut sink = EventSink(|event: Event<'a>| ready.push_back(event));
                        self.machine.step(input, true, &mut sink)
                    }
                    Input::Converted(text) => {
                        let mut sink =
                            EventSink(|event: Event<'_>| ready.push_back(event.into_owned()));
                        self.machine.step(text, true, &mut sink)
                    }
                };
                if !more {
                    return None;
                }
            }
        }
    }
}

#[cfg(feature = "reader-streaming")]
pub use iter::EventIter;

/// The events of a tree: the same ones the streaming readers give for its source.
pub fn events_from_doc(doc: &TeiDoc) -> Vec<OwnedEvent> {
    TreeEvents::of_doc(doc).map(Event::into_owned).collect()
}

/// Build a tree from events. An `EndElement` closes the innermost open element whatever its name,
/// and elements still open at the end are closed.
pub fn collect_doc<'a>(events: impl IntoIterator<Item = Event<'a>>) -> TeiDoc {
    let span = Span::NONE;
    let mut tree = TreeBuilder::default();
    for event in events {
        match event {
            Event::Decl {
                version,
                encoding,
                standalone,
            } => tree.declaration(version, encoding, standalone, span),
            Event::StartElement { name, attrs } => tree.start(name, attrs, 0),
            Event::EndElement { name } => tree.end(name, 0),
            Event::EmptyElement { name, attrs } => tree.empty(name, attrs, span),
            Event::Doctype(content) => tree.doctype(content, span),
            Event::ProcessingInstruction { target, data } => tree.instruction(target, data, span),
            Event::Text(content) => tree.text(content, span),
            Event::Cdata(content) => tree.cdata(content, span),
            Event::Comment(content) => tree.comment(content, span),
            Event::EntityRef { name, replacement } => tree.entity_ref(name, replacement, span),
            Event::Raw(content) => tree.push(Node::Raw {
                content: content.into_owned(),
                span,
            }),
        }
    }
    tree.finish(0)
}

/// Iterator over the events of a tree. It doesn't recurse, so nesting depth is no problem.
pub(crate) struct TreeEvents<'a> {
    decl: Option<&'a XmlDecl>,
    /// The nodes left at each level, and the name of the element they are in.
    open: Vec<(std::slice::Iter<'a, Node>, Option<&'a str>)>,
}

impl<'a> TreeEvents<'a> {
    pub(crate) fn of_doc(doc: &'a TeiDoc) -> Self {
        TreeEvents {
            decl: doc.xml_decl.as_ref(),
            ..TreeEvents::of_nodes(&doc.nodes)
        }
    }

    pub(crate) fn of_nodes(nodes: &'a [Node]) -> Self {
        TreeEvents {
            decl: None,
            open: vec![(nodes.iter(), None)],
        }
    }
}

impl<'a> Iterator for TreeEvents<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        if let Some(decl) = self.decl.take() {
            return Some(Event::Decl {
                version: Cow::Borrowed(&decl.version),
                encoding: decl.encoding.as_deref().map(Cow::Borrowed),
                standalone: decl.standalone.as_deref().map(Cow::Borrowed),
            });
        }
        let (nodes, parent) = self.open.last_mut()?;
        let Some(node) = nodes.next() else {
            let name = Cow::Borrowed((*parent)?);
            self.open.pop();
            return Some(Event::EndElement { name });
        };
        Some(match node {
            Node::Element {
                name,
                attrs,
                children,
                self_closing,
                ..
            } => {
                let attrs = attrs
                    .iter()
                    .map(|(n, v)| (Cow::Borrowed(&**n), v.borrowed()))
                    .collect();
                let event_name = Cow::Borrowed(&**name);
                if children.is_empty() && *self_closing {
                    return Some(Event::EmptyElement {
                        name: event_name,
                        attrs,
                    });
                }
                self.open.push((children.iter(), Some(name)));
                Event::StartElement {
                    name: event_name,
                    attrs,
                }
            }
            Node::Text { content, .. } => Event::Text(Cow::Borrowed(content)),
            Node::Cdata { content, .. } => Event::Cdata(Cow::Borrowed(content)),
            Node::Comment { content, .. } => Event::Comment(Cow::Borrowed(content)),
            Node::ProcessingInstruction { target, data, .. } => Event::ProcessingInstruction {
                target: Cow::Borrowed(target),
                data: Cow::Borrowed(data),
            },
            Node::Doctype { content, .. } => Event::Doctype(Cow::Borrowed(content)),
            Node::EntityRef {
                name, replacement, ..
            } => Event::EntityRef {
                name: Cow::Borrowed(name),
                replacement: replacement.clone(),
            },
            Node::Raw { content, .. } => Event::Raw(Cow::Borrowed(content)),
        })
    }
}
