//! A generic XML tree, for content the format doesn't define a type for.

use std::borrow::Cow;
use std::fmt;

use rescribe_format_api::Span;

use crate::xml::is_name;

/// The value of an attribute. Reads as a `str`.
///
/// A reference to an entity whose text isn't known shows up in it as in the
/// source, `&name;`. Such references are also written as references again,
/// whereas the same characters in a value made from a string are escaped.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct AttrValue<'a> {
    text: Cow<'a, str>,
    /// Where in `text` there is a reference, in ascending order.
    references: Vec<usize>,
}

impl<'a> AttrValue<'a> {
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The names of the entities it refers to.
    pub fn references(&self) -> impl Iterator<Item = &str> {
        self.pieces().filter_map(|(_, name)| name)
    }

    pub fn push_str(&mut self, text: &str) {
        self.text.to_mut().push_str(text);
    }

    /// Append `&name;`, as a reference if `name` is a valid name.
    pub fn push_reference(&mut self, name: &str) {
        if is_name(name) {
            self.references.push(self.text.len());
        }
        self.push_str(&format!("&{name};"));
    }

    pub fn into_owned(self) -> AttrValue<'static> {
        AttrValue {
            text: Cow::Owned(self.text.into_owned()),
            references: self.references,
        }
    }

    /// Stretches of text, each with the name in the reference that follows it.
    pub(crate) fn pieces(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        let mut from = 0;
        let mut references = self.references.iter();
        let mut done = false;
        std::iter::from_fn(move || {
            if done {
                return None;
            }
            let Some(&at) = references.next() else {
                done = true;
                return Some((&self.text[from..], None));
            };
            let text = &self.text[from..at];
            let name = self.text[at + 1..].split(';').next().unwrap_or_default();
            from = at + name.len() + 2;
            Some((text, Some(name)))
        })
    }
}

impl std::ops::Deref for AttrValue<'_> {
    type Target = str;

    fn deref(&self) -> &str {
        &self.text
    }
}

impl fmt::Debug for AttrValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.text, f)?;
        if !self.references.is_empty() {
            write!(f, " with references at {:?}", self.references)?;
        }
        Ok(())
    }
}

impl fmt::Display for AttrValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl<'a> From<Cow<'a, str>> for AttrValue<'a> {
    fn from(text: Cow<'a, str>) -> Self {
        AttrValue {
            text,
            references: Vec::new(),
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

impl PartialEq<str> for AttrValue<'_> {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

impl PartialEq<&str> for AttrValue<'_> {
    fn eq(&self, other: &&str) -> bool {
        self.text == *other
    }
}

/// Names and values in source order.
pub type OwnedAttrs = Vec<(String, AttrValue<'static>)>;

/// What a [`Leaf`] was written as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LeafKind {
    /// Character data, with references resolved.
    Text,
    /// The inside of `<![CDATA[...]]>`.
    CData,
    /// The inside of `<!--...-->`.
    Comment,
    /// The inside of `<?...?>`, starting with the target.
    Pi,
    /// What follows `<!DOCTYPE`, up to the closing `>`.
    Doctype,
    /// A reference to an entity whose text isn't known: the name in `&name;`.
    EntityRef,
}

/// Any XML construct that isn't an element.
#[derive(Clone, Debug, PartialEq)]
pub struct Leaf {
    pub kind: LeafKind,
    pub content: String,
    pub span: Span,
}

/// An XML element with its attributes and content in source order.
#[derive(Default)]
pub struct Element {
    /// The name as written, including any namespace prefix.
    pub name: String,
    pub attrs: OwnedAttrs,
    pub children: Vec<XmlNode>,
    /// Written `<name/>` and not `<name></name>`. Ignored when there are
    /// children.
    pub self_closing: bool,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum XmlNode {
    Element(Element),
    Leaf(Leaf),
}

impl From<Element> for XmlNode {
    fn from(element: Element) -> Self {
        XmlNode::Element(element)
    }
}

impl XmlNode {
    pub fn text(content: impl Into<String>) -> Self {
        XmlNode::Leaf(Leaf {
            kind: LeafKind::Text,
            content: content.into(),
            span: Span::NONE,
        })
    }

    pub fn as_element(&self) -> Option<&Element> {
        match self {
            XmlNode::Element(element) => Some(element),
            XmlNode::Leaf(_) => None,
        }
    }
}

impl Element {
    fn without_children(&self) -> Self {
        Element {
            name: self.name.clone(),
            attrs: self.attrs.clone(),
            children: Vec::new(),
            self_closing: self.self_closing,
            span: self.span,
        }
    }

    pub fn new(name: impl Into<String>) -> Self {
        Element {
            name: name.into(),
            attrs: Vec::new(),
            children: Vec::new(),
            self_closing: false,
            span: Span::NONE,
        }
    }

    pub fn with_attr(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.attrs.push((name.into(), value.into().into()));
        self
    }

    pub fn with_child(mut self, child: impl Into<XmlNode>) -> Self {
        self.children.push(child.into());
        self
    }

    pub fn with_text(self, text: impl Into<String>) -> Self {
        self.with_child(XmlNode::text(text))
    }

    /// The value of the first attribute with this name.
    pub fn attr(&self, name: &str) -> Option<&str> {
        find_attr(&self.attrs, name)
    }

    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(XmlNode::as_element)
    }

    /// The first child element with this name.
    pub fn child(&self, name: &str) -> Option<&Element> {
        self.elements().find(|element| element.name == name)
    }

    /// All character data in this element and its descendants, with references
    /// as `&name;`.
    pub fn text(&self) -> String {
        struct Text(String);
        impl Visitor for Text {
            fn start(&mut self, _: &str, _: &OwnedAttrs, _: bool) {}
            fn end(&mut self) {}
            fn leaf(&mut self, kind: LeafKind, content: &str) {
                match kind {
                    LeafKind::Text | LeafKind::CData => self.0.push_str(content),
                    LeafKind::EntityRef => self.0.extend(["&", content, ";"]),
                    LeafKind::Comment | LeafKind::Pi | LeafKind::Doctype => {}
                }
            }
        }
        let mut text = Text(String::new());
        walk(&self.children, &mut text);
        text.0
    }
}

// Trees can be deeper than the stack allows for recursion, so the traits that
// go through a whole tree do so in a loop.

impl Clone for Element {
    fn clone(&self) -> Self {
        let mut open = vec![(self.without_children(), self.children.iter())];
        loop {
            let (copy, rest) = open.last_mut().expect("returns with the last one");
            match rest.next() {
                Some(XmlNode::Element(child)) => {
                    open.push((child.without_children(), child.children.iter()));
                }
                Some(XmlNode::Leaf(leaf)) => copy.children.push(XmlNode::Leaf(leaf.clone())),
                None => {
                    let copy = std::mem::take(copy);
                    open.pop();
                    match open.last_mut() {
                        Some((parent, _)) => parent.children.push(XmlNode::Element(copy)),
                        None => return copy,
                    }
                }
            }
        }
    }
}

impl PartialEq for Element {
    fn eq(&self, other: &Self) -> bool {
        let mut pending = vec![(self, other)];
        while let Some((a, b)) = pending.pop() {
            if a.name != b.name
                || a.attrs != b.attrs
                || a.self_closing != b.self_closing
                || a.span != b.span
                || a.children.len() != b.children.len()
            {
                return false;
            }
            for pair in a.children.iter().zip(&b.children) {
                match pair {
                    (XmlNode::Element(a), XmlNode::Element(b)) => pending.push((a, b)),
                    (XmlNode::Leaf(a), XmlNode::Leaf(b)) if a == b => {}
                    _ => return false,
                }
            }
        }
        true
    }
}

/// Shows the tree as a list of tags and text, without spans.
impl fmt::Debug for Element {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut tags = DebugTags::new(f);
        tags.start(&self.name, &self.attrs, self.self_closing);
        walk(&self.children, &mut tags);
        tags.end();
        tags.finish()
    }
}

pub(crate) struct DebugTags<'f, 'g> {
    f: &'f mut fmt::Formatter<'g>,
    result: fmt::Result,
}

impl<'f, 'g> DebugTags<'f, 'g> {
    pub(crate) fn new(f: &'f mut fmt::Formatter<'g>) -> Self {
        DebugTags { f, result: Ok(()) }
    }

    pub(crate) fn finish(self) -> fmt::Result {
        self.result
    }
}

impl Visitor for DebugTags<'_, '_> {
    fn start(&mut self, name: &str, attrs: &OwnedAttrs, self_closing: bool) {
        self.result = self.result.and_then(|()| {
            write!(self.f, "<{name}")?;
            for (name, value) in attrs {
                write!(self.f, " {name}={value:?}")?;
            }
            self.f.write_str(if self_closing { "/>" } else { ">" })
        });
    }

    fn end(&mut self) {
        self.result = self.result.and_then(|()| self.f.write_str("</>"));
    }

    fn leaf(&mut self, kind: LeafKind, content: &str) {
        self.result = self
            .result
            .and_then(|()| write!(self.f, "{kind:?}({content:?})"));
    }
}

impl Drop for Element {
    fn drop(&mut self) {
        let mut pending = std::mem::take(&mut self.children);
        while let Some(node) = pending.pop() {
            if let XmlNode::Element(mut element) = node {
                pending.append(&mut element.children);
            }
        }
    }
}

pub(crate) fn find_attr<'a>(attrs: &'a OwnedAttrs, name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

pub(crate) fn clear_spans<'a>(nodes: impl IntoIterator<Item = &'a mut XmlNode>) {
    let mut pending: Vec<&mut XmlNode> = nodes.into_iter().collect();
    while let Some(node) = pending.pop() {
        match node {
            XmlNode::Element(element) => {
                element.span = Span::NONE;
                pending.extend(&mut element.children);
            }
            XmlNode::Leaf(leaf) => leaf.span = Span::NONE,
        }
    }
}

/// Told about a tree in document order.
pub(crate) trait Visitor {
    fn start(&mut self, name: &str, attrs: &OwnedAttrs, self_closing: bool);
    fn end(&mut self);
    fn leaf(&mut self, kind: LeafKind, content: &str);
}

pub(crate) fn walk(nodes: &[XmlNode], visitor: &mut impl Visitor) {
    let mut stack = vec![nodes.iter()];
    while let Some(siblings) = stack.last_mut() {
        match siblings.next() {
            Some(XmlNode::Element(e)) => {
                visitor.start(&e.name, &e.attrs, e.self_closing && e.children.is_empty());
                stack.push(e.children.iter());
            }
            Some(XmlNode::Leaf(leaf)) => visitor.leaf(leaf.kind, &leaf.content),
            None => {
                stack.pop();
                if !stack.is_empty() {
                    visitor.end();
                }
            }
        }
    }
}
