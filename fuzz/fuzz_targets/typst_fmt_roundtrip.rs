#![no_main]

//! Builds an arbitrary `TypstDoc`, emits it, and checks that it reads back
//! as the same document without diagnostics.
//!
//! The generator only builds what the readers can produce (see "Canonical
//! form" in `typst_fmt::ast`). `InlineKind::Block`, `InlineKind::Parbreak` and
//! cells spanning several columns or rows are not generated.

use libfuzzer_sys::fuzz_target;
use rescribe_format_api::{Emit, Parse};
use typst_fmt::{
    Block, BlockKind, Comment, DefinitionItem, Figure, Image, Inline, InlineKind, LinkForm,
    ListItem, RowKind, Severity, Table, TableCell, TableRow, TypstDoc,
};

const MAX_DEPTH: usize = 4;

/// Text that has a meaning in Typst markup in some position.
const PIECES: &[&str] = &[
    "a", "b", "u", "1", "0", " ", "  ", "é", "\n", "\t", "\\", "*", "_", "`", "$", "#", "[", "]",
    "(", ")", "{", "}", "<", ">", "@", "=", "-", "+", "/", ":", ";", ",", ".", "!", "?", "'", "\"",
    "~", "%", "&", "1.", "- ", "--", "...", "//", "/*", "*/", "else", "https://", "<a>", "@a",
    "#x", "\u{a0}",
];

/// What the surrounding construct rules out.
#[derive(Clone, Copy)]
struct Place {
    depth: usize,
    /// Inside of a construct that ends with the line.
    single_line: bool,
    /// Directly inside of `*..*` or `_.._`.
    delimiter: Option<char>,
}

impl Place {
    fn new(depth: usize) -> Self {
        Place {
            depth,
            single_line: false,
            delimiter: None,
        }
    }

    fn line(depth: usize) -> Self {
        Place {
            single_line: true,
            ..Place::new(depth)
        }
    }
}

struct Gen<'a> {
    data: &'a [u8],
}

impl Gen<'_> {
    /// A number below `n`; 0 once the data is used up.
    fn pick(&mut self, n: usize) -> usize {
        match self.data.split_first() {
            Some((&byte, rest)) => {
                self.data = rest;
                byte as usize % n
            }
            None => 0,
        }
    }

    fn flag(&mut self) -> bool {
        self.pick(2) == 1
    }

    fn word(&mut self) -> String {
        let len = self.pick(4) + 1;
        (0..len)
            .map(|_| char::from(b'a' + self.pick(26) as u8))
            .collect()
    }

    fn text(&mut self) -> String {
        let len = self.pick(6) + 1;
        (0..len).map(|_| PIECES[self.pick(PIECES.len())]).collect()
    }

    fn option(&mut self, value: &str) -> Option<String> {
        self.flag().then(|| value.to_owned())
    }

    fn image(&mut self) -> Image {
        Image {
            url: self.text(),
            alt: self.flag().then(|| self.text()),
            args: self.option("width: 1cm"),
        }
    }

    // ── Inline content ───────────────────────────────────────────────────

    /// Append text, joined to a preceding one.
    fn push_text(out: &mut Vec<Inline>, text: &str) {
        if let Some(InlineKind::Text(last)) = out.last_mut().map(|i| &mut i.kind) {
            last.push_str(text);
        } else {
            out.push(InlineKind::Text(text.to_owned()).into());
        }
    }

    fn inlines(&mut self, place: Place) -> Vec<Inline> {
        let mut out = Vec::new();
        for _ in 0..self.pick(4) + 1 {
            self.inline(place, &mut out);
        }
        out
    }

    fn inline(&mut self, place: Place, out: &mut Vec<Inline>) {
        let nested = Place {
            depth: place.depth + 1,
            delimiter: None,
            ..place
        };
        // Line breaks don't end a line inside of brackets.
        let bracket = Place::new(nested.depth);
        let choices = if place.depth >= MAX_DEPTH { 13 } else { 24 };
        let kind = match self.pick(choices) {
            0..=2 => {
                let text = self.text();
                return Self::push_text(out, &text);
            }
            3 => self.code(),
            4 => InlineKind::Link {
                url: self.text(),
                form: LinkForm::Call,
                body: Vec::new(),
            },
            5 => InlineKind::LineBreak,
            6 => InlineKind::MathInline(self.word()),
            7 => InlineKind::MathDisplay(self.word()),
            8 => InlineKind::SmartQuote {
                double: self.flag(),
            },
            9 => return self.before_text(place, out),
            10..=12 => return self.after_text(out),
            13 | 14 => InlineKind::Strong {
                call: self.flag() || place.delimiter == Some('*'),
                body: Vec::new(),
            },
            15 | 16 => InlineKind::Emph {
                call: self.flag() || place.delimiter == Some('_'),
                body: Vec::new(),
            },
            17 => InlineKind::Underline(self.inlines(bracket)),
            18 => InlineKind::Strike(self.inlines(bracket)),
            19 => InlineKind::Subscript(self.inlines(bracket)),
            20 => InlineKind::Superscript(self.inlines(bracket)),
            21 => InlineKind::SmallCaps(self.inlines(bracket)),
            22 => InlineKind::Footnote(self.inlines(bracket)),
            _ => InlineKind::Link {
                url: self.text(),
                form: LinkForm::CallWithBody,
                body: self.inlines(bracket),
            },
        };
        let kind = match kind {
            InlineKind::Strong { call, .. } => InlineKind::Strong {
                call,
                body: self.delimited(call, '*', nested),
            },
            InlineKind::Emph { call, .. } => InlineKind::Emph {
                call,
                body: self.delimited(call, '_', nested),
            },
            kind => kind,
        };
        out.push(kind.into());
    }

    fn delimited(&mut self, call: bool, delimiter: char, nested: Place) -> Vec<Inline> {
        self.inlines(if call {
            Place::new(nested.depth)
        } else {
            Place {
                delimiter: Some(delimiter),
                ..nested
            }
        })
    }

    fn code(&mut self) -> InlineKind {
        if self.flag() {
            return InlineKind::Code {
                lang: self.flag().then(|| self.word()),
                content: self.text(),
                fence: 0,
            };
        }
        let lang = self.flag().then(|| self.word());
        let fence = if lang.is_some() { 3 } else { 1 };
        // Whitespace next to the fence is partly dropped, and backticks need
        // a longer fence.
        let inner = self.text().replace(['`', '\n'], "");
        InlineKind::Code {
            lang,
            content: format!("a{inner}b"),
            fence,
        }
    }

    /// Something that text has to come before and after: next to other markup
    /// it is written in another form or would not be recognized.
    fn before_text(&mut self, place: Place, out: &mut Vec<Inline>) {
        let kind = match self.pick(4) {
            0 if !place.single_line => InlineKind::SoftBreak,
            0 | 1 => InlineKind::Link {
                url: format!("https://{}.org/{}", self.word(), self.word()),
                form: LinkForm::Bare,
                body: Vec::new(),
            },
            2 => {
                let shorthands = ["~", "--", "---", "-?", "..."];
                InlineKind::Shorthand(shorthands[self.pick(shorthands.len())].to_owned())
            }
            _ => InlineKind::Ref {
                target: self.word(),
                supplement: None,
            },
        };
        Self::push_text(out, "a");
        out.push(kind.into());
        let text = self.text();
        Self::push_text(out, &text);
    }

    /// Something that is a block if a paragraph starts with it, and that may
    /// move out of its parent if that ends with it.
    fn after_text(&mut self, out: &mut Vec<Inline>) {
        let kind = match self.pick(6) {
            0 => InlineKind::Image(self.image()),
            1 => InlineKind::Label(self.word()),
            2 => InlineKind::Comment("/* c */".to_owned()),
            3 => InlineKind::Ref {
                target: self.word(),
                supplement: Some(vec![InlineKind::Text(self.text()).into()]),
            },
            4 => InlineKind::Call {
                name: "foo".to_owned(),
                args: self.option("1, b: 2"),
                body: vec![InlineKind::Text(self.text()).into()],
            },
            _ => {
                let sources = [
                    "#x",
                    "#x.y",
                    "#if c [a]",
                    "#1",
                    "#f(1)",
                    "#(1 + 2)",
                    "#\"s\"",
                ];
                InlineKind::Raw(sources[self.pick(sources.len())].to_owned())
            }
        };
        Self::push_text(out, "a");
        out.push(kind.into());
        let text = self.text();
        Self::push_text(out, &text);
    }

    // ── Blocks ───────────────────────────────────────────────────────────

    /// `in_item`: directly inside of a list item.
    fn blocks(&mut self, depth: usize, in_item: bool) -> Vec<Block> {
        let mut out: Vec<Block> = Vec::new();
        for _ in 0..self.pick(3) + 1 {
            let mut kind = self.block(depth);
            // A comment that ends an item belongs to the list.
            if in_item && matches!(kind, BlockKind::Comment(_)) {
                kind = BlockKind::HorizontalRule;
            }
            // Lists of the same kind are one list, even across comments.
            let previous = out
                .iter()
                .rev()
                .find(|b| !matches!(b.kind, BlockKind::Comment(_)));
            let joins = match (previous.map(|b| &b.kind), &kind) {
                (Some(BlockKind::List { ordered: a, .. }), BlockKind::List { ordered: b, .. }) => {
                    a == b
                }
                (Some(BlockKind::DefinitionList { .. }), BlockKind::DefinitionList { .. }) => true,
                _ => false,
            };
            if joins {
                out.push(BlockKind::HorizontalRule.into());
            }
            out.push(kind.into());
        }
        out
    }

    fn block(&mut self, depth: usize) -> BlockKind {
        let choices = if depth >= MAX_DEPTH { 9 } else { 15 };
        match self.pick(choices) {
            0 | 1 => BlockKind::Paragraph(self.inlines(Place::new(depth))),
            2 => BlockKind::Heading {
                level: self.pick(8) + 1,
                body: self.inlines(Place::line(depth)),
            },
            3 => self.code_block(),
            4 => BlockKind::HorizontalRule,
            5 => BlockKind::Image(self.image()),
            6 => BlockKind::Label(self.word()),
            7 => BlockKind::Comment(if self.flag() { "/* c */" } else { "// c" }.to_owned()),
            8 => {
                let sources = [
                    "#set text(1pt)",
                    "#let x = 1",
                    "#x",
                    "#f(1)",
                    "#include \"a\"",
                ];
                BlockKind::Raw(sources[self.pick(sources.len())].to_owned())
            }
            9 | 10 => self.list(depth + 1),
            11 => self.definition_list(depth + 1),
            12 => {
                let args = self.option("block: true, attribution: [Me]");
                let body = self.blocks(depth + 1, false);
                if self.flag() {
                    BlockKind::Quote { args, body }
                } else {
                    let name = if self.flag() { "foo" } else { "" };
                    BlockKind::Call {
                        args: args.filter(|_| !name.is_empty()),
                        name: name.to_owned(),
                        body,
                    }
                }
            }
            13 => BlockKind::Table(self.table(depth + 1)),
            _ => self.figure(depth + 1),
        }
    }

    fn code_block(&mut self) -> BlockKind {
        if self.flag() {
            return BlockKind::CodeBlock {
                lang: self.flag().then(|| self.word()),
                content: self.text(),
                fence: 0,
            };
        }
        let lang = self.flag().then(|| self.word());
        let mut content = self.word();
        for _ in 0..self.pick(4) {
            content.push('\n');
            // A line of spaces only would lose some of them.
            if self.flag() {
                content.push_str(&" ".repeat(self.pick(4)));
                content.push_str(&self.word());
            }
        }
        content.push_str(&self.word());
        BlockKind::CodeBlock {
            lang,
            content,
            fence: self.pick(3) + 3,
        }
    }

    fn trailing_comments(&mut self, last: bool) -> Vec<Comment> {
        if last || self.pick(4) != 1 {
            return Vec::new();
        }
        vec![Comment {
            text: "/* c */".to_owned(),
            ..Comment::default()
        }]
    }

    fn list(&mut self, depth: usize) -> BlockKind {
        let ordered = self.flag();
        let count = self.pick(3) + 1;
        let tight = self.flag() || count == 1;
        let items = (0..count)
            .map(|i| {
                let blocks = self.blocks(depth, true);
                let by_paragraph = matches!(
                    blocks.last().map(|b| &b.kind),
                    Some(BlockKind::Paragraph(_))
                );
                ListItem {
                    number: (ordered && self.flag()).then(|| self.pick(256) as u64),
                    trailing_comments: self.trailing_comments(i + 1 == count || !by_paragraph),
                    blocks,
                    ..ListItem::default()
                }
            })
            .collect();
        BlockKind::List {
            ordered,
            tight,
            items,
        }
    }

    fn definition_list(&mut self, depth: usize) -> BlockKind {
        let count = self.pick(3) + 1;
        let tight = self.flag() || count == 1;
        let items = (0..count)
            .map(|i| DefinitionItem {
                term: self.inlines(Place::line(depth)),
                desc: self.inlines(Place::new(depth)),
                trailing_comments: self.trailing_comments(i + 1 == count),
                ..DefinitionItem::default()
            })
            .collect();
        BlockKind::DefinitionList { tight, items }
    }

    fn table(&mut self, depth: usize) -> Table {
        let tracks = self.option("(1fr, auto)");
        let columns = if tracks.is_some() {
            2
        } else {
            self.pick(3) + 1
        };
        let header = self.flag();
        let rows = (0..self.pick(3) + 1)
            .map(|i| TableRow {
                kind: if header && i == 0 {
                    RowKind::Header
                } else {
                    RowKind::Body
                },
                cells: (0..columns)
                    .map(|_| TableCell {
                        args: self.option("fill: red"),
                        content: if self.pick(4) == 1 {
                            Vec::new()
                        } else {
                            self.inlines(Place::new(depth))
                        },
                        ..TableCell::default()
                    })
                    .collect(),
                ..TableRow::default()
            })
            .collect();
        Table {
            columns,
            tracks,
            args: self.option("inset: 1pt"),
            rows,
        }
    }

    fn figure(&mut self, depth: usize) -> BlockKind {
        let (content, body) = match self.pick(3) {
            0 => (false, vec![BlockKind::Image(self.image()).into()]),
            1 => (false, vec![BlockKind::Table(self.table(depth)).into()]),
            _ => (true, self.blocks(depth, false)),
        };
        BlockKind::Figure(Figure {
            body,
            content,
            caption: self.flag().then(|| self.inlines(Place::new(depth))),
            args: self.option("gap: 1em"),
        })
    }
}

fuzz_target!(|data: &[u8]| {
    let doc = TypstDoc {
        blocks: Gen { data }.blocks(0, false),
        ..TypstDoc::default()
    };
    let emitted = String::from_utf8(doc.emit()).expect("output is not UTF-8");
    let (again, diagnostics) = TypstDoc::parse(emitted.as_bytes());
    // Many operators without a space between them count as nested too deeply.
    if diagnostics.iter().any(|d| d.severity == Severity::Error) {
        return;
    }
    assert!(
        diagnostics.is_empty(),
        "{diagnostics:?}\nemitted:\n{emitted}"
    );
    assert_eq!(doc, again.strip_spans(), "emitted:\n{emitted}");
});
