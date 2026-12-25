//! Writes an AST, by feeding its events to the [`Writer`].

use std::borrow::Cow;

use crate::ast::*;
use crate::events::Event;
use crate::writer::Writer;

pub(crate) fn emit(doc: &TikiwikiDoc) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    for block in &doc.blocks {
        block_events(block, &mut |e| writer.write_event(e));
    }
    writer.finish()
}

type Out<'f, 'a> = &'f mut dyn FnMut(Event<'a>);

fn block_events<'a>(block: &'a Block, out: Out<'_, 'a>) {
    match block {
        Block::Paragraph { inlines, .. } => {
            out(Event::StartParagraph);
            inline_events(inlines, out);
            out(Event::EndParagraph);
        }
        Block::Heading {
            level,
            fold,
            numbering,
            inlines,
            ..
        } => {
            out(Event::StartHeading {
                level: *level,
                fold: *fold,
                numbering: *numbering,
            });
            inline_events(inlines, out);
            out(Event::EndHeading);
        }
        Block::TitleBar { inlines, .. } => {
            out(Event::StartTitleBar);
            inline_events(inlines, out);
            out(Event::EndTitleBar);
        }
        Block::CodeBlock {
            params, content, ..
        } => out(Event::CodeBlock {
            params: params.clone(),
            content: content.into(),
        }),
        Block::Preformatted { wiki, content, .. } => out(Event::Preformatted {
            wiki: *wiki,
            content: content.into(),
        }),
        Block::Blockquote { params, blocks, .. } => {
            out(Event::StartBlockquote {
                params: params.clone(),
            });
            for block in blocks {
                block_events(block, out);
            }
            out(Event::EndBlockquote);
        }
        Block::Container {
            kind,
            params,
            blocks,
            ..
        } => {
            out(Event::StartContainer {
                kind: *kind,
                params: params.clone(),
            });
            for block in blocks {
                block_events(block, out);
            }
            out(Event::EndContainer);
        }
        Block::List { ordered, items, .. } => {
            out(Event::StartList { ordered: *ordered });
            for item in items {
                out(Event::StartListItem {
                    implicit: item.implicit,
                    fold: item.fold,
                });
                inline_events(&item.inlines, out);
                for block in &item.children {
                    block_events(block, out);
                }
                out(Event::EndListItem);
            }
            out(Event::EndList);
        }
        Block::DefinitionList { items, .. } => {
            out(Event::StartDefinitionList);
            for item in items {
                out(Event::StartDefinitionItem);
                out(Event::StartDefinitionTerm);
                inline_events(&item.term, out);
                out(Event::EndDefinitionTerm);
                out(Event::StartDefinitionDesc);
                inline_events(&item.desc, out);
                out(Event::EndDefinitionDesc);
                out(Event::EndDefinitionItem);
            }
            out(Event::EndDefinitionList);
        }
        Block::Table { rows, .. } => {
            out(Event::StartTable);
            for row in rows {
                out(Event::StartTableRow {
                    delimiter: row.delimiter,
                });
                for cell in &row.cells {
                    out(Event::StartTableCell);
                    inline_events(&cell.inlines, out);
                    out(Event::EndTableCell);
                }
                out(Event::EndTableRow);
            }
            out(Event::EndTable);
        }
        Block::HorizontalRule { width, .. } => out(Event::HorizontalRule { width: *width }),
        Block::PageBreak { .. } => out(Event::PageBreak),
    }
}

fn inline_events<'a>(inlines: &'a [Inline], out: Out<'_, 'a>) {
    for inline in inlines {
        let (start, children, end) = match inline {
            Inline::Bold(c, _) => (Event::StartBold, c, Event::EndBold),
            Inline::Italic(c, _) => (Event::StartItalic, c, Event::EndItalic),
            Inline::Underline(c, _) => (Event::StartUnderline, c, Event::EndUnderline),
            Inline::Strikethrough(c, _) => (Event::StartStrikethrough, c, Event::EndStrikethrough),
            Inline::Superscript(c, _) => (Event::StartSuperscript, c, Event::EndSuperscript),
            Inline::Subscript(c, _) => (Event::StartSubscript, c, Event::EndSubscript),
            Inline::Box(c, _) => (Event::StartBox, c, Event::EndBox),
            Inline::Center(c, _) => (Event::StartCenter, c, Event::EndCenter),
            Inline::Color {
                foreground,
                background,
                children,
                ..
            } => (
                Event::StartColor {
                    foreground: foreground.into(),
                    background: borrowed(background),
                },
                children,
                Event::EndColor,
            ),
            Inline::Link {
                url,
                children,
                relation,
                ..
            } => (
                Event::StartLink {
                    url: url.into(),
                    relation: borrowed(relation),
                },
                children,
                Event::EndLink,
            ),
            Inline::WikiLink {
                page,
                anchor,
                relation,
                children,
                ..
            } => (
                Event::StartWikiLink {
                    page: page.into(),
                    anchor: borrowed(anchor),
                    relation: borrowed(relation),
                },
                children,
                Event::EndWikiLink,
            ),
            Inline::Text(s, _) => {
                out(Event::Text(s.into()));
                continue;
            }
            Inline::SoftBreak { .. } => {
                out(Event::SoftBreak);
                continue;
            }
            Inline::LineBreak { .. } => {
                out(Event::LineBreak);
                continue;
            }
            Inline::Code(s, _) => {
                out(Event::InlineCode(s.into()));
                continue;
            }
            Inline::Nowiki(s, _) => {
                out(Event::Nowiki(s.into()));
                continue;
            }
            Inline::Image {
                url, alt, params, ..
            } => {
                out(Event::InlineImage {
                    url: url.clone(),
                    alt: alt.clone(),
                    params: params.clone(),
                });
                continue;
            }
            Inline::Preformatted { wiki, content, .. } => {
                out(Event::InlinePreformatted {
                    wiki: *wiki,
                    content: content.into(),
                });
                continue;
            }
            Inline::Comment { html, content, .. } => {
                out(Event::Comment {
                    html: *html,
                    content: content.into(),
                });
                continue;
            }
            Inline::CharRef { source, ch, .. } => {
                out(Event::CharRef {
                    source: source.into(),
                    ch: *ch,
                });
                continue;
            }
            Inline::Plugin {
                name, args, body, ..
            } => {
                out(Event::Plugin {
                    name: name.into(),
                    args: args.into(),
                    body: borrowed(body),
                });
                continue;
            }
        };
        out(start);
        inline_events(children, out);
        out(end);
    }
}

fn borrowed(s: &Option<String>) -> Option<Cow<'_, str>> {
    s.as_deref().map(Cow::Borrowed)
}
