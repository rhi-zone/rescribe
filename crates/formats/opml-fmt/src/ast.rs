//! AST for OPML (Outline Processor Markup Language) documents, as specified at
//! <http://opml.org/spec2.opml>.
//!
//! `<opml>`, `<head>`, `<body>` and `<outline>` have their own types. Anything
//! else, including the fields of `<head>`, comments and elements from other
//! vocabularies, is an [`XmlNode`] at the place where it occurred. Whitespace
//! around the children of the four typed elements is layout and isn't kept;
//! inside any other element it is content.

use std::fmt;

use crate::emit::{DocVisitor, walk_outlines};
use crate::node::{DebugTags, Visitor, clear_spans, find_attr};
use crate::structure::Kind;

pub use crate::node::{AttrValue, Element, Leaf, LeafKind, OwnedAttrs, XmlNode};
pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// The XML declaration, `<?xml version="1.0" encoding="UTF-8"?>`.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct XmlDecl {
    pub version: String,
    /// The label of a Unicode encoding, or of another one in the WHATWG Encoding
    /// Standard that extends ASCII. The document is written in it. For any other
    /// label, the declaration and the document are written as UTF-8.
    pub encoding: Option<String>,
    pub standalone: Option<String>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct OpmlDoc {
    pub xml_decl: Option<XmlDecl>,
    /// What comes before `<opml>`, or the whole input if there is none.
    pub prolog: Vec<XmlNode>,
    pub opml: Option<Opml>,
    /// What comes after `</opml>`.
    pub epilog: Vec<XmlNode>,
    pub span: Span,
}

/// The `<opml>` element.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Opml {
    pub attrs: OwnedAttrs,
    pub children: Vec<OpmlItem>,
    pub self_closing: bool,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum OpmlItem {
    /// Only the first `<head>`; another one is a [`OpmlItem::Node`].
    Head(Head),
    /// Only the first `<body>`; another one is a [`OpmlItem::Node`].
    Body(Body),
    Node(XmlNode),
}

/// `<head>`: metadata about the document, one element per field.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Head {
    pub attrs: OwnedAttrs,
    pub children: Vec<XmlNode>,
    pub self_closing: bool,
    pub span: Span,
}

/// `<body>`: the top level of the outline.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Body {
    pub attrs: OwnedAttrs,
    pub children: Vec<OutlineItem>,
    pub self_closing: bool,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum OutlineItem {
    Outline(Outline),
    Node(XmlNode),
}

/// An `<outline>` element: a headline, a feed subscription, a link, or an
/// inclusion, depending on its attributes.
#[derive(Default)]
pub struct Outline {
    /// All attributes in source order. Applications may add their own.
    pub attrs: OwnedAttrs,
    pub children: Vec<OutlineItem>,
    /// Written `<outline/>` and not `<outline></outline>`. Ignored when there
    /// are children.
    pub self_closing: bool,
    pub span: Span,
}

impl OpmlDoc {
    /// An OPML 2.0 document in UTF-8.
    pub fn new(head: Head, outlines: impl IntoIterator<Item = Outline>) -> Self {
        let body = Body {
            children: outlines.into_iter().map(OutlineItem::Outline).collect(),
            ..Body::default()
        };
        OpmlDoc {
            xml_decl: Some(XmlDecl {
                version: "1.0".to_string(),
                encoding: Some("UTF-8".to_string()),
                ..XmlDecl::default()
            }),
            opml: Some(Opml {
                attrs: vec![("version".to_string(), "2.0".into())],
                children: vec![OpmlItem::Head(head), OpmlItem::Body(body)],
                ..Opml::default()
            }),
            ..OpmlDoc::default()
        }
    }

    /// The version of OPML the document declares.
    pub fn version(&self) -> Option<&str> {
        find_attr(&self.opml.as_ref()?.attrs, "version")
    }

    pub fn head(&self) -> Option<&Head> {
        self.opml.as_ref()?.children.iter().find_map(|c| match c {
            OpmlItem::Head(head) => Some(head),
            _ => None,
        })
    }

    pub fn body(&self) -> Option<&Body> {
        self.opml.as_ref()?.children.iter().find_map(|c| match c {
            OpmlItem::Body(body) => Some(body),
            _ => None,
        })
    }

    /// The top-level outlines.
    pub fn outlines(&self) -> impl Iterator<Item = &Outline> {
        outlines(self.body().map_or(&[], |body| &body.children))
    }

    pub fn strip_spans(&self) -> OpmlDoc {
        let mut doc = self.clone();
        doc.span = Span::NONE;
        if let Some(decl) = &mut doc.xml_decl {
            decl.span = Span::NONE;
        }
        clear_spans(doc.prolog.iter_mut().chain(&mut doc.epilog));
        if let Some(opml) = &mut doc.opml {
            opml.span = Span::NONE;
            for child in &mut opml.children {
                match child {
                    OpmlItem::Head(head) => {
                        head.span = Span::NONE;
                        clear_spans(&mut head.children);
                    }
                    OpmlItem::Body(body) => {
                        body.span = Span::NONE;
                        clear_outline_spans(&mut body.children);
                    }
                    OpmlItem::Node(node) => clear_spans([node]),
                }
            }
        }
        doc
    }
}

fn clear_outline_spans(items: &mut [OutlineItem]) {
    let mut pending: Vec<&mut OutlineItem> = items.iter_mut().collect();
    while let Some(item) = pending.pop() {
        match item {
            OutlineItem::Outline(outline) => {
                outline.span = Span::NONE;
                pending.extend(&mut outline.children);
            }
            OutlineItem::Node(node) => clear_spans([node]),
        }
    }
}

fn outlines(items: &[OutlineItem]) -> impl Iterator<Item = &Outline> {
    items.iter().filter_map(|item| match item {
        OutlineItem::Outline(outline) => Some(outline),
        OutlineItem::Node(_) => None,
    })
}

macro_rules! head_fields {
    ($($method:ident = $name:literal,)*) => {
        $(
            #[doc = concat!("The text of `<", $name, ">`.")]
            pub fn $method(&self) -> Option<String> {
                self.field($name)
            }
        )*
    };
}

impl Head {
    /// The text of the first field with this element name.
    pub fn field(&self, name: &str) -> Option<String> {
        self.children
            .iter()
            .filter_map(XmlNode::as_element)
            .find(|field| field.name == name)
            .map(Element::text)
    }

    pub fn with_field(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        let field = Element::new(name).with_text(value);
        self.children.push(field.into());
        self
    }

    head_fields! {
        title = "title",
        date_created = "dateCreated",
        date_modified = "dateModified",
        owner_name = "ownerName",
        owner_email = "ownerEmail",
        owner_id = "ownerId",
        docs = "docs",
        expansion_state = "expansionState",
        vert_scroll_state = "vertScrollState",
        window_top = "windowTop",
        window_left = "windowLeft",
        window_bottom = "windowBottom",
        window_right = "windowRight",
    }
}

impl Outline {
    pub fn new(text: impl Into<String>) -> Self {
        Outline {
            attrs: vec![("text".to_string(), text.into().into())],
            children: Vec::new(),
            self_closing: true,
            span: Span::NONE,
        }
    }

    pub fn with_attr(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.attrs.push((name.into(), value.into().into()));
        self
    }

    pub fn with_child(mut self, child: Outline) -> Self {
        self.children.push(OutlineItem::Outline(child));
        self
    }

    /// The nested outlines.
    pub fn outlines(&self) -> impl Iterator<Item = &Outline> {
        outlines(&self.children)
    }

    /// The value of the first attribute with this name.
    pub fn attr(&self, name: &str) -> Option<&str> {
        find_attr(&self.attrs, name)
    }

    /// `text`: what an outliner displays.
    ///
    /// The specification lets it contain HTML markup, but doesn't say how to
    /// tell markup from plain text that looks like it. This crate returns and
    /// writes the value as it is.
    pub fn text(&self) -> Option<&str> {
        self.attr("text")
    }

    /// `title`: usually the title of the feed that `xmlUrl` points at.
    pub fn title(&self) -> Option<&str> {
        self.attr("title")
    }

    /// `type`: how to interpret the other attributes, such as `rss`, `link` or
    /// `include`. Case doesn't matter.
    pub fn outline_type(&self) -> Option<&str> {
        self.attr("type")
    }

    /// `isComment`. `None` if absent or neither `true` nor `false`.
    pub fn is_comment(&self) -> Option<bool> {
        self.attr("isComment")?.parse().ok()
    }

    /// `isBreakpoint`. `None` if absent or neither `true` nor `false`.
    pub fn is_breakpoint(&self) -> Option<bool> {
        self.attr("isBreakpoint")?.parse().ok()
    }

    /// Whether [`Outline::outline_type`] is this one.
    pub fn is_type(&self, name: &str) -> bool {
        self.outline_type()
            .is_some_and(|t| t.eq_ignore_ascii_case(name))
    }

    pub fn created(&self) -> Option<&str> {
        self.attr("created")
    }

    pub fn category(&self) -> Option<&str> {
        self.attr("category")
    }

    /// `xmlUrl`: the address of a feed.
    pub fn xml_url(&self) -> Option<&str> {
        self.attr("xmlUrl")
    }

    /// `htmlUrl`: the web page a feed belongs to.
    pub fn html_url(&self) -> Option<&str> {
        self.attr("htmlUrl")
    }

    /// `description`: the description element of a feed.
    pub fn description(&self) -> Option<&str> {
        self.attr("description")
    }

    /// `language`: the language element of a feed.
    pub fn language(&self) -> Option<&str> {
        self.attr("language")
    }

    /// `version`: the format of a feed, such as `RSS2`.
    pub fn version(&self) -> Option<&str> {
        self.attr("version")
    }

    /// `url`: the target of an outline of type `link` or `include`.
    pub fn url(&self) -> Option<&str> {
        self.attr("url")
    }
}

// Loops instead of recursion, as for `Element`.

impl Clone for Outline {
    fn clone(&self) -> Self {
        let shallow = |outline: &Outline| Outline {
            attrs: outline.attrs.clone(),
            children: Vec::new(),
            self_closing: outline.self_closing,
            span: outline.span,
        };
        let mut open = vec![(shallow(self), self.children.iter())];
        loop {
            let (copy, rest) = open.last_mut().expect("returns with the last one");
            match rest.next() {
                Some(OutlineItem::Outline(child)) => {
                    open.push((shallow(child), child.children.iter()));
                }
                Some(OutlineItem::Node(node)) => {
                    copy.children.push(OutlineItem::Node(node.clone()));
                }
                None => {
                    let copy = std::mem::take(copy);
                    open.pop();
                    match open.last_mut() {
                        Some((parent, _)) => parent.children.push(OutlineItem::Outline(copy)),
                        None => return copy,
                    }
                }
            }
        }
    }
}

impl PartialEq for Outline {
    fn eq(&self, other: &Self) -> bool {
        let mut pending = vec![(self, other)];
        while let Some((a, b)) = pending.pop() {
            if a.attrs != b.attrs
                || a.self_closing != b.self_closing
                || a.span != b.span
                || a.children.len() != b.children.len()
            {
                return false;
            }
            for pair in a.children.iter().zip(&b.children) {
                match pair {
                    (OutlineItem::Outline(a), OutlineItem::Outline(b)) => pending.push((a, b)),
                    (OutlineItem::Node(a), OutlineItem::Node(b)) if a == b => {}
                    _ => return false,
                }
            }
        }
        true
    }
}

/// Shows the tree as a list of tags and text, without spans.
impl fmt::Debug for Outline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut tags = DebugTags::new(f);
        tags.start_typed(Kind::Outline, &self.attrs, self.self_closing);
        walk_outlines(&self.children, &mut tags);
        tags.end();
        tags.finish()
    }
}

impl DocVisitor for DebugTags<'_, '_> {
    fn decl(&mut self, _: &XmlDecl) {}

    fn start_typed(&mut self, kind: Kind, attrs: &OwnedAttrs, self_closing: bool) {
        self.start(kind.name(), attrs, self_closing);
    }
}

impl Drop for Outline {
    fn drop(&mut self) {
        let mut pending = std::mem::take(&mut self.children);
        while let Some(item) = pending.pop() {
            if let OutlineItem::Outline(mut outline) = item {
                pending.append(&mut outline.children);
            }
        }
    }
}
