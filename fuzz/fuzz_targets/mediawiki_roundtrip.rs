#![no_main]
//! MediaWiki roundtrip fuzz target.
//!
//! Direction: arbitrary MediawikiDoc → emit → parse → strip_spans → assert equal.
//! Text is unrestricted, since the writer escapes whatever reads as markup.

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use mediawiki_fmt::{Block, HtmlTag, Inline, ListItem, MediawikiDoc, Span};
use rescribe_format_api::{Emit as _, Parse as _};

#[derive(Arbitrary, Debug)]
enum FuzzBlock {
    Para(FuzzText),
    Heading { level: u8, text: FuzzText },
    List { ordered: bool, items: Vec<FuzzText> },
    Pre(String),
    Hr,
}

/// Styled text between plain text, so that no two pieces of text or
/// apostrophe markup touch.
#[derive(Arbitrary, Debug)]
struct FuzzText {
    first: String,
    rest: Vec<(FuzzStyle, String, String)>,
}

#[derive(Arbitrary, Debug)]
enum FuzzStyle {
    Bold,
    Italic,
    BoldItalic,
    Strikeout,
    Code,
}

const NO: Span = Span::NONE;

/// Adjacent text nodes merge and empty ones vanish, so neither is generated.
fn text(s: &str) -> Vec<Inline> {
    vec![Inline::text(format!("x{s}"))]
}

fn inlines(t: &FuzzText) -> Vec<Inline> {
    let mut out = text(&t.first);
    for (style, inner, after) in &t.rest {
        let children = text(inner);
        out.push(match style {
            FuzzStyle::Bold => Inline::Bold {
                tag: None,
                children,
                span: NO,
            },
            FuzzStyle::Italic => Inline::Italic {
                tag: None,
                children,
                span: NO,
            },
            FuzzStyle::BoldItalic => Inline::Italic {
                tag: None,
                children: vec![Inline::Bold {
                    tag: None,
                    children,
                    span: NO,
                }],
                span: NO,
            },
            FuzzStyle::Strikeout => Inline::Strikeout {
                tag: HtmlTag::new("s"),
                children,
                span: NO,
            },
            FuzzStyle::Code => Inline::Code {
                tag: HtmlTag::new("code"),
                children,
                span: NO,
            },
        });
        out.extend(text(after));
    }
    out
}

fn paragraph(t: &FuzzText) -> Block {
    Block::Paragraph {
        inlines: inlines(t),
        span: NO,
    }
}

fuzz_target!(|blocks: Vec<FuzzBlock>| {
    let mut doc = MediawikiDoc::default();
    for b in &blocks {
        doc.blocks.push(match b {
            FuzzBlock::Para(t) => paragraph(t),
            FuzzBlock::Heading { level, text } => Block::Heading {
                level: level % 6 + 1,
                inlines: inlines(text),
                span: NO,
            },
            FuzzBlock::List { ordered, items } if !items.is_empty() => Block::List {
                ordered: *ordered,
                items: items
                    .iter()
                    .map(|t| ListItem {
                        blocks: vec![paragraph(t)],
                        span: NO,
                    })
                    .collect(),
                span: NO,
            },
            FuzzBlock::List { .. } => continue,
            FuzzBlock::Pre(content) => Block::PreBlock {
                attrs: String::new(),
                content: content.clone(),
                span: NO,
            },
            FuzzBlock::Hr => Block::HorizontalRule {
                tag: None,
                span: NO,
            },
        });
    }

    let wiki_text = doc.emit();
    let (parsed, _) = MediawikiDoc::parse(&wiki_text);
    assert_eq!(
        doc,
        parsed.strip_spans(),
        "MediaWiki roundtrip mismatch\n  emitted: {:?}",
        String::from_utf8_lossy(&wiki_text)
    );
});
