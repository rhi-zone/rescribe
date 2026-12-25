//! What the parser reports to: the AST builder and the event queue implement
//! [`Sink`], and the parser is monomorphized over them.

use std::borrow::Cow;
use std::collections::VecDeque;

use crate::ast::*;
use crate::events::TextileEvent;
use crate::syntax;

/// A method per construct. Those that take a start offset open a construct
/// with content, which ends at the matching [`close`](Sink::close).
pub(crate) trait Sink<'a> {
    fn paragraph(&mut self, attrs: BlockAttrs, bare: bool, start: usize);
    fn heading(&mut self, level: u8, attrs: BlockAttrs, start: usize);
    fn footnote(&mut self, label: String, attrs: BlockAttrs, start: usize);
    fn note(&mut self, label: String, backlinks: Option<char>, attrs: BlockAttrs, start: usize);
    fn quote(&mut self, attrs: BlockAttrs, cite: Option<String>, extended: bool, start: usize);
    fn list(&mut self, ordered: bool, start: usize);
    fn item(&mut self, attrs: BlockAttrs, number: Option<String>, start: usize);
    fn definition_list(&mut self, style: DefinitionStyle, start: usize);
    fn definition_item(&mut self, is_term: bool, attrs: BlockAttrs, start: usize);
    fn table(&mut self, attrs: BlockAttrs, summary: Option<String>, start: usize);
    fn caption(&mut self, attrs: BlockAttrs, start: usize);
    fn row(&mut self, attrs: BlockAttrs, group: Option<RowGroup>, start: usize);
    fn cell(
        &mut self,
        is_header: bool,
        attrs: BlockAttrs,
        colspan: Option<u32>,
        rowspan: Option<u32>,
        start: usize,
    );
    fn phrase(
        &mut self,
        kind: PhraseKind,
        attrs: BlockAttrs,
        cite: Option<String>,
        bracketed: bool,
        start: usize,
    );
    fn link(
        &mut self,
        url: String,
        title: Option<String>,
        attrs: BlockAttrs,
        bracketed: bool,
        start: usize,
    );
    fn close(&mut self, end: usize);

    fn code_block(
        &mut self,
        content: Cow<'a, str>,
        preformatted: bool,
        attrs: BlockAttrs,
        span: Span,
    );
    fn raw_block(&mut self, content: Cow<'a, str>, span: Span);
    fn html_block(&mut self, content: Cow<'a, str>, span: Span);
    fn comment(&mut self, content: Cow<'a, str>, span: Span);
    fn rule(&mut self, span: Span);
    fn note_list(
        &mut self,
        attrs: BlockAttrs,
        start: Option<char>,
        backlinks: Option<char>,
        unreferenced: bool,
        span: Span,
    );
    fn link_alias(&mut self, name: String, url: String, span: Span);
    /// Column groups of the open table.
    fn columns(&mut self, spec: String);

    fn text(&mut self, text: Cow<'a, str>, span: Span);
    fn code(&mut self, content: Cow<'a, str>, span: Span);
    fn raw(&mut self, content: Cow<'a, str>, span: Span);
    fn html(&mut self, content: Cow<'a, str>, span: Span);
    fn image(
        &mut self,
        url: String,
        alt: Option<String>,
        attrs: BlockAttrs,
        href: Option<String>,
        bracketed: bool,
        span: Span,
    );
    fn footnote_ref(&mut self, label: String, linked: bool, span: Span);
    fn note_ref(&mut self, label: String, attrs: BlockAttrs, linked: bool, span: Span);
    fn line_break(&mut self, span: Span);
    fn soft_break(&mut self, span: Span);
    fn acronym(&mut self, text: String, title: String, span: Span);

    fn diagnostic(&mut self, _span: Span, _code: &'static str, _message: &'static str) {}
}

// ── AST builder ───────────────────────────────────────────────────────────────

/// A node whose content is still being added.
enum Open {
    Block(Block),
    Item(ListItem),
    Definition(DefinitionItem),
    Caption(TableCaption),
    Row(TableRow),
    Cell(TableCell),
    Inline(Inline),
}

#[derive(Default)]
pub(crate) struct TreeSink {
    stack: Vec<Open>,
    root: Vec<Block>,
    pub diagnostics: Vec<Diagnostic>,
}

impl TreeSink {
    pub fn into_blocks(self) -> Vec<Block> {
        self.root
    }

    fn add_block(&mut self, block: Block) {
        let blocks = match self.stack.last_mut() {
            Some(Open::Block(Block::Blockquote { blocks, .. })) => blocks,
            Some(Open::Item(item)) => &mut item.blocks,
            Some(Open::Definition(item)) => &mut item.blocks,
            Some(Open::Cell(cell)) => &mut cell.blocks,
            _ => &mut self.root,
        };
        blocks.push(block);
    }

    fn add_inline(&mut self, inline: Inline) {
        match self.stack.last_mut() {
            Some(
                Open::Block(
                    Block::Paragraph { inlines, .. }
                    | Block::Heading { inlines, .. }
                    | Block::FootnoteDef { inlines, .. }
                    | Block::NoteDef { inlines, .. },
                )
                | Open::Caption(TableCaption { inlines, .. })
                | Open::Inline(
                    Inline::Phrase {
                        children: inlines, ..
                    }
                    | Inline::Link {
                        children: inlines, ..
                    },
                ),
            ) => inlines.push(inline),
            _ => debug_assert!(false, "inline content outside a construct that holds it"),
        }
    }

    fn open_block(&mut self, block: Block) {
        self.stack.push(Open::Block(block));
    }

    fn check(&mut self, attrs: &BlockAttrs, at: usize) {
        if !syntax::are_valid(attrs) {
            self.diagnostic(
                Span::new(at, at),
                "textile::invalid-attribute",
                "class, id or language with characters that Textile implementations reject",
            );
        }
    }
}

impl<'a> Sink<'a> for TreeSink {
    fn paragraph(&mut self, attrs: BlockAttrs, bare: bool, start: usize) {
        self.check(&attrs, start);
        self.open_block(Block::Paragraph {
            inlines: Vec::new(),
            attrs,
            bare,
            span: Span::new(start, start),
        });
    }

    fn heading(&mut self, level: u8, attrs: BlockAttrs, start: usize) {
        self.check(&attrs, start);
        self.open_block(Block::Heading {
            level,
            inlines: Vec::new(),
            attrs,
            span: Span::new(start, start),
        });
    }

    fn footnote(&mut self, label: String, attrs: BlockAttrs, start: usize) {
        self.check(&attrs, start);
        self.open_block(Block::FootnoteDef {
            label,
            attrs,
            inlines: Vec::new(),
            span: Span::new(start, start),
        });
    }

    fn note(&mut self, label: String, backlinks: Option<char>, attrs: BlockAttrs, start: usize) {
        self.check(&attrs, start);
        self.open_block(Block::NoteDef {
            label,
            backlinks,
            attrs,
            inlines: Vec::new(),
            span: Span::new(start, start),
        });
    }

    fn quote(&mut self, attrs: BlockAttrs, cite: Option<String>, extended: bool, start: usize) {
        self.check(&attrs, start);
        self.open_block(Block::Blockquote {
            blocks: Vec::new(),
            attrs,
            cite,
            extended,
            span: Span::new(start, start),
        });
    }

    fn list(&mut self, ordered: bool, start: usize) {
        self.open_block(Block::List {
            ordered,
            items: Vec::new(),
            span: Span::new(start, start),
        });
    }

    fn item(&mut self, attrs: BlockAttrs, number: Option<String>, start: usize) {
        self.check(&attrs, start);
        self.stack.push(Open::Item(ListItem {
            attrs,
            number,
            blocks: Vec::new(),
            span: Span::new(start, start),
        }));
    }

    fn definition_list(&mut self, style: DefinitionStyle, start: usize) {
        self.open_block(Block::DefinitionList {
            style,
            items: Vec::new(),
            span: Span::new(start, start),
        });
    }

    fn definition_item(&mut self, is_term: bool, attrs: BlockAttrs, start: usize) {
        self.check(&attrs, start);
        self.stack.push(Open::Definition(DefinitionItem {
            is_term,
            attrs,
            blocks: Vec::new(),
            span: Span::new(start, start),
        }));
    }

    fn table(&mut self, attrs: BlockAttrs, summary: Option<String>, start: usize) {
        self.check(&attrs, start);
        self.open_block(Block::Table {
            attrs,
            summary,
            caption: None,
            columns: None,
            rows: Vec::new(),
            span: Span::new(start, start),
        });
    }

    fn caption(&mut self, attrs: BlockAttrs, start: usize) {
        self.check(&attrs, start);
        self.stack.push(Open::Caption(TableCaption {
            attrs,
            inlines: Vec::new(),
            span: Span::new(start, start),
        }));
    }

    fn row(&mut self, attrs: BlockAttrs, group: Option<RowGroup>, start: usize) {
        self.check(&attrs, start);
        if let Some(group) = &group {
            self.check(&group.attrs, start);
        }
        self.stack.push(Open::Row(TableRow {
            attrs,
            group,
            cells: Vec::new(),
            span: Span::new(start, start),
        }));
    }

    fn cell(
        &mut self,
        is_header: bool,
        attrs: BlockAttrs,
        colspan: Option<u32>,
        rowspan: Option<u32>,
        start: usize,
    ) {
        self.check(&attrs, start);
        self.stack.push(Open::Cell(TableCell {
            is_header,
            attrs,
            colspan,
            rowspan,
            blocks: Vec::new(),
            span: Span::new(start, start),
        }));
    }

    fn phrase(
        &mut self,
        kind: PhraseKind,
        attrs: BlockAttrs,
        cite: Option<String>,
        bracketed: bool,
        start: usize,
    ) {
        self.check(&attrs, start);
        self.stack.push(Open::Inline(Inline::Phrase {
            kind,
            attrs,
            cite,
            bracketed,
            children: Vec::new(),
            span: Span::new(start, start),
        }));
    }

    fn link(
        &mut self,
        url: String,
        title: Option<String>,
        attrs: BlockAttrs,
        bracketed: bool,
        start: usize,
    ) {
        self.check(&attrs, start);
        self.stack.push(Open::Inline(Inline::Link {
            url,
            title,
            attrs,
            bracketed,
            children: Vec::new(),
            span: Span::new(start, start),
        }));
    }

    fn close(&mut self, end: usize) {
        let Some(open) = self.stack.pop() else {
            return;
        };
        match open {
            Open::Block(mut block) => {
                block.span_mut().end = end;
                self.add_block(block);
            }
            Open::Inline(mut inline) => {
                inline.span_mut().end = end;
                self.add_inline(inline);
            }
            Open::Item(mut item) => {
                item.span.end = end;
                if let Some(Open::Block(Block::List { items, .. })) = self.stack.last_mut() {
                    items.push(item);
                }
            }
            Open::Definition(mut item) => {
                item.span.end = end;
                if let Some(Open::Block(Block::DefinitionList { items, .. })) =
                    self.stack.last_mut()
                {
                    items.push(item);
                }
            }
            Open::Caption(mut new) => {
                new.span.end = end;
                if let Some(Open::Block(Block::Table { caption, .. })) = self.stack.last_mut() {
                    *caption = Some(new);
                }
            }
            Open::Row(mut row) => {
                row.span.end = end;
                if let Some(Open::Block(Block::Table { rows, .. })) = self.stack.last_mut() {
                    rows.push(row);
                }
            }
            Open::Cell(mut cell) => {
                cell.span.end = end;
                if let Some(Open::Row(row)) = self.stack.last_mut() {
                    row.cells.push(cell);
                }
            }
        }
    }

    fn code_block(
        &mut self,
        content: Cow<'a, str>,
        preformatted: bool,
        attrs: BlockAttrs,
        span: Span,
    ) {
        self.check(&attrs, span.start);
        self.add_block(Block::CodeBlock {
            content: content.into_owned(),
            preformatted,
            attrs,
            span,
        });
    }

    fn raw_block(&mut self, content: Cow<'a, str>, span: Span) {
        self.add_block(Block::Raw {
            content: content.into_owned(),
            span,
        });
    }

    fn html_block(&mut self, content: Cow<'a, str>, span: Span) {
        self.add_block(Block::Html {
            content: content.into_owned(),
            span,
        });
    }

    fn comment(&mut self, content: Cow<'a, str>, span: Span) {
        self.add_block(Block::Comment {
            content: content.into_owned(),
            span,
        });
    }

    fn rule(&mut self, span: Span) {
        self.add_block(Block::HorizontalRule { span });
    }

    fn note_list(
        &mut self,
        attrs: BlockAttrs,
        start: Option<char>,
        backlinks: Option<char>,
        unreferenced: bool,
        span: Span,
    ) {
        self.check(&attrs, span.start);
        self.add_block(Block::NoteList {
            attrs,
            start,
            backlinks,
            unreferenced,
            span,
        });
    }

    fn link_alias(&mut self, name: String, url: String, span: Span) {
        self.add_block(Block::LinkAlias { name, url, span });
    }

    fn columns(&mut self, spec: String) {
        if let Some(Open::Block(Block::Table { columns, .. })) = self.stack.last_mut() {
            *columns = Some(spec);
        }
    }

    fn text(&mut self, text: Cow<'a, str>, span: Span) {
        self.add_inline(Inline::Text(text.into_owned(), span));
    }

    fn code(&mut self, content: Cow<'a, str>, span: Span) {
        self.add_inline(Inline::Code(content.into_owned(), span));
    }

    fn raw(&mut self, content: Cow<'a, str>, span: Span) {
        self.add_inline(Inline::Raw(content.into_owned(), span));
    }

    fn html(&mut self, content: Cow<'a, str>, span: Span) {
        self.add_inline(Inline::Html(content.into_owned(), span));
    }

    fn image(
        &mut self,
        url: String,
        alt: Option<String>,
        attrs: BlockAttrs,
        href: Option<String>,
        bracketed: bool,
        span: Span,
    ) {
        self.check(&attrs, span.start);
        self.add_inline(Inline::Image {
            url,
            alt,
            attrs,
            href,
            bracketed,
            span,
        });
    }

    fn footnote_ref(&mut self, label: String, linked: bool, span: Span) {
        self.add_inline(Inline::FootnoteRef {
            label,
            linked,
            span,
        });
    }

    fn note_ref(&mut self, label: String, attrs: BlockAttrs, linked: bool, span: Span) {
        self.check(&attrs, span.start);
        self.add_inline(Inline::NoteRef {
            label,
            attrs,
            linked,
            span,
        });
    }

    fn line_break(&mut self, span: Span) {
        self.add_inline(Inline::LineBreak(span));
    }

    fn soft_break(&mut self, span: Span) {
        self.add_inline(Inline::SoftBreak(span));
    }

    fn acronym(&mut self, text: String, title: String, span: Span) {
        self.add_inline(Inline::Acronym { text, title, span });
    }

    fn diagnostic(&mut self, span: Span, code: &'static str, message: &'static str) {
        self.diagnostics.push(
            Diagnostic::new(Severity::Info, message)
                .with_span(span)
                .with_code(code),
        );
    }
}

// ── Event queue ───────────────────────────────────────────────────────────────

/// Holds the events of the construct that was completed last, until they are
/// taken.
#[derive(Default)]
pub(crate) struct EventSink<'a> {
    pub queue: VecDeque<TextileEvent<'a>>,
    /// End events of the open constructs.
    ends: Vec<TextileEvent<'static>>,
}

impl<'a> EventSink<'a> {
    fn open(&mut self, start: TextileEvent<'a>, end: TextileEvent<'static>) {
        self.queue.push_back(start);
        self.ends.push(end);
    }

    fn add(&mut self, event: TextileEvent<'a>) {
        self.queue.push_back(event);
    }
}

use TextileEvent as E;

impl<'a> Sink<'a> for EventSink<'a> {
    fn paragraph(&mut self, attrs: BlockAttrs, bare: bool, _: usize) {
        self.open(E::StartParagraph { attrs, bare }, E::EndParagraph);
    }

    fn heading(&mut self, level: u8, attrs: BlockAttrs, _: usize) {
        self.open(E::StartHeading { level, attrs }, E::EndHeading);
    }

    fn footnote(&mut self, label: String, attrs: BlockAttrs, _: usize) {
        self.open(E::StartFootnoteDef { label, attrs }, E::EndFootnoteDef);
    }

    fn note(&mut self, label: String, backlinks: Option<char>, attrs: BlockAttrs, _: usize) {
        let start = E::StartNoteDef {
            label,
            backlinks,
            attrs,
        };
        self.open(start, E::EndNoteDef);
    }

    fn quote(&mut self, attrs: BlockAttrs, cite: Option<String>, extended: bool, _: usize) {
        let start = E::StartBlockquote {
            attrs,
            cite,
            extended,
        };
        self.open(start, E::EndBlockquote);
    }

    fn list(&mut self, ordered: bool, _: usize) {
        self.open(E::StartList { ordered }, E::EndList);
    }

    fn item(&mut self, attrs: BlockAttrs, number: Option<String>, _: usize) {
        self.open(E::StartListItem { attrs, number }, E::EndListItem);
    }

    fn definition_list(&mut self, style: DefinitionStyle, _: usize) {
        self.open(E::StartDefinitionList { style }, E::EndDefinitionList);
    }

    fn definition_item(&mut self, is_term: bool, attrs: BlockAttrs, _: usize) {
        if is_term {
            self.open(E::StartDefinitionTerm { attrs }, E::EndDefinitionTerm);
        } else {
            self.open(E::StartDefinitionDesc { attrs }, E::EndDefinitionDesc);
        }
    }

    fn table(&mut self, attrs: BlockAttrs, summary: Option<String>, _: usize) {
        self.open(E::StartTable { attrs, summary }, E::EndTable);
    }

    fn caption(&mut self, attrs: BlockAttrs, _: usize) {
        self.open(E::StartTableCaption { attrs }, E::EndTableCaption);
    }

    fn row(&mut self, attrs: BlockAttrs, group: Option<RowGroup>, _: usize) {
        self.open(E::StartTableRow { attrs, group }, E::EndTableRow);
    }

    fn cell(
        &mut self,
        is_header: bool,
        attrs: BlockAttrs,
        colspan: Option<u32>,
        rowspan: Option<u32>,
        _: usize,
    ) {
        let start = E::StartTableCell {
            is_header,
            attrs,
            colspan,
            rowspan,
        };
        self.open(start, E::EndTableCell);
    }

    fn phrase(
        &mut self,
        kind: PhraseKind,
        attrs: BlockAttrs,
        cite: Option<String>,
        bracketed: bool,
        _: usize,
    ) {
        let start = E::StartPhrase {
            kind,
            attrs,
            cite,
            bracketed,
        };
        self.open(start, E::EndPhrase);
    }

    fn link(
        &mut self,
        url: String,
        title: Option<String>,
        attrs: BlockAttrs,
        bracketed: bool,
        _: usize,
    ) {
        let start = E::StartLink {
            url,
            title,
            attrs,
            bracketed,
        };
        self.open(start, E::EndLink);
    }

    fn close(&mut self, _: usize) {
        if let Some(end) = self.ends.pop() {
            self.queue.push_back(end);
        }
    }

    fn code_block(
        &mut self,
        content: Cow<'a, str>,
        preformatted: bool,
        attrs: BlockAttrs,
        _: Span,
    ) {
        self.add(E::CodeBlock {
            content,
            preformatted,
            attrs,
        });
    }

    fn raw_block(&mut self, content: Cow<'a, str>, _: Span) {
        self.add(E::RawBlock { content });
    }

    fn html_block(&mut self, content: Cow<'a, str>, _: Span) {
        self.add(E::HtmlBlock { content });
    }

    fn comment(&mut self, content: Cow<'a, str>, _: Span) {
        self.add(E::Comment { content });
    }

    fn rule(&mut self, _: Span) {
        self.add(E::HorizontalRule);
    }

    fn note_list(
        &mut self,
        attrs: BlockAttrs,
        start: Option<char>,
        backlinks: Option<char>,
        unreferenced: bool,
        _: Span,
    ) {
        self.add(E::NoteList {
            attrs,
            start,
            backlinks,
            unreferenced,
        });
    }

    fn link_alias(&mut self, name: String, url: String, _: Span) {
        self.add(E::LinkAlias { name, url });
    }

    fn columns(&mut self, spec: String) {
        self.add(E::TableColumns { spec });
    }

    fn text(&mut self, text: Cow<'a, str>, _: Span) {
        self.add(E::Text(text));
    }

    fn code(&mut self, content: Cow<'a, str>, _: Span) {
        self.add(E::InlineCode(content));
    }

    fn raw(&mut self, content: Cow<'a, str>, _: Span) {
        self.add(E::RawInline { content });
    }

    fn html(&mut self, content: Cow<'a, str>, _: Span) {
        self.add(E::HtmlInline { content });
    }

    fn image(
        &mut self,
        url: String,
        alt: Option<String>,
        attrs: BlockAttrs,
        href: Option<String>,
        bracketed: bool,
        _: Span,
    ) {
        self.add(E::InlineImage {
            url,
            alt,
            attrs,
            href,
            bracketed,
        });
    }

    fn footnote_ref(&mut self, label: String, linked: bool, _: Span) {
        self.add(E::FootnoteRef { label, linked });
    }

    fn note_ref(&mut self, label: String, attrs: BlockAttrs, linked: bool, _: Span) {
        self.add(E::NoteRef {
            label,
            attrs,
            linked,
        });
    }

    fn line_break(&mut self, _: Span) {
        self.add(E::LineBreak);
    }

    fn soft_break(&mut self, _: Span) {
        self.add(E::SoftBreak);
    }

    fn acronym(&mut self, text: String, title: String, _: Span) {
        self.add(E::Acronym { text, title });
    }
}
