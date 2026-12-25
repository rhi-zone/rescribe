//! AST writer: walks the tree and drives the streaming [`Writer`].

use crate::ast::*;
use crate::events::Event;
use crate::inline::wiki_word_label;
use crate::writer::Writer;

pub(crate) fn build(doc: &TwikiDoc) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    walk_blocks(&doc.blocks, &mut |event| writer.write_event(event));
    writer.finish()
}

/// The text a reader of the rendered page would see, without formatting.
pub fn collect_inline_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    collect(inlines, &mut out);
    out
}

fn collect(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::Text(text, _) | Inline::Escape { text, .. } => out.push_str(text),
            Inline::Code(code, _) | Inline::BoldCode(code, _) => {
                out.push_str(&crate::decode_entities(code));
            }
            Inline::Verbatim {
                content,
                tag: CodeTag::Pre,
                ..
            } => out.push_str(&crate::pre_text(content)),
            Inline::Verbatim { content, .. } => out.push_str(content),
            Inline::Bold(children, _)
            | Inline::Italic(children, _)
            | Inline::BoldItalic(children, _)
            | Inline::Strikethrough(children, _)
            | Inline::Superscript(children, _)
            | Inline::Subscript(children, _)
            | Inline::Underline(children, _)
            | Inline::Element { children, .. } => collect(children, out),
            Inline::Link { url, label, .. } if label.is_empty() => out.push_str(url),
            Inline::Link { label, .. } => collect(label, out),
            Inline::Autolink { url, .. } => out.push_str(url),
            Inline::SoftBreak { .. } => out.push(' '),
            Inline::LineBreak { .. } => out.push('\n'),
            Inline::Image { alt, .. } => out.push_str(alt),
            Inline::RawInline { content, .. } => out.push_str(content),
            Inline::WikiWord { word, .. } => out.push_str(wiki_word_label(word)),
            Inline::Html { .. } | Inline::Anchor { .. } => {}
        }
    }
}

fn walk_blocks<'a>(blocks: &'a [Block], f: &mut impl FnMut(Event<'a>)) {
    for block in blocks {
        match block {
            Block::Paragraph { inlines, .. } => {
                f(Event::StartParagraph);
                walk_inlines(inlines, f);
                f(Event::EndParagraph);
            }
            Block::Heading {
                level,
                no_toc,
                html,
                inlines,
                ..
            } => {
                f(Event::StartHeading {
                    level: *level,
                    no_toc: *no_toc,
                    html: *html,
                });
                walk_inlines(inlines, f);
                f(Event::EndHeading);
            }
            Block::CodeBlock {
                content,
                tag,
                attrs,
                ..
            } => f(Event::CodeBlock {
                content: content.into(),
                tag: *tag,
                attrs: attrs.into(),
            }),
            Block::Literal { content, attrs, .. } => f(Event::Literal {
                content: content.into(),
                attrs: attrs.into(),
            }),
            Block::Comment { content, .. } => f(Event::Comment {
                content: content.into(),
            }),
            Block::HorizontalRule { html, .. } => f(Event::HorizontalRule { html: *html }),
            Block::RawBlock { content, .. } => f(Event::RawBlock {
                content: content.into(),
            }),
            Block::List { style, items, .. } => {
                f(Event::StartList { style: *style });
                for item in items {
                    f(Event::StartListItem {
                        number: item.number,
                        icon: item.icon.as_deref().map(Into::into),
                    });
                    walk_inlines(&item.inlines, f);
                    walk_blocks(&item.children, f);
                    f(Event::EndListItem);
                }
                f(Event::EndList);
            }
            Block::DefinitionList { items, .. } => {
                f(Event::StartDefinitionList);
                for item in items {
                    f(Event::StartDefinitionItem {
                        legacy: item.legacy,
                    });
                    f(Event::StartDefinitionTerm);
                    walk_inlines(&item.term, f);
                    f(Event::EndDefinitionTerm);
                    f(Event::StartDefinitionDesc);
                    walk_inlines(&item.desc, f);
                    f(Event::EndDefinitionDesc);
                    walk_blocks(&item.children, f);
                    f(Event::EndDefinitionItem);
                }
                f(Event::EndDefinitionList);
            }
            Block::Table { rows, .. } => {
                f(Event::StartTable);
                for row in rows {
                    f(Event::StartTableRow);
                    for cell in &row.cells {
                        f(Event::StartTableCell {
                            is_header: cell.is_header,
                            align: cell.align,
                            colspan: cell.colspan,
                            continues_above: cell.continues_above,
                        });
                        walk_inlines(&cell.inlines, f);
                        walk_blocks(&cell.children, f);
                        f(Event::EndTableCell);
                    }
                    f(Event::EndTableRow);
                }
                f(Event::EndTable);
            }
            Block::Blockquote {
                attrs, children, ..
            } => {
                f(Event::StartBlockquote {
                    attrs: attrs.into(),
                });
                walk_blocks(children, f);
                f(Event::EndBlockquote);
            }
        }
    }
}

fn walk_inlines<'a>(inlines: &'a [Inline], f: &mut impl FnMut(Event<'a>)) {
    for inline in inlines {
        let (start, children, end) = match inline {
            Inline::Bold(c, _) => (Event::StartBold, c, Event::EndBold),
            Inline::Italic(c, _) => (Event::StartItalic, c, Event::EndItalic),
            Inline::BoldItalic(c, _) => (Event::StartBoldItalic, c, Event::EndBoldItalic),
            Inline::Strikethrough(c, _) => (Event::StartStrikethrough, c, Event::EndStrikethrough),
            Inline::Superscript(c, _) => (Event::StartSuperscript, c, Event::EndSuperscript),
            Inline::Subscript(c, _) => (Event::StartSubscript, c, Event::EndSubscript),
            Inline::Underline(c, _) => (Event::StartUnderline, c, Event::EndUnderline),
            Inline::Element {
                tag,
                attrs,
                children,
                ..
            } => (
                Event::StartElement {
                    tag: tag.into(),
                    attrs: attrs.into(),
                },
                children,
                Event::EndElement,
            ),
            Inline::Link { url, label, .. } => {
                (Event::StartLink { url: url.into() }, label, Event::EndLink)
            }
            leaf => {
                f(leaf_event(leaf));
                continue;
            }
        };
        f(start);
        walk_inlines(children, f);
        f(end);
    }
}

fn leaf_event(inline: &Inline) -> Event<'_> {
    match inline {
        Inline::Text(text, _) => Event::Text(text.into()),
        Inline::Escape { source, text, .. } => Event::Escape {
            source: source.into(),
            text: text.into(),
        },
        Inline::SoftBreak { .. } => Event::SoftBreak,
        Inline::Code(code, _) => Event::InlineCode(code.into()),
        Inline::BoldCode(code, _) => Event::BoldCode(code.into()),
        Inline::Verbatim {
            content,
            tag,
            attrs,
            ..
        } => Event::Verbatim {
            content: content.into(),
            tag: *tag,
            attrs: attrs.into(),
        },
        Inline::Autolink { url, email, .. } => Event::Autolink {
            url: url.into(),
            email: *email,
        },
        Inline::LineBreak { html, .. } => Event::LineBreak { html: *html },
        Inline::Image {
            url, alt, attrs, ..
        } => Event::Image {
            url: url.clone(),
            alt: alt.clone(),
            attrs: attrs.clone(),
        },
        Inline::RawInline { content, .. } => Event::RawInline {
            content: content.into(),
        },
        Inline::Html { content, .. } => Event::Html {
            content: content.into(),
        },
        Inline::WikiWord { word, .. } => Event::WikiWord { word: word.into() },
        Inline::Anchor { name, .. } => Event::Anchor { name: name.into() },
        Inline::Bold(..)
        | Inline::Italic(..)
        | Inline::BoldItalic(..)
        | Inline::Strikethrough(..)
        | Inline::Superscript(..)
        | Inline::Subscript(..)
        | Inline::Underline(..)
        | Inline::Element { .. }
        | Inline::Link { .. } => unreachable!("walk_inlines handles containers"),
    }
}
