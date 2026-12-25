#![no_main]

//! Parsing what `emit` wrote for an arbitrary AST gives the AST back.
//!
//! Text is arbitrary, since the writer escapes what looks like markup. The
//! generator keeps to trees that Textile can express: no neighboring text
//! nodes, no phrase within its own kind, at most one paragraph per item or
//! cell, and brackets around phrases that need them.

use libfuzzer_sys::fuzz_target;
use rescribe_format_api::{Emit, Parse};
use textile_fmt::emit::add_brackets;
use textile_fmt::{
    Block, BlockAttrs, DefinitionItem, DefinitionStyle, Inline, ListItem, PhraseKind, Span,
    TableCell, TableRow, TextileDoc,
};

const NONE: Span = Span::NONE;

const PHRASES: [PhraseKind; 10] = [
    PhraseKind::Strong,
    PhraseKind::Bold,
    PhraseKind::Emphasis,
    PhraseKind::Italic,
    PhraseKind::Deleted,
    PhraseKind::Inserted,
    PhraseKind::Superscript,
    PhraseKind::Subscript,
    PhraseKind::Citation,
    PhraseKind::Span,
];

struct Gen<'a> {
    data: &'a [u8],
}

impl Gen<'_> {
    fn byte(&mut self) -> u8 {
        let Some((&first, rest)) = self.data.split_first() else {
            return 0;
        };
        self.data = rest;
        first
    }

    fn below(&mut self, n: u8) -> u8 {
        self.byte() % n
    }

    /// Text made mostly of the characters that mean something in Textile.
    fn text(&mut self) -> String {
        const CHARS: &[u8] = b"ab1 *_-+^~%?@=\"!:;#|[](){}<>&./$'hp";
        let len = 1 + self.below(6);
        (0..len)
            .map(|_| CHARS[usize::from(self.byte()) % CHARS.len()] as char)
            .collect()
    }

    fn word(&mut self) -> String {
        let len = 1 + self.below(4);
        (0..len).map(|_| (b'a' + self.below(26)) as char).collect()
    }

    fn attrs(&mut self) -> BlockAttrs {
        let mut attrs = BlockAttrs::default();
        match self.below(6) {
            0 => attrs.class = Some(self.word()),
            1 => attrs.id = Some(self.word()),
            2 => attrs.style = Some(format!("{}: x", self.word())),
            3 => attrs.lang = Some(self.word()),
            _ => {}
        }
        attrs
    }

    fn inlines(&mut self, open: &mut Vec<PhraseKind>, in_link: bool) -> Vec<Inline> {
        let mut out: Vec<Inline> = Vec::new();
        for _ in 0..1 + self.below(3) {
            let inline = match self.below(8) {
                0 => Inline::Code(self.word(), NONE),
                1 | 2 if open.len() < 3 => {
                    let kind = PHRASES[usize::from(self.below(10))];
                    let delimiter = kind.delimiter().as_bytes()[0];
                    if open
                        .iter()
                        .any(|k| k.delimiter().as_bytes()[0] == delimiter)
                    {
                        continue;
                    }
                    open.push(kind);
                    let children = self.inlines(open, in_link);
                    open.pop();
                    Inline::Phrase {
                        kind,
                        attrs: self.attrs(),
                        cite: None,
                        bracketed: false,
                        children,
                        span: NONE,
                    }
                }
                3 if !in_link => Inline::Link {
                    url: format!("http://{}.org/", self.word()),
                    title: (self.below(2) == 0).then(|| self.word()),
                    attrs: self.attrs(),
                    bracketed: false,
                    children: self.inlines(&mut Vec::new(), true),
                    span: NONE,
                },
                _ if matches!(out.last(), Some(Inline::Text(..))) => continue,
                _ => Inline::Text(self.text(), NONE),
            };
            out.push(inline);
        }
        if out.is_empty() {
            out.push(Inline::Text(self.text(), NONE));
        }
        add_brackets(&mut out);
        out
    }

    fn paragraph(&mut self, attrs: BlockAttrs) -> Block {
        Block::Paragraph {
            inlines: self.inlines(&mut Vec::new(), false),
            attrs,
            bare: false,
            span: NONE,
        }
    }

    fn list(&mut self, depth: u8) -> Block {
        let items = (0..1 + self.below(3)).map(|_| {
            let mut blocks = vec![self.paragraph(BlockAttrs::default())];
            if depth < 3 && self.below(4) == 0 {
                blocks.push(self.list(depth + 1));
            }
            ListItem {
                attrs: self.attrs(),
                blocks,
                ..ListItem::default()
            }
        });
        let items = items.collect();
        Block::List {
            ordered: self.below(2) == 0,
            items,
            span: NONE,
        }
    }

    fn block(&mut self) -> Block {
        match self.below(7) {
            0 => Block::Heading {
                level: 1 + self.below(6),
                inlines: self.inlines(&mut Vec::new(), false),
                attrs: self.attrs(),
                span: NONE,
            },
            1 => self.list(1),
            2 => Block::CodeBlock {
                content: self.word(),
                preformatted: self.below(2) == 0,
                attrs: self.attrs(),
                span: NONE,
            },
            3 => {
                let columns = 1 + self.below(3);
                let rows = (0..1 + self.below(3)).map(|_| TableRow {
                    cells: (0..columns)
                        .map(|_| TableCell {
                            is_header: self.below(2) == 0,
                            attrs: self.attrs(),
                            blocks: vec![self.paragraph(BlockAttrs::default())],
                            ..TableCell::default()
                        })
                        .collect(),
                    ..TableRow::default()
                });
                Block::Table {
                    rows: rows.collect(),
                    attrs: self.attrs(),
                    summary: None,
                    caption: None,
                    columns: None,
                    span: NONE,
                }
            }
            4 => Block::Blockquote {
                blocks: vec![self.paragraph(BlockAttrs::default())],
                attrs: self.attrs(),
                cite: None,
                extended: false,
                span: NONE,
            },
            5 => Block::DefinitionList {
                style: if self.below(2) == 0 {
                    DefinitionStyle::Textile
                } else {
                    DefinitionStyle::RedCloth
                },
                items: [true, false]
                    .map(|is_term| DefinitionItem {
                        is_term,
                        blocks: vec![self.paragraph(BlockAttrs::default())],
                        ..DefinitionItem::default()
                    })
                    .into(),
                span: NONE,
            },
            _ => {
                let attrs = self.attrs();
                self.paragraph(attrs)
            }
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let mut g = Gen { data };
    let doc = TextileDoc {
        blocks: (0..1 + g.below(3)).map(|_| g.block()).collect(),
        span: NONE,
    };
    let output = doc.emit();
    let (again, _) = TextileDoc::parse(&output);
    assert_eq!(
        doc,
        again.strip_spans(),
        "emitted: {:?}",
        String::from_utf8_lossy(&output)
    );
});
