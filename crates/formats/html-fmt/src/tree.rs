//! A tree under construction, in which nodes can still be moved.

use crate::ast::{HtmlDoc, Node, Span};
use crate::sink::{Backend, Place};
use crate::{Diagnostic, NodeId};

#[derive(Default)]
struct Slot {
    /// `None` until the node itself arrives: children can be moved into an
    /// element before it is inserted.
    node: Option<Node>,
    parent: Option<usize>,
    children: Vec<usize>,
}

/// Arena of nodes. Index 0 is the document.
#[derive(Default)]
pub(crate) struct Tree {
    slots: Vec<Slot>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Tree {
    fn slot(&mut self, i: usize) -> &mut Slot {
        if i >= self.slots.len() {
            self.slots.resize_with(i + 1, Slot::default);
        }
        &mut self.slots[i]
    }

    pub fn insert(&mut self, i: usize, node: Node, parent: usize, before: Option<usize>) {
        self.slot(i).node = Some(node);
        self.attach(i, parent, before);
    }

    /// Put `i` under `parent`, taking it out of its present parent first.
    pub fn attach(&mut self, i: usize, parent: usize, before: Option<usize>) {
        self.detach(i);
        self.slot(i).parent = Some(parent);
        let siblings = &mut self.slot(parent).children;
        // Searched from the end: the sibling is an open table, so little or
        // nothing follows it.
        let at = before.and_then(|b| siblings.iter().rposition(|&s| s == b));
        siblings.insert(at.unwrap_or(siblings.len()), i);
    }

    pub fn detach(&mut self, i: usize) {
        if let Some(parent) = self.slot(i).parent.take() {
            let siblings = &mut self.slots[parent].children;
            if let Some(at) = siblings.iter().rposition(|&s| s == i) {
                siblings.remove(at);
            }
        }
    }

    pub fn move_children(&mut self, from: usize, to: usize) {
        let moving = std::mem::take(&mut self.slot(from).children);
        for &child in &moving {
            self.slots[child].parent = Some(to);
        }
        self.slot(to).children.extend(moving);
    }

    pub fn append_text(&mut self, i: usize, text: &str, more: Span) {
        if let Some(Node::Text { content, span }) = &mut self.slot(i).node {
            content.push_str(text);
            span.start = span.start.min(more.start);
            span.end = span.end.max(more.end);
        }
    }

    pub fn add_attrs(&mut self, i: usize, more: Vec<(String, String)>) {
        if let Some(Node::Element { attrs, .. }) = &mut self.slot(i).node {
            attrs.extend(more);
        }
    }

    pub fn set_span(&mut self, i: usize, new: Span) {
        if let Some(Node::Element { span, .. }) = &mut self.slot(i).node {
            *span = new;
        }
    }

    pub fn finish(mut self) -> HtmlDoc {
        struct Frame {
            slot: usize,
            pending: std::vec::IntoIter<usize>,
            done: Vec<Node>,
        }
        let open = |slots: &mut Vec<Slot>, slot: usize| {
            let children = std::mem::take(&mut slots[slot].children);
            Frame {
                slot,
                done: Vec::with_capacity(children.len()),
                pending: children.into_iter(),
            }
        };
        self.slot(0);
        let mut stack = vec![open(&mut self.slots, 0)];
        while let Some(top) = stack.last_mut() {
            if let Some(child) = top.pending.next() {
                if self.slots[child].children.is_empty() {
                    top.done.extend(self.slots[child].node.take());
                } else {
                    stack.push(open(&mut self.slots, child));
                }
                continue;
            }
            let Some(Frame { slot, done, .. }) = stack.pop() else {
                break;
            };
            let Some(parent) = stack.last_mut() else {
                return HtmlDoc { nodes: done };
            };
            match self.slots[slot].node.take() {
                Some(Node::Element {
                    tag, attrs, span, ..
                }) => parent.done.push(Node::Element {
                    tag,
                    attrs,
                    children: done,
                    self_closing: false,
                    span,
                }),
                other => {
                    parent.done.extend(other);
                    parent.done.extend(done);
                }
            }
        }
        HtmlDoc { nodes: Vec::new() }
    }
}

fn index(id: NodeId) -> usize {
    id.0 as usize
}

/// Used by `parse()`: the sink numbers nodes densely, so ids are indices.
impl Backend for Tree {
    fn insert(&mut self, id: NodeId, at: Place, node: Node) {
        Tree::insert(
            self,
            index(id),
            node,
            index(at.parent),
            at.before.map(index),
        );
    }
    fn append_text(&mut self, id: NodeId, text: &str, span: Span) {
        Tree::append_text(self, index(id), text, span);
    }
    fn text(&mut self, id: NodeId, at: Place, text: &str, span: Span) {
        let node = Node::Text {
            content: text.to_owned(),
            span,
        };
        Backend::insert(self, id, at, node);
    }
    fn end(&mut self, id: NodeId, _tag: &str, span: Span) {
        self.set_span(index(id), span);
    }
    fn reparent(&mut self, id: NodeId, at: Place) {
        self.attach(index(id), index(at.parent), at.before.map(index));
    }
    fn reparent_children(&mut self, from: NodeId, to: NodeId) {
        self.move_children(index(from), index(to));
    }
    fn detach(&mut self, id: NodeId) {
        Tree::detach(self, index(id));
    }
    fn add_attrs(&mut self, id: NodeId, attrs: Vec<(String, String)>) {
        Tree::add_attrs(self, index(id), attrs);
    }
    fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }
}
