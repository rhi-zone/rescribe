//! AST parser.

use crate::ast::{
    Diagnostic, NativeDoc, NativeItem, NativeNode, NativeProp, NativeResource, NativeValue,
    Severity, Span,
};
use crate::lex::Text;
use crate::scan::{Scanner, Sink};

/// Parse native format text into a [`NativeDoc`]. Infallible: malformed input
/// is kept as text and reported.
pub fn parse<I: AsRef<[u8]> + ?Sized>(input: &I) -> (NativeDoc, Vec<Diagnostic>) {
    let input = input.as_ref();
    let mut scanner = Scanner::new();
    let mut builder = Builder {
        input,
        bom: false,
        items: Vec::new(),
        stack: Vec::new(),
        diagnostics: Vec::new(),
    };
    if let Err(e) = std::str::from_utf8(input) {
        let start = e.valid_up_to();
        builder.diagnostics.push(
            Diagnostic::new(
                Severity::Error,
                "input is not valid UTF-8 from here on; invalid bytes become U+FFFD",
            )
            .with_span(Span::new(start, input.len()))
            .with_code("native::invalid-utf8"),
        );
    }
    while scanner.advance(input, true, &mut builder) {}
    let doc = NativeDoc {
        bom: builder.bom,
        items: builder.items,
        span: Span::new(0, input.len()),
    };
    (doc, builder.diagnostics)
}

enum Kind {
    Node(String),
    Metadata,
    Resources,
    Resource,
    List(Vec<NativeValue>),
    Map,
}

/// A construct whose end has not been reached.
struct Open {
    kind: Kind,
    start: usize,
    /// A property still without a value has the default one.
    props: Vec<NativeProp>,
    children: Vec<NativeNode>,
    resources: Vec<NativeResource>,
}

struct Builder<'a> {
    input: &'a [u8],
    bom: bool,
    items: Vec<NativeItem>,
    stack: Vec<Open>,
    diagnostics: Vec<Diagnostic>,
}

impl Builder<'_> {
    fn open(&mut self, kind: Kind, start: usize) {
        self.stack.push(Open {
            kind,
            start,
            props: Vec::new(),
            children: Vec::new(),
            resources: Vec::new(),
        });
    }

    fn set(&mut self, value: NativeValue, end: usize) {
        let Some(open) = self.stack.last_mut() else {
            return;
        };
        if let Kind::List(items) = &mut open.kind {
            items.push(value);
        } else if let Some(prop) = open.props.last_mut() {
            prop.value = value;
            prop.span.end = end;
        }
    }

    fn close(&mut self, end: usize) {
        let Some(open) = self.stack.pop() else {
            return;
        };
        let span = Span::new(open.start, end);
        match open.kind {
            Kind::Node(kind) => {
                let node = NativeNode {
                    kind,
                    props: open.props,
                    children: open.children,
                    span,
                };
                match self.stack.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => self.items.push(NativeItem::Content(node)),
                }
            }
            Kind::Metadata => self.items.push(NativeItem::Metadata {
                props: open.props,
                span,
            }),
            Kind::Resources => self.items.push(NativeItem::Resources {
                resources: open.resources,
                span,
            }),
            Kind::Resource => {
                if let Some(parent) = self.stack.last_mut() {
                    parent.resources.push(NativeResource {
                        props: open.props,
                        span,
                    });
                }
            }
            Kind::List(items) => self.set(NativeValue::List(items), end),
            Kind::Map => self.set(NativeValue::Map(open.props), end),
        }
    }
}

impl Sink for Builder<'_> {
    fn start_document(&mut self, bom: bool) {
        self.bom = bom;
    }

    fn end_document(&mut self) {}

    fn start_metadata(&mut self, start: usize) {
        self.open(Kind::Metadata, start);
    }

    fn end_metadata(&mut self, end: usize) {
        self.close(end);
    }

    fn start_resources(&mut self, start: usize) {
        self.open(Kind::Resources, start);
    }

    fn end_resources(&mut self, end: usize) {
        self.close(end);
    }

    fn start_resource(&mut self, start: usize) {
        self.open(Kind::Resource, start);
    }

    fn end_resource(&mut self, end: usize) {
        self.close(end);
    }

    fn start_node(&mut self, kind: Text, start: usize) {
        let kind = kind.decode(self.input).into_owned();
        self.open(Kind::Node(kind), start);
    }

    fn end_node(&mut self, end: usize) {
        self.close(end);
    }

    fn key(&mut self, key: Text, start: usize) {
        if let Some(open) = self.stack.last_mut() {
            open.props.push(NativeProp {
                key: key.decode(self.input).into_owned(),
                value: NativeValue::default(),
                span: Span::new(start, start),
            });
        }
    }

    fn string(&mut self, value: Text, end: usize) {
        let value = value.decode(self.input).into_owned();
        self.set(NativeValue::String(value), end);
    }

    fn int(&mut self, value: i64, end: usize) {
        self.set(NativeValue::Int(value), end);
    }

    fn float(&mut self, value: f64, end: usize) {
        self.set(NativeValue::Float(value), end);
    }

    fn bool(&mut self, value: bool, end: usize) {
        self.set(NativeValue::Bool(value), end);
    }

    // A value has no span of its own, so where it starts does not matter.
    fn start_list(&mut self) {
        self.open(Kind::List(Vec::new()), 0);
    }

    fn end_list(&mut self, end: usize) {
        self.close(end);
    }

    fn start_map(&mut self) {
        self.open(Kind::Map, 0);
    }

    fn end_map(&mut self, end: usize) {
        self.close(end);
    }

    fn problem(&mut self, code: &'static str, message: &'static str, start: usize, end: usize) {
        self.diagnostics.push(
            Diagnostic::new(Severity::Warning, message)
                .with_span(Span::new(start, end))
                .with_code(code),
        );
    }
}
