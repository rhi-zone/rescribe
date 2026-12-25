//! The tree writer.

use crate::ast::{Block, Inline, RtfDoc};
use crate::format::Format;
use crate::sem_writer::{Serializer, ShapeStart};
use crate::tables;

pub(crate) fn emit(doc: &RtfDoc) -> String {
    let (fonts, colors) = tables::complete(doc);
    let mut ser = Serializer::default();
    ser.start_document(&fonts, &colors, &doc.prolog);
    blocks(&mut ser, &doc.blocks);
    ser.end_document();
    ser.out
}

fn blocks(ser: &mut Serializer, content: &[Block]) {
    for block in content {
        match block {
            Block::Paragraph {
                inlines: content,
                align,
                para_props,
                ..
            } => {
                ser.start_paragraph(*align, None, para_props);
                inlines(ser, content);
                ser.end_paragraph();
            }
            Block::Heading {
                level,
                inlines: content,
                align,
                para_props,
                ..
            } => {
                ser.start_paragraph(*align, Some(*level), para_props);
                inlines(ser, content);
                ser.end_paragraph();
            }
            Block::List { ordered, items, .. } => {
                ser.start_list(*ordered);
                for item in items {
                    ser.start_item();
                    blocks(ser, item);
                    ser.end_block();
                }
                ser.end_block();
            }
            Block::Table { rows, .. } => {
                for row in rows {
                    ser.start_row(&row.props);
                    for cell in &row.cells {
                        ser.start_cell();
                        blocks(ser, &cell.blocks);
                        ser.end_cell();
                    }
                    ser.end_row();
                }
            }
            Block::Raw { rtf, .. } => ser.raw_block(rtf),
        }
    }
}

fn inlines(ser: &mut Serializer, content: &[Inline]) {
    for inline in content {
        if let Some((format, children)) = Format::of(inline) {
            ser.start_format(&format);
            inlines(ser, children);
            ser.end_format();
            continue;
        }
        match inline {
            Inline::Text { text, .. } => ser.text(text),
            Inline::LineBreak { .. } => ser.line_break(),
            Inline::Raw { rtf, .. } => ser.raw_inline(rtf),
            Inline::Link {
                url,
                field,
                children,
                ..
            } => {
                ser.start_link(url, field);
                inlines(ser, children);
                ser.end_field();
            }
            Inline::Field {
                field, children, ..
            } => {
                ser.start_field(field);
                inlines(ser, children);
                ser.end_field();
            }
            Inline::Footnote {
                endnote, content, ..
            } => {
                ser.start_footnote(*endnote);
                blocks(ser, content);
                ser.end_footnote();
            }
            Inline::Shape {
                x,
                y,
                width,
                height,
                z_order,
                shape_props,
                named_props,
                text,
                fallback_raw,
                ..
            } => {
                ser.start_shape(&ShapeStart {
                    x: *x,
                    y: *y,
                    width: *width,
                    height: *height,
                    z_order: *z_order,
                    props: shape_props,
                    named_props,
                });
                blocks(ser, text);
                ser.end_shape(fallback_raw);
            }
            // Formatting, handled above.
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{Align, Span, TableCell, TableRow};
    use crate::parse::parse;

    fn text(s: &str) -> Inline {
        Inline::Text {
            text: s.into(),
            span: Span::NONE,
        }
    }

    fn para(inlines: Vec<Inline>) -> Block {
        Block::Paragraph {
            inlines,
            align: Align::Default,
            para_props: String::new(),
            span: Span::NONE,
        }
    }

    /// A tree built by hand, in none of the parser's habits.
    #[test]
    fn built_trees_survive() {
        let span = Span::NONE;
        let italic_bold = Inline::Italic {
            children: vec![Inline::Bold {
                children: vec![text("a"), text("b")],
                span,
            }],
            span,
        };
        let color = Inline::Color {
            r: 1,
            g: 2,
            b: 3,
            children: vec![Inline::Font {
                name: "Mono".into(),
                children: vec![text("code")],
                span,
            }],
            span,
        };
        let nested = Block::List {
            ordered: true,
            items: vec![vec![para(vec![text("inner")])]],
            span,
        };
        let doc = RtfDoc {
            blocks: vec![
                para(vec![italic_bold, color]),
                Block::List {
                    ordered: false,
                    items: vec![
                        vec![para(vec![text("one")]), para(vec![text("more")])],
                        vec![para(vec![text("two")]), nested],
                    ],
                    span,
                },
                Block::Table {
                    rows: vec![TableRow {
                        cells: vec![
                            TableCell {
                                blocks: vec![para(vec![text("x")]), para(vec![text("y")])],
                                span,
                            },
                            TableCell::default(),
                        ],
                        props: String::new(),
                        span,
                    }],
                    span,
                },
                para(vec![]),
            ],
            ..RtfDoc::default()
        }
        .normalize();
        let emitted = emit(&doc);
        assert_eq!(parse(emitted.as_bytes()).0.strip_spans(), doc, "{emitted}");
    }
}
