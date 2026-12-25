//! Writes an AST by walking it and feeding the streaming writer.

use std::borrow::Cow;

use crate::ast::*;
use crate::events::MuseEvent;
use crate::writer::Writer;

/// Write a document as Muse markup.
pub fn build(doc: &MuseDoc) -> String {
    let mut w = Writer::new(Vec::new());
    w.write_event(MuseEvent::StartDocument);
    for d in &doc.directives {
        w.write_event(MuseEvent::Directive {
            name: Cow::Borrowed(&d.name),
            value: Cow::Borrowed(&d.value),
        });
    }
    blocks(&mut w, &doc.blocks);
    w.write_event(MuseEvent::EndDocument);
    String::from_utf8(w.finish()).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into())
}

type Out = Writer<Vec<u8>>;

fn borrowed(s: &Option<String>) -> Option<Cow<'_, str>> {
    s.as_deref().map(Cow::Borrowed)
}

/// Indentation can only mark a single paragraph.
fn usable(syntax: BlockSyntax, children: &[Block]) -> BlockSyntax {
    match children {
        [Block::Paragraph { .. }] => syntax,
        _ => BlockSyntax::Tag,
    }
}

fn blocks(w: &mut Out, list: &[Block]) {
    for b in list {
        block(w, b);
    }
}

fn wrap(w: &mut Out, start: MuseEvent<'_>, children: &[Block], end: MuseEvent<'_>) {
    w.write_event(start);
    blocks(w, children);
    w.write_event(end);
}

fn span(w: &mut Out, start: MuseEvent<'_>, children: &[Inline], end: MuseEvent<'_>) {
    w.write_event(start);
    inlines(w, children);
    w.write_event(end);
}

fn block(w: &mut Out, b: &Block) {
    match b {
        Block::Paragraph { inlines, .. } => span(
            w,
            MuseEvent::StartParagraph,
            inlines,
            MuseEvent::EndParagraph,
        ),
        Block::Heading {
            level,
            anchor,
            inlines,
            ..
        } => span(
            w,
            MuseEvent::StartHeading {
                level: *level,
                anchor: anchor.clone(),
            },
            inlines,
            MuseEvent::EndHeading,
        ),
        Block::CodeBlock {
            content, syntax, ..
        } => w.write_event(MuseEvent::CodeBlock {
            content: Cow::Borrowed(content),
            syntax: *syntax,
        }),
        Block::Blockquote {
            children, syntax, ..
        } => wrap(
            w,
            MuseEvent::StartBlockquote {
                syntax: usable(*syntax, children),
            },
            children,
            MuseEvent::EndBlockquote,
        ),
        Block::CenteredBlock {
            children, syntax, ..
        } => wrap(
            w,
            MuseEvent::StartCenteredBlock {
                syntax: usable(*syntax, children),
            },
            children,
            MuseEvent::EndCenteredBlock,
        ),
        Block::RightBlock {
            children, syntax, ..
        } => wrap(
            w,
            MuseEvent::StartRightBlock {
                syntax: usable(*syntax, children),
            },
            children,
            MuseEvent::EndRightBlock,
        ),
        Block::Region { kind, children, .. } => wrap(
            w,
            MuseEvent::StartRegion { kind: kind.clone() },
            children,
            MuseEvent::EndRegion,
        ),
        Block::List {
            kind,
            indent,
            items,
            ..
        } => {
            w.write_event(MuseEvent::StartList {
                kind: *kind,
                indent: *indent,
            });
            for item in items {
                wrap(
                    w,
                    MuseEvent::StartListItem,
                    &item.children,
                    MuseEvent::EndListItem,
                );
            }
            w.write_event(MuseEvent::EndList);
        }
        Block::DefinitionList { indent, items, .. } => {
            w.write_event(MuseEvent::StartDefinitionList { indent: *indent });
            for item in items {
                span(
                    w,
                    MuseEvent::StartDefinitionTerm,
                    &item.term,
                    MuseEvent::EndDefinitionTerm,
                );
                for description in &item.descriptions {
                    wrap(
                        w,
                        MuseEvent::StartDefinitionDesc,
                        description,
                        MuseEvent::EndDefinitionDesc,
                    );
                }
            }
            w.write_event(MuseEvent::EndDefinitionList);
        }
        Block::HorizontalRule { .. } => w.write_event(MuseEvent::HorizontalRule),
        Block::PageBreak { .. } => w.write_event(MuseEvent::PageBreak),
        Block::Verse { lines, syntax, .. } => {
            w.write_event(MuseEvent::StartVerse {
                syntax: match lines[..] {
                    [] => VerseSyntax::Tag,
                    _ => *syntax,
                },
            });
            for line in lines {
                span(
                    w,
                    MuseEvent::StartVerseLine {
                        indent: line.indent,
                    },
                    &line.inlines,
                    MuseEvent::EndVerseLine,
                );
            }
            w.write_event(MuseEvent::EndVerse);
        }
        Block::LiteralBlock {
            style,
            exact,
            content,
            ..
        } => w.write_event(MuseEvent::LiteralBlock {
            style: borrowed(style),
            exact: *exact,
            content: Cow::Borrowed(content),
        }),
        Block::SrcBlock { lang, content, .. } => w.write_event(MuseEvent::SrcBlock {
            lang: borrowed(lang),
            content: Cow::Borrowed(content),
        }),
        Block::Comment {
            content, syntax, ..
        } => w.write_event(MuseEvent::Comment {
            content: Cow::Borrowed(content),
            syntax: *syntax,
        }),
        Block::Evaluated { source, .. } => w.write_event(MuseEvent::EvaluatedBlock {
            source: Cow::Borrowed(source),
        }),
        Block::GridTable { content, .. } => w.write_event(MuseEvent::GridTable {
            content: Cow::Borrowed(content),
        }),
        Block::Table { rows, .. } => {
            w.write_event(MuseEvent::StartTable);
            for row in rows {
                w.write_event(MuseEvent::StartTableRow {
                    kind: row.kind.clone(),
                });
                for cell in &row.cells {
                    span(
                        w,
                        MuseEvent::StartTableCell,
                        &cell.inlines,
                        MuseEvent::EndTableCell,
                    );
                }
                w.write_event(MuseEvent::EndTableRow);
            }
            w.write_event(MuseEvent::EndTable);
        }
        Block::FootnoteDef {
            label,
            secondary,
            children,
            ..
        } => wrap(
            w,
            MuseEvent::StartFootnoteDef {
                label: Cow::Borrowed(label),
                secondary: *secondary,
            },
            children,
            MuseEvent::EndFootnoteDef,
        ),
    }
}

fn inlines(w: &mut Out, list: &[Inline]) {
    for i in list {
        inline(w, i);
    }
}

fn inline(w: &mut Out, i: &Inline) {
    match i {
        Inline::Text(s, _) => w.write_event(MuseEvent::Text(Cow::Borrowed(s))),
        Inline::SoftBreak(_) => w.write_event(MuseEvent::SoftBreak),
        Inline::NonBreakingSpace(_) => w.write_event(MuseEvent::NonBreakingSpace),
        Inline::LineBreak(_) => w.write_event(MuseEvent::LineBreak),
        Inline::Bold(children, syntax, _) => span(
            w,
            MuseEvent::StartBold { syntax: *syntax },
            children,
            MuseEvent::EndBold,
        ),
        Inline::Italic(children, syntax, _) => span(
            w,
            MuseEvent::StartItalic { syntax: *syntax },
            children,
            MuseEvent::EndItalic,
        ),
        Inline::Underline(children, _) => span(
            w,
            MuseEvent::StartUnderline,
            children,
            MuseEvent::EndUnderline,
        ),
        Inline::Strikethrough(children, _) => span(
            w,
            MuseEvent::StartStrikethrough,
            children,
            MuseEvent::EndStrikethrough,
        ),
        Inline::Superscript(children, _) => span(
            w,
            MuseEvent::StartSuperscript,
            children,
            MuseEvent::EndSuperscript,
        ),
        Inline::Subscript(children, _) => span(
            w,
            MuseEvent::StartSubscript,
            children,
            MuseEvent::EndSubscript,
        ),
        Inline::Span { kind, children, .. } => span(
            w,
            MuseEvent::StartSpan { kind: kind.clone() },
            children,
            MuseEvent::EndSpan,
        ),
        Inline::Link { url, children, .. } => span(
            w,
            MuseEvent::StartLink {
                url: Cow::Borrowed(url),
            },
            children,
            MuseEvent::EndLink,
        ),
        Inline::Image {
            src,
            options,
            children,
            ..
        } => span(
            w,
            MuseEvent::StartImage {
                src: Cow::Borrowed(src),
                options: borrowed(options),
            },
            children,
            MuseEvent::EndImage,
        ),
        Inline::Code(s, syntax, _) => w.write_event(MuseEvent::Code {
            content: Cow::Borrowed(s),
            syntax: *syntax,
        }),
        Inline::FootnoteRef {
            label, secondary, ..
        } => w.write_event(MuseEvent::FootnoteRef {
            label: Cow::Borrowed(label),
            secondary: *secondary,
        }),
        Inline::Anchor { name, .. } => w.write_event(MuseEvent::Anchor {
            name: Cow::Borrowed(name),
        }),
        Inline::Ruby { base, text, .. } => w.write_event(MuseEvent::Ruby {
            base: Cow::Borrowed(base),
            text: Cow::Borrowed(text),
        }),
        Inline::Math(s, _) => w.write_event(MuseEvent::Math(Cow::Borrowed(s))),
        Inline::Literal {
            style,
            exact,
            content,
            ..
        } => w.write_event(MuseEvent::Literal {
            style: borrowed(style),
            exact: *exact,
            content: Cow::Borrowed(content),
        }),
        Inline::Evaluated { source, .. } => w.write_event(MuseEvent::Evaluated {
            source: Cow::Borrowed(source),
        }),
        Inline::Cite { kind, content, .. } => w.write_event(MuseEvent::Cite {
            kind: borrowed(kind),
            content: Cow::Borrowed(content),
        }),
    }
}
