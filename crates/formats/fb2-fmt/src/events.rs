//! Pull iterators over document events.

use std::borrow::Cow;

use crate::ast::{Attribute, Element, FictionBook, Node, Tag};

/// One step through a document, in document order.
///
/// The first element started is always `FictionBook`, and every start has its end, whatever the
/// input. An empty-element tag is a start directly followed by its end.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    StartElement {
        tag: Tag,
        attributes: Vec<Attribute<'a>>,
    },
    EndElement {
        tag: Tag,
    },
    /// A whole run of character data, unescaped. The base64 data of a `<binary>` is one run.
    Text(Cow<'a, str>),
    Comment(Cow<'a, str>),
    /// What stands between `<?` and `?>`.
    ProcessingInstruction(Cow<'a, str>),
    /// What stands between `<!DOCTYPE` and its `>`.
    Doctype(Cow<'a, str>),
}

pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        match self {
            Event::StartElement { tag, attributes } => Event::StartElement {
                tag,
                attributes: attributes.into_iter().map(Attribute::into_owned).collect(),
            },
            Event::EndElement { tag } => Event::EndElement { tag },
            Event::Text(s) => Event::Text(Cow::Owned(s.into_owned())),
            Event::Comment(s) => Event::Comment(Cow::Owned(s.into_owned())),
            Event::ProcessingInstruction(s) => {
                Event::ProcessingInstruction(Cow::Owned(s.into_owned()))
            }
            Event::Doctype(s) => Event::Doctype(Cow::Owned(s.into_owned())),
        }
    }
}

#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
impl<'a> Event<'a> {
    pub(crate) fn leaf(kind: crate::machine::Leaf, text: Cow<'a, str>) -> Self {
        use crate::machine::Leaf;
        match kind {
            Leaf::Text => Event::Text(text),
            Leaf::Comment => Event::Comment(text),
            Leaf::ProcessingInstruction => Event::ProcessingInstruction(text),
            Leaf::Doctype => Event::Doctype(text),
        }
    }
}

#[cfg(feature = "reader-streaming")]
mod iter {
    use std::borrow::Cow;
    use std::collections::VecDeque;

    use rescribe_format_api::{Diagnostic, Span};

    use super::Event;
    use crate::ast::{Attribute, Tag};
    use crate::machine::{Leaf, Machine, Sink};

    /// Iterator over the events of an input held in memory; text borrows from it where nothing
    /// had to be decoded.
    pub struct EventIter<'a> {
        input: Cow<'a, [u8]>,
        machine: Machine,
        /// Events of the last step: one token can close several elements.
        ready: VecDeque<Event<'a>>,
    }

    pub(crate) fn events(input: &[u8]) -> EventIter<'_> {
        let (machine, input) = Machine::for_input(input);
        EventIter {
            input,
            machine,
            ready: VecDeque::new(),
        }
    }

    impl EventIter<'_> {
        /// What was wrong with the input read so far.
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
                let more = match &self.input {
                    Cow::Borrowed(input) => self.machine.step(input, true, &mut self.ready),
                    Cow::Owned(input) => {
                        let mut events = VecDeque::new();
                        let more = self.machine.step(input, true, &mut events);
                        for event in events {
                            self.ready.push_back(event.into_owned());
                        }
                        more
                    }
                };
                if !more {
                    return None;
                }
            }
        }
    }

    impl<'a> Sink<'a> for VecDeque<Event<'a>> {
        fn start(&mut self, tag: &Tag, attributes: Vec<Attribute<'a>>, _start: usize) {
            self.push_back(Event::StartElement {
                tag: tag.clone(),
                attributes,
            });
        }

        fn end(&mut self, tag: Tag, _end: usize) {
            self.push_back(Event::EndElement { tag });
        }

        fn leaf(&mut self, kind: Leaf, text: Cow<'a, str>, _span: Span) {
            self.push_back(Event::leaf(kind, text));
        }
    }
}

#[cfg(feature = "reader-streaming")]
pub use iter::EventIter;
#[cfg(feature = "reader-streaming")]
pub(crate) use iter::events;

impl FictionBook {
    /// The events of this tree: the same ones the streaming readers give for its source.
    pub fn to_events(&self) -> TreeEvents<'_> {
        TreeEvents {
            open: vec![
                Frame::inside(&self.epilog, None),
                Frame::Element(&self.root),
                Frame::inside(&self.prolog, None),
            ],
        }
    }
}

/// Iterator over the events of a tree; see [`FictionBook::to_events`].
pub struct TreeEvents<'a> {
    open: Vec<Frame<'a>>,
}

enum Frame<'a> {
    Element(&'a Element),
    Inside {
        nodes: std::slice::Iter<'a, Node>,
        closes: Option<&'a Tag>,
    },
}

impl<'a> Frame<'a> {
    fn inside(nodes: &'a [Node], closes: Option<&'a Tag>) -> Self {
        Frame::Inside {
            nodes: nodes.iter(),
            closes,
        }
    }
}

impl<'a> TreeEvents<'a> {
    #[cfg(feature = "writer-builder")]
    pub(crate) fn of_nodes(nodes: &'a [Node]) -> Self {
        TreeEvents {
            open: vec![Frame::inside(nodes, None)],
        }
    }

    fn enter(&mut self, element: &'a Element) -> Event<'a> {
        self.open
            .push(Frame::inside(&element.children, Some(&element.tag)));
        Event::StartElement {
            tag: element.tag.clone(),
            attributes: element.attributes.iter().map(Attribute::borrowed).collect(),
        }
    }
}

impl<'a> Iterator for TreeEvents<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        loop {
            let node = match self.open.last_mut()? {
                Frame::Element(element) => {
                    let element = *element;
                    self.open.pop();
                    return Some(self.enter(element));
                }
                Frame::Inside { nodes, closes } => match nodes.next() {
                    Some(node) => node,
                    None => {
                        let closes = *closes;
                        self.open.pop();
                        match closes {
                            Some(tag) => return Some(Event::EndElement { tag: tag.clone() }),
                            None => continue,
                        }
                    }
                },
            };
            return Some(match node {
                Node::Element(element) => self.enter(element),
                Node::Text { text, .. } => Event::Text(Cow::Borrowed(text)),
                Node::Comment { text, .. } => Event::Comment(Cow::Borrowed(text)),
                Node::ProcessingInstruction { text, .. } => {
                    Event::ProcessingInstruction(Cow::Borrowed(text))
                }
                Node::Doctype { text, .. } => Event::Doctype(Cow::Borrowed(text)),
            });
        }
    }
}
