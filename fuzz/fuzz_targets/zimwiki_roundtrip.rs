#![no_main]
//! `parse(emit(ast))` must give back any AST that ZimWiki can express.
//!
//! ZimWiki has no escapes outside of tables, so text is made of letters,
//! which never read as markup, with a space between inline elements.

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use rescribe_format_api::Parse;
use zimwiki::{
    Align, Block, Checkbox, Column, Inline, ListItem, Marker, Span, TableCell, TableRow, ZimwikiDoc,
};

const NONE: Span = Span::NONE;

/// At least two letters.
#[derive(Arbitrary, Debug)]
struct Word(u8, u8, Vec<u8>);

impl Word {
    fn text(&self) -> String {
        [self.0, self.1]
            .iter()
            .chain(&self.2)
            .map(|b| char::from(b'a' + b % 26))
            .collect()
    }
}

#[derive(Arbitrary, Debug)]
enum FuzzInline {
    Text(Word),
    Bold(Word),
    Italic(Word),
    Underline(Word),
    Strikethrough(Word),
    Subscript(Word),
    Superscript(Word),
    Nested(Word),
    Code(Word),
    Link(Word, Option<Word>),
    Autolink(Word),
    Image(Word, Option<u16>, Option<Word>),
    Anchor(Word),
    Tag(Word),
}

#[derive(Arbitrary, Debug)]
enum FuzzMarker {
    Bullet,
    UnicodeBullet,
    Unchecked,
    Checked,
    XChecked,
    Migrated,
    Transmigrated,
}

#[derive(Arbitrary, Debug)]
struct FuzzList {
    ordered: bool,
    items: Vec<FuzzItem>,
}

#[derive(Arbitrary, Debug)]
struct FuzzItem {
    marker: FuzzMarker,
    number: u16,
    content: Vec<FuzzInline>,
    nested: Option<Box<FuzzList>>,
}

#[derive(Arbitrary, Debug)]
enum FuzzAlign {
    Normal,
    Left,
    Right,
    Center,
}

#[derive(Arbitrary, Debug)]
enum FuzzBlock {
    Paragraph(u8, Vec<Vec<FuzzInline>>),
    Heading(u8, Vec<FuzzInline>),
    Code(u8, Vec<Word>),
    Object(u8, Word, Option<Word>, Vec<Word>),
    List(u8, FuzzList),
    Table(
        Vec<(FuzzAlign, bool, Option<Word>)>,
        Vec<Vec<Vec<FuzzInline>>>,
    ),
    HorizontalRule,
}

fn text(word: &Word) -> Vec<Inline> {
    vec![Inline::Text(word.text(), NONE)]
}

fn inlines(items: &[FuzzInline]) -> Vec<Inline> {
    let mut out = Vec::new();
    for item in items {
        if !out.is_empty() {
            push_text(&mut out, " ");
        }
        out.push(match item {
            FuzzInline::Text(word) => {
                push_text(&mut out, &word.text());
                continue;
            }
            FuzzInline::Bold(word) => Inline::Bold(text(word), NONE),
            FuzzInline::Italic(word) => Inline::Italic(text(word), NONE),
            FuzzInline::Underline(word) => Inline::Underline(text(word), NONE),
            FuzzInline::Strikethrough(word) => Inline::Strikethrough(text(word), NONE),
            FuzzInline::Subscript(word) => Inline::Subscript(text(word), NONE),
            FuzzInline::Superscript(word) => Inline::Superscript(text(word), NONE),
            FuzzInline::Nested(word) => {
                let struck = Inline::Strikethrough(text(word), NONE);
                Inline::Bold(vec![Inline::Italic(vec![struck], NONE)], NONE)
            }
            FuzzInline::Code(word) => Inline::Code(word.text(), NONE),
            FuzzInline::Link(url, label) => Inline::Link {
                url: url.text(),
                children: label.as_ref().map(text).unwrap_or_default(),
                autolink: false,
                span: NONE,
            },
            FuzzInline::Autolink(host) => Inline::Link {
                url: format!("https://{}.org/", host.text()),
                children: Vec::new(),
                autolink: true,
                span: NONE,
            },
            FuzzInline::Image(url, width, alt) => Inline::Image {
                url: url.text(),
                options: width.map(|width| format!("width={width}")),
                alt: alt.as_ref().map(Word::text),
                span: NONE,
            },
            FuzzInline::Anchor(name) => Inline::Anchor {
                name: name.text(),
                span: NONE,
            },
            FuzzInline::Tag(name) => Inline::Tag {
                name: name.text(),
                span: NONE,
            },
        });
    }
    out
}

/// Adjacent text would come back as one node.
fn push_text(out: &mut Vec<Inline>, text: &str) {
    if let Some(Inline::Text(last, _)) = out.last_mut() {
        last.push_str(text);
    } else {
        out.push(Inline::Text(text.to_string(), NONE));
    }
}

fn paragraph(indent: usize, inlines: Vec<Inline>) -> Block {
    Block::Paragraph {
        indent,
        inlines,
        span: NONE,
    }
}

fn lines(words: &[Word]) -> String {
    let words: Vec<_> = words.iter().map(Word::text).collect();
    words.join("\n")
}

fn list(list: &FuzzList, indent: usize) -> Option<Block> {
    if list.items.is_empty() {
        return None;
    }
    let items = list.items.iter().map(|item| {
        let marker = if list.ordered {
            Marker::Number(item.number.to_string())
        } else {
            match item.marker {
                FuzzMarker::Bullet => Marker::Bullet,
                FuzzMarker::UnicodeBullet => Marker::UnicodeBullet,
                FuzzMarker::Unchecked => Marker::Checkbox(Checkbox::Unchecked),
                FuzzMarker::Checked => Marker::Checkbox(Checkbox::Checked),
                FuzzMarker::XChecked => Marker::Checkbox(Checkbox::XChecked),
                FuzzMarker::Migrated => Marker::Checkbox(Checkbox::Migrated),
                FuzzMarker::Transmigrated => Marker::Checkbox(Checkbox::Transmigrated),
            }
        };
        let mut children = Vec::new();
        if !item.content.is_empty() {
            children.push(paragraph(0, inlines(&item.content)));
        }
        children.extend(
            item.nested
                .as_ref()
                .and_then(|nested| self::list(nested, 0)),
        );
        ListItem {
            marker,
            children,
            span: NONE,
        }
    });
    Some(Block::List {
        ordered: list.ordered,
        indent,
        items: items.collect(),
        span: NONE,
    })
}

fn block(block: &FuzzBlock) -> Option<Block> {
    let indent = |n: &u8| usize::from(n % 4);
    Some(match block {
        FuzzBlock::Paragraph(n, content) => {
            let mut out = Vec::new();
            for line in content.iter().filter(|line| !line.is_empty()) {
                if !out.is_empty() {
                    out.push(Inline::LineBreak { span: NONE });
                }
                out.extend(inlines(line));
            }
            if out.is_empty() {
                return None;
            }
            paragraph(indent(n), out)
        }
        FuzzBlock::Heading(_, content) if content.is_empty() => return None,
        FuzzBlock::Heading(level, content) => Block::Heading {
            level: level % 5 + 1,
            inlines: inlines(content),
            span: NONE,
        },
        FuzzBlock::Code(n, words) => Block::CodeBlock {
            indent: indent(n),
            content: lines(words),
            span: NONE,
        },
        FuzzBlock::Object(n, object_type, param, words) => Block::Object {
            indent: indent(n),
            object_type: object_type.text(),
            params: param
                .as_ref()
                .map(|value| format!("lang=\"{}\"", value.text()))
                .unwrap_or_default(),
            content: lines(words),
            span: NONE,
        },
        FuzzBlock::List(n, items) => return list(items, indent(n)),
        FuzzBlock::Table(columns, rows) if columns.is_empty() || rows.is_empty() => return None,
        FuzzBlock::Table(columns, rows) => {
            let cell = |inlines| TableCell {
                inlines,
                span: NONE,
            };
            let row = |cells| TableRow { cells, span: NONE };
            let header = columns
                .iter()
                .map(|(_, _, title)| cell(title.as_ref().map(text).unwrap_or_default()));
            let mut out = vec![row(header.collect())];
            for cells in rows {
                let empty = Vec::new();
                let cells =
                    (0..columns.len()).map(|i| cell(inlines(cells.get(i).unwrap_or(&empty))));
                out.push(row(cells.collect()));
            }
            Block::Table {
                columns: columns
                    .iter()
                    .map(|(align, wrap, _)| Column {
                        align: match align {
                            FuzzAlign::Normal => Align::Normal,
                            FuzzAlign::Left => Align::Left,
                            FuzzAlign::Right => Align::Right,
                            FuzzAlign::Center => Align::Center,
                        },
                        wrap: *wrap,
                    })
                    .collect(),
                rows: out,
                span: NONE,
            }
        }
        FuzzBlock::HorizontalRule => Block::HorizontalRule { span: NONE },
    })
}

fuzz_target!(|blocks: Vec<FuzzBlock>| {
    let doc = ZimwikiDoc {
        headers: Vec::new(),
        blocks: blocks.iter().filter_map(block).collect(),
        span: NONE,
    };
    let (output, losses) = doc.emit_checked();
    assert!(losses.is_empty(), "{losses:?}");
    let (parsed, _) = ZimwikiDoc::parse(&output);
    assert_eq!(
        format!("{:?}", parsed.strip_spans()),
        format!("{doc:?}"),
        "output: {}",
        String::from_utf8_lossy(&output)
    );
});
