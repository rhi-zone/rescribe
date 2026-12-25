//! Writes a tree by walking it into a [`Writer`].

use crate::ast::{Block, Inline, MarkuaDoc};
use crate::events::MarkuaEvent as E;
use crate::writer::Writer;

pub(crate) fn emit(doc: &MarkuaDoc) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    blocks(&doc.blocks, &mut writer);
    writer.finish()
}

fn blocks(blocks: &[Block], out: &mut Writer<Vec<u8>>) {
    for child in blocks {
        block(child, out);
    }
}

fn block(node: &Block, out: &mut Writer<Vec<u8>>) {
    match node {
        Block::Paragraph { inlines: text, .. } => {
            out.write_event(E::StartParagraph);
            inlines(text, out);
            out.write_event(E::EndParagraph);
        }
        Block::Heading {
            level,
            setext,
            inlines: text,
            ..
        } => {
            out.write_event(E::StartHeading {
                level: *level,
                setext: *setext,
            });
            inlines(text, out);
            out.write_event(E::EndHeading);
        }
        Block::CodeBlock {
            content,
            language,
            meta,
            fence,
            ..
        } => out.write_event(E::CodeBlock {
            language: language.clone(),
            meta: meta.clone(),
            fence: *fence,
            content: content.into(),
        }),
        Block::HtmlBlock { content, .. } => out.write_event(E::HtmlBlock(content.into())),
        Block::Blockquote {
            form,
            attributes,
            children,
            ..
        } => {
            out.write_event(E::StartBlockquote {
                form: *form,
                attributes: attributes.clone(),
            });
            blocks(children, out);
            out.write_event(E::EndBlockquote);
        }
        Block::SpecialBlock {
            block_type,
            form,
            attributes,
            children,
            ..
        } => {
            out.write_event(E::StartSpecialBlock {
                kind: block_type.clone(),
                form: *form,
                attributes: attributes.clone(),
            });
            blocks(children, out);
            out.write_event(E::EndSpecialBlock);
        }
        Block::List {
            ordered,
            marker,
            items,
            ..
        } => {
            out.write_event(E::StartList {
                ordered: *ordered,
                marker: *marker,
            });
            for item in items {
                if item.preceded_by_blank {
                    out.write_event(E::BlankLine);
                }
                out.write_event(E::StartListItem {
                    number: item.number,
                });
                let mut gaps = item.gaps.iter().peekable();
                for (i, child) in item.children.iter().enumerate() {
                    if gaps.next_if(|&&gap| gap <= i).is_some() {
                        out.write_event(E::BlankLine);
                    }
                    block(child, out);
                }
                out.write_event(E::EndListItem);
            }
            out.write_event(E::EndList);
        }
        Block::DefinitionList { items, .. } => {
            out.write_event(E::StartDefinitionList);
            for item in items {
                out.write_event(E::StartDefinitionTerm);
                inlines(&item.term, out);
                out.write_event(E::EndDefinitionTerm);
                for definition in &item.definitions {
                    out.write_event(E::StartDefinitionDesc);
                    blocks(&definition.children, out);
                    out.write_event(E::EndDefinitionDesc);
                }
            }
            out.write_event(E::EndDefinitionList);
        }
        Block::FootnoteDefinition {
            label,
            endnote,
            children,
            ..
        } => {
            out.write_event(E::StartFootnoteDefinition {
                label: label.clone(),
                endnote: *endnote,
            });
            blocks(children, out);
            out.write_event(E::EndFootnoteDefinition);
        }
        Block::LinkDefinition {
            label, url, title, ..
        } => out.write_event(E::LinkDefinition {
            label: label.clone(),
            url: url.clone(),
            title: title.clone(),
        }),
        Block::Table {
            alignments, rows, ..
        } => {
            out.write_event(E::StartTable {
                alignments: alignments.clone(),
            });
            for (i, row) in rows.iter().enumerate() {
                out.write_event(E::StartTableRow { header: i == 0 });
                for cell in &row.cells {
                    out.write_event(E::StartTableCell);
                    inlines(&cell.inlines, out);
                    out.write_event(E::EndTableCell);
                }
                out.write_event(E::EndTableRow);
            }
            out.write_event(E::EndTable);
        }
        Block::HorizontalRule { marker, .. } => {
            out.write_event(E::HorizontalRule { marker: *marker });
        }
        Block::PageBreak { .. } => out.write_event(E::PageBreak),
        Block::Directive {
            keyword, argument, ..
        } => out.write_event(E::Directive {
            keyword: keyword.clone(),
            argument: argument.clone(),
        }),
        Block::AttributeList {
            attributes,
            attached,
            ..
        } => out.write_event(E::BlockAttributes {
            attributes: attributes.clone(),
            attached: *attached,
        }),
        Block::Settings { content, .. } => out.write_event(E::Settings {
            content: content.clone(),
        }),
        Block::QuizItem {
            kind,
            inlines: text,
            ..
        } => {
            out.write_event(E::StartQuizItem { kind: kind.clone() });
            inlines(text, out);
            out.write_event(E::EndQuizItem);
        }
        Block::QuizHint { children, .. } => {
            out.write_event(E::StartQuizHint);
            blocks(children, out);
            out.write_event(E::EndQuizHint);
        }
        Block::WrittenAnswer { children, .. } => {
            out.write_event(E::StartWrittenAnswer);
            blocks(children, out);
            out.write_event(E::EndWrittenAnswer);
        }
        Block::MalformedBraces { content, .. } => out.write_event(E::MalformedBraces {
            content: content.clone(),
        }),
        Block::QuizAnswer {
            points, content, ..
        } => out.write_event(E::QuizAnswer {
            points: points.clone(),
            content: content.clone(),
        }),
    }
}

fn inlines(inlines: &[Inline], out: &mut Writer<Vec<u8>>) {
    for child in inlines {
        inline(child, out);
    }
}

fn inline(inline: &Inline, out: &mut Writer<Vec<u8>>) {
    let (start, children, end) = match inline {
        Inline::Strong {
            delimiter,
            children,
            ..
        } => (
            E::StartStrong {
                delimiter: *delimiter,
            },
            children,
            E::EndStrong,
        ),
        Inline::Emphasis {
            delimiter,
            children,
            ..
        } => (
            E::StartEmphasis {
                delimiter: *delimiter,
            },
            children,
            E::EndEmphasis,
        ),
        Inline::Underline(children, _) => (E::StartUnderline, children, E::EndUnderline),
        Inline::Strikethrough(children, _) => {
            (E::StartStrikethrough, children, E::EndStrikethrough)
        }
        Inline::Subscript(children, _) => (E::StartSubscript, children, E::EndSubscript),
        Inline::Superscript(children, _) => (E::StartSuperscript, children, E::EndSuperscript),
        Inline::Span(children, _) => (E::StartSpan, children, E::EndSpan),
        Inline::Link {
            url,
            title,
            children,
            ..
        } => (
            E::StartLink {
                url: url.clone(),
                title: title.clone(),
            },
            children,
            E::EndLink,
        ),
        Inline::Image {
            url, title, alt, ..
        } => (
            E::StartImage {
                url: url.clone(),
                title: title.clone(),
            },
            alt,
            E::EndImage,
        ),
        Inline::Reference {
            label,
            form,
            image,
            children,
            ..
        } => (
            E::StartReference {
                label: label.clone(),
                form: *form,
                image: *image,
            },
            children,
            E::EndReference,
        ),
        Inline::Text(text, _) => return out.write_event(E::Text(text.into())),
        Inline::Code(code, _) => return out.write_event(E::InlineCode(code.into())),
        Inline::Html(html, _) => return out.write_event(E::InlineHtml(html.into())),
        Inline::Math {
            content, format, ..
        } => {
            return out.write_event(E::Math {
                content: content.clone(),
                format: *format,
            });
        }
        Inline::Autolink { url, email, .. } => {
            return out.write_event(E::Autolink {
                url: url.clone(),
                email: *email,
            });
        }
        Inline::FootnoteRef { label, endnote, .. } => {
            return out.write_event(E::FootnoteRef {
                label: label.clone(),
                endnote: *endnote,
            });
        }
        Inline::AttributeList { attributes, .. } => {
            return out.write_event(E::InlineAttributes {
                attributes: attributes.clone(),
            });
        }
        Inline::Emoji(name, _) => return out.write_event(E::Emoji { name: name.clone() }),
        Inline::Blank { length, .. } => return out.write_event(E::Blank { length: *length }),
        Inline::Substitution(substitution, _) => {
            return out.write_event(E::Substitution(*substitution));
        }
        Inline::LineBreak { backslash, .. } => {
            return out.write_event(E::LineBreak {
                backslash: *backslash,
            });
        }
        Inline::SoftBreak(_) => return out.write_event(E::SoftBreak),
    };
    out.write_event(start);
    inlines(children, out);
    out.write_event(end);
}

/// The text of inlines without their markup. What has none, such as raw HTML
/// and footnote references, is left out.
pub fn collect_inline_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    collect(inlines, &mut out);
    out
}

fn collect(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::Text(text, _) | Inline::Code(text, _) => out.push_str(text),
            Inline::Strong { children, .. }
            | Inline::Emphasis { children, .. }
            | Inline::Link { children, .. }
            | Inline::Image { alt: children, .. }
            | Inline::Reference { children, .. }
            | Inline::Underline(children, _)
            | Inline::Strikethrough(children, _)
            | Inline::Subscript(children, _)
            | Inline::Superscript(children, _)
            | Inline::Span(children, _) => collect(children, out),
            Inline::Math { content, .. } => out.push_str(content),
            Inline::Autolink { url, .. } => out.push_str(url),
            Inline::Substitution(substitution, _) => out.push_str(substitution.rendered()),
            Inline::Emoji(name, _) => {
                out.push(':');
                out.push_str(name);
                out.push(':');
            }
            Inline::Blank { length, .. } => out.extend(std::iter::repeat_n('_', *length)),
            Inline::LineBreak { .. } => out.push('\n'),
            Inline::SoftBreak(_) => out.push(' '),
            Inline::FootnoteRef { .. } | Inline::AttributeList { .. } | Inline::Html(..) => {}
        }
    }
}
