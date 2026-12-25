#![no_main]

//! docbook-fmt native AST roundtrip fuzz target.
//!
//! Constructs an arbitrary DocBookDoc from fuzz data, emits it to XML bytes,
//! parses back, and asserts structural equality (after strip_spans).
//!
//! Direction: arbitrary_docbook_ast → emit → parse → assert equality
//!
use docbook_fmt::{AttrStyle, Attribute, DocBookDoc, Node};
use libfuzzer_sys::fuzz_target;
use rescribe_format_api::{Emit as _, Parse as _};

struct Gen<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Gen<'a> {
    fn new(data: &'a [u8]) -> Self {
        Gen { data, pos: 0 }
    }

    fn byte(&mut self) -> u8 {
        if self.pos < self.data.len() {
            let b = self.data[self.pos];
            self.pos += 1;
            b
        } else {
            0
        }
    }

    fn bytes(&mut self, n: usize) -> &[u8] {
        let start = self.pos;
        let end = (self.pos + n).min(self.data.len());
        self.pos = end;
        &self.data[start..end]
    }

    /// Lowercase ASCII letters only — never empty, never contains any
    /// character that requires XML escaping or could form markup (`<`, `&`,
    /// `"`, `-`, `]`, whitespace).
    fn safe_text(&mut self, n: usize) -> String {
        let raw: String = self
            .bytes(n)
            .iter()
            .map(|b| ((*b % 26) + b'a') as char)
            .collect();
        if raw.is_empty() { "x".to_string() } else { raw }
    }

    /// Text with characters that need escaping. Never empty.
    fn any_text(&mut self, n: usize) -> String {
        const CHARS: [char; 16] = [
            'a', 'b', ' ', '<', '>', '&', '"', '\'', '\n', '\r', '\t', ']', '-', ';', '\u{e9}', '/',
        ];
        let raw: String = self
            .bytes(n)
            .iter()
            .map(|b| CHARS[usize::from(*b % 16)])
            .collect();
        if raw.is_empty() { "x".to_string() } else { raw }
    }

    /// A valid XML name. The prefix keeps it apart from `xml*` and, for
    /// entities, from the names that the crate can resolve.
    fn safe_name(&mut self, prefix: &str, n: usize) -> String {
        format!("{prefix}{}", self.safe_text(n))
    }

    fn attrs(&mut self) -> Vec<Attribute> {
        let count = self.byte() % 3;
        // The index keeps the names distinct, as XML requires.
        (0..count)
            .map(|i| {
                let name = format!("{}{i}", self.safe_name("a", 3));
                let style = match self.byte() % 2 {
                    0 => AttrStyle::Double,
                    _ => AttrStyle::Single,
                };
                let mut attr = Attribute::new(name, self.any_text(3));
                attr.style = style;
                attr
            })
            .collect()
    }

    /// A leaf node that is never `Text` — used to break up runs of text so
    /// two adjacent `Text` nodes (which the parser would merge back into
    /// one) never appear in the generated tree.
    fn non_text_leaf(&mut self) -> Node {
        match self.byte() % 3 {
            0 => Node::Comment {
                content: self.safe_text(4),
                span: docbook_fmt::Span::NONE,
            },
            1 => Node::Cdata {
                content: self.safe_text(4),
                span: docbook_fmt::Span::NONE,
            },
            _ => Node::EntityRef {
                // No standard entity name starts like this.
                name: self.safe_name("qq", 3),
                expansion: None,
                span: docbook_fmt::Span::NONE,
            },
        }
    }

    fn node(&mut self, depth: u8) -> Node {
        if depth > 2 {
            return Node::Text {
                content: self.any_text(3),
                span: docbook_fmt::Span::NONE,
            };
        }
        match self.byte() % 5 {
            0 => Node::Text {
                content: self.any_text(3),
                span: docbook_fmt::Span::NONE,
            },
            1 | 2 => Node::Element {
                name: self.safe_name("n", 4),
                attrs: self.attrs(),
                children: self.children(depth + 1),
                self_closing: false,
                span: docbook_fmt::Span::NONE,
            },
            _ => self.non_text_leaf(),
        }
    }

    fn children(&mut self, depth: u8) -> Vec<Node> {
        let count = (self.byte() % 3) + 1;
        let mut out: Vec<Node> = Vec::new();
        for _ in 0..count {
            let mut n = self.node(depth);
            // Never allow two adjacent Text nodes — the parser coalesces
            // consecutive text runs into a single node, so generating two
            // in a row would make the "expected" tree diverge from what
            // parse() actually produces.
            if matches!(n, Node::Text { .. }) && matches!(out.last(), Some(Node::Text { .. })) {
                n = self.non_text_leaf();
            }
            out.push(n);
        }
        out
    }
}

fuzz_target!(|data: &[u8]| {
    if data.len() < 4 {
        return;
    }

    let mut g = Gen::new(data);

    let mut nodes: Vec<Node> = Vec::new();
    if g.byte() % 2 == 0 {
        nodes.push(Node::Doctype {
            content: g.safe_text(6),
            span: docbook_fmt::Span::NONE,
        });
    }
    if g.byte() % 2 == 0 {
        nodes.push(Node::ProcessingInstruction {
            target: g.safe_name("p", 3),
            data: g.safe_text(3),
            span: docbook_fmt::Span::NONE,
        });
    }
    nodes.push(Node::Element {
        name: g.safe_name("n", 4),
        attrs: g.attrs(),
        children: g.children(0),
        self_closing: false,
        span: docbook_fmt::Span::NONE,
    });

    let doc = DocBookDoc {
        xml_decl: None,
        nodes,
    };

    // Emit — must not panic.
    let emitted = doc.emit();

    // Parse back — must not panic.
    let (doc2, mut diags) = DocBookDoc::parse(&emitted);
    // The generated references have no declarations.
    diags.retain(|d| d.code != "docbook::unresolved-entity");
    assert!(
        diags.is_empty(),
        "unexpected diagnostics reparsing generated document: {diags:?}\nemitted: {}",
        String::from_utf8_lossy(&emitted)
    );

    assert_eq!(
        doc.strip_spans(),
        doc2.strip_spans(),
        "docbook-fmt roundtrip mismatch\n  emitted: {}",
        String::from_utf8_lossy(&emitted)
    );
});
