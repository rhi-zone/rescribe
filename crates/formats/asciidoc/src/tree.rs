//! The tree builder, and the events of a tree.

use crate::ast::*;
use crate::events::Event;
use crate::sink::{InlineSink, Sink};
use std::borrow::Cow;

// ── Building ──────────────────────────────────────────────────────────────────

/// Puts the nodes the parser finds in their place in the tree.
#[derive(Default)]
pub(crate) struct Builder {
    blocks: Vec<Block>,
    /// Content outside of any block.
    inlines: Vec<Inline>,
    open: Vec<Open>,
}

/// A node whose content isn't complete.
enum Open {
    Block(Block),
    Inline(Inline),
    Item(ListItem),
    Term(DefinitionTerm),
    Desc(DefinitionDesc),
    Row(TableRow),
    Cell(TableCell),
}

impl Builder {
    pub(crate) fn finish(self, span: Span) -> AsciiDoc {
        AsciiDoc {
            blocks: self.blocks,
            span,
        }
    }

    pub(crate) fn finish_inlines(self) -> Vec<Inline> {
        self.inlines
    }

    fn add_block(&mut self, block: Block) {
        let blocks = match self.open.last_mut() {
            Some(Open::Block(Block::Blockquote { children, .. } | Block::Div { children, .. })) => {
                children
            }
            Some(Open::Item(item)) => &mut item.blocks,
            Some(Open::Desc(desc)) => &mut desc.blocks,
            Some(Open::Cell(cell)) => &mut cell.blocks,
            _ => &mut self.blocks,
        };
        blocks.push(block);
    }

    fn add_inline(&mut self, inline: Inline) {
        let inlines = match self.open.last_mut() {
            Some(Open::Block(
                Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. },
            )) => inlines,
            Some(Open::Inline(parent)) => match parent.children_mut() {
                Some(children) => children,
                None => return,
            },
            Some(Open::Term(term)) => &mut term.inlines,
            Some(Open::Cell(cell)) => &mut cell.inlines,
            _ => &mut self.inlines,
        };
        inlines.push(inline);
    }

    fn definitions(&mut self) -> Option<&mut Vec<DefinitionItem>> {
        match self.open.last_mut() {
            Some(Open::Block(Block::DefinitionList { items, .. })) => Some(items),
            _ => None,
        }
    }

    fn add_term(&mut self, term: DefinitionTerm) {
        let span = term.span;
        let Some(items) = self.definitions() else {
            return;
        };
        match items.last_mut().filter(|item| item.desc.is_none()) {
            Some(item) => {
                item.span.end = span.end;
                item.terms.push(term);
            }
            None => items.push(DefinitionItem {
                terms: vec![term],
                desc: None,
                span,
            }),
        }
    }
}

impl<'s> InlineSink<'s> for Builder {
    fn text(&mut self, text: Cow<'s, str>, span: Span) {
        let text = text.into_owned();
        self.add_inline(Inline::Text { text, span });
    }

    fn inline(&mut self, inline: Inline) {
        self.add_inline(inline);
    }

    fn open_inline(&mut self, inline: Inline) {
        self.open.push(Open::Inline(inline));
    }

    fn close(&mut self, span: Span) {
        match self.open.pop() {
            Some(Open::Block(mut block)) => {
                *block.span_mut() = span;
                self.add_block(block);
            }
            Some(Open::Inline(mut inline)) => {
                *inline.span_mut() = span;
                self.add_inline(inline);
            }
            Some(Open::Item(item)) => {
                if let Some(Open::Block(Block::List { items, .. })) = self.open.last_mut() {
                    items.push(ListItem { span, ..item });
                }
            }
            Some(Open::Term(term)) => self.add_term(DefinitionTerm { span, ..term }),
            Some(Open::Desc(desc)) => {
                if let Some(item) = self.definitions().and_then(|items| items.last_mut()) {
                    item.span.end = span.end;
                    item.desc = Some(DefinitionDesc { span, ..desc });
                }
            }
            Some(Open::Row(row)) => {
                if let Some(Open::Block(Block::Table { rows, .. })) = self.open.last_mut() {
                    rows.push(TableRow { span, ..row });
                }
            }
            Some(Open::Cell(cell)) => {
                if let Some(Open::Row(row)) = self.open.last_mut() {
                    row.cells.push(TableCell { span, ..cell });
                }
            }
            None => {}
        }
    }
}

impl<'s> Sink<'s> for Builder {
    fn block(&mut self, block: Block) {
        self.add_block(block);
    }

    fn code_block(&mut self, mut block: Block, text: Cow<'s, str>) {
        if let Block::CodeBlock { content, .. } = &mut block {
            *content = text.into_owned();
        }
        self.add_block(block);
    }

    fn open_block(&mut self, block: Block) {
        self.open.push(Open::Block(block));
    }

    fn open_item(&mut self, checked: Option<bool>, span: Span) {
        self.open.push(Open::Item(ListItem {
            blocks: Vec::new(),
            checked,
            span,
        }));
    }

    fn open_term(&mut self, span: Span) {
        self.open.push(Open::Term(DefinitionTerm {
            inlines: Vec::new(),
            span,
        }));
    }

    fn open_desc(&mut self, span: Span) {
        self.open.push(Open::Desc(DefinitionDesc {
            blocks: Vec::new(),
            span,
        }));
    }

    fn open_row(&mut self, is_header: bool, span: Span) {
        self.open.push(Open::Row(TableRow {
            cells: Vec::new(),
            is_header,
            span,
        }));
    }

    fn open_cell(&mut self, spec: CellSpec, span: Span) {
        self.open.push(Open::Cell(TableCell {
            spec,
            span,
            ..TableCell::default()
        }));
    }
}

// ── Tree to events ────────────────────────────────────────────────────────────

impl AsciiDoc {
    /// The events of this document, as [`crate::events_str`] produces them for
    /// its source.
    pub fn to_events(&self) -> Vec<Event<'_>> {
        let mut out = Vec::new();
        self.visit_events(&mut |event| out.push(event));
        out
    }

    pub(crate) fn visit_events<'t>(&'t self, sink: &mut dyn FnMut(Event<'t>)) {
        sink(Event::StartDocument);
        visit_blocks(&self.blocks, sink);
        sink(Event::EndDocument);
    }
}

fn visit_blocks<'t>(blocks: &'t [Block], sink: &mut dyn FnMut(Event<'t>)) {
    for block in blocks {
        sink(block_event(block));
        match block {
            Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => {
                visit_inlines(inlines, sink)
            }
            Block::CodeBlock { content, .. } => {
                sink(Event::CodeBlockContent(Cow::Borrowed(content)))
            }
            Block::Blockquote { children, .. } | Block::Div { children, .. } => {
                visit_blocks(children, sink)
            }
            Block::List { items, .. } => {
                for item in items {
                    sink(Event::StartListItem {
                        checked: item.checked,
                    });
                    visit_blocks(&item.blocks, sink);
                    sink(Event::EndListItem);
                }
            }
            Block::DefinitionList { items, .. } => {
                for item in items {
                    for term in &item.terms {
                        sink(Event::StartDefinitionTerm);
                        visit_inlines(&term.inlines, sink);
                        sink(Event::EndDefinitionTerm);
                    }
                    if let Some(desc) = &item.desc {
                        sink(Event::StartDefinitionDesc);
                        visit_blocks(&desc.blocks, sink);
                        sink(Event::EndDefinitionDesc);
                    }
                }
            }
            Block::Table { rows, .. } => {
                for row in rows {
                    sink(Event::StartTableRow {
                        is_header: row.is_header,
                    });
                    for cell in &row.cells {
                        sink(Event::StartTableCell {
                            spec: cell.spec.clone(),
                        });
                        visit_inlines(&cell.inlines, sink);
                        visit_blocks(&cell.blocks, sink);
                        sink(Event::EndTableCell);
                    }
                    sink(Event::EndTableRow);
                }
            }
            _ => {}
        }
        if let Some(end) = end_event(block) {
            sink(end);
        }
    }
}

fn end_event(block: &Block) -> Option<Event<'static>> {
    Some(match block {
        Block::Paragraph { .. } => Event::EndParagraph,
        Block::Heading { .. } => Event::EndHeading,
        Block::CodeBlock { .. } => Event::EndCodeBlock,
        Block::Blockquote { .. } => Event::EndBlockquote,
        Block::Div { .. } => Event::EndDiv,
        Block::List { .. } => Event::EndList,
        Block::DefinitionList { .. } => Event::EndDefinitionList,
        Block::Table { .. } => Event::EndTable,
        _ => return None,
    })
}

/// The first event of a block. Not part of the recursion over the blocks,
/// whose stack frames would otherwise hold every arm's fields.
fn block_event(block: &Block) -> Event<'static> {
    match block {
        Block::Paragraph { attrs, .. } => Event::StartParagraph {
            attrs: attrs.clone(),
        },
        Block::Heading {
            level,
            marker,
            attrs,
            ..
        } => Event::StartHeading {
            level: *level,
            marker: *marker,
            attrs: attrs.clone(),
        },
        Block::Author { text, .. } => Event::Author { text: text.clone() },
        Block::Revision { text, .. } => Event::Revision { text: text.clone() },
        Block::CodeBlock {
            language,
            literal,
            form,
            attrs,
            ..
        } => Event::StartCodeBlock {
            language: language.clone(),
            literal: *literal,
            form: form.clone(),
            attrs: attrs.clone(),
        },
        Block::Blockquote {
            attribution,
            citation,
            verse,
            form,
            attrs,
            ..
        } => Event::StartBlockquote {
            attribution: attribution.clone(),
            citation: citation.clone(),
            verse: *verse,
            form: form.clone(),
            attrs: attrs.clone(),
        },
        Block::List {
            ordered,
            marker,
            attrs,
            ..
        } => Event::StartList {
            ordered: *ordered,
            marker: marker.clone(),
            attrs: attrs.clone(),
        },
        Block::DefinitionList { marker, attrs, .. } => Event::StartDefinitionList {
            marker: marker.clone(),
            attrs: attrs.clone(),
        },
        Block::HorizontalRule { marker, attrs, .. } => Event::HorizontalRule {
            marker: marker.clone(),
            attrs: attrs.clone(),
        },
        Block::PageBreak { attrs, .. } => Event::PageBreak {
            attrs: attrs.clone(),
        },
        Block::Figure { image, attrs, .. } => Event::Figure {
            image: image.clone(),
            attrs: attrs.clone(),
        },
        Block::Macro {
            name,
            target,
            text,
            attrs,
            ..
        } => Event::BlockMacro {
            name: name.clone(),
            target: target.clone(),
            text: text.clone(),
            attrs: attrs.clone(),
        },
        Block::Div {
            kind, form, attrs, ..
        } => Event::StartDiv {
            kind: kind.clone(),
            form: form.clone(),
            attrs: attrs.clone(),
        },
        Block::RawBlock {
            format,
            content,
            form,
            attrs,
            ..
        } => Event::RawBlock {
            format: format.clone(),
            content: content.clone(),
            form: form.clone(),
            attrs: attrs.clone(),
        },
        Block::MathBlock {
            content,
            flavor,
            form,
            attrs,
            ..
        } => Event::MathBlock {
            content: content.clone(),
            flavor: flavor.clone(),
            form: form.clone(),
            attrs: attrs.clone(),
        },
        Block::Table {
            delimiter, attrs, ..
        } => Event::StartTable {
            delimiter: delimiter.clone(),
            attrs: attrs.clone(),
        },
        Block::Comment {
            text, form, attrs, ..
        } => Event::BlockComment {
            text: text.clone(),
            form: form.clone(),
            attrs: attrs.clone(),
        },
        Block::Directive {
            name, target, text, ..
        } => Event::BlockDirective {
            name: name.clone(),
            target: target.clone(),
            text: text.clone(),
        },
        Block::Attribute { name, value, .. } => Event::Metadata {
            key: name.clone(),
            value: value.clone(),
        },
        Block::OrphanAttributes { source, .. } => Event::OrphanAttributes {
            source: source.clone(),
        },
    }
}

pub(crate) fn visit_inlines<'t>(inlines: &'t [Inline], sink: &mut dyn FnMut(Event<'t>)) {
    for inline in inlines {
        let (start, end) = match inline {
            Inline::Text { text, .. } => {
                sink(Event::Text(Cow::Borrowed(text)));
                continue;
            }
            Inline::Strong(_, mark, _) => (Event::StartStrong(mark.clone()), Event::EndStrong),
            Inline::Emphasis(_, mark, _) => {
                (Event::StartEmphasis(mark.clone()), Event::EndEmphasis)
            }
            Inline::Code(_, mark, _) => (Event::StartCode(mark.clone()), Event::EndCode),
            Inline::Superscript(_, mark, _) => {
                (Event::StartSuperscript(mark.clone()), Event::EndSuperscript)
            }
            Inline::Subscript(_, mark, _) => {
                (Event::StartSubscript(mark.clone()), Event::EndSubscript)
            }
            Inline::Highlight(_, mark, _) => {
                (Event::StartHighlight(mark.clone()), Event::EndHighlight)
            }
            Inline::Strikeout(_, mark, _) => {
                (Event::StartStrikeout(mark.clone()), Event::EndStrikeout)
            }
            Inline::Underline(_, mark, _) => {
                (Event::StartUnderline(mark.clone()), Event::EndUnderline)
            }
            Inline::SmallCaps(_, mark, _) => {
                (Event::StartSmallCaps(mark.clone()), Event::EndSmallCaps)
            }
            Inline::Styled(_, mark, _) => (Event::StartStyled(mark.clone()), Event::EndStyled),
            Inline::Quoted {
                quote_type, mark, ..
            } => (
                Event::StartQuoted {
                    quote_type: *quote_type,
                    mark: mark.clone(),
                },
                Event::EndQuoted,
            ),
            Inline::Link {
                url,
                resolved,
                target,
                form,
                attrs,
                ..
            } => (
                Event::StartLink {
                    url: url.clone(),
                    resolved: resolved.clone(),
                    target: target.clone(),
                    form: *form,
                    attrs: attrs.clone(),
                },
                Event::EndLink,
            ),
            Inline::FootnoteDef { label, .. } => (
                Event::StartFootnoteDef {
                    label: label.clone(),
                },
                Event::EndFootnoteDef,
            ),
            _ => {
                sink(atom_event(inline));
                continue;
            }
        };
        sink(start);
        visit_inlines(inline.children(), sink);
        sink(end);
    }
}

/// The event of an inline element without children.
fn atom_event(inline: &Inline) -> Event<'_> {
    match inline {
        Inline::SoftBreak { .. } => Event::SoftBreak,
        Inline::LineBreak { .. } => Event::LineBreak,
        Inline::Image(image, _) => Event::InlineImage {
            image: image.clone(),
        },
        Inline::FootnoteRef { label, .. } => Event::FootnoteRef {
            label: label.clone(),
        },
        Inline::MathInline {
            content, flavor, ..
        } => Event::MathInline {
            content: content.clone(),
            flavor: flavor.clone(),
        },
        Inline::RawInline {
            format, content, ..
        } => Event::RawInline {
            format: format.clone(),
            content: content.clone(),
        },
        Inline::Passthrough {
            content,
            form,
            children,
            ..
        } => Event::Passthrough {
            content: content.clone(),
            form: form.clone(),
            children: children.clone(),
        },
        Inline::Anchor {
            id, reftext, form, ..
        } => Event::Anchor {
            id: id.clone(),
            reftext: reftext.clone(),
            form: *form,
        },
        Inline::AttributeRef {
            name,
            value,
            content,
            ..
        } => Event::AttributeRef {
            name: name.clone(),
            value: value.clone(),
            content: content.clone(),
        },
        Inline::Symbol { source, text, .. } => Event::Symbol {
            source: source.clone(),
            text: text.clone(),
        },
        Inline::IndexTerm { terms, visible, .. } => Event::IndexTerm {
            terms: terms.clone(),
            visible: *visible,
        },
        Inline::Macro {
            name, target, text, ..
        } => Event::InlineMacro {
            name: name.clone(),
            target: target.clone(),
            text: text.clone(),
        },
        Inline::Comment { text, .. } => Event::InlineComment { text: text.clone() },
        Inline::Directive {
            name, target, text, ..
        } => Event::InlineDirective {
            name: name.clone(),
            target: target.clone(),
            text: text.clone(),
        },
        other => Event::Text(Cow::Owned(plain_text(std::slice::from_ref(other)))),
    }
}

/// The text of `inlines` without its formatting.
pub(crate) fn plain_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Text { text, .. } | Inline::Symbol { text, .. } => out.push_str(text),
            Inline::Passthrough {
                content, children, ..
            } if children.is_empty() => out.push_str(content),
            Inline::MathInline { content, .. } | Inline::RawInline { content, .. } => {
                out.push_str(content)
            }
            Inline::AttributeRef { value, content, .. } => match content.is_empty() {
                true => out.push_str(value),
                false => out.push_str(&plain_text(content)),
            },
            Inline::IndexTerm {
                terms,
                visible: true,
                ..
            } => out.push_str(&terms.join(",")),
            Inline::SoftBreak { .. } | Inline::LineBreak { .. } => out.push('\n'),
            Inline::Link {
                url,
                resolved,
                children,
                ..
            } if children.is_empty() => out.push_str(resolved.as_deref().unwrap_or(url)),
            _ => out.push_str(&plain_text(inline.children())),
        }
    }
    out
}
