#![no_main]

//! An arbitrary OpmlDoc must survive emit and parse unchanged.

use libfuzzer_sys::fuzz_target;
use opml_fmt::{
    AttrValue, Element, Head, Leaf, LeafKind, OpmlDoc, Outline, OutlineItem, Severity, Span,
    XmlNode,
};
use rescribe_format_api::{Emit as _, Parse as _};

/// Encodings with and without the characters in the text.
const LABELS: [&str; 8] = [
    "UTF-8",
    "ISO-8859-1",
    "US-ASCII",
    "windows-1252",
    "Shift_JIS",
    "UTF-16",
    "UTF-16LE",
    "UTF-16BE",
];

struct Gen<'a> {
    data: &'a [u8],
    pos: usize,
    /// Each is reported, as its entity isn't declared.
    references: usize,
}

impl<'a> Gen<'a> {
    fn new(data: &'a [u8]) -> Self {
        Gen {
            data,
            pos: 0,
            references: 0,
        }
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

    /// Letters, whitespace and characters that need escaping. Never empty.
    fn text(&mut self, n: usize) -> String {
        const CHARS: [char; 16] = [
            'a', 'b', 'c', '\u{e9}', '\u{2014}', ' ', '\t', '\n', '\r', '&', '<', '>', '"', '\'',
            ']', ';',
        ];
        let raw: String = self
            .bytes(n)
            .iter()
            .map(|b| CHARS[usize::from(b % 16)])
            .collect();
        if raw.is_empty() { "x".to_string() } else { raw }
    }

    fn value(&mut self) -> AttrValue<'static> {
        let mut value = AttrValue::from(self.text(3));
        if self.byte() % 4 == 0 {
            value.push_reference("e");
            self.references += 1;
        }
        value
    }

    fn attrs(&mut self) -> Vec<(String, AttrValue<'static>)> {
        // The index keeps names on one element distinct.
        let count = self.byte() % 3;
        (0..count)
            .map(|i| (format!("a{i}"), self.value()))
            .collect()
    }

    fn element(&mut self, depth: u8) -> Element {
        let mut element = Element::new("app:x");
        element.attrs = self.attrs();
        // Text and elements alternate, since adjacent text nodes would merge.
        for _ in 0..self.byte() % 3 {
            element = element.with_text(self.text(4));
            if self.byte() % 4 == 0 {
                self.references += 1;
                element.children.push(XmlNode::Leaf(Leaf {
                    kind: LeafKind::EntityRef,
                    content: "e".to_string(),
                    span: Span::NONE,
                }));
            }
            element = if depth < 3 {
                let child = self.element(depth + 1);
                element.with_child(child)
            } else {
                element.with_child(Element::new("app:y"))
            };
        }
        element.self_closing = element.children.is_empty() && self.byte() % 2 == 0;
        element
    }

    fn outline(&mut self, depth: u8) -> Outline {
        let mut outline = Outline::default();
        outline.attrs = self.attrs();
        if depth < 3 {
            for _ in 0..self.byte() % 4 {
                outline.children.push(if self.byte() % 4 == 0 {
                    OutlineItem::Node(self.element(0).into())
                } else {
                    OutlineItem::Outline(self.outline(depth + 1))
                });
            }
        }
        outline.self_closing = outline.children.is_empty() && self.byte() % 2 == 0;
        outline
    }

    fn head(&mut self) -> Head {
        const FIELDS: [&str; 4] = ["title", "dateCreated", "ownerName", "futureField"];
        let mut head = Head::default();
        for name in &FIELDS[usize::from(self.byte() % 5)..] {
            head = head.with_field(*name, self.text(4));
        }
        head
    }
}

fuzz_target!(|data: &[u8]| {
    let mut g = Gen::new(data);
    let head = g.head();
    let count = g.byte() % 5;
    let outlines: Vec<Outline> = (0..count).map(|_| g.outline(0)).collect();
    let mut doc = OpmlDoc::new(head, outlines);
    if let Some(decl) = &mut doc.xml_decl {
        decl.encoding = Some(LABELS[usize::from(g.byte() % 8)].to_string());
    }

    let emitted = doc.emit();
    let (again, diagnostics) = OpmlDoc::parse(&emitted);
    let text = String::from_utf8_lossy(&emitted);
    let problems = diagnostics
        .iter()
        .filter(|d| d.severity != Severity::Info)
        .count();
    if diagnostics.len() < 1000 {
        assert_eq!(problems, g.references, "{diagnostics:?}\n{text}");
    }
    assert_eq!(doc, again.strip_spans(), "{text}");
});
