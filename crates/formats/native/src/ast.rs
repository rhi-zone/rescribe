//! AST types of the native format.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// A parsed native format document: its sections in source order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativeDoc {
    pub items: Vec<NativeItem>,
    /// Whether the input starts with a UTF-8 byte order mark.
    pub bom: bool,
    pub span: Span,
}

/// A section of a document. A well-formed document has at most one of each.
#[derive(Debug, Clone, PartialEq)]
pub enum NativeItem {
    Content(NativeNode),
    Metadata {
        props: Vec<NativeProp>,
        span: Span,
    },
    Resources {
        resources: Vec<NativeResource>,
        span: Span,
    },
}

impl NativeDoc {
    /// The root node: the first `content` section that is not a [stray
    /// token](NativeNode::is_stray).
    pub fn content(&self) -> Option<&NativeNode> {
        self.items.iter().find_map(|item| match item {
            NativeItem::Content(node) if !node.is_stray() => Some(node),
            _ => None,
        })
    }

    pub fn metadata(&self) -> impl Iterator<Item = &NativeProp> {
        self.items.iter().flat_map(|item| match item {
            NativeItem::Metadata { props, .. } => props.as_slice(),
            _ => &[],
        })
    }

    pub fn resources(&self) -> impl Iterator<Item = &NativeResource> {
        self.items.iter().flat_map(|item| match item {
            NativeItem::Resources { resources, .. } => resources.as_slice(),
            _ => &[],
        })
    }

    /// Reset all spans to [`Span::NONE`].
    pub fn strip_spans(mut self) -> Self {
        self.span = Span::NONE;
        for item in &mut self.items {
            match item {
                NativeItem::Content(node) => strip_node(node),
                NativeItem::Metadata { props, span } => {
                    *span = Span::NONE;
                    strip_props(props);
                }
                NativeItem::Resources { resources, span } => {
                    *span = Span::NONE;
                    for resource in resources {
                        resource.span = Span::NONE;
                        strip_props(&mut resource.props);
                    }
                }
            }
        }
        self
    }
}

/// A node: `kind( { key: value }) [ children ]`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativeNode {
    pub kind: String,
    pub props: Vec<NativeProp>,
    pub children: Vec<NativeNode>,
    pub span: Span,
}

impl NativeNode {
    pub fn new(kind: impl Into<String>) -> Self {
        NativeNode {
            kind: kind.into(),
            props: Vec::new(),
            children: Vec::new(),
            span: Span::NONE,
        }
    }

    /// The value of the last property named `key`.
    pub fn get(&self, key: &str) -> Option<&NativeValue> {
        get(&self.props, key)
    }

    /// Whether the parser made this node from a token it did not expect.
    pub fn is_stray(&self) -> bool {
        let is_native =
            |value: &NativeValue| matches!(value, NativeValue::String(s) if s == "native");
        self.kind == "raw_inline" && self.get("format").is_some_and(is_native)
    }

    /// Reset all spans to [`Span::NONE`].
    pub fn strip_spans(mut self) -> Self {
        strip_node(&mut self);
        self
    }
}

// Dropping nested `Vec`s recursively would overflow the stack on deep trees.
impl Drop for NativeNode {
    fn drop(&mut self) {
        let mut stack = std::mem::take(&mut self.children);
        while let Some(mut node) = stack.pop() {
            stack.append(&mut node.children);
        }
    }
}

/// A `key: value` pair.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativeProp {
    pub key: String,
    pub value: NativeValue,
    pub span: Span,
}

impl NativeProp {
    pub fn new(key: impl Into<String>, value: NativeValue) -> Self {
        NativeProp {
            key: key.into(),
            value,
            span: Span::NONE,
        }
    }
}

/// An embedded resource's description: `Resource { id: ..., mime: ..., size: ... }`.
/// The format does not hold the resource's data.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativeResource {
    pub props: Vec<NativeProp>,
    pub span: Span,
}

impl NativeResource {
    pub fn new(id: impl Into<String>, mime_type: impl Into<String>, size: usize) -> Self {
        NativeResource {
            props: vec![
                NativeProp::new("id", NativeValue::String(id.into())),
                NativeProp::new("mime", NativeValue::String(mime_type.into())),
                NativeProp::new(
                    "size",
                    NativeValue::Int(i64::try_from(size).unwrap_or(i64::MAX)),
                ),
            ],
            span: Span::NONE,
        }
    }

    pub fn id(&self) -> Option<&str> {
        self.str("id")
    }

    pub fn mime_type(&self) -> Option<&str> {
        self.str("mime")
    }

    pub fn size(&self) -> Option<usize> {
        match get(&self.props, "size") {
            Some(NativeValue::Int(size)) => usize::try_from(*size).ok(),
            _ => None,
        }
    }

    fn str(&self, key: &str) -> Option<&str> {
        match get(&self.props, key) {
            Some(NativeValue::String(value)) => Some(value),
            _ => None,
        }
    }
}

/// A value in native format properties.
#[derive(Debug, Clone, PartialEq)]
pub enum NativeValue {
    String(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    List(Vec<NativeValue>),
    Map(Vec<NativeProp>),
}

impl Default for NativeValue {
    fn default() -> Self {
        NativeValue::String(String::new())
    }
}

impl NativeValue {
    fn take_nested(&mut self, stack: &mut Vec<NativeValue>) {
        match self {
            NativeValue::List(items) => stack.append(items),
            NativeValue::Map(props) => stack.extend(props.drain(..).map(|p| p.value)),
            _ => {}
        }
    }
}

// See `NativeNode`'s.
impl Drop for NativeValue {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        self.take_nested(&mut stack);
        while let Some(mut value) = stack.pop() {
            value.take_nested(&mut stack);
        }
    }
}

fn get<'a>(props: &'a [NativeProp], key: &str) -> Option<&'a NativeValue> {
    props.iter().rev().find(|p| p.key == key).map(|p| &p.value)
}

fn strip_node(root: &mut NativeNode) {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        node.span = Span::NONE;
        strip_props(&mut node.props);
        stack.extend(node.children.iter_mut());
    }
}

fn strip_props(props: &mut [NativeProp]) {
    let mut stack: Vec<&mut NativeProp> = props.iter_mut().collect();
    let mut values: Vec<&mut NativeValue> = Vec::new();
    loop {
        if let Some(prop) = stack.pop() {
            prop.span = Span::NONE;
            values.push(&mut prop.value);
        } else if let Some(value) = values.pop() {
            match value {
                NativeValue::List(items) => values.extend(items),
                NativeValue::Map(props) => stack.extend(props),
                _ => {}
            }
        } else {
            return;
        }
    }
}
