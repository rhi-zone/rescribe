//! What the parser reports to.
//!
//! The parser calls a [`Sink`] once per construct. The tree builder puts the
//! nodes it gets in their place; [`Events`] turns each call into events.

use crate::ast::*;
use crate::events::{Event, OwnedEvent};
use crate::source::SpanMap;
use std::borrow::Cow;
use std::collections::VecDeque;

pub(crate) trait InlineSink<'s> {
    fn text(&mut self, text: Cow<'s, str>, span: Span);

    /// An element other than text whose content doesn't follow.
    fn inline(&mut self, inline: Inline);

    /// An element whose children follow, up to `close`. It has its full span
    /// and no children yet.
    fn open_inline(&mut self, inline: Inline);

    /// End the innermost open element or block.
    fn close(&mut self, span: Span);
}

/// The spans of opened blocks are empty; `close` gives the full one.
pub(crate) trait Sink<'s>: InlineSink<'s> {
    /// A block whose content doesn't follow.
    fn block(&mut self, block: Block);

    /// A `Block::CodeBlock` with its content.
    fn code_block(&mut self, block: Block, content: Cow<'s, str>);

    /// A block whose content follows, up to `close`, and is empty in `block`.
    fn open_block(&mut self, block: Block);

    fn open_item(&mut self, checked: Option<bool>, span: Span);
    fn open_term(&mut self, span: Span);
    fn open_desc(&mut self, span: Span);
    fn open_row(&mut self, is_header: bool, span: Span);
    fn open_cell(&mut self, spec: CellSpec, span: Span);
}

// ── Positions ─────────────────────────────────────────────────────────────────

/// Passes on what was parsed from a rewritten text, with the spans that `map`
/// gives and without borrowing from that text.
pub(crate) struct Rebased<'r, 'i> {
    pub inner: &'r mut dyn Sink<'i>,
    pub map: &'r SpanMap,
}

pub(crate) fn rebase_inline(inline: &mut Inline, map: &SpanMap) {
    let span = inline.span_mut();
    *span = map.span(*span);
    for child in inline.children_mut().into_iter().flatten() {
        rebase_inline(child, map);
    }
}

impl Rebased<'_, '_> {
    fn rebase(&self, mut block: Block) -> Block {
        let span = block.span_mut();
        *span = self.map.span(*span);
        block
    }
}

impl InlineSink<'_> for Rebased<'_, '_> {
    fn text(&mut self, text: Cow<'_, str>, span: Span) {
        let text = Cow::Owned(text.into_owned());
        self.inner.text(text, self.map.span(span));
    }

    fn inline(&mut self, mut inline: Inline) {
        rebase_inline(&mut inline, self.map);
        self.inner.inline(inline);
    }

    fn open_inline(&mut self, mut inline: Inline) {
        rebase_inline(&mut inline, self.map);
        self.inner.open_inline(inline);
    }

    fn close(&mut self, span: Span) {
        self.inner.close(self.map.span(span));
    }
}

impl Sink<'_> for Rebased<'_, '_> {
    fn block(&mut self, block: Block) {
        let block = self.rebase(block);
        self.inner.block(block);
    }

    fn code_block(&mut self, block: Block, content: Cow<'_, str>) {
        let block = self.rebase(block);
        self.inner
            .code_block(block, Cow::Owned(content.into_owned()));
    }

    fn open_block(&mut self, block: Block) {
        let block = self.rebase(block);
        self.inner.open_block(block);
    }

    fn open_item(&mut self, checked: Option<bool>, span: Span) {
        self.inner.open_item(checked, self.map.span(span));
    }

    fn open_term(&mut self, span: Span) {
        self.inner.open_term(self.map.span(span));
    }

    fn open_desc(&mut self, span: Span) {
        self.inner.open_desc(self.map.span(span));
    }

    fn open_row(&mut self, is_header: bool, span: Span) {
        self.inner.open_row(is_header, self.map.span(span));
    }

    fn open_cell(&mut self, spec: CellSpec, span: Span) {
        self.inner.open_cell(spec, self.map.span(span));
    }
}

// ── Events ────────────────────────────────────────────────────────────────────

pub(crate) trait Target<'s> {
    fn event(&mut self, event: Event<'s>, span: Span);
}

impl<'s> Target<'s> for VecDeque<(Event<'s>, Span)> {
    fn event(&mut self, event: Event<'s>, span: Span) {
        self.push_back((event, span));
    }
}

/// Sends events to a [`Target`].
pub(crate) struct Events<T> {
    pub target: T,
    /// End events of what is open.
    ends: Vec<OwnedEvent>,
}

impl<T> Events<T> {
    pub(crate) fn new(target: T) -> Self {
        Events {
            target,
            ends: Vec::new(),
        }
    }
}

impl<'s, T: Target<'s>> InlineSink<'s> for Events<T> {
    fn text(&mut self, text: Cow<'s, str>, span: Span) {
        self.target.event(Event::Text(text), span);
    }

    fn inline(&mut self, inline: Inline) {
        let span = inline.span();
        self.target.event(leaf_inline(inline), span);
    }

    fn open_inline(&mut self, inline: Inline) {
        let span = inline.span();
        let (start, end) = inline_events(inline);
        self.ends.push(end);
        self.target.event(start, span);
    }

    fn close(&mut self, span: Span) {
        if let Some(end) = self.ends.pop() {
            self.target.event(end, span);
        }
    }
}

impl<'s, T: Target<'s>> Sink<'s> for Events<T> {
    fn block(&mut self, block: Block) {
        let span = block.span();
        self.target.event(leaf_block(block), span);
    }

    fn code_block(&mut self, block: Block, content: Cow<'s, str>) {
        let span = block.span();
        let start = Span::new(span.start, span.start);
        self.target.event(block_events(block).0, start);
        self.target.event(Event::CodeBlockContent(content), span);
        self.target.event(Event::EndCodeBlock, span);
    }

    fn open_block(&mut self, block: Block) {
        let span = block.span();
        let (start, end) = block_events(block);
        self.ends.push(end);
        self.target.event(start, span);
    }

    fn open_item(&mut self, checked: Option<bool>, span: Span) {
        self.ends.push(Event::EndListItem);
        self.target.event(Event::StartListItem { checked }, span);
    }

    fn open_term(&mut self, span: Span) {
        self.ends.push(Event::EndDefinitionTerm);
        self.target.event(Event::StartDefinitionTerm, span);
    }

    fn open_desc(&mut self, span: Span) {
        self.ends.push(Event::EndDefinitionDesc);
        self.target.event(Event::StartDefinitionDesc, span);
    }

    fn open_row(&mut self, is_header: bool, span: Span) {
        self.ends.push(Event::EndTableRow);
        self.target.event(Event::StartTableRow { is_header }, span);
    }

    fn open_cell(&mut self, spec: CellSpec, span: Span) {
        self.ends.push(Event::EndTableCell);
        self.target.event(Event::StartTableCell { spec }, span);
    }
}

/// The start and end events of a block with content, without the content.
fn block_events(block: Block) -> (OwnedEvent, OwnedEvent) {
    match block {
        Block::Paragraph { attrs, .. } => (Event::StartParagraph { attrs }, Event::EndParagraph),
        Block::Heading {
            level,
            marker,
            attrs,
            ..
        } => (
            Event::StartHeading {
                level,
                marker,
                attrs,
            },
            Event::EndHeading,
        ),
        Block::CodeBlock {
            language,
            literal,
            form,
            attrs,
            ..
        } => (
            Event::StartCodeBlock {
                language,
                literal,
                form,
                attrs,
            },
            Event::EndCodeBlock,
        ),
        Block::Blockquote {
            attribution,
            citation,
            verse,
            form,
            attrs,
            ..
        } => (
            Event::StartBlockquote {
                attribution,
                citation,
                verse,
                form,
                attrs,
            },
            Event::EndBlockquote,
        ),
        Block::Div {
            kind, form, attrs, ..
        } => (Event::StartDiv { kind, form, attrs }, Event::EndDiv),
        Block::List {
            ordered,
            marker,
            attrs,
            ..
        } => (
            Event::StartList {
                ordered,
                marker,
                attrs,
            },
            Event::EndList,
        ),
        Block::DefinitionList { marker, attrs, .. } => (
            Event::StartDefinitionList { marker, attrs },
            Event::EndDefinitionList,
        ),
        Block::Table {
            delimiter, attrs, ..
        } => (Event::StartTable { delimiter, attrs }, Event::EndTable),
        other => unreachable!("{other:?} has no content"),
    }
}

fn leaf_block(block: Block) -> OwnedEvent {
    match block {
        Block::Author { text, .. } => Event::Author { text },
        Block::Revision { text, .. } => Event::Revision { text },
        Block::HorizontalRule { marker, attrs, .. } => Event::HorizontalRule { marker, attrs },
        Block::PageBreak { attrs, .. } => Event::PageBreak { attrs },
        Block::Figure { image, attrs, .. } => Event::Figure { image, attrs },
        Block::Macro {
            name,
            target,
            text,
            attrs,
            ..
        } => Event::BlockMacro {
            name,
            target,
            text,
            attrs,
        },
        Block::RawBlock {
            format,
            content,
            form,
            attrs,
            ..
        } => Event::RawBlock {
            format,
            content,
            form,
            attrs,
        },
        Block::MathBlock {
            content,
            flavor,
            form,
            attrs,
            ..
        } => Event::MathBlock {
            content,
            flavor,
            form,
            attrs,
        },
        Block::Comment {
            text, form, attrs, ..
        } => Event::BlockComment { text, form, attrs },
        Block::Directive {
            name, target, text, ..
        } => Event::BlockDirective { name, target, text },
        Block::Attribute { name, value, .. } => Event::Metadata { key: name, value },
        Block::OrphanAttributes { source, .. } => Event::OrphanAttributes { source },
        other => unreachable!("{other:?} has content"),
    }
}

fn inline_events(inline: Inline) -> (OwnedEvent, OwnedEvent) {
    match inline {
        Inline::Strong(_, mark, _) => (Event::StartStrong(mark), Event::EndStrong),
        Inline::Emphasis(_, mark, _) => (Event::StartEmphasis(mark), Event::EndEmphasis),
        Inline::Code(_, mark, _) => (Event::StartCode(mark), Event::EndCode),
        Inline::Superscript(_, mark, _) => (Event::StartSuperscript(mark), Event::EndSuperscript),
        Inline::Subscript(_, mark, _) => (Event::StartSubscript(mark), Event::EndSubscript),
        Inline::Highlight(_, mark, _) => (Event::StartHighlight(mark), Event::EndHighlight),
        Inline::Strikeout(_, mark, _) => (Event::StartStrikeout(mark), Event::EndStrikeout),
        Inline::Underline(_, mark, _) => (Event::StartUnderline(mark), Event::EndUnderline),
        Inline::SmallCaps(_, mark, _) => (Event::StartSmallCaps(mark), Event::EndSmallCaps),
        Inline::Styled(_, mark, _) => (Event::StartStyled(mark), Event::EndStyled),
        Inline::Quoted {
            quote_type, mark, ..
        } => (Event::StartQuoted { quote_type, mark }, Event::EndQuoted),
        Inline::Link {
            url,
            resolved,
            target,
            form,
            attrs,
            ..
        } => (
            Event::StartLink {
                url,
                resolved,
                target,
                form,
                attrs,
            },
            Event::EndLink,
        ),
        Inline::FootnoteDef { label, .. } => {
            (Event::StartFootnoteDef { label }, Event::EndFootnoteDef)
        }
        other => unreachable!("{other:?} has no children"),
    }
}

fn leaf_inline(inline: Inline) -> OwnedEvent {
    match inline {
        Inline::Text { text, .. } => Event::Text(Cow::Owned(text)),
        Inline::SoftBreak { .. } => Event::SoftBreak,
        Inline::LineBreak { .. } => Event::LineBreak,
        Inline::Image(image, _) => Event::InlineImage { image },
        Inline::FootnoteRef { label, .. } => Event::FootnoteRef { label },
        Inline::MathInline {
            content, flavor, ..
        } => Event::MathInline { content, flavor },
        Inline::RawInline {
            format, content, ..
        } => Event::RawInline { format, content },
        Inline::Passthrough {
            content,
            form,
            children,
            ..
        } => Event::Passthrough {
            content,
            form,
            children,
        },
        Inline::Anchor {
            id, reftext, form, ..
        } => Event::Anchor { id, reftext, form },
        Inline::AttributeRef {
            name,
            value,
            content,
            ..
        } => Event::AttributeRef {
            name,
            value,
            content,
        },
        Inline::Symbol { source, text, .. } => Event::Symbol { source, text },
        Inline::IndexTerm { terms, visible, .. } => Event::IndexTerm { terms, visible },
        Inline::Macro {
            name, target, text, ..
        } => Event::InlineMacro { name, target, text },
        Inline::Comment { text, .. } => Event::InlineComment { text },
        Inline::Directive {
            name, target, text, ..
        } => Event::InlineDirective { name, target, text },
        other => unreachable!("{other:?} has children"),
    }
}
