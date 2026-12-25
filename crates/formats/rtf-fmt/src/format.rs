//! Character formatting as the set of properties in force for a run of text,
//! and the one way such sets nest into a tree.

use crate::ast::{Inline, Span, UnderlineKind};
use std::sync::Arc;

/// One character property. Each corresponds to one wrapper variant of
/// [`Inline`]. Declaration order is nesting order, outermost first, for
/// properties that start together.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Format {
    Lang(u16),
    Font(Arc<str>),
    BgColor(u8, u8, u8),
    CharSpan(Arc<str>),
    Color(u8, u8, u8),
    FontSize(u16),
    Superscript,
    Subscript,
    Bold,
    Italic,
    Underline(UnderlineKind),
    Strikethrough { double: bool },
    Hidden,
    AllCaps,
    SmallCaps,
}

impl Format {
    pub(crate) fn wrap(self, children: Vec<Inline>, span: Span) -> Inline {
        match self {
            Format::Lang(lcid) => Inline::Lang {
                lcid,
                children,
                span,
            },
            Format::Font(name) => Inline::Font {
                name: name.to_string(),
                children,
                span,
            },
            Format::BgColor(r, g, b) => Inline::BgColor {
                r,
                g,
                b,
                children,
                span,
            },
            Format::CharSpan(props) => Inline::CharSpan {
                char_props: props.to_string(),
                children,
                span,
            },
            Format::Color(r, g, b) => Inline::Color {
                r,
                g,
                b,
                children,
                span,
            },
            Format::FontSize(size) => Inline::FontSize {
                size,
                children,
                span,
            },
            Format::Superscript => Inline::Superscript { children, span },
            Format::Subscript => Inline::Subscript { children, span },
            Format::Bold => Inline::Bold { children, span },
            Format::Italic => Inline::Italic { children, span },
            Format::Underline(kind) => Inline::Underline {
                kind,
                children,
                span,
            },
            Format::Strikethrough { double } => Inline::Strikethrough {
                double,
                children,
                span,
            },
            Format::Hidden => Inline::Hidden { children, span },
            Format::AllCaps => Inline::AllCaps { children, span },
            Format::SmallCaps => Inline::SmallCaps { children, span },
        }
    }

    /// The property a wrapper node applies, or `None` for any other node.
    pub(crate) fn of(inline: &Inline) -> Option<(Format, &[Inline])> {
        Some(match inline {
            Inline::Lang { lcid, children, .. } => (Format::Lang(*lcid), children),
            Inline::Font { name, children, .. } => {
                (Format::Font(Arc::from(name.as_str())), children)
            }
            Inline::BgColor {
                r, g, b, children, ..
            } => (Format::BgColor(*r, *g, *b), children),
            Inline::CharSpan {
                char_props,
                children,
                ..
            } => (Format::CharSpan(Arc::from(char_props.as_str())), children),
            Inline::Color {
                r, g, b, children, ..
            } => (Format::Color(*r, *g, *b), children),
            Inline::FontSize { size, children, .. } => (Format::FontSize(*size), children),
            Inline::Superscript { children, .. } => (Format::Superscript, children),
            Inline::Subscript { children, .. } => (Format::Subscript, children),
            Inline::Bold { children, .. } => (Format::Bold, children),
            Inline::Italic { children, .. } => (Format::Italic, children),
            Inline::Underline { kind, children, .. } => (Format::Underline(*kind), children),
            Inline::Strikethrough {
                double, children, ..
            } => (Format::Strikethrough { double: *double }, children),
            Inline::Hidden { children, .. } => (Format::Hidden, children),
            Inline::AllCaps { children, .. } => (Format::AllCaps, children),
            Inline::SmallCaps { children, .. } => (Format::SmallCaps, children),
            Inline::Text { .. }
            | Inline::LineBreak { .. }
            | Inline::Link { .. }
            | Inline::Field { .. }
            | Inline::Raw { .. }
            | Inline::Footnote { .. }
            | Inline::Shape { .. } => return None,
        })
    }

    /// Position in nesting order. Properties of equal rank replace each other.
    pub(crate) fn rank(&self) -> u8 {
        match self {
            Format::Lang(_) => 0,
            Format::Font(_) => 1,
            Format::BgColor(..) => 2,
            Format::CharSpan(_) => 3,
            Format::Color(..) => 4,
            Format::FontSize(_) => 5,
            Format::Superscript | Format::Subscript => 6,
            Format::Bold => 7,
            Format::Italic => 8,
            Format::Underline(_) => 9,
            Format::Strikethrough { .. } => 10,
            Format::Hidden => 11,
            Format::AllCaps => 12,
            Format::SmallCaps => 13,
        }
    }
}

/// How to get from the wrappers in `open` (outermost first) to exactly the
/// properties in `target` (in nesting order): keep the first `n` wrappers, then
/// open the returned ones.
pub(crate) fn plan(open: &[Format], target: &[Format]) -> (usize, Vec<Format>) {
    let keep = open
        .iter()
        .position(|f| !target.contains(f))
        .unwrap_or(open.len());
    let add = target
        .iter()
        .filter(|f| !open[..keep].contains(f))
        .cloned()
        .collect();
    (keep, add)
}
