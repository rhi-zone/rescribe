//! Streaming HTML writer.
//!
//! # What is held back
//!
//! Bytes cannot be taken back, so an element is written once no event of a
//! stream that follows the HTML standard's tree construction can still put
//! something before it or move it (see [`crate::events`]). Everything is
//! written as it arrives, except:
//!
//! - a `table` waits for its end, because misplaced content goes before it;
//! - a block inside an open formatting element (`<b><p>`) waits for its end,
//!   because a misnested `</b>` moves it out;
//! - `body` waits for its first content that rules out a `<frameset>`, which
//!   would replace it; normally that is its first text.
//!
//! The output is the same as `emit()` of the finished tree, with one
//! exception: attributes that a second `<html>` or `<body>` tag adds after
//! the element was written are written as such a second tag.
//!
//! # Example
//! ```
//! use html_fmt::writer::Writer;
//! use html_fmt::{Event, NodeId, Span};
//!
//! let p = NodeId::for_doctest(1);
//! let mut w = Writer::new(Vec::<u8>::new());
//! w.write_event(Event::StartElement {
//!     node: p,
//!     parent: NodeId::DOCUMENT,
//!     before_sibling: None,
//!     tag: "p".into(),
//!     attrs: vec![],
//!     self_closing: false,
//!     span: Span::NONE,
//! });
//! w.write_event(Event::Text {
//!     node: NodeId::for_doctest(2),
//!     parent: p,
//!     before_sibling: None,
//!     content: "Hello".into(),
//!     span: Span::NONE,
//! });
//! w.write_event(Event::EndElement { node: p, tag: "p".into(), span: Span::NONE });
//! assert_eq!(w.finish(), b"<p>Hello</p>");
//! ```

use std::collections::{HashMap, VecDeque};
use std::io::Write;

use crate::events::{Event, NodeId};
use crate::markup::{Serializer, is_formatting};

enum Item {
    /// Children were moved here before the element itself arrived.
    Unknown,
    Document,
    Doctype {
        name: String,
        public_id: String,
        system_id: String,
    },
    Element {
        tag: String,
        attrs: Vec<(String, String)>,
        void: bool,
    },
    /// Text that is not written yet.
    Text(String),
    Comment(String),
    Raw(String),
}

struct Pending {
    item: Item,
    parent: Option<NodeId>,
    /// Children not completely written.
    children: VecDeque<NodeId>,
    ended: bool,
}

impl Pending {
    fn new(item: Item) -> Self {
        Pending {
            item,
            parent: None,
            children: VecDeque::new(),
            ended: false,
        }
    }
}

/// An element whose start tag is written.
struct Open {
    node: NodeId,
    /// It is, or is inside, a formatting element that a misnested end tag can
    /// still close.
    in_formatting: bool,
}

/// Streaming HTML writer. See the [module docs](self).
///
/// I/O errors end the output; to detect them, check the sink.
pub struct Writer<W: Write> {
    out: Serializer<W>,
    nodes: HashMap<NodeId, Pending>,
    /// From the document down to the element being written into.
    open: Vec<Open>,
    /// No `<frameset>` can replace the body anymore.
    body_is_final: bool,
    finishing: bool,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            out: Serializer::new(sink),
            nodes: HashMap::from([(NodeId::DOCUMENT, Pending::new(Item::Document))]),
            open: vec![Open {
                node: NodeId::DOCUMENT,
                in_formatting: false,
            }],
            body_is_final: false,
            finishing: false,
        }
    }

    /// Add one event, writing all output it settles.
    pub fn write_event(&mut self, event: Event<'_>) {
        match event {
            Event::Doctype {
                node,
                name,
                public_id,
                system_id,
                ..
            } => {
                let item = Item::Doctype {
                    name: name.into_owned(),
                    public_id: public_id.into_owned(),
                    system_id: system_id.into_owned(),
                };
                self.insert(node, item, NodeId::DOCUMENT, None);
            }
            Event::StartElement {
                node,
                parent,
                before_sibling,
                tag,
                attrs,
                self_closing,
                ..
            } => {
                self.body_is_final |= rules_out_frameset(&tag, &attrs);
                let item = Item::Element {
                    tag: tag.into_owned(),
                    attrs,
                    void: self_closing,
                };
                self.insert(node, item, parent, before_sibling);
            }
            Event::EndElement { node, .. } => {
                if let Some(pending) = self.nodes.get_mut(&node) {
                    pending.ended = true;
                }
            }
            Event::Text {
                node,
                parent,
                before_sibling,
                content,
                ..
            } => {
                self.note_text(parent, &content);
                self.insert(
                    node,
                    Item::Text(content.into_owned()),
                    parent,
                    before_sibling,
                );
            }
            Event::TextAppended { node, content, .. } => {
                if let Some(pending) = self.nodes.get_mut(&node) {
                    if let Item::Text(text) = &mut pending.item {
                        text.push_str(&content);
                    }
                    if let Some(parent) = pending.parent {
                        self.note_text(parent, &content);
                    }
                } else {
                    // Not in a stream from the parser, which only appends to
                    // the last text before something that is held back.
                    let parent = self.innermost();
                    self.insert(node, Item::Text(content.into_owned()), parent, None);
                }
            }
            Event::Comment {
                node,
                parent,
                before_sibling,
                content,
                ..
            } => self.insert(
                node,
                Item::Comment(content.into_owned()),
                parent,
                before_sibling,
            ),
            Event::Raw {
                node,
                parent,
                before_sibling,
                content,
                ..
            } => self.insert(
                node,
                Item::Raw(content.into_owned()),
                parent,
                before_sibling,
            ),
            Event::NodeReparented {
                node,
                new_parent,
                before_sibling,
            } => {
                self.detach(node);
                self.attach(node, new_parent, before_sibling);
            }
            Event::ChildrenReparented { from, to } => {
                let moving = self
                    .nodes
                    .get_mut(&from)
                    .map(|n| std::mem::take(&mut n.children))
                    .unwrap_or_default();
                for child in &moving {
                    if let Some(child) = self.nodes.get_mut(child) {
                        child.parent = Some(to);
                    }
                }
                self.nodes
                    .entry(to)
                    .or_insert_with(|| Pending::new(Item::Unknown))
                    .children
                    .extend(moving);
            }
            Event::NodeDetached { node } => self.detach(node),
            Event::AttrsAdded { node, attrs } => self.add_attrs(node, attrs),
        }
        self.write_settled();
    }

    /// Write what is still held back and return the sink.
    pub fn finish(mut self) -> W {
        self.finishing = true;
        self.write_settled();
        self.out.into_inner()
    }

    fn innermost(&self) -> NodeId {
        self.open.last().map_or(NodeId::DOCUMENT, |o| o.node)
    }

    fn insert(&mut self, node: NodeId, item: Item, parent: NodeId, before: Option<NodeId>) {
        self.nodes
            .entry(node)
            .or_insert_with(|| Pending::new(Item::Unknown))
            .item = item;
        self.attach(node, parent, before);
    }

    fn attach(&mut self, node: NodeId, parent: NodeId, before: Option<NodeId>) {
        self.nodes
            .entry(node)
            .or_insert_with(|| Pending::new(Item::Unknown))
            .parent = Some(parent);
        let siblings = &mut self
            .nodes
            .entry(parent)
            .or_insert_with(|| Pending::new(Item::Unknown))
            .children;
        let at = before.and_then(|b| siblings.iter().rposition(|&s| s == b));
        siblings.insert(at.unwrap_or(siblings.len()), node);
    }

    fn detach(&mut self, node: NodeId) {
        let parent = self.nodes.get_mut(&node).and_then(|n| n.parent.take());
        if let Some(parent) = parent.and_then(|p| self.nodes.get_mut(&p))
            && let Some(at) = parent.children.iter().rposition(|&s| s == node)
        {
            parent.children.remove(at);
        }
    }

    fn add_attrs(&mut self, node: NodeId, more: Vec<(String, String)>) {
        let written = self.open.iter().any(|o| o.node == node);
        let Some(Pending {
            item: Item::Element { tag, attrs, .. },
            ..
        }) = self.nodes.get_mut(&node)
        else {
            return;
        };
        if !written {
            attrs.extend(more);
            return;
        }
        // The parser adds the attributes of a repeated tag to the element
        // wherever the tag is. It has to be written before anything that
        // follows, which may be a `<plaintext>`.
        let mut repeated = Serializer::new(Vec::new());
        repeated.start(tag, &more, true);
        let markup = String::from_utf8(repeated.into_inner()).unwrap_or_default();
        self.out.raw(&markup);
    }

    fn note_text(&mut self, parent: NodeId, text: &str) {
        if self.body_is_final || text.bytes().all(|b| b.is_ascii_whitespace()) {
            return;
        }
        // Text in these does not count as visible content.
        self.body_is_final = !matches!(
            self.nodes.get(&parent).map(|n| &n.item),
            Some(Item::Element { tag, .. }) if matches!(
                tag.as_str(),
                "title" | "style" | "script" | "noembed" | "noframes"
            )
        );
    }

    /// Whether nothing can come before `node` anymore, nor move it.
    fn is_settled(&self, node: NodeId, in_formatting: bool) -> bool {
        let Some(pending) = self.nodes.get(&node) else {
            return true;
        };
        if self.finishing || pending.ended {
            return true;
        }
        match &pending.item {
            Item::Unknown => false,
            Item::Element { tag, void, .. } => {
                *void
                    || match tag.as_str() {
                        "table" => false,
                        "body" => self.body_is_final,
                        tag => !(in_formatting && is_movable(tag)),
                    }
            }
            _ => true,
        }
    }

    fn write_settled(&mut self) {
        while let Some(&Open {
            node: current,
            in_formatting,
        }) = self.open.last()
        {
            let Some(pending) = self.nodes.get(&current) else {
                return;
            };
            let may_end = self.open.len() > 1 && (pending.ended || self.finishing);
            let Some(&child) = pending.children.front() else {
                if !may_end {
                    return;
                }
                if let Some(Pending {
                    item: Item::Element { tag, .. },
                    ..
                }) = self.nodes.remove(&current)
                {
                    self.out.end(&tag);
                }
                self.open.pop();
                self.drop_first_child();
                continue;
            };
            let next = pending.children.get(1).copied();
            if !self.is_settled(child, in_formatting) {
                return;
            }
            let Some(first) = self.nodes.get_mut(&child) else {
                self.drop_first_child();
                continue;
            };
            match &mut first.item {
                Item::Text(text) => {
                    self.out.text(text);
                    text.clear();
                    // It can still grow while nothing is known to follow it.
                    let complete = match next {
                        Some(next) => self.is_settled(next, in_formatting),
                        None => may_end || self.finishing,
                    };
                    if !complete {
                        return;
                    }
                }
                Item::Doctype {
                    name,
                    public_id,
                    system_id,
                } => self.out.doctype(name, public_id, system_id),
                Item::Comment(content) => self.out.comment(content),
                Item::Raw(content) => self.out.raw(content),
                Item::Element { tag, attrs, void } => {
                    self.out.start(tag, attrs, *void);
                    if *void {
                        self.out.end(tag);
                    } else {
                        let in_formatting =
                            is_formatting(tag) || (in_formatting && !is_scope_boundary(tag));
                        self.open.push(Open {
                            node: child,
                            in_formatting,
                        });
                        continue;
                    }
                }
                // Only at the end of a stream that never sent the element.
                Item::Unknown | Item::Document => {
                    let orphans = std::mem::take(&mut first.children);
                    self.nodes.remove(&child);
                    self.drop_first_child();
                    if let Some(current) = self.nodes.get_mut(&current) {
                        for orphan in orphans.into_iter().rev() {
                            current.children.push_front(orphan);
                        }
                    }
                    continue;
                }
            }
            self.nodes.remove(&child);
            self.drop_first_child();
        }
    }

    fn drop_first_child(&mut self) {
        let current = self.innermost();
        if let Some(pending) = self.nodes.get_mut(&current) {
            pending.children.pop_front();
        }
    }
}

/// Elements that close off formatting elements outside of them: an end tag
/// inside cannot affect those.
fn is_scope_boundary(tag: &str) -> bool {
    matches!(
        tag,
        "applet" | "caption" | "html" | "table" | "td" | "th" | "marquee" | "object" | "template"
    )
}

/// The standard's "special" elements that have content and are not scope
/// boundaries: the ones a misnested formatting end tag moves.
fn is_movable(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "body"
            | "button"
            | "center"
            | "colgroup"
            | "dd"
            | "details"
            | "dir"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "frameset"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "head"
            | "header"
            | "hgroup"
            | "iframe"
            | "li"
            | "listing"
            | "main"
            | "menu"
            | "nav"
            | "noembed"
            | "noframes"
            | "noscript"
            | "ol"
            | "p"
            | "plaintext"
            | "pre"
            | "script"
            | "search"
            | "section"
            | "select"
            | "style"
            | "summary"
            | "tbody"
            | "textarea"
            | "tfoot"
            | "thead"
            | "title"
            | "tr"
            | "ul"
            | "xmp"
    )
}

/// Start tags that set the standard's "frameset-ok" flag to "not ok".
fn rules_out_frameset(tag: &str, attrs: &[(String, String)]) -> bool {
    match tag {
        "applet" | "area" | "br" | "button" | "dd" | "dt" | "embed" | "hr" | "iframe" | "img"
        | "keygen" | "li" | "listing" | "marquee" | "object" | "pre" | "select" | "table"
        | "textarea" | "wbr" | "xmp" => true,
        "input" => !attrs
            .iter()
            .any(|(n, v)| n == "type" && v.eq_ignore_ascii_case("hidden")),
        _ => false,
    }
}
