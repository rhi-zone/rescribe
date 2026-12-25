//! Streaming events for HTML documents.
//!
//! # Positions and corrections
//!
//! The HTML standard's tree construction does not append nodes strictly in
//! document order. Content misplaced in a table goes before the table, whose
//! start was already reported, and a misnested end tag such as
//! `<b>1<p>2</b>3</p>` moves elements that are still open. So each node has a
//! [`NodeId`], each event that adds one names its parent and, if it is not
//! the last child, the sibling it goes before, and three events correct what
//! was reported earlier: [`Event::NodeReparented`],
//! [`Event::ChildrenReparented`], [`Event::NodeDetached`]. A fourth,
//! [`Event::AttrsAdded`], is for a second `<html>` or `<body>` tag, whose
//! attributes are added to the first. When the parser moves nodes, an event
//! can name a parent whose own `StartElement` follows a few events later.
//!
//! Ends are reliable: every element with content gets one
//! [`Event::EndElement`], after those of all its descendants, and nothing is
//! added to, moved into, or moved out of an element after it.
//!
//! # Memory
//!
//! The reader holds the unfinished token, the open elements, and the active
//! formatting elements. The standard has no limit on the latter: formatting
//! elements that are never closed stay in the list, and are repeated in each
//! following block, until the document ends. It also requires text directly
//! in a table to be collected until the next tag. For finished nodes nothing
//! is kept.
//!
//! # Time
//!
//! Time is linear in the input, except where the standard, as html5ever
//! implements it, searches all open or active formatting elements for a tag:
//!
//! - an end tag without a start tag searches the open elements up to the
//!   nearest table cell or similar boundary (`TreeBuilder::in_scope`);
//! - form controls inside a form, and nested `<form>` tags, make it search
//!   all of them for a `template` (`in_html_elem_named`);
//! - a formatting tag is compared with every active formatting element
//!   (`create_formatting_element_for`), and each block repeats those that
//!   were never closed.
//!
//! So thousands of such tags inside thousands of unclosed elements take
//! quadratic time. Nesting alone does not.
//!
//! # Diagnostics
//!
//! Events carry none. To receive them, set a callback with
//! [`EventIter::on_diagnostic`] or [`crate::StreamingParser::on_diagnostic`].
//!
//! [`collect_doc`] applies all events and gives the tree `parse()` returns.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};

use rescribe_format_api::Handler;

use crate::ast::*;
pub use crate::ids::NodeId;
use crate::sink::{Backend, Driver, Place};
use crate::tree::Tree;

/// A streaming event from an HTML document. See the [module docs](self).
#[derive(Clone, Debug, PartialEq)]
pub enum Event<'a> {
    Doctype {
        node: NodeId,
        name: Cow<'a, str>,
        public_id: Cow<'a, str>,
        system_id: Cow<'a, str>,
        span: Span,
    },
    StartElement {
        node: NodeId,
        parent: NodeId,
        before_sibling: Option<NodeId>,
        tag: Cow<'a, str>,
        attrs: Vec<(String, String)>,
        /// A void element: it has no content and no `EndElement`.
        self_closing: bool,
        /// The start tag; empty if the source has none.
        span: Span,
    },
    EndElement {
        node: NodeId,
        tag: Cow<'a, str>,
        /// The whole element.
        span: Span,
    },
    Text {
        node: NodeId,
        parent: NodeId,
        before_sibling: Option<NodeId>,
        content: Cow<'a, str>,
        span: Span,
    },
    /// More text for the text node `node`.
    TextAppended {
        node: NodeId,
        content: Cow<'a, str>,
        span: Span,
    },
    Comment {
        node: NodeId,
        parent: NodeId,
        before_sibling: Option<NodeId>,
        content: Cow<'a, str>,
        span: Span,
    },
    /// Raw HTML to be written verbatim. Never produced by the reader.
    Raw {
        node: NodeId,
        parent: NodeId,
        before_sibling: Option<NodeId>,
        content: Cow<'a, str>,
        span: Span,
    },
    /// `node`, an open element, moves under `new_parent`.
    NodeReparented {
        node: NodeId,
        new_parent: NodeId,
        before_sibling: Option<NodeId>,
    },
    /// All present children of `from` move, in order, to the end of `to`.
    ChildrenReparented { from: NodeId, to: NodeId },
    /// `node` is taken out of the tree. If no `NodeReparented` follows, it is
    /// gone with all its content: a `<frameset>` replaces a `<body>` that has
    /// no visible content yet. Its elements still get their `EndElement`.
    NodeDetached { node: NodeId },
    /// Further attributes for the `html` or `body` element, none of which it
    /// has yet.
    AttrsAdded {
        node: NodeId,
        attrs: Vec<(String, String)>,
    },
}

/// Owned event (all `Cow` fields are `Cow::Owned`).
pub type OwnedEvent = Event<'static>;

fn own(text: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(text.into_owned())
}

impl Event<'_> {
    /// Convert to an owned event.
    pub fn into_owned(self) -> OwnedEvent {
        match self {
            Event::Doctype {
                node,
                name,
                public_id,
                system_id,
                span,
            } => Event::Doctype {
                node,
                name: own(name),
                public_id: own(public_id),
                system_id: own(system_id),
                span,
            },
            Event::StartElement {
                node,
                parent,
                before_sibling,
                tag,
                attrs,
                self_closing,
                span,
            } => Event::StartElement {
                node,
                parent,
                before_sibling,
                tag: own(tag),
                attrs,
                self_closing,
                span,
            },
            Event::EndElement { node, tag, span } => Event::EndElement {
                node,
                tag: own(tag),
                span,
            },
            Event::Text {
                node,
                parent,
                before_sibling,
                content,
                span,
            } => Event::Text {
                node,
                parent,
                before_sibling,
                content: own(content),
                span,
            },
            Event::TextAppended {
                node,
                content,
                span,
            } => Event::TextAppended {
                node,
                content: own(content),
                span,
            },
            Event::Comment {
                node,
                parent,
                before_sibling,
                content,
                span,
            } => Event::Comment {
                node,
                parent,
                before_sibling,
                content: own(content),
                span,
            },
            Event::Raw {
                node,
                parent,
                before_sibling,
                content,
                span,
            } => Event::Raw {
                node,
                parent,
                before_sibling,
                content: own(content),
                span,
            },
            Event::NodeReparented {
                node,
                new_parent,
                before_sibling,
            } => Event::NodeReparented {
                node,
                new_parent,
                before_sibling,
            },
            Event::ChildrenReparented { from, to } => Event::ChildrenReparented { from, to },
            Event::NodeDetached { node } => Event::NodeDetached { node },
            Event::AttrsAdded { node, attrs } => Event::AttrsAdded { node, attrs },
        }
    }
}

/// Turns tree construction into events for a handler.
pub(crate) struct EventBackend<'a, H> {
    /// The whole input if it is in memory, to borrow text from.
    input: Option<&'a [u8]>,
    handler: H,
    pub on_diagnostic: Option<Box<dyn FnMut(Diagnostic) + 'a>>,
}

impl<'a, H> EventBackend<'a, H> {
    pub fn new(input: Option<&'a [u8]>, handler: H) -> Self {
        EventBackend {
            input,
            handler,
            on_diagnostic: None,
        }
    }

    fn content(&self, text: &str, span: Span) -> Cow<'a, str> {
        self.input
            .and_then(|input| input.get(span.start..span.end))
            .filter(|source| *source == text.as_bytes())
            .and_then(|source| std::str::from_utf8(source).ok())
            .map_or_else(|| Cow::Owned(text.to_owned()), Cow::Borrowed)
    }
}

impl<'a, H: Handler<Event<'a>>> Backend for EventBackend<'a, H> {
    fn insert(&mut self, id: NodeId, at: Place, node: Node) {
        self.handler.handle(node_event(id, at, node));
    }

    fn text(&mut self, id: NodeId, at: Place, text: &str, span: Span) {
        let content = self.content(text, span);
        self.handler.handle(Event::Text {
            node: id,
            parent: at.parent,
            before_sibling: at.before,
            content,
            span,
        });
    }

    fn append_text(&mut self, id: NodeId, text: &str, span: Span) {
        let content = self.content(text, span);
        self.handler.handle(Event::TextAppended {
            node: id,
            content,
            span,
        });
    }

    fn end(&mut self, id: NodeId, tag: &str, span: Span) {
        self.handler.handle(Event::EndElement {
            node: id,
            tag: Cow::Owned(tag.to_owned()),
            span,
        });
    }

    fn reparent(&mut self, id: NodeId, at: Place) {
        self.handler.handle(Event::NodeReparented {
            node: id,
            new_parent: at.parent,
            before_sibling: at.before,
        });
    }

    fn reparent_children(&mut self, from: NodeId, to: NodeId) {
        self.handler.handle(Event::ChildrenReparented { from, to });
    }

    fn detach(&mut self, id: NodeId) {
        self.handler.handle(Event::NodeDetached { node: id });
    }

    fn add_attrs(&mut self, id: NodeId, attrs: Vec<(String, String)>) {
        self.handler.handle(Event::AttrsAdded { node: id, attrs });
    }

    fn diagnostic(&mut self, diagnostic: Diagnostic) {
        if let Some(callback) = &mut self.on_diagnostic {
            callback(diagnostic);
        }
    }
}

/// The event that adds `node`, leaving out its children.
fn node_event(id: NodeId, at: Place, node: Node) -> OwnedEvent {
    let Place {
        parent,
        before: before_sibling,
    } = at;
    match node {
        Node::Doctype {
            name,
            public_id,
            system_id,
            span,
        } => Event::Doctype {
            node: id,
            name: name.into(),
            public_id: public_id.into(),
            system_id: system_id.into(),
            span,
        },
        Node::Element {
            tag,
            attrs,
            self_closing,
            span,
            ..
        } => Event::StartElement {
            node: id,
            parent,
            before_sibling,
            tag: tag.into(),
            attrs,
            self_closing,
            span,
        },
        Node::Text { content, span } => Event::Text {
            node: id,
            parent,
            before_sibling,
            content: content.into(),
            span,
        },
        Node::Comment { content, span } => Event::Comment {
            node: id,
            parent,
            before_sibling,
            content: content.into(),
            span,
        },
        Node::Raw { content, span } => Event::Raw {
            node: id,
            parent,
            before_sibling,
            content: content.into(),
            span,
        },
    }
}

struct Queue<'a>(VecDeque<Event<'a>>);

impl<'a> Handler<Event<'a>> for Queue<'a> {
    fn handle(&mut self, event: Event<'a>) {
        self.0.push_back(event);
    }
}

/// Input parsed at a time when the queue is empty.
const CHUNK: usize = 4096;

/// Iterator over HTML events.
///
/// Holds the parser and the events of the last few kilobytes parsed; `next()`
/// parses further only once those are used up. Text that appears literally in
/// the input is borrowed from it.
pub struct EventIter<'a> {
    rest: &'a [u8],
    driver: Option<Driver<EventBackend<'a, Queue<'a>>>>,
    queue: VecDeque<Event<'a>>,
}

impl<'a> EventIter<'a> {
    pub(crate) fn new(input: &'a [u8]) -> Self {
        let backend = EventBackend::new(Some(input), Queue(VecDeque::new()));
        EventIter {
            rest: input,
            driver: Some(Driver::new(backend)),
            queue: VecDeque::new(),
        }
    }

    /// Call `callback` for each diagnostic. The iterator parses ahead a
    /// little, so one can arrive before the events around it.
    pub fn on_diagnostic(self, callback: impl FnMut(Diagnostic) + 'a) -> Self {
        if let Some(driver) = &self.driver {
            driver.backend().on_diagnostic = Some(Box::new(callback));
        }
        self
    }
}

impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        while self.queue.is_empty() {
            if self.rest.is_empty() {
                self.queue = self.driver.take()?.finish().handler.0;
                break;
            }
            let driver = self.driver.as_mut()?;
            let (chunk, rest) = self.rest.split_at(CHUNK.min(self.rest.len()));
            self.rest = rest;
            driver.feed(chunk);
            std::mem::swap(&mut driver.backend().handler.0, &mut self.queue);
        }
        self.queue.pop_front()
    }
}

/// The events that describe a finished tree: in document order, without
/// corrections.
pub fn events_from_doc(doc: &HtmlDoc) -> Vec<OwnedEvent> {
    enum Step<'a> {
        Node(NodeId, &'a Node),
        End(NodeId, &'a str, Span),
    }
    let mut events = Vec::new();
    let mut next_id = 1;
    let mut steps: Vec<Step<'_>> = doc
        .nodes
        .iter()
        .rev()
        .map(|n| Step::Node(NodeId::DOCUMENT, n))
        .collect();
    while let Some(step) = steps.pop() {
        let (parent, node) = match step {
            Step::Node(parent, node) => (parent, node),
            Step::End(node, tag, span) => {
                events.push(Event::EndElement {
                    node,
                    tag: Cow::Owned(tag.to_owned()),
                    span,
                });
                continue;
            }
        };
        let id = NodeId(next_id);
        next_id += 1;
        let at = Place {
            parent,
            before: None,
        };
        if let Node::Element {
            tag,
            attrs,
            children,
            self_closing,
            span,
        } = node
        {
            let self_closing = *self_closing && children.is_empty();
            events.push(Event::StartElement {
                node: id,
                parent,
                before_sibling: None,
                tag: Cow::Owned(tag.clone()),
                attrs: attrs.clone(),
                self_closing,
                span: *span,
            });
            if !self_closing {
                steps.push(Step::End(id, tag, *span));
                steps.extend(children.iter().rev().map(|n| Step::Node(id, n)));
            }
        } else {
            events.push(node_event(id, at, node.clone()));
        }
    }
    events
}

/// Build the tree that an event stream describes.
pub fn collect_doc<'a>(events: impl IntoIterator<Item = Event<'a>>) -> HtmlDoc {
    let mut tree = Tree::default();
    let mut indices = HashMap::from([(NodeId::DOCUMENT, 0)]);
    let mut index = |id: NodeId| {
        let next = indices.len();
        *indices.entry(id).or_insert(next)
    };
    for event in events {
        match event {
            Event::Doctype {
                node,
                name,
                public_id,
                system_id,
                span,
            } => {
                let doctype = Node::Doctype {
                    name: name.into_owned(),
                    public_id: public_id.into_owned(),
                    system_id: system_id.into_owned(),
                    span,
                };
                tree.insert(index(node), doctype, 0, None);
            }
            Event::StartElement {
                node,
                parent,
                before_sibling,
                tag,
                attrs,
                self_closing,
                span,
            } => {
                let element = Node::Element {
                    tag: tag.into_owned(),
                    attrs,
                    children: Vec::new(),
                    self_closing,
                    span,
                };
                let (node, parent) = (index(node), index(parent));
                tree.insert(node, element, parent, before_sibling.map(&mut index));
            }
            Event::EndElement { node, span, .. } => tree.set_span(index(node), span),
            Event::Text {
                node,
                parent,
                before_sibling,
                content,
                span,
            } => {
                let text = Node::Text {
                    content: content.into_owned(),
                    span,
                };
                let (node, parent) = (index(node), index(parent));
                tree.insert(node, text, parent, before_sibling.map(&mut index));
            }
            Event::TextAppended {
                node,
                content,
                span,
            } => tree.append_text(index(node), &content, span),
            Event::Comment {
                node,
                parent,
                before_sibling,
                content,
                span,
            } => {
                let comment = Node::Comment {
                    content: content.into_owned(),
                    span,
                };
                let (node, parent) = (index(node), index(parent));
                tree.insert(node, comment, parent, before_sibling.map(&mut index));
            }
            Event::Raw {
                node,
                parent,
                before_sibling,
                content,
                span,
            } => {
                let raw = Node::Raw {
                    content: content.into_owned(),
                    span,
                };
                let (node, parent) = (index(node), index(parent));
                tree.insert(node, raw, parent, before_sibling.map(&mut index));
            }
            Event::NodeReparented {
                node,
                new_parent,
                before_sibling,
            } => {
                let (node, parent) = (index(node), index(new_parent));
                tree.attach(node, parent, before_sibling.map(&mut index));
            }
            Event::ChildrenReparented { from, to } => {
                let (from, to) = (index(from), index(to));
                tree.move_children(from, to);
            }
            Event::NodeDetached { node } => tree.detach(index(node)),
            Event::AttrsAdded { node, attrs } => tree.add_attrs(index(node), attrs),
        }
    }
    tree.finish()
}
