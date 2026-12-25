//! `Document` to `RtfDoc`.

use super::{EMU_PER_TWIP, LANGUAGES, UNKNOWN_LANGUAGE};
use crate::props::has_word;
use crate::raw::verbatim;
use crate::sem_writer::DEFAULT_CELL_WIDTH;
use crate::tables::{self, CellDef, Merge};
use crate::{Align, Block, Color, Font, Inline, RtfDoc, Span, TableCell, TableRow, UnderlineKind};
use rescribe_core::{
    ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue,
    ResourceId, Severity, WarningKind,
};
use rescribe_format_api::Emit as _;
use rescribe_std::{node, prop};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Font for code that names none.
const CODE_FONT: &str = "Courier New";
const RULE_PROPS: &str = "\\brdrb\\brdrs\\brdrw10\\brsp20";
/// `\li` for quotations and definitions, in twips.
const INDENT: i64 = 720;
/// The most columns a cell can span in HTML.
const MAX_SPAN: i64 = 1000;
/// Notes can refer to each other, even in circles, and each reference is
/// written with a copy of the note.
const MAX_OPEN_NOTES: usize = 2;

/// Emit a document as RTF.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document as RTF with custom options.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut rtf = RtfDoc::default();
    let text = |key: &str| doc.metadata.get_str(key);
    if let Some(prolog) = text("rtf:prolog") {
        rtf.prolog = verbatim(prolog);
        let codepage = tables::document_codepage(&rtf.prolog);
        let fonts = text("rtf:font-table").unwrap_or_default();
        rtf.font_table = tables::parse_font_table(&verbatim(fonts), codepage).0;
        let colors = text("rtf:color-table").unwrap_or_default();
        rtf.color_table = tables::parse_color_table(&verbatim(colors));
    } else {
        rtf.font_table.push(Font {
            index: 0,
            name: "Times New Roman".to_string(),
            props: "\\froman".to_string(),
            ..Font::default()
        });
        let info = tables::INFO_FIELDS.iter();
        let info = info.filter_map(|key| Some((*key, text(key)?)));
        rtf.prolog = format!("\\ansi\\deff0{}", tables::info_rtf(info));
    }
    let mut writer = Writer {
        doc,
        colors: rtf.color_table.clone(),
        notes: HashMap::new(),
        referenced: HashSet::new(),
        open_notes: 0,
        warnings: Vec::new(),
    };
    writer.check_metadata(&rtf);
    writer.collect_notes(&doc.content);
    rtf.blocks = writer.blocks(&doc.content.children);
    let uses_code = crate::collect_used_fonts(&rtf)
        .iter()
        .any(|f| f == CODE_FONT);
    if uses_code && rtf.font_table.iter().all(|f| f.name != CODE_FONT) {
        let last = rtf.font_table.iter().map(|f| f.index).max();
        rtf.font_table.push(Font {
            index: last.unwrap_or(0).saturating_add(1),
            name: CODE_FONT.to_string(),
            props: "\\fmodern".to_string(),
            ..Font::default()
        });
    }
    Ok(ConversionResult::with_warnings(rtf.emit(), writer.warnings))
}

struct Writer<'a> {
    doc: &'a Document,
    colors: Vec<Color>,
    /// `footnote_def` nodes by label.
    notes: HashMap<&'a str, &'a Node>,
    /// Labels that a reference takes its content from.
    referenced: HashSet<&'a str>,
    /// Definitions around the current position.
    open_notes: usize,
    warnings: Vec<FidelityWarning>,
}

/// A row to be written.
struct RowSource<'n> {
    node: Option<&'n Node>,
    cells: Vec<&'n Node>,
    is_header: bool,
}

fn is_inline(node: &Node) -> bool {
    matches!(
        node.kind.as_str(),
        node::TEXT
            | node::EMPHASIS
            | node::STRONG
            | node::STRIKEOUT
            | node::UNDERLINE
            | node::SUBSCRIPT
            | node::SUPERSCRIPT
            | node::CODE
            | node::LINK
            | node::IMAGE
            | node::LINE_BREAK
            | node::SOFT_BREAK
            | node::SPAN
            | node::RAW_INLINE
            | node::FOOTNOTE_REF
            | node::SMALL_CAPS
            | node::ALL_CAPS
            | node::HIDDEN
            | node::QUOTED
            | node::CITE
            | node::POSITIONED_CONTAINER
    )
}

fn paragraph(inlines: Vec<Inline>, align: Align, para_props: String) -> Block {
    Block::Paragraph {
        inlines,
        align,
        para_props,
        span: Span::NONE,
    }
}

fn text(text: impl Into<String>) -> Inline {
    Inline::Text {
        text: text.into(),
        span: Span::NONE,
    }
}

fn in_font(name: &str, children: Vec<Inline>) -> Inline {
    Inline::Font {
        name: name.to_string(),
        children,
        span: Span::NONE,
    }
}

impl<'a> Writer<'a> {
    /// Reports metadata that does not get into the file.
    fn check_metadata(&mut self, rtf: &RtfDoc) {
        let written: HashMap<String, String> = rtf.info().into_iter().collect();
        let mut entries: Vec<_> = self.doc.metadata.iter().collect();
        entries.sort_by_key(|(key, _)| *key);
        for (key, value) in entries {
            let is_written = matches!(value, PropValue::String(v) if written.get(key) == Some(v));
            if !is_written && !key.starts_with("rtf:") {
                self.bad_value(key, value);
            }
        }
    }

    fn collect_notes(&mut self, node: &'a Node) {
        if let Some(label) = node.props.get_str(prop::LABEL) {
            match node.kind.as_str() {
                node::FOOTNOTE_DEF => {
                    self.notes.insert(label, node);
                }
                node::FOOTNOTE_REF if node.children.is_empty() => {
                    self.referenced.insert(label);
                }
                _ => {}
            }
        }
        for child in &node.children {
            self.collect_notes(child);
        }
    }

    fn warn(&mut self, severity: Severity, kind: WarningKind, message: String) {
        self.warnings
            .push(FidelityWarning::new(severity, kind, message));
    }

    fn unsupported(&mut self, node: &Node, kept: &str) {
        let kind = node.kind.as_str().to_string();
        let message = format!("RTF output has no {kind}, {kept}");
        self.warn(Severity::Major, WarningKind::UnsupportedNode(kind), message);
    }

    // ── Blocks ────────────────────────────────────────────────────────────────

    /// Runs of inline nodes become paragraphs.
    fn blocks(&mut self, nodes: &[Node]) -> Vec<Block> {
        let mut out = Vec::new();
        for run in nodes.chunk_by(|a, b| is_inline(a) && is_inline(b)) {
            match run {
                [node] if !is_inline(node) => self.block(node, &mut out),
                _ => {
                    let inlines = self.inlines(run);
                    out.push(paragraph(inlines, Align::Default, String::new()));
                }
            }
        }
        out
    }

    fn block(&mut self, node: &Node, out: &mut Vec<Block>) {
        let align = node.props.get_str(prop::STYLE_ALIGN);
        let align = align.map_or(Align::Default, alignment);
        let own_props = node.props.get_str("rtf:para-props").map(verbatim);
        match node.kind.as_str() {
            node::PARAGRAPH => {
                let inlines = self.inlines(&node.children);
                out.push(paragraph(inlines, align, own_props.unwrap_or_default()));
            }
            node::HEADING => {
                let level = node.props.get_int(prop::LEVEL).unwrap_or(1).clamp(1, 9) as u8;
                let mut inlines = self.inlines(&node.children);
                if own_props.is_none() {
                    // Without a style sheet a heading looks like one only if
                    // its text is formatted so.
                    let sizes = [48, 40, 32, 28];
                    inlines = vec![Inline::FontSize {
                        size: *sizes.get(usize::from(level) - 1).unwrap_or(&24),
                        children: vec![Inline::Bold {
                            children: inlines,
                            span: Span::NONE,
                        }],
                        span: Span::NONE,
                    }];
                }
                out.push(Block::Heading {
                    level,
                    inlines,
                    align,
                    para_props: own_props.unwrap_or_default(),
                    span: Span::NONE,
                });
            }
            node::HORIZONTAL_RULE if node.props.get_bool(prop::LAYOUT_PAGE_BREAK) == Some(true) => {
                let page = Inline::Raw {
                    rtf: "\\page".to_string(),
                    span: Span::NONE,
                };
                out.push(paragraph(vec![page], align, String::new()));
            }
            node::HORIZONTAL_RULE => {
                let props = own_props.unwrap_or_else(|| RULE_PROPS.to_string());
                out.push(paragraph(Vec::new(), align, props));
            }
            node::CODE_BLOCK => out.push(self.code_block(node)),
            node::BLOCKQUOTE | node::DEFINITION_DESC => {
                let mut blocks = self.blocks(&node.children);
                blocks.iter_mut().for_each(indent);
                out.extend(blocks);
            }
            node::DEFINITION_TERM => {
                let bold = Inline::Bold {
                    children: self.inlines(&node.children),
                    span: Span::NONE,
                };
                out.push(paragraph(vec![bold], Align::Default, String::new()));
            }
            node::LIST => out.push(self.list(node)),
            node::TABLE => {
                let mut rows = Vec::new();
                self.rows(node, false, &mut rows, out);
                out.push(Block::Table {
                    rows: self.table(&rows),
                    span: Span::NONE,
                });
            }
            node::RAW_BLOCK => match node.props.get_str(prop::FORMAT) {
                Some("rtf") => out.push(Block::Raw {
                    rtf: verbatim(node.props.get_str(prop::CONTENT).unwrap_or_default()),
                    span: Span::NONE,
                }),
                _ => self.unsupported(node, "leaving it out"),
            },
            node::FOOTNOTE_DEF => {
                let label = node.props.get_str(prop::LABEL);
                if label.is_some_and(|l| self.referenced.contains(l)) {
                    // Written where it is referred to.
                    return;
                }
                self.warn(
                    Severity::Minor,
                    WarningKind::Simplified(node::FOOTNOTE_DEF.to_string()),
                    "nothing refers to the note, anchoring it where it is defined".to_string(),
                );
                let note = Inline::Footnote {
                    endnote: false,
                    content: self.blocks(&node.children),
                    span: Span::NONE,
                };
                out.push(paragraph(vec![note], Align::Default, String::new()));
            }
            node::DOCUMENT
            | node::DIV
            | node::FIGURE
            | node::CAPTION
            | node::LIST_ITEM
            | node::DEFINITION_LIST => out.extend(self.blocks(&node.children)),
            _ => {
                self.unsupported(node, "keeping only its text");
                if let Some(content) = node.props.get_str(prop::CONTENT) {
                    out.push(paragraph(vec![text(content)], align, String::new()));
                }
                out.extend(self.blocks(&node.children));
            }
        }
    }

    fn code_block(&mut self, node: &Node) -> Block {
        if let Some(language) = node.props.get_str(prop::LANGUAGE) {
            self.warn(
                Severity::Minor,
                WarningKind::UnsupportedProperty(prop::LANGUAGE.to_string()),
                format!("RTF does not record that the code is {language}"),
            );
        }
        let content = node.props.get_str(prop::CONTENT).unwrap_or_default();
        let mut lines = Vec::new();
        for (i, line) in content.trim_end_matches('\n').split('\n').enumerate() {
            if i > 0 {
                lines.push(Inline::LineBreak { span: Span::NONE });
            }
            lines.push(text(line));
        }
        let small = Inline::FontSize {
            size: 20,
            children: lines,
            span: Span::NONE,
        };
        let code = in_font(CODE_FONT, vec![small]);
        paragraph(vec![code], Align::Default, String::new())
    }

    fn list(&mut self, node: &Node) -> Block {
        if node.props.get_int(prop::START).is_some_and(|n| n != 1) {
            self.warn(
                Severity::Minor,
                WarningKind::UnsupportedProperty(prop::START.to_string()),
                "the list will start at 1".to_string(),
            );
        }
        let items = node.children.iter().map(|item| {
            if item.kind.as_str() == node::LIST_ITEM {
                self.blocks(&item.children)
            } else {
                self.blocks(std::slice::from_ref(item))
            }
        });
        Block::List {
            items: items.collect(),
            ordered: node.props.get_bool(prop::ORDERED).unwrap_or(false),
            span: Span::NONE,
        }
    }

    /// Collects the rows under `node`. Anything else there goes to `before`.
    fn rows<'n>(
        &mut self,
        node: &'n Node,
        in_head: bool,
        rows: &mut Vec<RowSource<'n>>,
        before: &mut Vec<Block>,
    ) {
        for child in &node.children {
            let is_header_cell = |n: &Node| n.kind.as_str() == node::TABLE_HEADER;
            let is_cell = |n: &Node| n.kind.as_str() == node::TABLE_CELL;
            let mut push = |is_header| {
                rows.push(RowSource {
                    node: Some(child),
                    cells: child.children.iter().collect(),
                    is_header,
                });
            };
            match child.kind.as_str() {
                node::TABLE_HEAD => self.rows(child, true, rows, before),
                node::TABLE_BODY | node::TABLE_FOOT => self.rows(child, false, rows, before),
                node::TABLE_ROW => {
                    let headers = child.children.iter().filter(|c| is_header_cell(c)).count();
                    let is_header = in_head || headers > 0 && headers == child.children.len();
                    if headers > 0 && !is_header {
                        self.warn(
                            Severity::Minor,
                            WarningKind::UnsupportedNode(node::TABLE_HEADER.to_string()),
                            "RTF has header rows, not single header cells".to_string(),
                        );
                    }
                    push(is_header);
                }
                // Either a header row, or a header cell in a row of its own.
                node::TABLE_HEADER if child.children.iter().any(is_cell) => push(true),
                node::TABLE_HEADER => rows.push(RowSource {
                    node: None,
                    cells: vec![child],
                    is_header: true,
                }),
                _ => before.extend(self.blocks(std::slice::from_ref(child))),
            }
        }
    }

    fn table(&mut self, sources: &[RowSource<'_>]) -> Vec<TableRow> {
        // Cells that reach down into the next rows: their width and the number
        // of those rows, by column.
        let mut reaching: BTreeMap<usize, (usize, i64)> = BTreeMap::new();
        let mut rows = Vec::new();
        for source in sources {
            let props = source.node.and_then(|n| n.props.get_str("rtf:row-props"));
            if let (Some(node), Some(props)) = (source.node, props) {
                rows.push(self.defined_row(node, source.is_header, props));
                continue;
            }
            let mut cells = Vec::new();
            let mut defs = Vec::new();
            for cell in &source.cells {
                cover(&mut reaching, &mut cells, &mut defs);
                let count = |key| cell.props.get_int(key).unwrap_or(1).max(1);
                let width = count(prop::COLSPAN).min(MAX_SPAN) as usize;
                let below = count(prop::ROWSPAN) - 1;
                if below > 0 {
                    reaching.insert(cells.len(), (width, below));
                }
                let down = match below {
                    0 => Merge::None,
                    _ => Merge::First,
                };
                push_range(&mut cells, &mut defs, self.cell(cell), width, down);
            }
            cover(&mut reaching, &mut cells, &mut defs);
            let is_plain = |d: &CellDef| (d.across, d.down) == (Merge::None, Merge::None);
            // Without properties the row gets the default ones.
            let props = match !source.is_header && defs.iter().all(is_plain) {
                true => String::new(),
                false => tables::row_props(source.is_header, &defs),
            };
            rows.push(TableRow {
                cells,
                props,
                span: Span::NONE,
            });
        }
        rows
    }

    /// A row that comes with its RTF definition.
    fn defined_row(&mut self, node: &Node, is_header: bool, props: &str) -> TableRow {
        let mut props = verbatim(props);
        if is_header && !has_word(&props, "trhdr") {
            props.insert_str(0, "\\trhdr");
        }
        let mut cells: Vec<TableCell> = node.children.iter().map(|c| self.cell(c)).collect();
        if let Some(PropValue::List(covered)) = node.props.get("rtf:covered") {
            for cell in covered {
                let PropValue::Map(map) = cell else { continue };
                let index = match map.get("index") {
                    Some(PropValue::Int(n)) => usize::try_from(*n).unwrap_or(usize::MAX),
                    _ => usize::MAX,
                };
                let blocks = map.get("para-props").map(|value| {
                    let align = match map.get("align") {
                        Some(PropValue::String(align)) => alignment(align),
                        _ => Align::Default,
                    };
                    let props = match value {
                        PropValue::String(props) => verbatim(props),
                        _ => String::new(),
                    };
                    paragraph(Vec::new(), align, props)
                });
                let cell = TableCell {
                    blocks: blocks.into_iter().collect(),
                    span: Span::NONE,
                };
                cells.insert(index.min(cells.len()), cell);
            }
        }
        TableRow {
            cells,
            props,
            span: Span::NONE,
        }
    }

    fn cell(&mut self, node: &Node) -> TableCell {
        TableCell {
            blocks: self.blocks(&node.children),
            span: Span::NONE,
        }
    }

    // ── Inlines ───────────────────────────────────────────────────────────────

    fn inlines(&mut self, nodes: &[Node]) -> Vec<Inline> {
        let mut out = Vec::new();
        for node in nodes {
            self.inline(node, &mut out);
        }
        out
    }

    fn inline(&mut self, node: &Node, out: &mut Vec<Inline>) {
        let span = Span::NONE;
        let content = node.props.get_str(prop::CONTENT).unwrap_or_default();
        let inline = match node.kind.as_str() {
            node::TEXT => text(content),
            node::LINE_BREAK => Inline::LineBreak { span },
            node::SOFT_BREAK => text(" "),
            node::CODE => {
                let font = node.props.get_str(prop::STYLE_FONT).unwrap_or(CODE_FONT);
                in_font(font, vec![text(content)])
            }
            node::STRONG => Inline::Bold {
                children: self.inlines(&node.children),
                span,
            },
            node::EMPHASIS => Inline::Italic {
                children: self.inlines(&node.children),
                span,
            },
            node::UNDERLINE => {
                let kind = node.props.get_str("rtf:underline");
                Inline::Underline {
                    kind: kind.and_then(UnderlineKind::from_word).unwrap_or_default(),
                    children: self.inlines(&node.children),
                    span,
                }
            }
            // Text marked as deleted.
            node::STRIKEOUT if node.props.contains("rtf:char-props") => {
                let children = self.inlines(&node.children);
                out.extend(self.span(node, children));
                return;
            }
            node::STRIKEOUT => Inline::Strikethrough {
                double: node.props.get_bool("rtf:double").unwrap_or(false),
                children: self.inlines(&node.children),
                span,
            },
            node::SUPERSCRIPT => Inline::Superscript {
                children: self.inlines(&node.children),
                span,
            },
            node::SUBSCRIPT => Inline::Subscript {
                children: self.inlines(&node.children),
                span,
            },
            node::ALL_CAPS => Inline::AllCaps {
                children: self.inlines(&node.children),
                span,
            },
            node::SMALL_CAPS => Inline::SmallCaps {
                children: self.inlines(&node.children),
                span,
            },
            node::HIDDEN => Inline::Hidden {
                children: self.inlines(&node.children),
                span,
            },
            node::LINK => {
                let url = node.props.get_str(prop::URL).unwrap_or_default();
                let title = node.props.get_str(prop::TITLE).filter(|t| !t.is_empty());
                let field = match (node.props.get_str("rtf:field"), title) {
                    (Some(field), _) => verbatim(field),
                    (None, Some(_)) => tables::hyperlink_rtf(url, title),
                    (None, None) => String::new(),
                };
                Inline::Link {
                    url: url.into(),
                    field,
                    children: self.inlines(&node.children),
                    span,
                }
            }
            node::SPAN => {
                let children = self.inlines(&node.children);
                out.extend(self.span(node, children));
                return;
            }
            node::QUOTED => {
                let single = node.props.get_str(prop::QUOTE_TYPE) == Some("single");
                let (open, close) = match single {
                    true => ("\u{2018}", "\u{2019}"),
                    false => ("\u{201C}", "\u{201D}"),
                };
                out.push(text(open));
                out.extend(self.inlines(&node.children));
                text(close)
            }
            node::RAW_INLINE if node.props.get_str(prop::FORMAT) == Some("rtf") => Inline::Raw {
                rtf: verbatim(content),
                span,
            },
            node::RAW_INLINE => return self.unsupported(node, "leaving it out"),
            node::IMAGE => match self.image(node) {
                Some(image) => image,
                None => return,
            },
            node::FOOTNOTE_REF => {
                let label = node.props.get_str(prop::LABEL).unwrap_or_default();
                let content = if !node.children.is_empty() {
                    self.blocks(&node.children)
                } else if let Some(definition) = self.notes.get(label).copied()
                    && self.open_notes < MAX_OPEN_NOTES
                {
                    self.open_notes += 1;
                    let content = self.blocks(&definition.children);
                    self.open_notes -= 1;
                    content
                } else {
                    self.warn(
                        Severity::Major,
                        WarningKind::FeatureLost(node::FOOTNOTE_REF.to_string()),
                        format!("note {label:?} has no content here, writing it empty"),
                    );
                    Vec::new()
                };
                Inline::Footnote {
                    endnote: node.props.get_bool("rtf:endnote").unwrap_or(false),
                    content,
                    span,
                }
            }
            // A note at the place it belongs to.
            node::FOOTNOTE_DEF => {
                let label = node.props.get_str(prop::LABEL);
                if label.is_some_and(|l| self.referenced.contains(l)) {
                    return;
                }
                Inline::Footnote {
                    endnote: false,
                    content: self.blocks(&node.children),
                    span,
                }
            }
            node::POSITIONED_CONTAINER => self.shape(node),
            kind => {
                if kind != node::CITE {
                    self.unsupported(node, "keeping only its text");
                }
                if !content.is_empty() {
                    out.push(text(content));
                }
                out.extend(self.inlines(&node.children));
                return;
            }
        };
        out.push(inline);
    }

    /// Wraps `children` in what the node's properties say.
    fn span(&mut self, node: &Node, mut children: Vec<Inline>) -> Vec<Inline> {
        let span = Span::NONE;
        let own_props = node.props.get_str("rtf:char-props").unwrap_or_default();
        let own_background = tables::background(own_props, &self.colors);
        let mut wrap = |make: &dyn Fn(Vec<Inline>) -> Inline| {
            children = vec![make(std::mem::take(&mut children))];
        };
        let mut props: Vec<_> = node.props.iter().collect();
        // Properties have no order of their own; the output should.
        props.sort_by_key(|(key, _)| *key);
        for (key, value) in props {
            let string = node.props.get_str(key).unwrap_or_default();
            match key.as_str() {
                prop::STYLE_SIZE => match half_points(string) {
                    Some(size) => wrap(&|children| Inline::FontSize {
                        size,
                        children,
                        span,
                    }),
                    None => self.bad_value(key, value),
                },
                prop::STYLE_COLOR => match hex_color(string) {
                    Some((r, g, b)) => wrap(&|children| Inline::Color {
                        r,
                        g,
                        b,
                        children,
                        span,
                    }),
                    None => self.bad_value(key, value),
                },
                // The character properties say so already.
                prop::STYLE_BG_COLOR
                    if own_background.is_some() && own_background == hex_color(string) => {}
                "style:background" | prop::STYLE_BG_COLOR => match hex_color(string) {
                    Some((r, g, b)) => wrap(&|children| Inline::BgColor {
                        r,
                        g,
                        b,
                        children,
                        span,
                    }),
                    None => self.bad_value(key, value),
                },
                prop::STYLE_FONT => wrap(&|children| in_font(string, children)),
                "lang" => match language(node, string) {
                    Some(lcid) => wrap(&|children| Inline::Lang {
                        lcid,
                        children,
                        span,
                    }),
                    None => self.bad_value(key, value),
                },
                "rtf:char-props" => wrap(&|children| Inline::CharSpan {
                    char_props: verbatim(string),
                    children,
                    span,
                }),
                "rtf:field" => wrap(&|children| Inline::Field {
                    field: verbatim(string),
                    children,
                    span,
                }),
                // Goes with `lang`.
                "rtf:lcid" => {}
                _ => self.bad_value(key, value),
            }
        }
        children
    }

    fn bad_value(&mut self, key: &str, value: &PropValue) {
        self.warn(
            Severity::Minor,
            WarningKind::UnsupportedProperty(key.to_string()),
            format!("cannot write {key} = {value:?} to RTF"),
        );
    }

    fn image(&mut self, node: &Node) -> Option<Inline> {
        let span = Span::NONE;
        let get = |key: &str| node.props.get_str(key);
        if let Some(rtf) = get("rtf:raw") {
            let rtf = verbatim(rtf);
            return Some(Inline::Raw { rtf, span });
        }
        if let Some(title) = node.props.get(prop::TITLE) {
            self.bad_value(prop::TITLE, title);
        }
        if let Some(id) = get(prop::RESOURCE_ID) {
            let id = ResourceId::from_string(id);
            let width = self.length(node, "width");
            let height = self.length(node, "height");
            let resource = self.doc.resource(&id);
            let picture =
                resource.and_then(|r| crate::picture_rtf(&r.mime_type, &r.data, width, height));
            if let Some(rtf) = picture {
                return Some(Inline::Raw { rtf, span });
            }
            self.warn(
                Severity::Major,
                WarningKind::ResourceFailed(id),
                "only PNG and JPEG images can be embedded in RTF".to_string(),
            );
        }
        let alt = get(prop::ALT).filter(|alt| !alt.is_empty()).map(text);
        let Some(url) = get(prop::URL) else {
            return alt;
        };
        for key in ["width", "height"] {
            if let Some(value) = node.props.get(key) {
                self.bad_value(key, value);
            }
        }
        let field = match get("rtf:field") {
            Some(field) => verbatim(field),
            None => tables::field_rtf(&[("INCLUDEPICTURE", url)]),
        };
        Some(Inline::Field {
            field,
            children: alt.into_iter().collect(),
            span,
        })
    }

    /// A length in twips.
    fn length(&mut self, node: &Node, key: &str) -> Option<i32> {
        let value = node.props.get(key)?;
        let twips = match value {
            PropValue::Int(pixels) => length_in_twips(&pixels.to_string()),
            PropValue::Float(pixels) => length_in_twips(&pixels.to_string()),
            PropValue::String(length) => length_in_twips(length),
            _ => None,
        };
        if twips.is_none() {
            self.bad_value(key, value);
        }
        twips
    }

    fn shape(&mut self, node: &Node) -> Inline {
        let twips = |key: &str| node.props.get_int(key).unwrap_or(0) / EMU_PER_TWIP;
        let raw = |key: &str| verbatim(node.props.get_str(key).unwrap_or_default());
        if node.props.contains(prop::POSITION_ROTATION) {
            self.warn(
                Severity::Minor,
                WarningKind::UnsupportedProperty(prop::POSITION_ROTATION.to_string()),
                "RTF shapes have no rotation".to_string(),
            );
        }
        let field = |map: &HashMap<String, PropValue>, key: &str| match map.get(key) {
            Some(PropValue::String(s)) => verbatim(s),
            _ => String::new(),
        };
        let named_props = match node.props.get("rtf:sp") {
            Some(PropValue::List(pairs)) => pairs
                .iter()
                .filter_map(|pair| match pair {
                    PropValue::Map(map) => Some((field(map, "name"), field(map, "value"))),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        Inline::Shape {
            x: twips(prop::POSITION_X),
            y: twips(prop::POSITION_Y),
            width: twips(prop::POSITION_WIDTH),
            height: twips(prop::POSITION_HEIGHT),
            z_order: node.props.get_int(prop::POSITION_Z_ORDER).unwrap_or(0),
            shape_props: raw("rtf:shpinst-props"),
            named_props,
            text: self.blocks(&node.children),
            fallback_raw: raw("rtf:shprslt"),
            span: Span::NONE,
        }
    }
}

fn alignment(value: &str) -> Align {
    match value {
        "left" => Align::Left,
        "center" => Align::Center,
        "right" => Align::Right,
        "justify" => Align::Justify,
        _ => Align::Default,
    }
}

/// Adds the cells at the end of the row that cells above reach into.
fn cover(
    reaching: &mut BTreeMap<usize, (usize, i64)>,
    cells: &mut Vec<TableCell>,
    defs: &mut Vec<CellDef>,
) {
    while let Some((width, below)) = reaching.remove(&cells.len()) {
        if below > 1 {
            reaching.insert(cells.len(), (width, below - 1));
        }
        push_range(cells, defs, TableCell::default(), width, Merge::Rest);
    }
}

/// Adds a cell that is `width` columns wide.
fn push_range(
    cells: &mut Vec<TableCell>,
    defs: &mut Vec<CellDef>,
    cell: TableCell,
    width: usize,
    down: Merge,
) {
    cells.push(cell);
    cells.resize_with(cells.len() + width - 1, TableCell::default);
    for i in 0..width {
        let across = match i {
            0 if width == 1 => Merge::None,
            0 => Merge::First,
            _ => Merge::Rest,
        };
        let edge = (defs.len() + 1) * DEFAULT_CELL_WIDTH;
        defs.push(CellDef {
            across,
            down,
            edge: i32::try_from(edge).unwrap_or(i32::MAX),
        });
    }
}

/// Reads a length with a CSS unit, or a number of pixels.
fn length_in_twips(length: &str) -> Option<i32> {
    let length = length.trim();
    let unit = length.find(|c: char| c.is_ascii_alphabetic() || c == '%');
    let (number, unit) = length.split_at(unit.unwrap_or(length.len()));
    let twips_per_unit = match unit {
        "" | "px" => 15.0,
        "pt" => 20.0,
        "pc" => 240.0,
        "in" => 1440.0,
        "cm" => 1440.0 / 2.54,
        "mm" => 144.0 / 2.54,
        _ => return None,
    };
    let twips = (number.trim().parse::<f64>().ok()? * twips_per_unit).round();
    (1.0..=f64::from(i32::MAX))
        .contains(&twips)
        .then_some(twips as i32)
}

/// Indents a block that does not say how far it is indented.
fn indent(block: &mut Block) {
    if let Block::Paragraph { para_props, .. } | Block::Heading { para_props, .. } = block
        && !has_word(para_props, "li")
    {
        para_props.push_str(&format!("\\li{INDENT}"));
    }
}

fn half_points(size: &str) -> Option<u16> {
    let points: f64 = size.strip_suffix("pt")?.trim().parse().ok()?;
    let half = (points * 2.0).round();
    (1.0..=f64::from(u16::MAX))
        .contains(&half)
        .then_some(half as u16)
}

fn hex_color(color: &str) -> Option<(u8, u8, u8)> {
    let digits = color.strip_prefix('#').filter(|d| d.len() == 6)?;
    let value = u32::from_str_radix(digits, 16).ok()?;
    let [_, r, g, b] = value.to_be_bytes();
    Some((r, g, b))
}

fn language(node: &Node, tag: &str) -> Option<u16> {
    if let Some(lcid) = node.props.get_int("rtf:lcid") {
        return u16::try_from(lcid).ok();
    }
    if let Some(lcid) = tag.strip_prefix(UNKNOWN_LANGUAGE) {
        return lcid.parse().ok();
    }
    let found = LANGUAGES.iter().find(|(_, t)| t.eq_ignore_ascii_case(tag));
    found.map(|(lcid, _)| *lcid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emit_blocks(blocks: Vec<Node>) -> (String, Vec<FidelityWarning>) {
        let doc = Document::new().with_content(Node::new(node::DOCUMENT).children(blocks));
        let result = emit(&doc).unwrap();
        (String::from_utf8(result.value).unwrap(), result.warnings)
    }

    fn text_node(content: &str) -> Node {
        Node::new(node::TEXT).prop(prop::CONTENT, content)
    }

    #[test]
    fn heading_and_code() {
        let code = Node::new(node::CODE).prop(prop::CONTENT, "x");
        let (out, warnings) = emit_blocks(vec![
            Node::new(node::HEADING)
                .prop(prop::LEVEL, 1)
                .child(text_node("T")),
            Node::new(node::PARAGRAPH).child(code),
        ]);
        assert!(out.contains(r"\outlinelevel0 {\fs48 {\b T}}"), "{out}");
        assert!(out.contains(r"{\f1 x}"), "{out}");
        assert!(out.contains(r"{\f1\fmodern Courier New;}"), "{out}");
        assert!(warnings.is_empty());
    }

    #[test]
    fn quotes_rules_and_links() {
        let link = Node::new(node::LINK)
            .prop(prop::URL, "http://x")
            .child(text_node("y"));
        let (out, _) = emit_blocks(vec![
            Node::new(node::BLOCKQUOTE).child(Node::new(node::PARAGRAPH).child(link)),
            Node::new(node::HORIZONTAL_RULE),
        ]);
        assert!(out.contains(r"\li720 "), "{out}");
        assert!(out.contains(r#"HYPERLINK "http://x""#), "{out}");
        assert!(out.contains(r"\brdrb"), "{out}");
    }

    #[test]
    fn loss_is_reported() {
        let raw = Node::new(node::RAW_BLOCK)
            .prop(prop::FORMAT, "html")
            .prop(prop::CONTENT, "<hr>");
        assert_eq!(emit_blocks(vec![raw]).1.len(), 1);
        let span = Node::new(node::SPAN)
            .prop("html:class", "x")
            .child(text_node("y"));
        assert_eq!(emit_blocks(vec![span]).1.len(), 1);
    }

    #[test]
    fn metadata_is_written_or_reported() {
        let mut doc = Document::new();
        for key in ["title", "company", "publisher"] {
            doc.metadata.set(key, "x");
        }
        let result = emit(&doc).unwrap();
        let out = String::from_utf8(result.value).unwrap();
        assert!(out.contains(r"{\info{\title x}{\company x}}"), "{out}");
        assert_eq!(result.warnings.len(), 1);
    }

    #[test]
    fn notes_are_written_for_each_reference() {
        let reference = |label: &str| Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, label);
        let definition = |label: &str, content: Node| {
            Node::new(node::FOOTNOTE_DEF)
                .prop(prop::LABEL, label)
                .child(content)
        };
        let (out, warnings) = emit_blocks(vec![
            Node::new(node::PARAGRAPH).children([reference("a"), reference("a")]),
            definition("a", text_node("first")),
            definition("b", text_node("second")),
        ]);
        assert_eq!(out.matches("first").count(), 2, "{out}");
        assert_eq!(out.matches("second").count(), 1, "{out}");
        assert_eq!(warnings.len(), 1);

        let note = Node::new(node::FOOTNOTE_DEF).child(text_node("third"));
        let (out, warnings) = emit_blocks(vec![
            Node::new(node::PARAGRAPH).children([text_node("x"), note]),
        ]);
        assert!(out.contains(r"x{\footnote"), "{out}");
        assert!(out.contains("third") && warnings.is_empty());

        let (_, warnings) = emit_blocks(vec![
            Node::new(node::PARAGRAPH).child(reference("a")),
            definition("a", reference("a")),
        ]);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn header_rows_and_merged_cells() {
        let cell = |kind: &str| Node::new(kind).child(text_node("x"));
        let (out, warnings) = emit_blocks(vec![Node::new(node::TABLE).children([
            Node::new(node::TABLE_ROW).children([
                cell(node::TABLE_HEADER).prop(prop::ROWSPAN, 2),
                cell(node::TABLE_HEADER).prop(prop::COLSPAN, 2),
            ]),
            Node::new(node::TABLE_ROW).children([cell(node::TABLE_CELL), cell(node::TABLE_CELL)]),
        ])]);
        let first = r"\trowd\trhdr\clvmgf\cellx2000\clmgf\cellx4000\clmrg\cellx6000";
        let second = r"\trowd\clvmrg\cellx2000\cellx4000\cellx6000";
        assert!(out.contains(first), "{out}");
        assert!(out.contains(second), "{out}");
        assert_eq!(out.matches(r"\cell").count(), 6 + 6, "{out}");
        assert!(warnings.is_empty());
    }

    #[test]
    fn link_titles_and_image_sizes() {
        let mut doc = Document::new();
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x04\0\0\0\x02".to_vec();
        let id = doc.embed(rescribe_core::Resource::image("image/png", png));
        doc.content = Node::new(node::DOCUMENT).child(
            Node::new(node::PARAGRAPH).children([
                Node::new(node::LINK)
                    .prop(prop::URL, "http://x")
                    .prop(prop::TITLE, "tip")
                    .child(text_node("y")),
                Node::new(node::IMAGE)
                    .prop(prop::RESOURCE_ID, id.as_str())
                    .prop("width", "1in")
                    .prop("height", 48),
            ]),
        );
        let result = emit(&doc).unwrap();
        let out = String::from_utf8(result.value).unwrap();
        assert!(out.contains(r#"HYPERLINK "http://x" \\o "tip""#), "{out}");
        let size = r"\picw4\pich2\picwgoal1440\pichgoal720 ";
        assert!(out.contains(size), "{out}");
        assert!(result.warnings.is_empty());
    }

    #[test]
    fn backgrounds_are_written_for_word_too() {
        let span = Node::new(node::SPAN)
            .prop(prop::STYLE_BG_COLOR, "#010203")
            .child(text_node("x"));
        let (out, _) = emit_blocks(vec![span]);
        assert!(out.contains(r"{\cb1\chshdng0\chcbpat1 x}"), "{out}");
    }

    #[test]
    fn indents_are_not_mistaken() {
        let quoted = Node::new(node::PARAGRAPH)
            .prop("rtf:para-props", r"\lin5\lisb6")
            .child(text_node("x"));
        let (out, _) = emit_blocks(vec![Node::new(node::BLOCKQUOTE).child(quoted)]);
        assert!(out.contains(r"\lin5\lisb6\li720 x"), "{out}");
    }

    #[test]
    fn values() {
        assert_eq!(half_points("12.5pt"), Some(25));
        assert_eq!(half_points("bad"), None);
        assert_eq!(length_in_twips("72pt"), Some(1440));
        assert_eq!(length_in_twips("2.54cm"), Some(1440));
        assert_eq!(length_in_twips("50%"), None);
        assert_eq!(hex_color("#0080ff"), Some((0, 128, 255)));
        assert_eq!(hex_color("#00é0f"), None);
    }
}
