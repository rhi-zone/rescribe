//! `RtfDoc` to `Document`.

use super::{EMU_PER_TWIP, LANGUAGES, UNKNOWN_LANGUAGE};
use crate::props::has_word;
use crate::tables::{self, CellDef, Merge};
use crate::{Align, Block, Color, Inline, RtfDoc, Span, TableCell, TableRow, UnderlineKind};
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, PropValue,
    Resource, Severity, WarningKind,
};
use rescribe_format_api::Parse as _;
use rescribe_std::{node, prop};
use std::collections::{HashMap, HashSet};

/// Parse an RTF document.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse an RTF document with custom options.
pub fn parse_with_options(
    input: &str,
    _options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    let (rtf, diagnostics) = RtfDoc::parse(input.as_bytes());
    let mut reader = Reader {
        doc: Document::new(),
        monospaced: rtf
            .font_table
            .iter()
            .filter(|f| has_word(&f.props, "fmodern"))
            .map(|f| f.name.clone())
            .collect(),
        codepage: tables::document_codepage(&rtf.prolog),
        colors: rtf.color_table.clone(),
        warnings: Vec::new(),
    };
    let blocks = reader.blocks(&rtf.blocks);
    let mut doc = reader.doc;
    doc.content = Node::new(node::DOCUMENT)
        .span(span(rtf.span))
        .children(blocks);

    for (key, value) in rtf.info() {
        doc.metadata.set(key, value);
    }
    for (key, value) in [
        ("rtf:font-table", tables::font_table_rtf(&rtf.font_table)),
        ("rtf:color-table", tables::color_table_rtf(&rtf.color_table)),
        ("rtf:prolog", rtf.prolog),
    ] {
        doc.metadata.set(key, value);
    }

    let mut warnings = reader.warnings;
    warnings.extend(diagnostics.into_iter().map(|d| {
        let severity = match d.severity {
            crate::Severity::Info => Severity::Info,
            crate::Severity::Warning => Severity::Minor,
            crate::Severity::Error => Severity::Major,
        };
        let kind = WarningKind::FeatureLost(format!("rtf:{}", d.code));
        FidelityWarning::new(severity, kind, d.message).at(span(d.span))
    }));
    Ok(ConversionResult::with_warnings(doc, warnings))
}

fn span(span: Span) -> rescribe_core::Span {
    rescribe_core::Span {
        start: span.start,
        end: span.end,
    }
}

struct Reader {
    /// Receives embedded images.
    doc: Document,
    /// Names of the fonts in the `\fmodern` family.
    monospaced: HashSet<String>,
    codepage: u16,
    colors: Vec<Color>,
    warnings: Vec<FidelityWarning>,
}

fn hex(r: u8, g: u8, b: u8) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// What an empty cell is made of, or `None` if it has content.
fn empty_cell(cell: &TableCell) -> Option<HashMap<String, PropValue>> {
    match &cell.blocks[..] {
        [] => Some(HashMap::new()),
        [
            Block::Paragraph {
                inlines,
                align,
                para_props,
                ..
            },
        ] if inlines.is_empty() => {
            let props = PropValue::String(para_props.clone());
            let mut map = HashMap::from([("para-props".to_string(), props)]);
            if let Some(align) = align_value(*align) {
                map.insert("align".to_string(), PropValue::String(align.to_string()));
            }
            Some(map)
        }
        _ => None,
    }
}

impl Reader {
    fn blocks(&mut self, blocks: &[Block]) -> Vec<Node> {
        blocks.iter().map(|b| self.block(b)).collect()
    }

    fn block(&mut self, block: &Block) -> Node {
        let result = match block {
            Block::Paragraph {
                inlines,
                align,
                para_props,
                ..
            } => {
                let is_rule = inlines.is_empty() && has_word(para_props, "brdrb");
                let kind = match is_rule {
                    true => node::HORIZONTAL_RULE,
                    false => node::PARAGRAPH,
                };
                let result = Node::new(kind).children(self.inlines(inlines));
                let result = with_text(result, "rtf:para-props", para_props);
                with_align(result, *align)
            }
            Block::Heading {
                level,
                inlines,
                align,
                para_props,
                ..
            } => {
                // Set even if empty: it tells the writer that the heading's
                // look is given by its content.
                let result = Node::new(node::HEADING)
                    .prop(prop::LEVEL, i64::from(*level))
                    .prop("rtf:para-props", para_props.clone())
                    .children(self.inlines(inlines));
                with_align(result, *align)
            }
            Block::List { ordered, items, .. } => {
                let items: Vec<Node> = items
                    .iter()
                    .map(|item| {
                        let mut result = Node::new(node::LIST_ITEM).children(self.blocks(item));
                        if let (Some(first), Some(last)) = (item.first(), item.last()) {
                            let range = Span::new(first.span().start, last.span().end);
                            result = result.span(span(range));
                        }
                        result
                    })
                    .collect();
                Node::new(node::LIST)
                    .prop(prop::ORDERED, *ordered)
                    .children(items)
            }
            Block::Table { rows, .. } => self.table(rows),
            Block::Raw { rtf, .. } => Node::new(node::RAW_BLOCK)
                .prop(prop::FORMAT, "rtf")
                .prop(prop::CONTENT, rtf.clone()),
        };
        result.span(span(block.span()))
    }

    /// A range of merged cells becomes one cell. The cells it covers are left
    /// out; what they were made of is kept on their row.
    fn table(&mut self, rows: &[TableRow]) -> Node {
        let defs: Vec<Vec<CellDef>> = rows.iter().map(|r| tables::cell_defs(&r.props)).collect();
        let mut covered = HashSet::new();
        let mut result = Vec::with_capacity(rows.len());
        for (r, row) in rows.iter().enumerate() {
            let is_header = has_word(&row.props, "trhdr");
            let mut cells = Vec::new();
            let mut left_out = Vec::new();
            for (c, cell) in row.cells.iter().enumerate() {
                if covered.contains(&(r, c)) {
                    let mut map = empty_cell(cell).unwrap_or_default();
                    map.insert("index".to_string(), PropValue::Int(c as i64));
                    left_out.push(PropValue::Map(map));
                    continue;
                }
                let kind = match is_header {
                    true => node::TABLE_HEADER,
                    false => node::TABLE_CELL,
                };
                let mut result = self.cell(kind, cell);
                let (across, down) = merged(&defs, r, c);
                let range: Vec<_> = down
                    .iter()
                    .flat_map(|(r, c)| (0..across).map(move |i| (*r, c + i)))
                    .skip(1)
                    .collect();
                let is_empty = |(r, c): &(usize, usize)| {
                    rows[*r]
                        .cells
                        .get(*c)
                        .is_some_and(|c| empty_cell(c).is_some())
                };
                if range.iter().all(is_empty) {
                    for (key, count) in [(prop::COLSPAN, across), (prop::ROWSPAN, down.len())] {
                        if count > 1 {
                            result = result.prop(key, count as i64);
                        }
                    }
                    covered.extend(range);
                } else {
                    self.warnings.push(
                        FidelityWarning::new(
                            Severity::Minor,
                            WarningKind::FeatureLost("rtf:merged-cells".to_string()),
                            "merged cells with content of their own are kept apart",
                        )
                        .at(span(cell.span)),
                    );
                }
                cells.push(result);
            }
            let node = Node::new(node::TABLE_ROW)
                .span(span(row.span))
                .children(cells);
            let node = with_text(node, "rtf:row-props", &row.props);
            result.push(match left_out.is_empty() {
                true => node,
                false => node.prop("rtf:covered", PropValue::List(left_out)),
            });
        }
        Node::new(node::TABLE).children(result)
    }

    /// A cell with one paragraph and nothing special about it holds its content
    /// directly.
    fn cell(&mut self, kind: &str, cell: &TableCell) -> Node {
        let children = match &cell.blocks[..] {
            [
                Block::Paragraph {
                    inlines,
                    align: Align::Default,
                    para_props,
                    ..
                },
            ] if para_props.is_empty() => self.inlines(inlines),
            blocks => self.blocks(blocks),
        };
        Node::new(kind).span(span(cell.span)).children(children)
    }

    fn inlines(&mut self, inlines: &[Inline]) -> Vec<Node> {
        inlines.iter().map(|i| self.inline(i)).collect()
    }

    fn inline(&mut self, inline: &Inline) -> Node {
        let (result, children): (Node, &[Inline]) = match inline {
            Inline::Text { text, .. } => {
                let result = Node::new(node::TEXT).prop(prop::CONTENT, text.clone());
                (result, &[])
            }
            Inline::LineBreak { .. } => (Node::new(node::LINE_BREAK), &[]),
            Inline::Bold { children, .. } => (Node::new(node::STRONG), children),
            Inline::Italic { children, .. } => (Node::new(node::EMPHASIS), children),
            Inline::Underline { kind, children, .. } => {
                let result = Node::new(node::UNDERLINE);
                let result = match kind {
                    UnderlineKind::Single => result,
                    kind => result.prop("rtf:underline", kind.word()),
                };
                (result, children)
            }
            Inline::Strikethrough {
                double, children, ..
            } => {
                let result = Node::new(node::STRIKEOUT);
                let result = match double {
                    true => result.prop("rtf:double", true),
                    false => result,
                };
                (result, children)
            }
            Inline::Superscript { children, .. } => (Node::new(node::SUPERSCRIPT), children),
            Inline::Subscript { children, .. } => (Node::new(node::SUBSCRIPT), children),
            Inline::AllCaps { children, .. } => (Node::new(node::ALL_CAPS), children),
            Inline::SmallCaps { children, .. } => (Node::new(node::SMALL_CAPS), children),
            Inline::Hidden { children, .. } => (Node::new(node::HIDDEN), children),
            Inline::FontSize { size, children, .. } => {
                let points = f64::from(*size) / 2.0;
                let result = Node::new(node::SPAN).prop(prop::STYLE_SIZE, format!("{points}pt"));
                (result, children)
            }
            Inline::Color {
                r, g, b, children, ..
            } => {
                let result = Node::new(node::SPAN).prop(prop::STYLE_COLOR, hex(*r, *g, *b));
                (result, children)
            }
            Inline::BgColor {
                r, g, b, children, ..
            } => {
                let result = Node::new(node::SPAN).prop(prop::STYLE_BG_COLOR, hex(*r, *g, *b));
                (result, children)
            }
            Inline::Font { name, children, .. } => match &children[..] {
                [Inline::Text { text, .. }] if self.monospaced.contains(name) => {
                    let result = Node::new(node::CODE)
                        .prop(prop::CONTENT, text.clone())
                        .prop(prop::STYLE_FONT, name.clone());
                    (result, &[])
                }
                _ => {
                    let result = Node::new(node::SPAN).prop(prop::STYLE_FONT, name.clone());
                    (result, children)
                }
            },
            Inline::Lang { lcid, children, .. } => (language(*lcid), children),
            Inline::CharSpan {
                char_props,
                children,
                ..
            } => {
                let kind = match tables::is_deleted(char_props) {
                    true => node::STRIKEOUT,
                    false => node::SPAN,
                };
                let result = Node::new(kind).prop("rtf:char-props", char_props.clone());
                let result = match tables::background(char_props, &self.colors) {
                    Some((r, g, b)) => result.prop(prop::STYLE_BG_COLOR, hex(r, g, b)),
                    None => result,
                };
                (result, children)
            }
            Inline::Link {
                url,
                field,
                children,
                ..
            } => {
                let result = Node::new(node::LINK).prop(prop::URL, url.clone());
                let title = tables::hyperlink(field, self.codepage).and_then(|link| link.title);
                let result = with_text(result, prop::TITLE, &title.unwrap_or_default());
                (with_text(result, "rtf:field", field), children)
            }
            Inline::Field {
                field, children, ..
            } => match (
                tables::included_picture(field, self.codepage),
                &children[..],
            ) {
                (Some(url), []) => {
                    let result = Node::new(node::IMAGE).prop(prop::URL, url);
                    (result.prop("rtf:field", field.clone()), &[])
                }
                (Some(url), [Inline::Text { text, .. }]) => {
                    let result = Node::new(node::IMAGE).prop(prop::URL, url);
                    let result = result.prop(prop::ALT, text.clone());
                    (result.prop("rtf:field", field.clone()), &[])
                }
                _ => {
                    let result = Node::new(node::SPAN).prop("rtf:field", field.clone());
                    (result, children)
                }
            },
            Inline::Raw { rtf, .. } => (self.raw(rtf), &[]),
            Inline::Footnote {
                endnote, content, ..
            } => {
                let result = Node::new(node::FOOTNOTE_REF).children(self.blocks(content));
                let result = match endnote {
                    true => result.prop("rtf:endnote", true),
                    false => result,
                };
                (result, &[])
            }
            Inline::Shape { text, .. } => (shape(inline).children(self.blocks(text)), &[]),
        };
        let children = self.inlines(children);
        result.children(children).span(span(inline.span()))
    }

    fn raw(&mut self, rtf: &str) -> Node {
        match crate::picture(rtf) {
            Some(picture) => {
                let resource = Resource::image(picture.mime_type, picture.data);
                let id = self.doc.embed(resource);
                Node::new(node::IMAGE)
                    .prop(prop::RESOURCE_ID, id.as_str())
                    .prop("rtf:raw", rtf)
            }
            None => {
                let result = Node::new(node::RAW_INLINE)
                    .prop(prop::FORMAT, "rtf")
                    .prop(prop::CONTENT, rtf);
                match rtf {
                    "\\page" => result.prop(prop::LAYOUT_PAGE_BREAK, true),
                    _ => result,
                }
            }
        }
    }
}

/// The range of merged cells that starts with cell `c` of row `r`: its width,
/// and the first cell of each of its rows.
fn merged(defs: &[Vec<CellDef>], r: usize, c: usize) -> (usize, Vec<(usize, usize)>) {
    let mut down = vec![(r, c)];
    let Some(first) = defs[r].get(c) else {
        return (1, down);
    };
    let across = match first.across {
        Merge::First => {
            let rest = defs[r][c + 1..].iter();
            1 + rest.take_while(|d| d.across == Merge::Rest).count()
        }
        _ => 1,
    };
    if first.down == Merge::First {
        for (r, row) in defs.iter().enumerate().skip(r + 1) {
            // The cell with the same right edge, as rows can differ in their
            // other cells.
            let below = row
                .iter()
                .position(|d| d.down == Merge::Rest && d.edge == first.edge);
            match below {
                Some(c) => down.push((r, c)),
                None => break,
            }
        }
    }
    (across, down)
}

fn shape(inline: &Inline) -> Node {
    let result = Node::new(node::POSITIONED_CONTAINER);
    let Inline::Shape {
        x,
        y,
        width,
        height,
        z_order,
        shape_props,
        named_props,
        fallback_raw,
        ..
    } = inline
    else {
        return result;
    };
    let result = result
        .prop(prop::POSITION_X, x * EMU_PER_TWIP)
        .prop(prop::POSITION_Y, y * EMU_PER_TWIP)
        .prop(prop::POSITION_WIDTH, width * EMU_PER_TWIP)
        .prop(prop::POSITION_HEIGHT, height * EMU_PER_TWIP)
        .prop(prop::POSITION_Z_ORDER, *z_order);
    let result = with_text(result, "rtf:shpinst-props", shape_props);
    let result = with_text(result, "rtf:shprslt", fallback_raw);
    if named_props.is_empty() {
        return result;
    }
    let pairs = named_props
        .iter()
        .map(|(name, value)| {
            PropValue::Map(HashMap::from([
                ("name".to_string(), PropValue::String(name.clone())),
                ("value".to_string(), PropValue::String(value.clone())),
            ]))
        })
        .collect();
    result.prop("rtf:sp", PropValue::List(pairs))
}

fn language(lcid: u16) -> Node {
    let result = Node::new(node::SPAN);
    let Some((_, tag)) = LANGUAGES.iter().find(|(id, _)| *id == lcid) else {
        return result.prop("lang", format!("{UNKNOWN_LANGUAGE}{lcid}"));
    };
    let result = result.prop("lang", *tag);
    match LANGUAGES.iter().find(|(_, t)| t == tag) {
        Some((first, _)) if *first != lcid => result.prop("rtf:lcid", i64::from(lcid)),
        _ => result,
    }
}

/// Sets a property unless it would be empty.
fn with_text(node: Node, key: &str, value: &str) -> Node {
    match value {
        "" => node,
        value => node.prop(key, value),
    }
}

fn align_value(align: Align) -> Option<&'static str> {
    match align {
        Align::Default => None,
        Align::Left => Some("left"),
        Align::Center => Some("center"),
        Align::Right => Some("right"),
        Align::Justify => Some("justify"),
    }
}

fn with_align(node: Node, align: Align) -> Node {
    match align_value(align) {
        Some(value) => node.prop(prop::STYLE_ALIGN, value),
        None => node,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraph_and_heading() {
        let doc = parse(r"{\rtf1\pard\qc\fs48 a\par\outlinelevel1 b\par}")
            .unwrap()
            .value;
        let [first, second] = &doc.content.children[..] else {
            panic!("{:?}", doc.content);
        };
        assert_eq!(first.props.get_str(prop::STYLE_ALIGN), Some("center"));
        let size = first.children[0].props.get_str(prop::STYLE_SIZE);
        assert_eq!(size, Some("24pt"));
        assert_eq!(second.kind.as_str(), node::HEADING);
        assert_eq!(second.props.get_int(prop::LEVEL), Some(2));
    }

    #[test]
    fn pictures_become_resources() {
        let doc = parse(r"{\rtf1{\pict\pngblip 8950}\par}").unwrap().value;
        let image = &doc.content.children[0].children[0];
        assert_eq!(image.kind.as_str(), node::IMAGE);
        assert_eq!(doc.resources.len(), 1);
    }

    fn first(input: &str) -> Node {
        parse(input).unwrap().value.content.children.remove(0)
    }

    #[test]
    fn only_a_bottom_border_makes_a_rule() {
        for (border, kind) in [
            ("brdrb", node::HORIZONTAL_RULE),
            ("brdrbar", node::PARAGRAPH),
            ("brdrbtw", node::PARAGRAPH),
        ] {
            let block = first(&format!(r"{{\rtf1\pard\{border}\brdrs\par}}"));
            assert_eq!(block.kind.as_str(), kind, "{border}");
        }
    }

    #[test]
    fn merged_cells_and_header_rows() {
        let table = first(
            r"{\rtf1\trowd\trhdr\clmgf\cellx1\clmrg\cellx2\clvmgf\cellx3\pard\intbl a\cell\cell b\cell\row\trowd\cellx1\cellx2\clvmrg\cellx3\pard\intbl c\cell d\cell\pard\intbl\ql\cell\row}",
        );
        let [head, body] = &table.children[..] else {
            panic!("{table:?}");
        };
        assert_eq!(head.children.len(), 2);
        assert_eq!(head.children[0].kind.as_str(), node::TABLE_HEADER);
        assert_eq!(head.children[0].props.get_int(prop::COLSPAN), Some(2));
        assert_eq!(head.children[1].props.get_int(prop::ROWSPAN), Some(2));
        assert_eq!(body.children.len(), 2);
        assert_eq!(body.children[0].kind.as_str(), node::TABLE_CELL);
    }

    #[test]
    fn character_properties_with_a_general_meaning() {
        let paragraph = first(
            r"{\rtf1{\colortbl;\red1\green2\blue3;}{\highlight1 a}{\chcbpat1 b}{\deleted c}\page\par}",
        );
        let [highlight, shading, deleted, page] = &paragraph.children[..] else {
            panic!("{paragraph:?}");
        };
        for node in [highlight, shading] {
            assert_eq!(node.props.get_str(prop::STYLE_BG_COLOR), Some("#010203"));
        }
        assert_eq!(deleted.kind.as_str(), node::STRIKEOUT);
        assert_eq!(page.props.get_bool(prop::LAYOUT_PAGE_BREAK), Some(true));
    }

    #[test]
    fn link_titles() {
        let paragraph =
            first(r#"{\rtf1{\field{\*\fldinst HYPERLINK "http://x" \\o "tip"}{\fldrslt y}}\par}"#);
        let title = paragraph.children[0].props.get_str(prop::TITLE);
        assert_eq!(title, Some("tip"));
    }

    #[test]
    fn title_and_warnings() {
        let result = parse(r"{\rtf1{\info{\title T}}\foo x\par}").unwrap();
        assert_eq!(result.value.metadata.get_str("title"), Some("T"));
        assert!(result.has_warnings());
    }
}
