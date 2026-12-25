//! AST types for DocBook (and generic XML) documents.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// The XML declaration (`<?xml version="1.0" encoding="UTF-8"?>`).
///
/// `version` is empty if the source has none, which XML requires.
/// `encoding` also selects the byte encoding the writers produce; see
/// [`crate::Writer`].
#[derive(Clone, Debug, PartialEq, Default)]
pub struct XmlDecl {
    pub version: String,
    pub encoding: Option<String>,
    pub standalone: Option<String>,
    /// Pseudo-attributes that XML doesn't define.
    pub other: Vec<Attribute>,
}

/// A DocBook (or generic XML) document.
///
/// The tree is the XML structure only: elements, text, comments, CDATA
/// sections, processing instructions and references. Which element names mean
/// what is the `rescribe` module's concern.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct DocBookDoc {
    /// The `<?xml ... ?>` declaration, if the source had one.
    pub xml_decl: Option<XmlDecl>,
    /// Top-level nodes: usually a single root `Element`, plus any leading or
    /// trailing whitespace, comments, processing instructions and doctype.
    pub nodes: Vec<Node>,
}

impl DocBookDoc {
    pub fn strip_spans(&self) -> DocBookDoc {
        let mut doc = self.clone();
        let mut todo: Vec<&mut Node> = doc.nodes.iter_mut().collect();
        while let Some(node) = todo.pop() {
            *node.span_mut() = Span::NONE;
            if let Node::Element { children, .. } = node {
                todo.extend(children.iter_mut());
            }
        }
        doc
    }

    /// The root element, if the document has one.
    pub fn root(&self) -> Option<&Node> {
        self.nodes
            .iter()
            .find(|n| matches!(n, Node::Element { .. }))
    }
}

/// How an attribute's value was delimited in the source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AttrStyle {
    /// `name="value"`
    #[default]
    Double,
    /// `name='value'`
    Single,
    /// `name=value`. Legal in SGML DocBook, not in XML.
    Unquoted,
    /// `name` with no value. Legal in SGML DocBook, not in XML.
    Missing,
}

/// One attribute of an element.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Attribute {
    /// The name as written, including any namespace prefix.
    pub name: String,
    /// The value with references expanded and whitespace normalized (XML 1.0
    /// section 3.3.3). A reference that can't be resolved stays as `&name;`.
    pub value: String,
    /// Whether `value` has such an unresolved reference. Only `source` tells
    /// it from the same characters spelled `&amp;name;`.
    pub unresolved: bool,
    pub style: AttrStyle,
    /// The value as spelled in the source, present when `value` alone can't
    /// reproduce it: it had named entity references (other than the five
    /// predefined ones) or literal line breaks or tabs. The writers prefer it
    /// over `value`, so clear it when changing `value`.
    pub source: Option<String>,
}

impl Attribute {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Attribute {
            name: name.into(),
            value: value.into(),
            ..Attribute::default()
        }
    }
}

/// A node in the XML document tree.
///
/// Cloning, comparing and dropping a node don't recurse, so nesting depth is
/// bounded by memory and not by the stack. `Debug` does recurse.
#[derive(Debug)]
pub enum Node {
    /// An XML element with tag name, attributes, and children.
    Element {
        name: String,
        attrs: Vec<Attribute>,
        children: Vec<Node>,
        /// Whether an element without children was written `<foo/>` rather
        /// than `<foo></foo>`. Ignored when `children` is non-empty.
        self_closing: bool,
        span: Span,
    },
    /// Character data. Character references and the five predefined entities
    /// are expanded, and line breaks are `\n` (XML 1.0 section 2.11).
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
    /// `<!DOCTYPE ...>` declaration, verbatim, without the delimiters.
    Doctype { content: String, span: Span },
    /// A reference to a named entity other than the five predefined ones.
    EntityRef {
        name: String,
        /// What the entity stands for, from the document's own DOCTYPE or
        /// the standard ISO/HTML table, as XML: it can have markup, and `&`
        /// and `<` in text are escaped. References to other entities that
        /// the document declares are replaced already. See
        /// [`Node::expansion_nodes`] and [`Node::text_content`].
        ///
        /// `None` if neither declares the name, if it is external or
        /// recursive, or if the document's expansions add up to more than
        /// the limit that guards against entity bombs.
        expansion: Option<String>,
        span: Span,
    },
    /// XML written verbatim, without escaping. The parser never produces it;
    /// it lets a consumer splice in markup it already has as bytes.
    Raw { content: String, span: Span },
}

impl Node {
    pub fn span(&self) -> Span {
        match self {
            Node::Element { span, .. }
            | Node::Text { span, .. }
            | Node::Cdata { span, .. }
            | Node::Comment { span, .. }
            | Node::ProcessingInstruction { span, .. }
            | Node::Doctype { span, .. }
            | Node::EntityRef { span, .. }
            | Node::Raw { span, .. } => *span,
        }
    }

    fn span_mut(&mut self) -> &mut Span {
        match self {
            Node::Element { span, .. }
            | Node::Text { span, .. }
            | Node::Cdata { span, .. }
            | Node::Comment { span, .. }
            | Node::ProcessingInstruction { span, .. }
            | Node::Doctype { span, .. }
            | Node::EntityRef { span, .. }
            | Node::Raw { span, .. } => span,
        }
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
    pub fn attrs(&self) -> Option<&[Attribute]> {
        match self {
            Node::Element { attrs, .. } => Some(attrs),
            _ => None,
        }
    }

    /// The value of the attribute written as `name`, prefix included.
    pub fn get_attr(&self, name: &str) -> Option<&str> {
        self.attrs()?
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.value.as_str())
    }

    /// The nodes an [`Node::EntityRef`]'s replacement text stands for, or
    /// `None` for an unresolved reference and for every other node.
    pub fn expansion_nodes(&self) -> Option<Vec<Node>> {
        match self {
            Node::EntityRef {
                expansion: Some(text),
                ..
            } => Some(crate::parse::parse_fragment(text)),
            _ => None,
        }
    }

    /// Concatenation of all descendant text content, depth-first.
    pub fn text_content(&self) -> String {
        let mut out = String::new();
        walk(std::slice::from_ref(self), |visit| {
            let Visit::Enter(node) = visit else { return };
            match node {
                Node::Text { content, .. } | Node::Cdata { content, .. } => out.push_str(content),
                Node::EntityRef {
                    expansion: Some(text),
                    ..
                } if !text.contains(['<', '&']) => out.push_str(text),
                Node::EntityRef { .. } => {
                    // The expansion's own references are unresolved, so this
                    // recurses once.
                    for node in node.expansion_nodes().unwrap_or_default() {
                        out.push_str(&node.text_content());
                    }
                }
                _ => {}
            }
        });
        out
    }

    /// A copy of this node, with an element's children left out.
    fn clone_shallow(&self) -> Node {
        match self {
            Node::Element {
                name,
                attrs,
                self_closing,
                span,
                ..
            } => Node::Element {
                name: name.clone(),
                attrs: attrs.clone(),
                children: Vec::new(),
                self_closing: *self_closing,
                span: *span,
            },
            Node::Text { content, span } => Node::Text {
                content: content.clone(),
                span: *span,
            },
            Node::Cdata { content, span } => Node::Cdata {
                content: content.clone(),
                span: *span,
            },
            Node::Comment { content, span } => Node::Comment {
                content: content.clone(),
                span: *span,
            },
            Node::ProcessingInstruction { target, data, span } => Node::ProcessingInstruction {
                target: target.clone(),
                data: data.clone(),
                span: *span,
            },
            Node::Doctype { content, span } => Node::Doctype {
                content: content.clone(),
                span: *span,
            },
            Node::EntityRef {
                name,
                expansion,
                span,
            } => Node::EntityRef {
                name: name.clone(),
                expansion: expansion.clone(),
                span: *span,
            },
            Node::Raw { content, span } => Node::Raw {
                content: content.clone(),
                span: *span,
            },
        }
    }

    /// Whether two nodes are equal, an element's children aside.
    fn eq_shallow(&self, other: &Node) -> bool {
        if self.span() != other.span() {
            return false;
        }
        match (self, other) {
            (
                Node::Element {
                    name: a,
                    attrs: b,
                    self_closing: c,
                    ..
                },
                Node::Element {
                    name: x,
                    attrs: y,
                    self_closing: z,
                    ..
                },
            ) => a == x && b == y && c == z,
            (Node::Text { content: a, .. }, Node::Text { content: b, .. })
            | (Node::Cdata { content: a, .. }, Node::Cdata { content: b, .. })
            | (Node::Comment { content: a, .. }, Node::Comment { content: b, .. })
            | (Node::Doctype { content: a, .. }, Node::Doctype { content: b, .. })
            | (Node::Raw { content: a, .. }, Node::Raw { content: b, .. }) => a == b,
            (
                Node::ProcessingInstruction {
                    target: a, data: b, ..
                },
                Node::ProcessingInstruction {
                    target: x, data: y, ..
                },
            ) => a == x && b == y,
            (
                Node::EntityRef {
                    name: a,
                    expansion: b,
                    ..
                },
                Node::EntityRef {
                    name: x,
                    expansion: y,
                    ..
                },
            ) => a == x && b == y,
            _ => false,
        }
    }
}

impl Clone for Node {
    fn clone(&self) -> Node {
        let mut root = self.clone_shallow();
        // Elements whose children are still to be copied, with their copy.
        let mut todo = vec![(self, &mut root)];
        while let Some((from, to)) = todo.pop() {
            if let (Node::Element { children: from, .. }, Node::Element { children: to, .. }) =
                (from, to)
            {
                to.extend(from.iter().map(Node::clone_shallow));
                todo.extend(from.iter().zip(to.iter_mut()));
            }
        }
        root
    }
}

impl PartialEq for Node {
    fn eq(&self, other: &Node) -> bool {
        let mut todo = vec![(self, other)];
        while let Some((a, b)) = todo.pop() {
            if !a.eq_shallow(b) {
                return false;
            }
            if let (Some(a), Some(b)) = (a.children(), b.children()) {
                if a.len() != b.len() {
                    return false;
                }
                todo.extend(a.iter().zip(b));
            }
        }
        true
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let Node::Element { children, .. } = self else {
            return;
        };
        let mut todo = std::mem::take(children);
        while let Some(mut node) = todo.pop() {
            if let Node::Element { children, .. } = &mut node {
                todo.append(children);
            }
        }
    }
}

/// A step of [`walk`].
pub(crate) enum Visit<'a> {
    Enter(&'a Node),
    /// The end of an element for which [`is_empty_tag`] is false.
    Leave(&'a Node),
}

/// Whether a node is an element written as a single `<foo/>` tag.
pub(crate) fn is_empty_tag(node: &Node) -> bool {
    matches!(node, Node::Element { children, self_closing: true, .. } if children.is_empty())
}

/// Visit nodes in document order.
pub(crate) fn walk<'a>(nodes: &'a [Node], mut visit: impl FnMut(Visit<'a>)) {
    let mut open: Vec<(&'a Node, std::slice::Iter<'a, Node>)> = Vec::new();
    let mut siblings = nodes.iter();
    loop {
        if let Some(node) = siblings.next() {
            visit(Visit::Enter(node));
            if let Node::Element { children, .. } = node
                && !is_empty_tag(node)
            {
                open.push((node, std::mem::replace(&mut siblings, children.iter())));
            }
        } else if let Some((node, rest)) = open.pop() {
            visit(Visit::Leave(node));
            siblings = rest;
        } else {
            return;
        }
    }
}
