//! The RTF document tree.
//!
//! The tree holds what the RTF source says and nothing RTF cannot say, so
//! every tree in [canonical form](RtfDoc::normalize) survives being emitted and
//! parsed. Constructs without a node of their own are kept as RTF source in
//! `Raw` nodes and in the `*_props` strings; such strings are always pure ASCII
//! with balanced groups.

use crate::format::{Format, plan};
use crate::props::has_word;
use crate::sem_writer::{default_item_props, default_row_props};
use crate::tables;
use std::sync::Arc;

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// Paragraph text alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    /// No alignment word is in force.
    #[default]
    Default,
    /// `\ql`
    Left,
    /// `\qc`
    Center,
    /// `\qr`
    Right,
    /// `\qj`
    Justify,
}

/// The line drawn by an underline control word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnderlineKind {
    #[default]
    Single,
    /// Words only, not the spaces between them.
    Words,
    Double,
    Dotted,
    Dash,
    DashDot,
    DashDotDot,
    LongDash,
    Thick,
    ThickDotted,
    ThickDash,
    ThickDashDot,
    ThickDashDotDot,
    ThickLongDash,
    Wave,
    HeavyWave,
    DoubleWave,
}

impl UnderlineKind {
    const WORDS: [(UnderlineKind, &'static str); 17] = [
        (UnderlineKind::Single, "ul"),
        (UnderlineKind::Words, "ulw"),
        (UnderlineKind::Double, "uldb"),
        (UnderlineKind::Dotted, "uld"),
        (UnderlineKind::Dash, "uldash"),
        (UnderlineKind::DashDot, "uldashd"),
        (UnderlineKind::DashDotDot, "uldashdd"),
        (UnderlineKind::LongDash, "ulldash"),
        (UnderlineKind::Thick, "ulth"),
        (UnderlineKind::ThickDotted, "ulthd"),
        (UnderlineKind::ThickDash, "ulthdash"),
        (UnderlineKind::ThickDashDot, "ulthdashd"),
        (UnderlineKind::ThickDashDotDot, "ulthdashdd"),
        (UnderlineKind::ThickLongDash, "ulthldash"),
        (UnderlineKind::Wave, "ulwave"),
        (UnderlineKind::HeavyWave, "ulhwave"),
        (UnderlineKind::DoubleWave, "ululdbwave"),
    ];

    /// The control word, without its backslash.
    pub fn word(self) -> &'static str {
        Self::WORDS
            .iter()
            .find(|(kind, _)| *kind == self)
            .map_or("ul", |(_, word)| word)
    }

    /// The kind a control word (without its backslash) selects.
    pub fn from_word(word: &str) -> Option<Self> {
        Self::WORDS
            .iter()
            .find(|(_, w)| *w == word)
            .map(|(kind, _)| *kind)
    }
}

/// An entry of the font table.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Font {
    /// The `N` that `\fN` refers to.
    pub index: i32,
    pub name: String,
    /// The name as RTF, if it has bytes that could not be decoded; else empty.
    /// `name` has `\'hh` in their place then.
    pub raw_name: String,
    /// Everything else in the entry, as RTF: family, charset, `{\*\panose …}`.
    pub props: String,
}

/// An entry of the color table. `\cfN` refers to entries by position.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Color {
    /// `None` for an "auto" entry, which leaves the choice to the application.
    pub rgb: Option<(u8, u8, u8)>,
    /// Everything else in the entry, as RTF: theme color, tint, shade.
    pub props: String,
}

/// A parsed RTF document.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RtfDoc {
    pub blocks: Vec<Block>,
    pub font_table: Vec<Font>,
    pub color_table: Vec<Color>,
    /// The rest of the header and the document properties, as RTF, in source
    /// order: `\ansi`, `\deff0`, `{\stylesheet …}`, `{\info …}`, `\paperw12240`.
    pub prolog: String,
    pub span: Span,
}

impl RtfDoc {
    /// Return a copy of this document with all spans zeroed.
    pub fn strip_spans(&self) -> Self {
        let mut doc = self.clone();
        doc.span = Span::NONE;
        doc.blocks.iter_mut().for_each(Block::clear_spans);
        doc
    }

    /// Return this document in the form `parse` produces.
    ///
    /// Formatting is re-nested the way the parser nests it, adjacent text is
    /// merged, fonts and colors that are used but not declared are added to the
    /// tables, and list items and rows without properties get the defaults
    /// `emit` writes for them.
    pub fn normalize(&self) -> Self {
        let (font_table, color_table) = tables::complete(self);
        let default_font = tables::default_font_name(&font_table, &self.prolog);
        RtfDoc {
            blocks: normalize_blocks(&self.blocks, 0, default_font.as_deref()),
            font_table,
            color_table,
            prolog: self.prolog.clone(),
            span: self.span,
        }
    }

    /// The text fields of the `{\info …}` group, such as `title` and `author`,
    /// in source order.
    pub fn info(&self) -> Vec<(String, String)> {
        tables::parse_info(&self.prolog, tables::document_codepage(&self.prolog)).0
    }
}

/// Block-level element.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Paragraph {
        inlines: Vec<Inline>,
        align: Align,
        /// Other paragraph properties in force, as RTF (e.g. `\li720\keep`).
        para_props: String,
        span: Span,
    },
    /// A paragraph with `\outlinelevelN`, N in 0..=8.
    Heading {
        /// 1 for `\outlinelevel0`.
        level: u8,
        inlines: Vec<Inline>,
        align: Align,
        para_props: String,
        span: Span,
    },
    /// Consecutive paragraphs carrying the same list numbering.
    ///
    /// RTF has no list construct: each item's paragraph says which list it is
    /// in, by `{\*\pn …}` or `\lsN`, and that stays in its `para_props`.
    List {
        ordered: bool,
        items: Vec<Vec<Block>>,
        span: Span,
    },
    Table {
        rows: Vec<TableRow>,
        span: Span,
    },
    /// RTF source standing between paragraphs.
    Raw {
        rtf: String,
        span: Span,
    },
}

impl Block {
    pub fn span(&self) -> Span {
        match self {
            Block::Paragraph { span, .. }
            | Block::Heading { span, .. }
            | Block::List { span, .. }
            | Block::Table { span, .. }
            | Block::Raw { span, .. } => *span,
        }
    }

    pub fn strip_spans(&self) -> Self {
        let mut block = self.clone();
        block.clear_spans();
        block
    }

    fn clear_spans(&mut self) {
        match self {
            Block::Paragraph { inlines, span, .. } | Block::Heading { inlines, span, .. } => {
                *span = Span::NONE;
                inlines.iter_mut().for_each(Inline::clear_spans);
            }
            Block::List { items, span, .. } => {
                *span = Span::NONE;
                items.iter_mut().flatten().for_each(Block::clear_spans);
            }
            Block::Table { rows, span } => {
                *span = Span::NONE;
                for row in rows {
                    row.span = Span::NONE;
                    for cell in &mut row.cells {
                        cell.span = Span::NONE;
                        cell.blocks.iter_mut().for_each(Block::clear_spans);
                    }
                }
            }
            Block::Raw { span, .. } => *span = Span::NONE,
        }
    }
}

/// A table row.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TableRow {
    pub cells: Vec<TableCell>,
    /// The row definition, as RTF: what follows `\trowd`, `\cellxN` included.
    pub props: String,
    pub span: Span,
}

/// A table cell.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TableCell {
    pub blocks: Vec<Block>,
    pub span: Span,
}

/// Inline element.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    Text {
        text: String,
        span: Span,
    },
    Bold {
        children: Vec<Inline>,
        span: Span,
    },
    Italic {
        children: Vec<Inline>,
        span: Span,
    },
    Underline {
        kind: UnderlineKind,
        children: Vec<Inline>,
        span: Span,
    },
    Strikethrough {
        /// `\striked1` rather than `\strike`.
        double: bool,
        children: Vec<Inline>,
        span: Span,
    },
    /// A `HYPERLINK` field.
    Link {
        /// Target, with the bookmark given by `\l` after a `#`.
        url: String,
        /// The field up to its result, as RTF, if it says more than `url`
        /// does; else empty.
        field: String,
        children: Vec<Inline>,
        span: Span,
    },
    /// Any other field.
    Field {
        /// The field up to its result, as RTF: `{\*\fldinst PAGE}`.
        field: String,
        /// The result last computed for the field.
        children: Vec<Inline>,
        span: Span,
    },
    /// `\line`
    LineBreak {
        span: Span,
    },
    Superscript {
        children: Vec<Inline>,
        span: Span,
    },
    Subscript {
        children: Vec<Inline>,
        span: Span,
    },
    /// `\fsN`: size in half-points.
    FontSize {
        size: u16,
        children: Vec<Inline>,
        span: Span,
    },
    /// `\cfN`: text color.
    Color {
        r: u8,
        g: u8,
        b: u8,
        children: Vec<Inline>,
        span: Span,
    },
    /// `\caps`: the text is as stored, and displayed in capitals.
    AllCaps {
        children: Vec<Inline>,
        span: Span,
    },
    /// `\scaps`
    SmallCaps {
        children: Vec<Inline>,
        span: Span,
    },
    /// `\v`
    Hidden {
        children: Vec<Inline>,
        span: Span,
    },
    /// Character properties without a node of their own.
    CharSpan {
        /// The control words, as RTF (e.g. `\dn3\shad`).
        char_props: String,
        children: Vec<Inline>,
        span: Span,
    },
    /// `\fN`: a font other than the document's default.
    Font {
        name: String,
        children: Vec<Inline>,
        span: Span,
    },
    /// `\cbN`: background color. Also written as `\chcbpatN`, since Word does
    /// not know `\cb`.
    BgColor {
        r: u8,
        g: u8,
        b: u8,
        children: Vec<Inline>,
        span: Span,
    },
    /// `\langN`
    Lang {
        /// Windows language identifier (1033 is en-US).
        lcid: u16,
        children: Vec<Inline>,
        span: Span,
    },
    /// RTF source without a node of its own: a picture, a bookmark, `\page`.
    Raw {
        rtf: String,
        span: Span,
    },
    /// A footnote or endnote, at the place it is anchored.
    Footnote {
        /// `\ftnalt`: this is an endnote.
        endnote: bool,
        content: Vec<Block>,
        span: Span,
    },
    /// A drawing shape (`{\shp …}`), at the place it is anchored.
    ///
    /// The source gives corner coordinates; `width` and `height` are their
    /// differences. Lengths are in twips.
    Shape {
        /// `\shpleft`
        x: i64,
        /// `\shptop`
        y: i64,
        width: i64,
        height: i64,
        /// `\shpz`
        z_order: i64,
        /// Other control words of the shape, as RTF.
        shape_props: String,
        /// `{\sp{\sn name}{\sv value}}` pairs, both as RTF: a value can hold a
        /// whole picture.
        named_props: Vec<(String, String)>,
        /// Content of `{\shptxt …}`.
        text: Vec<Block>,
        /// Content of `{\shprslt …}`, the drawing for readers that do not
        /// know shapes, as RTF.
        fallback_raw: String,
        span: Span,
    },
}

impl Inline {
    pub fn span(&self) -> Span {
        match self {
            Inline::Text { span, .. }
            | Inline::Bold { span, .. }
            | Inline::Italic { span, .. }
            | Inline::Underline { span, .. }
            | Inline::Strikethrough { span, .. }
            | Inline::Link { span, .. }
            | Inline::Field { span, .. }
            | Inline::LineBreak { span }
            | Inline::Superscript { span, .. }
            | Inline::Subscript { span, .. }
            | Inline::FontSize { span, .. }
            | Inline::Color { span, .. }
            | Inline::AllCaps { span, .. }
            | Inline::SmallCaps { span, .. }
            | Inline::Hidden { span, .. }
            | Inline::CharSpan { span, .. }
            | Inline::Font { span, .. }
            | Inline::BgColor { span, .. }
            | Inline::Lang { span, .. }
            | Inline::Raw { span, .. }
            | Inline::Footnote { span, .. }
            | Inline::Shape { span, .. } => *span,
        }
    }

    pub fn strip_spans(&self) -> Self {
        let mut inline = self.clone();
        inline.clear_spans();
        inline
    }

    fn clear_spans(&mut self) {
        match self {
            Inline::Text { span, .. } | Inline::LineBreak { span } | Inline::Raw { span, .. } => {
                *span = Span::NONE;
            }
            Inline::Bold { children, span }
            | Inline::Italic { children, span }
            | Inline::Underline { children, span, .. }
            | Inline::Strikethrough { children, span, .. }
            | Inline::Link { children, span, .. }
            | Inline::Field { children, span, .. }
            | Inline::Superscript { children, span }
            | Inline::Subscript { children, span }
            | Inline::FontSize { children, span, .. }
            | Inline::Color { children, span, .. }
            | Inline::AllCaps { children, span }
            | Inline::SmallCaps { children, span }
            | Inline::Hidden { children, span }
            | Inline::CharSpan { children, span, .. }
            | Inline::Font { children, span, .. }
            | Inline::BgColor { children, span, .. }
            | Inline::Lang { children, span, .. } => {
                *span = Span::NONE;
                children.iter_mut().for_each(Inline::clear_spans);
            }
            Inline::Footnote { content, span, .. } => {
                *span = Span::NONE;
                content.iter_mut().for_each(Block::clear_spans);
            }
            Inline::Shape { text, span, .. } => {
                *span = Span::NONE;
                text.iter_mut().for_each(Block::clear_spans);
            }
        }
    }
}

// ── Canonical form ────────────────────────────────────────────────────────────

/// `depth` is the number of lists around the blocks.
fn normalize_blocks(blocks: &[Block], depth: usize, default_font: Option<&str>) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::with_capacity(blocks.len());
    for block in blocks {
        let block = normalize_block(block, depth, default_font);
        // Nothing in RTF separates adjacent tables, or adjacent lists whose
        // paragraphs are marked the same.
        match (out.last_mut(), block) {
            (
                Some(Block::Table { rows, span }),
                Block::Table {
                    rows: more,
                    span: s,
                },
            ) => {
                rows.extend(more);
                span.end = s.end;
            }
            (
                Some(Block::List {
                    ordered,
                    items,
                    span,
                }),
                Block::List {
                    ordered: o,
                    items: more,
                    span: s,
                },
            ) if *ordered == o && !has_list_id(items) && !has_list_id(&more) => {
                items.extend(more);
                span.end = s.end;
            }
            (_, block) => out.push(block),
        }
    }
    out
}

/// Whether the items are marked with `\lsN`.
fn has_list_id(items: &[Vec<Block>]) -> bool {
    items.iter().flatten().take(1).any(|b| {
        matches!(b, Block::Paragraph { para_props, .. } | Block::Heading { para_props, .. }
            if has_word(para_props, "ls"))
    })
}

fn normalize_block(block: &Block, depth: usize, default_font: Option<&str>) -> Block {
    let mut block = block.clone();
    match &mut block {
        Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => {
            *inlines = normalize_inlines(inlines, default_font);
        }
        Block::List { ordered, items, .. } => {
            for item in items {
                *item = normalize_blocks(item, depth + 1, default_font);
                for (i, child) in item.iter_mut().enumerate() {
                    if let Block::Paragraph { para_props, .. } | Block::Heading { para_props, .. } =
                        child
                    {
                        let defaults = default_item_props(*ordered, depth, i == 0, para_props);
                        para_props.insert_str(0, &defaults);
                    }
                }
            }
        }
        Block::Table { rows, .. } => {
            for row in rows {
                if row.props.is_empty() {
                    row.props = default_row_props(row.cells.len());
                }
                for cell in &mut row.cells {
                    cell.blocks = normalize_blocks(&cell.blocks, 0, default_font);
                    // RTF ends every cell with a paragraph, which says nothing
                    // if it is the only one or follows a table.
                    if let [
                        before @ ..,
                        Block::Paragraph {
                            inlines,
                            align: Align::Default,
                            para_props,
                            ..
                        },
                    ] = &cell.blocks[..]
                        && inlines.is_empty()
                        && para_props.is_empty()
                        && matches!(before, [] | [.., Block::Table { .. }])
                    {
                        cell.blocks.pop();
                    }
                }
            }
        }
        Block::Raw { .. } => {}
    }
    block
}

fn normalize_inlines(inlines: &[Inline], default_font: Option<&str>) -> Vec<Inline> {
    let mut nest = Nest {
        frames: Vec::new(),
        root: Vec::new(),
        default_font,
    };
    nest.add_all(inlines, &mut Vec::new());
    nest.close_to(0);
    nest.root
}

/// Rebuilds formatting nesting the way the parser does.
struct Nest<'a> {
    frames: Vec<(Format, Vec<Inline>, Span)>,
    root: Vec<Inline>,
    default_font: Option<&'a str>,
}

impl Nest<'_> {
    fn top(&mut self) -> &mut Vec<Inline> {
        match self.frames.last_mut() {
            Some((_, children, _)) => children,
            None => &mut self.root,
        }
    }

    fn close_to(&mut self, depth: usize) {
        while self.frames.len() > depth {
            if let Some((format, children, span)) = self.frames.pop() {
                let wrapped = format.wrap(children, span);
                self.top().push(wrapped);
            }
        }
    }

    fn sync(&mut self, active: &[Format], span: Span) {
        let mut target = active.to_vec();
        target.sort_by_key(Format::rank);
        let open: Vec<Format> = self.frames.iter().map(|(f, ..)| f.clone()).collect();
        let (keep, add) = plan(&open, &target);
        self.close_to(keep);
        for format in add {
            self.frames.push((format, Vec::new(), span));
        }
    }

    fn add_all(&mut self, inlines: &[Inline], active: &mut Vec<Format>) {
        for inline in inlines {
            if let Some((format, children)) = Format::of(inline) {
                let mut inner = active.clone();
                inner.retain(|f| f.rank() != format.rank());
                let is_default =
                    matches!(&format, Format::Font(n) if Some(&**n) == self.default_font);
                if !is_default {
                    inner.push(format);
                }
                self.add_all(children, &mut inner);
                continue;
            }
            match inline {
                Inline::Text { text, span } => {
                    if text.is_empty() {
                        continue;
                    }
                    self.sync(active, *span);
                    if let Some(Inline::Text { text: prev, .. }) = self.top().last_mut() {
                        prev.push_str(text);
                    } else {
                        self.top().push(inline.clone());
                    }
                }
                Inline::Link { .. } | Inline::Field { .. } => {
                    self.close_to(0);
                    let mut container = inline.clone();
                    if let Inline::Link { children, .. } | Inline::Field { children, .. } =
                        &mut container
                    {
                        let mut inner = Nest {
                            frames: Vec::new(),
                            root: Vec::new(),
                            default_font: self.default_font,
                        };
                        inner.add_all(children, active);
                        inner.close_to(0);
                        *children = inner.root;
                    }
                    self.root.push(container);
                }
                Inline::Raw { rtf, span } => {
                    if crate::words::raw_is_formatted(rtf) {
                        self.sync(active, *span);
                    } else if crate::words::raw_is_unknown_word(rtf) {
                        self.close_to(0);
                    }
                    self.top().push(inline.clone());
                }
                Inline::Footnote {
                    endnote,
                    content,
                    span,
                } => {
                    self.sync(active, *span);
                    let content = normalize_blocks(content, 0, self.default_font);
                    self.top().push(Inline::Footnote {
                        endnote: *endnote,
                        content,
                        span: *span,
                    });
                }
                Inline::Shape { text, span, .. } => {
                    self.sync(active, *span);
                    let normalized = normalize_blocks(text, 0, self.default_font);
                    let mut shape = inline.clone();
                    if let Inline::Shape { text, .. } = &mut shape {
                        *text = normalized;
                    }
                    self.top().push(shape);
                }
                _ => {
                    self.sync(active, inline.span());
                    self.top().push(inline.clone());
                }
            }
        }
    }
}

impl From<(u8, u8, u8)> for Color {
    fn from(rgb: (u8, u8, u8)) -> Self {
        Color {
            rgb: Some(rgb),
            props: String::new(),
        }
    }
}

pub(crate) type FontName = Arc<str>;
