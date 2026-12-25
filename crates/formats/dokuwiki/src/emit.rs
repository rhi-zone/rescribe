//! AST serialization.

use crate::ast::*;
use crate::events::Event;
use crate::writer::Writer;

/// Serialize a document, by feeding its nodes to a [`Writer`].
pub(crate) fn build(doc: &DokuwikiDoc) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    blocks(&doc.blocks, &mut writer);
    writer.finish()
}

/// Collect the text a reader sees in `inlines`, without formatting.
pub fn collect_inline_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    collect(inlines, &mut out);
    out
}

fn collect(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::Bold(children, _)
            | Inline::Italic(children, _)
            | Inline::Underline(children, _)
            | Inline::Strikethrough(children, _)
            | Inline::Superscript(children, _)
            | Inline::Subscript(children, _)
            | Inline::Code(children, _)
            | Inline::Footnote(children, _) => collect(children, out),
            Inline::Text(s, _) | Inline::Smiley(s, _) => out.push_str(s),
            Inline::Entity(s, _) => out.push_str(&entity_replacement(s).unwrap_or_default()),
            Inline::Nowiki { content, .. } | Inline::Raw { content, .. } => out.push_str(content),
            Inline::Link { url, label, .. } => match label {
                Some(LinkLabel::Text(s, _)) if !s.is_empty() => out.push_str(s),
                Some(LinkLabel::Image(image)) => {
                    out.push_str(image.alt.as_deref().unwrap_or(&image.url));
                }
                _ => out.push_str(url),
            },
            Inline::Image(image) => out.push_str(image.alt.as_deref().unwrap_or("")),
            Inline::LineBreak(_) => out.push('\n'),
            Inline::SoftBreak(_) => out.push(' '),
            Inline::Embedded(block) => match &**block {
                Block::CodeBlock { content, .. }
                | Block::FileBlock { content, .. }
                | Block::Preformatted { content, .. }
                | Block::RawBlock { content, .. } => out.push_str(content),
                Block::HorizontalRule(_) => {}
                Block::Paragraph { .. }
                | Block::Heading { .. }
                | Block::Blockquote { .. }
                | Block::List { .. }
                | Block::Table { .. } => collect_block(block, out),
            },
            Inline::Macro { .. } | Inline::Rss { .. } => {}
        }
    }
}

/// Puts each paragraph, headline, list item and table row on a line of its own.
fn collect_block(block: &Block, out: &mut String) {
    fn line(out: &mut String) {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
    }
    match block {
        Block::Paragraph { inlines, .. } => {
            line(out);
            collect(inlines, out);
        }
        Block::Heading { text, .. } => {
            line(out);
            out.push_str(text);
        }
        Block::Blockquote { children, .. } => {
            for child in children {
                collect_block(child, out);
            }
        }
        Block::List { items, .. } => {
            for item in items {
                line(out);
                collect(&item.inlines, out);
                for child in &item.children {
                    collect_block(child, out);
                }
            }
        }
        Block::Table { rows, .. } => {
            for row in rows {
                line(out);
                for (i, cell) in row.cells.iter().enumerate() {
                    if i > 0 {
                        out.push(' ');
                    }
                    collect(&cell.inlines, out);
                }
            }
        }
        Block::CodeBlock { content, .. }
        | Block::FileBlock { content, .. }
        | Block::Preformatted { content, .. }
        | Block::RawBlock { content, .. } => {
            line(out);
            out.push_str(content);
        }
        Block::HorizontalRule(_) => {}
    }
}

fn blocks(blocks: &[Block], w: &mut Writer<Vec<u8>>) {
    for node in blocks {
        block(node, w);
    }
}

fn borrowed(s: &Option<String>) -> Option<std::borrow::Cow<'_, str>> {
    s.as_deref().map(Into::into)
}

fn block(node: &Block, w: &mut Writer<Vec<u8>>) {
    match node {
        Block::Paragraph { inlines: nodes, .. } => {
            w.write_event(Event::StartParagraph);
            inlines(nodes, w);
            w.write_event(Event::EndParagraph);
        }
        Block::Heading { level, text, .. } => {
            w.write_event(Event::StartHeading { level: *level });
            w.write_event(Event::Text(text.into()));
            w.write_event(Event::EndHeading);
        }
        Block::CodeBlock {
            language,
            filename,
            options,
            content,
            ..
        } => w.write_event(Event::CodeBlock {
            language: borrowed(language),
            filename: borrowed(filename),
            options: borrowed(options),
            content: content.into(),
        }),
        Block::FileBlock {
            language,
            filename,
            options,
            content,
            ..
        } => w.write_event(Event::FileBlock {
            language: borrowed(language),
            filename: borrowed(filename),
            options: borrowed(options),
            content: content.into(),
        }),
        Block::Preformatted { content, .. } => w.write_event(Event::Preformatted {
            content: content.into(),
        }),
        Block::Blockquote { children, .. } => {
            w.write_event(Event::StartBlockquote);
            blocks(children, w);
            w.write_event(Event::EndBlockquote);
        }
        Block::List { ordered, items, .. } => {
            w.write_event(Event::StartList { ordered: *ordered });
            for item in items {
                w.write_event(Event::StartListItem);
                inlines(&item.inlines, w);
                blocks(&item.children, w);
                w.write_event(Event::EndListItem);
            }
            w.write_event(Event::EndList);
        }
        Block::Table { rows, .. } => {
            w.write_event(Event::StartTable);
            for row in rows {
                w.write_event(Event::StartTableRow {
                    is_header: row.is_header,
                    closed_by: row.closed_by,
                });
                for cell in &row.cells {
                    w.write_event(Event::StartTableCell {
                        is_header: cell.is_header,
                        align: cell.align,
                        colspan: cell.colspan,
                        continues_above: cell.continues_above,
                    });
                    inlines(&cell.inlines, w);
                    w.write_event(Event::EndTableCell);
                }
                w.write_event(Event::EndTableRow);
            }
            w.write_event(Event::EndTable);
        }
        Block::HorizontalRule(_) => w.write_event(Event::HorizontalRule),
        Block::RawBlock {
            format, content, ..
        } => w.write_event(Event::RawBlock {
            format: format.into(),
            content: content.into(),
        }),
    }
}

fn inlines(nodes: &[Inline], w: &mut Writer<Vec<u8>>) {
    for node in nodes {
        inline(node, w);
    }
}

fn span<'a>(start: Event<'a>, children: &[Inline], end: Event<'a>, w: &mut Writer<Vec<u8>>) {
    w.write_event(start);
    inlines(children, w);
    w.write_event(end);
}

fn image(image: &Image, w: &mut Writer<Vec<u8>>) {
    w.write_event(Event::InlineImage {
        url: (&image.url).into(),
        params: borrowed(&image.params),
        alt: borrowed(&image.alt),
        align: image.align,
    });
}

fn inline(node: &Inline, w: &mut Writer<Vec<u8>>) {
    match node {
        Inline::Text(s, _) => w.write_event(Event::Text(s.into())),
        Inline::Bold(c, _) => span(Event::StartBold, c, Event::EndBold, w),
        Inline::Italic(c, _) => span(Event::StartItalic, c, Event::EndItalic, w),
        Inline::Underline(c, _) => span(Event::StartUnderline, c, Event::EndUnderline, w),
        Inline::Strikethrough(c, _) => {
            span(Event::StartStrikethrough, c, Event::EndStrikethrough, w);
        }
        Inline::Superscript(c, _) => span(Event::StartSuperscript, c, Event::EndSuperscript, w),
        Inline::Subscript(c, _) => span(Event::StartSubscript, c, Event::EndSubscript, w),
        Inline::Code(c, _) => span(Event::StartCode, c, Event::EndCode, w),
        Inline::Footnote(c, _) => span(Event::StartFootnote, c, Event::EndFootnote, w),
        Inline::Nowiki { content, tag, .. } => w.write_event(Event::Nowiki {
            content: content.into(),
            tag: *tag,
        }),
        Inline::Link {
            url, label, syntax, ..
        } => {
            w.write_event(Event::StartLink {
                url: url.into(),
                syntax: *syntax,
            });
            match label {
                Some(LinkLabel::Text(s, _)) => w.write_event(Event::Text(s.into())),
                Some(LinkLabel::Image(node)) => image(node, w),
                None => {}
            }
            w.write_event(Event::EndLink);
        }
        Inline::Image(node) => image(node, w),
        Inline::LineBreak(_) => w.write_event(Event::LineBreak),
        Inline::SoftBreak(_) => w.write_event(Event::SoftBreak),
        Inline::Entity(s, _) => w.write_event(Event::Entity(s.into())),
        Inline::Smiley(s, _) => w.write_event(Event::Smiley(s.into())),
        Inline::Macro { name, .. } => w.write_event(Event::Macro { name: name.into() }),
        Inline::Rss { source, .. } => w.write_event(Event::Rss {
            source: source.into(),
        }),
        Inline::Raw {
            format, content, ..
        } => w.write_event(Event::RawInline {
            format: format.into(),
            content: content.into(),
        }),
        Inline::Embedded(node) => block(node, w),
    }
}
