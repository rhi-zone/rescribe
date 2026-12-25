//! AST types for JATS (and generic XML) documents.

use std::borrow::Cow;
use std::fmt;

use crate::events::{Event, TreeEvents, collect_doc};

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// The XML declaration (`<?xml version="1.0" encoding="UTF-8"?>`).
///
/// One that isn't well-formed is a [`Node::ProcessingInstruction`] with the target `xml` instead.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct XmlDecl {
    pub version: String,
    /// The encoding the source named. Documents are always written as UTF-8, and say so.
    pub encoding: Option<String>,
    pub standalone: Option<String>,
    pub span: Span,
}

/// A JATS (or generic XML) document.
///
/// This AST represents any XML document as a tree of elements, text, comments, CDATA sections, and
/// processing instructions. What the JATS element names mean is the concern of the `rescribe`
/// module.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct JatsDoc {
    /// The `<?xml ... ?>` declaration, if the source had one.
    pub xml_decl: Option<XmlDecl>,
    /// Top-level nodes: usually a single root `Element`, plus any leading or
    /// trailing comments / processing instructions / doctype.
    pub nodes: Vec<Node>,
}

impl JatsDoc {
    pub fn strip_spans(&self) -> JatsDoc {
        collect_doc(self.to_events())
    }

    /// The root element, if the document has one.
    pub fn root(&self) -> Option<&Node> {
        self.nodes
            .iter()
            .find(|n| matches!(n, Node::Element { .. }))
    }
}

/// An attribute of an element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute<'a> {
    /// As written, namespace prefix included.
    pub name: Cow<'a, str>,
    pub value: AttrValue<'a>,
    /// The tag doesn't have this attribute: its value is the default that the doctype declares.
    /// It isn't written.
    pub is_default: bool,
}

impl<'a> Attribute<'a> {
    pub fn new(name: impl Into<Cow<'a, str>>, value: impl Into<AttrValue<'a>>) -> Self {
        Attribute {
            name: name.into(),
            value: value.into(),
            is_default: false,
        }
    }

    pub fn into_owned(self) -> Attribute<'static> {
        Attribute {
            name: Cow::Owned(self.name.into_owned()),
            value: self.value.into_owned(),
            is_default: self.is_default,
        }
    }

    pub(crate) fn borrowed(&self) -> Attribute<'_> {
        Attribute {
            name: Cow::Borrowed(&self.name),
            value: self.value.borrowed(),
            is_default: self.is_default,
        }
    }
}

/// The value of an attribute, normalized as XML requires (section 3.3.3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttrValue<'a> {
    Text(Cow<'a, str>),
    /// A value with references that couldn't be resolved.
    Mixed(Vec<AttrPart<'a>>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttrPart<'a> {
    Text(Cow<'a, str>),
    /// The entity's name; see [`Node::EntityRef`].
    EntityRef(Cow<'a, str>),
}

impl<'a> AttrValue<'a> {
    /// The value as text, in which references appear as `&name;`.
    pub fn text(&self) -> Cow<'_, str> {
        match self {
            AttrValue::Text(text) => Cow::Borrowed(text),
            AttrValue::Mixed(_) => Cow::Owned(self.to_string()),
        }
    }

    pub fn into_owned(self) -> AttrValue<'static> {
        let own = |text: Cow<'a, str>| Cow::Owned(text.into_owned());
        match self {
            AttrValue::Text(text) => AttrValue::Text(own(text)),
            AttrValue::Mixed(parts) => AttrValue::Mixed(
                parts
                    .into_iter()
                    .map(|part| match part {
                        AttrPart::Text(text) => AttrPart::Text(own(text)),
                        AttrPart::EntityRef(name) => AttrPart::EntityRef(own(name)),
                    })
                    .collect(),
            ),
        }
    }

    fn borrowed(&self) -> AttrValue<'_> {
        match self {
            AttrValue::Text(text) => AttrValue::Text(Cow::Borrowed(text)),
            AttrValue::Mixed(parts) => AttrValue::Mixed(
                parts
                    .iter()
                    .map(|part| match part {
                        AttrPart::Text(text) => AttrPart::Text(Cow::Borrowed(text)),
                        AttrPart::EntityRef(name) => AttrPart::EntityRef(Cow::Borrowed(name)),
                    })
                    .collect(),
            ),
        }
    }
}

impl fmt::Display for AttrValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AttrValue::Text(text) => f.write_str(text),
            AttrValue::Mixed(parts) => parts.iter().try_for_each(|part| match part {
                AttrPart::Text(text) => f.write_str(text),
                AttrPart::EntityRef(name) => write!(f, "&{name};"),
            }),
        }
    }
}

impl<'a> From<Cow<'a, str>> for AttrValue<'a> {
    fn from(text: Cow<'a, str>) -> Self {
        AttrValue::Text(text)
    }
}

impl<'a> From<&'a str> for AttrValue<'a> {
    fn from(text: &'a str) -> Self {
        AttrValue::Text(Cow::Borrowed(text))
    }
}

impl From<String> for AttrValue<'_> {
    fn from(text: String) -> Self {
        AttrValue::Text(Cow::Owned(text))
    }
}

/// A node in the XML document tree.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// An XML element. Names are as written, namespace prefix included.
    Element {
        name: String,
        attrs: Vec<Attribute<'static>>,
        children: Vec<Node>,
        /// Whether an element without children is written `<a/>` rather than `<a></a>`. Of no
        /// effect if there are children.
        self_closing: bool,
        span: Span,
    },
    /// A whole run of character data, with references replaced by what they stand for. Line ends
    /// are `\n`, as XML requires of a parser.
    Text { content: String, span: Span },
    /// `<![CDATA[ ... ]]>` section.
    Cdata { content: String, span: Span },
    /// `<!-- comment -->`.
    Comment { content: String, span: Span },
    /// `<?target data?>` processing instruction.
    ProcessingInstruction {
        target: String,
        data: String,
        span: Span,
    },
    /// What stands between `<!DOCTYPE` and its `>`, internal subset included.
    Doctype { content: String, span: Span },
    /// A reference (`&name;`) to an entity that has no known replacement text, or one that can't
    /// be put into a text node: because it contains markup, refers to itself, or would expand to
    /// an unreasonable size. All other references are part of [`Node::Text`].
    EntityRef { name: String, span: Span },
    /// XML written as is. The parser produces it for what is malformed and has no other node: an
    /// end tag that closes nothing, and a comment with `--` in it or `-` at its end.
    Raw { content: String, span: Span },
}

// The derived drop would recurse, and overflow the stack on deeply nested input.
impl Drop for Node {
    fn drop(&mut self) {
        let Node::Element { children, .. } = self else {
            return;
        };
        let mut pending = std::mem::take(children);
        while let Some(mut node) = pending.pop() {
            if let Node::Element { children, .. } = &mut node {
                pending.append(children);
            }
        }
    }
}

impl Node {
    pub fn strip_spans(&self) -> Node {
        collect_doc(TreeEvents::of_nodes(std::slice::from_ref(self)))
            .nodes
            .remove(0)
    }

    /// The element name, if this is an `Element`.
    pub fn name(&self) -> Option<&str> {
        match self {
            Node::Element { name, .. } => Some(name),
            _ => None,
        }
    }

    /// The children, if this is an `Element`.
    pub fn children(&self) -> Option<&[Node]> {
        match self {
            Node::Element { children, .. } => Some(children),
            _ => None,
        }
    }

    /// The attributes, if this is an `Element`.
    pub fn attrs(&self) -> Option<&[Attribute<'static>]> {
        match self {
            Node::Element { attrs, .. } => Some(attrs),
            _ => None,
        }
    }

    /// The value of the attribute written with this name, namespace prefix included. A reference
    /// in it that couldn't be resolved appears as `&name;`.
    pub fn get_attr(&self, name: &str) -> Option<Cow<'_, str>> {
        let attribute = self.attrs()?.iter().find(|a| a.name == name)?;
        Some(attribute.value.text())
    }

    /// Concatenation of all descendant text content, depth-first.
    pub fn text_content(&self) -> String {
        TreeEvents::of_nodes(std::slice::from_ref(self))
            .filter_map(|event| match event {
                Event::Text(text) | Event::Cdata(text) => Some(text),
                _ => None,
            })
            .collect()
    }
}
