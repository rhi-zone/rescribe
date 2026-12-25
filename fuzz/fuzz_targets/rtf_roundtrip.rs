#![no_main]

//! Correct-direction RTF roundtrip fuzz target.
//!
//! Generates arbitrary RTF ASTs in canonical form, emits them to RTF bytes,
//! parses them back, and asserts structural equality.
//!
//! Direction: arbitrary AST → emit → parse → assert equal
//!
//! Why this direction: starting from bytes and round-tripping through parse
//! only tests consistency of the lossy parser with itself.  Starting from an
//! AST tests whether the emitter faithfully encodes every construct and whether
//! the parser faithfully recovers it.
//!
//! Canonical form is what `RtfDoc::normalize` gives: it nests formatting in a
//! fixed order and merges what continues, as the parser does.

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use rescribe_format_api::{Emit as _, Parse as _};
use rtf_fmt::{Align, Block, Inline, RtfDoc, Span, UnderlineKind};

// ── Char-level layout properties ──────────────────────────────────────────────

/// A character property without a node of its own, which ends up in `char_props`.
#[derive(Arbitrary, Debug)]
enum FuzzCharProp {
    Dn(u8),    // \dn<n>  (baseline down, half-points; 0 = off → skip)
    Up(u8),    // \up<n>  (baseline up, half-points; 0 = off → skip)
    Shad,      // \shad   (character shadow, binary flag)
    Expnd(u8), // \expnd<n> (letter spacing; 0 = off → skip)
}

impl FuzzCharProp {
    /// The property as RTF, or `None` for the values that turn it off.
    fn to_char_props(&self) -> Option<String> {
        match self {
            FuzzCharProp::Dn(0) | FuzzCharProp::Up(0) | FuzzCharProp::Expnd(0) => None,
            FuzzCharProp::Dn(n) => Some(format!("\\dn{n}")),
            FuzzCharProp::Up(n) => Some(format!("\\up{n}")),
            FuzzCharProp::Shad => Some("\\shad".to_string()),
            FuzzCharProp::Expnd(n) => Some(format!("\\expnd{n}")),
        }
    }
}

// ── Input types ───────────────────────────────────────────────────────────────

/// Vertical-position state: superscript, subscript, or neither.
/// Mutually exclusive — RTF `\super` clears `\sub` and vice versa.
#[derive(Arbitrary, Debug)]
enum VertPos {
    Neither,
    Super,
    Sub,
}

/// Fuzz-friendly paragraph alignment.
#[derive(Arbitrary, Debug)]
enum FuzzAlign {
    Default,
    Left,
    Center,
    Right,
    Justify,
}

impl FuzzAlign {
    fn to_align(&self) -> Align {
        match self {
            FuzzAlign::Default => Align::Default,
            FuzzAlign::Left => Align::Left,
            FuzzAlign::Center => Align::Center,
            FuzzAlign::Right => Align::Right,
            FuzzAlign::Justify => Align::Justify,
        }
    }
}

/// One inline element: a line break, or text with formatting.
#[derive(Arbitrary, Debug)]
enum FuzzInline {
    LineBreak,
    Leaf {
        text: String,
        bold: bool,
        italic: bool,
        underline: bool,
        strikethrough: bool,
        vert: VertPos,
        font_size: u16,
        color: Option<(u8, u8, u8)>,
        /// Optional char-level layout property (CharSpan outermost wrapper).
        char_prop: Option<FuzzCharProp>,
    },
}

/// A fuzz paragraph with explicit alignment.
#[derive(Arbitrary, Debug)]
struct FuzzPara {
    align: FuzzAlign,
    inlines: Vec<FuzzInline>,
}

// ── Conversion to rtf-fmt AST ─────────────────────────────────────────────────

/// Convert a fuzz inline to an `Inline`, returning `None` for empty text
/// (the parser drops empty text runs so they would cause spurious failures).
fn to_inline(fi: &FuzzInline) -> Option<Inline> {
    match fi {
        FuzzInline::LineBreak => Some(Inline::LineBreak { span: Span::NONE }),
        FuzzInline::Leaf {
            text,
            bold,
            italic,
            underline,
            strikethrough,
            vert,
            font_size,
            color,
            char_prop,
        } => {
            if text.is_empty() {
                return None;
            }
            let mut inline = Inline::Text {
                text: text.clone(),
                span: Span::NONE,
            };
            if *strikethrough {
                inline = Inline::Strikethrough {
                    double: false,
                    children: vec![inline],
                    span: Span::NONE,
                };
            }
            if *underline {
                inline = Inline::Underline {
                    kind: UnderlineKind::Single,
                    children: vec![inline],
                    span: Span::NONE,
                };
            }
            if *italic {
                inline = Inline::Italic {
                    children: vec![inline],
                    span: Span::NONE,
                };
            }
            if *bold {
                inline = Inline::Bold {
                    children: vec![inline],
                    span: Span::NONE,
                };
            }
            match vert {
                VertPos::Super => {
                    inline = Inline::Superscript {
                        children: vec![inline],
                        span: Span::NONE,
                    };
                }
                VertPos::Sub => {
                    inline = Inline::Subscript {
                        children: vec![inline],
                        span: Span::NONE,
                    };
                }
                VertPos::Neither => {}
            }
            // 0 stands for no size of its own.
            if *font_size != 0 {
                inline = Inline::FontSize {
                    size: *font_size,
                    children: vec![inline],
                    span: Span::NONE,
                };
            }
            if let Some((r, g, b)) = color {
                inline = Inline::Color {
                    r: *r,
                    g: *g,
                    b: *b,
                    children: vec![inline],
                    span: Span::NONE,
                };
            }
            if let Some(cp_str) = char_prop.as_ref().and_then(FuzzCharProp::to_char_props) {
                inline = Inline::CharSpan {
                    char_props: cp_str,
                    children: vec![inline],
                    span: Span::NONE,
                };
            }
            Some(inline)
        }
    }
}

// ── Fuzz target ───────────────────────────────────────────────────────────────

fuzz_target!(|paras: Vec<FuzzPara>| {
    // Build a document from the fuzz input.
    let blocks: Vec<Block> = paras
        .iter()
        .filter_map(|fuzz_para| {
            let inlines: Vec<Inline> = fuzz_para
                .inlines
                .iter()
                .filter_map(to_inline)
                .collect();
            if inlines.is_empty() {
                None
            } else {
                Some(Block::Paragraph {
                    inlines,
                    align: fuzz_para.align.to_align(),
                    para_props: String::new(),
                    span: Span::NONE,
                })
            }
        })
        .collect();

    if blocks.is_empty() {
        return;
    }

    // The tables are completed from what the text uses.
    let doc = RtfDoc {
        blocks,
        ..RtfDoc::default()
    }
    .normalize();
    let emitted = doc.emit();
    let (reparsed, _) = RtfDoc::parse(&emitted);

    assert_eq!(
        doc.strip_spans(),
        reparsed.strip_spans(),
        "RTF roundtrip changed AST\n  emitted: {emitted:?}"
    );
});
