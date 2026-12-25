#![no_main]

//! An arbitrary EndNoteDoc must survive emit and parse unchanged.

use endnotexml_fmt::{AttrValue, Element, EndNoteDoc, Leaf, LeafKind, Span, XmlNode};
use libfuzzer_sys::fuzz_target;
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
    data: std::slice::Iter<'a, u8>,
    /// Each is reported, as its entity isn't declared.
    references: usize,
}

impl Gen<'_> {
    fn below(&mut self, limit: u8) -> u8 {
        self.data.next().copied().unwrap_or(0) % limit
    }

    /// Letters, whitespace and characters that need escaping. Never empty.
    fn text(&mut self) -> String {
        const CHARS: [char; 16] = [
            'a', 'b', 'c', '\u{e9}', '\u{2014}', ' ', '\t', '\n', '\r', '&', '<', '>', '"', '\'',
            ']', ';',
        ];
        (0..=self.below(4))
            .map(|_| CHARS[usize::from(self.below(16))])
            .collect()
    }

    fn value(&mut self) -> AttrValue<'static> {
        let mut value = AttrValue::from(self.text());
        if self.below(4) == 0 {
            value.push_reference("e");
            self.references += 1;
        }
        value
    }

    /// Text and elements alternate, since adjacent text nodes would merge.
    fn element(&mut self, depth: u8) -> Element {
        const NAMES: [&str; 8] = [
            "record", "titles", "title", "style", "urls", "url", "notes", "x:y",
        ];
        let mut element = Element::new(NAMES[usize::from(self.below(8))]);
        // The index keeps names on one element distinct.
        for i in 0..self.below(3) {
            element.attrs.push((format!("a{i}"), self.value()));
        }
        if depth < 5 {
            for _ in 0..self.below(4) {
                if self.below(2) == 0 {
                    element = element.with_text(self.text());
                }
                if self.below(4) == 0 {
                    self.references += 1;
                    element.children.push(XmlNode::Leaf(Leaf {
                        kind: LeafKind::EntityRef,
                        content: "e".to_string(),
                        span: Span::NONE,
                    }));
                }
                element = element.with_child(self.element(depth + 1));
            }
        }
        if self.below(2) == 0 {
            element = element.with_text(self.text());
        }
        element.self_closing = element.children.is_empty() && self.below(2) == 0;
        element
    }
}

fuzz_target!(|data: &[u8]| {
    let mut g = Gen {
        data: data.iter(),
        references: 0,
    };
    let count = g.below(4);
    let mut doc = EndNoteDoc::new((0..count).map(|_| g.element(0)));
    if let Some(decl) = &mut doc.xml_decl {
        decl.encoding = Some(LABELS[usize::from(g.below(8))].to_string());
    }

    let emitted = doc.emit();
    let (again, diagnostics) = EndNoteDoc::parse(&emitted);
    let text = String::from_utf8_lossy(&emitted);
    if diagnostics.len() < 1000 {
        assert_eq!(diagnostics.len(), g.references, "{diagnostics:?}\n{text}");
    }
    assert_eq!(doc, again.strip_spans(), "{text}");
});
