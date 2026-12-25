//! Document events, and the pull iterators over them.

use std::borrow::Cow;
#[cfg(feature = "reader-streaming")]
use std::collections::VecDeque;

#[cfg(feature = "reader-streaming")]
use rescribe_format_api::Diagnostic;
use rescribe_format_api::Span;

use crate::ast::{Attribute, JatsDoc, Node, XmlDecl};
use crate::parse::{Builder, own_attrs};
#[cfg(feature = "reader-streaming")]
use crate::scan::Scanner;
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
use crate::scan::Sink;

/// In document order; defaults from the doctype come last.
pub type Attributes<'a> = Vec<Attribute<'a>>;

/// One step through a document, in document order.
///
/// Every start has its end, whatever the input. The contents of each event are those of the
/// [`Node`] of the same name.
#[derive(Clone, Debug, PartialEq)]
pub enum Event<'a> {
    Decl {
        version: Cow<'a, str>,
        encoding: Option<Cow<'a, str>>,
        standalone: Option<Cow<'a, str>>,
    },
    Doctype(Cow<'a, str>),
    ProcessingInstruction {
        target: Cow<'a, str>,
        data: Cow<'a, str>,
    },
    StartElement {
        name: Cow<'a, str>,
        attrs: Attributes<'a>,
    },
    EndElement {
        name: Cow<'a, str>,
    },
    /// A self-closing element (`<foo/>`); no `EndElement` follows.
    EmptyElement {
        name: Cow<'a, str>,
        attrs: Attributes<'a>,
    },
    Text(Cow<'a, str>),
    Cdata(Cow<'a, str>),
    Comment(Cow<'a, str>),
    /// The entity's name.
    EntityRef(Cow<'a, str>),
    Raw(Cow<'a, str>),
}

/// Owned event (all `Cow` fields are `Cow::Owned`).
pub type OwnedEvent = Event<'static>;

fn owned(text: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(text.into_owned())
}

impl<'a> Event<'a> {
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
            Event::Doctype(d) => Event::Doctype(owned(d)),
            Event::ProcessingInstruction { target, data } => Event::ProcessingInstruction {
                target: owned(target),
                data: owned(data),
            },
            Event::StartElement { name, attrs } => Event::StartElement {
                name: owned(name),
                attrs: own_attrs(attrs),
            },
            Event::EndElement { name } => Event::EndElement { name: owned(name) },
            Event::EmptyElement { name, attrs } => Event::EmptyElement {
                name: owned(name),
                attrs: own_attrs(attrs),
            },
            Event::Text(t) => Event::Text(owned(t)),
            Event::Cdata(t) => Event::Cdata(owned(t)),
            Event::Comment(t) => Event::Comment(owned(t)),
            Event::EntityRef(t) => Event::EntityRef(owned(t)),
            Event::Raw(t) => Event::Raw(owned(t)),
        }
    }
}

/// Gives the parts of a document to a function, as events.
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
pub(crate) struct EventSink<F>(pub(crate) F);

#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
impl<'a, F: FnMut(Event<'a>)> Sink<'a> for EventSink<F> {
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

    fn start(&mut self, name: Cow<'a, str>, attrs: Attributes<'a>, _start: usize) {
        self.0(Event::StartElement { name, attrs });
    }

    fn empty(&mut self, name: Cow<'a, str>, attrs: Attributes<'a>, _span: Span) {
        self.0(Event::EmptyElement { name, attrs });
    }

    fn end(&mut self, name: Cow<'a, str>, _end: usize) {
        self.0(Event::EndElement { name });
    }

    fn instruction(&mut self, target: Cow<'a, str>, data: Cow<'a, str>, _span: Span) {
        self.0(Event::ProcessingInstruction { target, data });
    }

    fn text(&mut self, text: Cow<'a, str>, _span: Span) {
        self.0(Event::Text(text));
    }

    fn cdata(&mut self, text: Cow<'a, str>, _span: Span) {
        self.0(Event::Cdata(text));
    }

    fn comment(&mut self, text: Cow<'a, str>, _span: Span) {
        self.0(Event::Comment(text));
    }

    fn doctype(&mut self, content: Cow<'a, str>, _span: Span) {
        self.0(Event::Doctype(content));
    }

    fn entity_ref(&mut self, name: Cow<'a, str>, _span: Span) {
        self.0(Event::EntityRef(name));
    }

    fn raw(&mut self, xml: Cow<'a, str>, _span: Span) {
        self.0(Event::Raw(xml));
    }
}

/// Iterator over the events of an input held in memory. What didn't have to be decoded borrows
/// from it; UTF-16 is decoded as a whole first.
#[cfg(feature = "reader-streaming")]
pub struct EventIter<'a> {
    input: Cow<'a, [u8]>,
    scanner: Scanner,
    /// Events of the last token: one can end a text run and close several elements.
    ready: VecDeque<Event<'a>>,
}

#[cfg(feature = "reader-streaming")]
impl<'a> EventIter<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        let mut scanner = Scanner::new();
        EventIter {
            input: scanner
                .transcode(input)
                .map_or(Cow::Borrowed(input), Cow::Owned),
            scanner,
            ready: VecDeque::new(),
        }
    }

    /// Diagnostics for the input read so far.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.scanner.diagnostics
    }
}

#[cfg(feature = "reader-streaming")]
impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        loop {
            if let Some(event) = self.ready.pop_front() {
                return Some(event);
            }
            let ready = &mut self.ready;
            let more = match &self.input {
                Cow::Borrowed(input) => {
                    let mut sink = EventSink(|event| ready.push_back(event));
                    self.scanner.step(input, true, &mut sink)
                }
                Cow::Owned(input) => {
                    let mut sink =
                        EventSink(|event: Event<'_>| ready.push_back(event.into_owned()));
                    self.scanner.step(input, true, &mut sink)
                }
            };
            if !more {
                return None;
            }
        }
    }
}

impl JatsDoc {
    /// The events of this tree: the same ones the streaming readers give for its source.
    pub fn to_events(&self) -> TreeEvents<'_> {
        TreeEvents {
            declaration: self.xml_decl.as_ref(),
            open: vec![(self.nodes.iter(), None)],
        }
    }
}

/// Iterator over the events of a tree; see [`JatsDoc::to_events`].
pub struct TreeEvents<'a> {
    declaration: Option<&'a XmlDecl>,
    /// Nodes still to come at each level, and the name of the element that contains them.
    open: Vec<(std::slice::Iter<'a, Node>, Option<&'a str>)>,
}

impl<'a> TreeEvents<'a> {
    pub(crate) fn of_nodes(nodes: &'a [Node]) -> Self {
        TreeEvents {
            declaration: None,
            open: vec![(nodes.iter(), None)],
        }
    }
}

impl<'a> Iterator for TreeEvents<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        if let Some(declaration) = self.declaration.take() {
            return Some(Event::Decl {
                version: Cow::Borrowed(&declaration.version),
                encoding: declaration.encoding.as_deref().map(Cow::Borrowed),
                standalone: declaration.standalone.as_deref().map(Cow::Borrowed),
            });
        }
        let (nodes, container) = self.open.last_mut()?;
        let Some(node) = nodes.next() else {
            let container = *container;
            self.open.pop();
            return container.map(|name| Event::EndElement {
                name: Cow::Borrowed(name),
            });
        };
        Some(match node {
            Node::Element {
                name,
                attrs,
                children,
                self_closing,
                ..
            } => {
                let attrs = attrs.iter().map(Attribute::borrowed).collect();
                if *self_closing && children.is_empty() {
                    Event::EmptyElement {
                        name: Cow::Borrowed(name),
                        attrs,
                    }
                } else {
                    self.open.push((children.iter(), Some(name)));
                    Event::StartElement {
                        name: Cow::Borrowed(name),
                        attrs,
                    }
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
            Node::EntityRef { name, .. } => Event::EntityRef(Cow::Borrowed(name)),
            Node::Raw { content, .. } => Event::Raw(Cow::Borrowed(content)),
        })
    }
}

/// [`JatsDoc::to_events`], collected and owned.
pub fn events_from_doc(doc: &JatsDoc) -> Vec<OwnedEvent> {
    doc.to_events().map(Event::into_owned).collect()
}

/// Build a document, without spans, from its events. Elements never ended are ended at the end.
pub fn collect_doc<'a>(events: impl IntoIterator<Item = Event<'a>>) -> JatsDoc {
    let mut builder = Builder::default();
    for event in events {
        let span = Span::NONE;
        let node = match event {
            Event::Decl {
                version,
                encoding,
                standalone,
            } => {
                builder.declare(XmlDecl {
                    version: version.into_owned(),
                    encoding: encoding.map(Cow::into_owned),
                    standalone: standalone.map(Cow::into_owned),
                    span,
                });
                continue;
            }
            Event::StartElement { name, attrs } => {
                builder.open(name.into_owned(), own_attrs(attrs), 0);
                continue;
            }
            Event::EndElement { .. } => {
                builder.close(0);
                continue;
            }
            Event::EmptyElement { name, attrs } => Node::Element {
                name: name.into_owned(),
                attrs: own_attrs(attrs),
                children: Vec::new(),
                self_closing: true,
                span,
            },
            Event::ProcessingInstruction { target, data } => Node::ProcessingInstruction {
                target: target.into_owned(),
                data: data.into_owned(),
                span,
            },
            Event::Doctype(content) => Node::Doctype {
                content: content.into_owned(),
                span,
            },
            Event::Text(content) => Node::Text {
                content: content.into_owned(),
                span,
            },
            Event::Cdata(content) => Node::Cdata {
                content: content.into_owned(),
                span,
            },
            Event::Comment(content) => Node::Comment {
                content: content.into_owned(),
                span,
            },
            Event::EntityRef(name) => Node::EntityRef {
                name: name.into_owned(),
                span,
            },
            Event::Raw(content) => Node::Raw {
                content: content.into_owned(),
                span,
            },
        };
        builder.push(node);
    }
    builder.finish()
}
