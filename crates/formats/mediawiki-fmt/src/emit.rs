//! AST writer: walks the tree into a [`Writer`].

use std::borrow::Cow;

use crate::ast::{Block, DefinitionKind, HtmlTag, Inline, MediawikiDoc};
use crate::events::Event;
use crate::writer::Writer;

/// Write `doc` as MediaWiki markup.
///
/// Recurses over the tree. Parsed trees are at most
/// [`MAX_DEPTH`](crate::ast::MAX_DEPTH) deep.
pub fn emit(doc: &MediawikiDoc) -> Vec<u8> {
    let mut w = Writer::new(Vec::new());
    blocks(&doc.blocks, &mut w);
    w.finish()
}

type Out = Writer<Vec<u8>>;

fn s(s: &str) -> Cow<'_, str> {
    Cow::Borrowed(s)
}

fn tag<'a>(tag: &'a Option<HtmlTag<'static>>) -> Option<HtmlTag<'a>> {
    tag.as_ref().map(HtmlTag::borrowed)
}

fn blocks(list: &[Block], w: &mut Out) {
    list.iter().for_each(|b| block(b, w));
}

fn inlines(list: &[Inline], w: &mut Out) {
    list.iter().for_each(|i| inline(i, w));
}

fn nest(start: Event<'_>, children: &[Inline], end: Event<'_>, w: &mut Out) {
    w.write_event(start);
    inlines(children, w);
    w.write_event(end);
}

fn block(b: &Block, w: &mut Out) {
    match b {
        Block::Paragraph { inlines, .. } => {
            nest(Event::StartParagraph, inlines, Event::EndParagraph, w);
        }
        Block::Heading { level, inlines, .. } => {
            let start = Event::StartHeading { level: *level };
            nest(start, inlines, Event::EndHeading, w);
        }
        Block::Preformatted { inlines, .. } => {
            nest(Event::StartPreformatted, inlines, Event::EndPreformatted, w);
        }
        Block::CodeBlock {
            tag,
            language,
            attrs,
            content,
            ..
        } => w.write_event(Event::CodeBlock {
            tag: s(tag),
            language: language.as_deref().map(s),
            attrs: s(attrs),
            content: s(content),
        }),
        Block::PreBlock { attrs, content, .. } => w.write_event(Event::PreBlock {
            attrs: s(attrs),
            content: s(content),
        }),
        Block::List { ordered, items, .. } => {
            w.write_event(Event::StartList { ordered: *ordered });
            for item in items {
                w.write_event(Event::StartListItem);
                blocks(&item.blocks, w);
                w.write_event(Event::EndListItem);
            }
            w.write_event(Event::EndList);
        }
        Block::DefinitionList { items, .. } => {
            w.write_event(Event::StartDefinitionList);
            for item in items {
                let (start, end) = match item.kind {
                    DefinitionKind::Term => (Event::StartDefinitionTerm, Event::EndDefinitionTerm),
                    DefinitionKind::Description { same_line } => (
                        Event::StartDefinitionDesc { same_line },
                        Event::EndDefinitionDesc,
                    ),
                };
                w.write_event(start);
                blocks(&item.blocks, w);
                w.write_event(end);
            }
            w.write_event(Event::EndDefinitionList);
        }
        Block::HorizontalRule { tag: t, .. } => {
            w.write_event(Event::HorizontalRule { tag: tag(t) });
        }
        Block::Table {
            attrs,
            captions,
            rows,
            ..
        } => {
            w.write_event(Event::StartTable { attrs: s(attrs) });
            let mut captions = captions.iter().peekable();
            let mut captions_before = |row: usize, w: &mut Out| {
                while let Some(c) = captions.next_if(|c| c.row <= row) {
                    let start = Event::StartTableCaption { attrs: s(&c.attrs) };
                    nest(start, &c.inlines, Event::EndTableCaption, w);
                }
            };
            for (i, row) in rows.iter().enumerate() {
                captions_before(i, w);
                w.write_event(Event::StartTableRow {
                    marker: row.marker,
                    attrs: s(&row.attrs),
                });
                for cell in &row.cells {
                    w.write_event(Event::StartTableCell {
                        is_header: cell.is_header,
                        same_line: cell.same_line,
                        attrs: s(&cell.attrs),
                    });
                    blocks(&cell.blocks, w);
                    w.write_event(Event::EndTableCell);
                }
                w.write_event(Event::EndTableRow);
            }
            captions_before(usize::MAX, w);
            w.write_event(Event::EndTable);
        }
        Block::Blockquote {
            attrs, children, ..
        } => {
            w.write_event(Event::StartBlockquote { attrs: s(attrs) });
            blocks(children, w);
            w.write_event(Event::EndBlockquote);
        }
        Block::HtmlBlock { tag, children, .. } => {
            w.write_event(Event::StartHtmlBlock {
                tag: tag.borrowed(),
            });
            blocks(children, w);
            w.write_event(Event::EndHtmlBlock);
        }
        Block::Comment { content, .. } => w.write_event(Event::BlockComment {
            content: s(content),
        }),
        Block::Redirect { target, .. } => w.write_event(Event::Redirect { target: s(target) }),
        Block::RawBlock { content, .. } => w.write_event(Event::RawBlock {
            content: s(content),
        }),
    }
}

fn inline(i: &Inline, w: &mut Out) {
    match i {
        Inline::Text { text, .. } => w.write_event(Event::Text(s(text))),
        Inline::Bold {
            tag: t, children, ..
        } => nest(
            Event::StartBold { tag: tag(t) },
            children,
            Event::EndBold,
            w,
        ),
        Inline::Italic {
            tag: t, children, ..
        } => nest(
            Event::StartItalic { tag: tag(t) },
            children,
            Event::EndItalic,
            w,
        ),
        Inline::Strikeout { tag, children, .. } => {
            let tag = tag.borrowed();
            nest(
                Event::StartStrikethrough { tag },
                children,
                Event::EndStrikethrough,
                w,
            );
        }
        Inline::Underline {
            attrs, children, ..
        } => {
            let attrs = s(attrs);
            nest(
                Event::StartUnderline { attrs },
                children,
                Event::EndUnderline,
                w,
            );
        }
        Inline::Subscript {
            attrs, children, ..
        } => {
            let attrs = s(attrs);
            nest(
                Event::StartSubscript { attrs },
                children,
                Event::EndSubscript,
                w,
            );
        }
        Inline::Superscript {
            attrs, children, ..
        } => {
            let attrs = s(attrs);
            nest(
                Event::StartSuperscript { attrs },
                children,
                Event::EndSuperscript,
                w,
            );
        }
        Inline::Code { tag, children, .. } => {
            let tag = tag.borrowed();
            nest(Event::StartCode { tag }, children, Event::EndCode, w);
        }
        Inline::Html { tag, children, .. } => {
            let tag = tag.borrowed();
            nest(Event::StartHtml { tag }, children, Event::EndHtml, w);
        }
        Inline::Link {
            kind,
            target,
            children,
            trail,
            ..
        } => {
            let start = Event::StartLink {
                kind: *kind,
                target: s(target),
            };
            nest(start, children, Event::EndLink { trail: s(trail) }, w);
        }
        Inline::Image {
            namespace,
            target,
            options,
            caption,
            ..
        } => {
            let start = Event::StartImage {
                namespace: s(namespace),
                target: s(target),
                options: options.iter().map(|o| s(o)).collect(),
            };
            nest(start, caption, Event::EndImage, w);
        }
        Inline::LineBreak { attrs, .. } => w.write_event(Event::LineBreak { attrs: s(attrs) }),
        Inline::SoftBreak { .. } => w.write_event(Event::SoftBreak),
        Inline::FootnoteRef {
            label,
            attrs,
            content,
            ..
        } => {
            let (label, attrs) = (s(label), s(attrs));
            match content {
                Some(content) => nest(
                    Event::StartFootnote { label, attrs },
                    content,
                    Event::EndFootnote,
                    w,
                ),
                None => w.write_event(Event::FootnoteRef { label, attrs }),
            }
        }
        Inline::MathInline { attrs, source, .. } => w.write_event(Event::MathInline {
            attrs: s(attrs),
            source: s(source),
        }),
        Inline::Template { content, .. } => w.write_event(Event::Template {
            content: s(content),
        }),
        Inline::Nowiki { content, .. } => w.write_event(Event::Nowiki {
            content: s(content),
        }),
        Inline::MagicWord { word, .. } => w.write_event(Event::MagicWord { word: s(word) }),
        Inline::Comment { content, .. } => w.write_event(Event::InlineComment {
            content: s(content),
        }),
        Inline::Extension { tag, content, .. } => w.write_event(Event::Extension {
            tag: tag.borrowed(),
            content: content.as_deref().map(s),
        }),
        Inline::RawInline { content, .. } => w.write_event(Event::RawInline {
            content: s(content),
        }),
    }
}

/// The markup of a single node, for callers that keep it verbatim.
#[cfg(feature = "rescribe")]
pub(crate) fn inline_markup(i: &Inline) -> String {
    let mut w = Writer::new(Vec::new());
    inline(i, &mut w);
    markup(w)
}

#[cfg(feature = "rescribe")]
pub(crate) fn block_markup(b: &Block) -> String {
    let mut w = Writer::new(Vec::new());
    block(b, &mut w);
    markup(w)
}

#[cfg(feature = "rescribe")]
fn markup(w: Out) -> String {
    let mut s = String::from_utf8_lossy(&w.finish()).into_owned();
    if s.ends_with('\n') {
        s.pop();
    }
    s
}
