//! `parse()`: the block machine building tree nodes.

use crate::ast::*;
use crate::block::{Cx, Machine, bom_len};
use crate::events::walk;
use crate::inline::Roles;
use crate::sink::{Owned, Sink, TagEnd};
use rescribe_format_api::{Diagnostic, Severity, Span};
use std::borrow::Cow;

/// A node whose end has not been reached.
enum Open<'a> {
    Block(Block<'a>),
    Item(ListItem<'a>),
    Definition(DefinitionItem<'a>),
    Field(Field<'a>),
    Option(OptionItem<'a>),
    Line(Line<'a>),
    Row(TableRow<'a>),
    Cell(TableCell<'a>),
    /// A term, classifier, field name or directive title.
    Part(TagEnd, Vec<Inline<'a>>),
    Inline(Inline<'a>),
}

#[derive(Default)]
struct TreeBuilder<'a> {
    stack: Vec<Open<'a>>,
    blocks: Vec<Block<'a>>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> TreeBuilder<'a> {
    fn open_block(&mut self, block: Block<'a>) {
        self.stack.push(Open::Block(block));
    }

    fn part(&mut self, tag: TagEnd) {
        self.stack.push(Open::Part(tag, Vec::new()));
    }

    fn block(&mut self, block: Block<'a>) {
        let list = match self.stack.last_mut() {
            Some(Open::Block(
                Block::Blockquote { children, .. }
                | Block::FootnoteDef { children, .. }
                | Block::CitationDef { children, .. }
                | Block::SubstitutionDef { children, .. }
                | Block::Directive { children, .. },
            ))
            | Some(Open::Item(ListItem { children, .. }))
            | Some(Open::Definition(DefinitionItem { children, .. }))
            | Some(Open::Field(Field { children, .. }))
            | Some(Open::Option(OptionItem { children, .. }))
            | Some(Open::Cell(TableCell { children, .. })) => children,
            _ => &mut self.blocks,
        };
        list.push(block);
    }

    fn inline(&mut self, inline: Inline<'a>) {
        match self.stack.last_mut() {
            Some(Open::Block(
                Block::Paragraph { inlines, .. }
                | Block::Heading { inlines, .. }
                | Block::Attribution { inlines, .. }
                | Block::ParsedLiteral { inlines, .. },
            ))
            | Some(Open::Line(Line { inlines, .. }))
            | Some(Open::Part(_, inlines))
            | Some(Open::Inline(
                Inline::Emphasis(inlines, _)
                | Inline::Strong(inlines, _)
                | Inline::Role {
                    children: inlines, ..
                }
                | Inline::Link {
                    children: inlines, ..
                }
                | Inline::Reference {
                    children: inlines, ..
                },
            )) => inlines.push(inline),
            _ => {}
        }
    }
}

const NONE: Span = Span::NONE;

impl<'a> Sink<'a> for TreeBuilder<'a> {
    fn end(&mut self, _: TagEnd, span: Span) {
        let Some(open) = self.stack.pop() else {
            return;
        };
        match (open, self.stack.last_mut()) {
            (Open::Block(mut block), _) => {
                *block.span_mut() = span;
                self.block(block);
            }
            (Open::Inline(mut inline), _) => {
                *inline.span_mut() = span;
                self.inline(inline);
            }
            (Open::Item(item), Some(Open::Block(Block::List { items, .. }))) => {
                items.push(ListItem { span, ..item });
            }
            (Open::Definition(item), Some(Open::Block(Block::DefinitionList { items, .. }))) => {
                items.push(DefinitionItem { span, ..item });
            }
            (Open::Field(field), Some(Open::Block(Block::FieldList { fields, .. }))) => {
                fields.push(Field { span, ..field });
            }
            (Open::Option(item), Some(Open::Block(Block::OptionList { items, .. }))) => {
                items.push(OptionItem { span, ..item });
            }
            (Open::Line(line), Some(Open::Block(Block::LineBlock { lines, .. }))) => {
                lines.push(Line { span, ..line });
            }
            (Open::Row(row), Some(Open::Block(Block::Table { rows, .. }))) => {
                rows.push(TableRow { span, ..row });
            }
            (Open::Cell(cell), Some(Open::Row(row))) => {
                row.cells.push(TableCell { span, ..cell });
            }
            (Open::Part(TagEnd::DefinitionTerm, term), Some(Open::Definition(item))) => {
                item.term = term;
            }
            (Open::Part(_, classifier), Some(Open::Definition(item))) => {
                item.classifiers.push(classifier);
            }
            (Open::Part(_, name), Some(Open::Field(field))) => field.name = name,
            (Open::Part(_, text), Some(Open::Block(Block::Directive { title, .. }))) => {
                *title = text;
            }
            // Every source of constructs nests them as above.
            _ => {}
        }
    }

    fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    fn start_paragraph(&mut self, _: usize) {
        self.open_block(Block::Paragraph {
            inlines: Vec::new(),
            span: NONE,
        });
    }

    fn start_heading(&mut self, level: i64, adornment: Option<Adornment>, _: usize) {
        self.open_block(Block::Heading {
            level,
            adornment,
            inlines: Vec::new(),
            span: NONE,
        });
    }

    fn start_blockquote(&mut self, _: usize) {
        self.open_block(Block::Blockquote {
            children: Vec::new(),
            span: NONE,
        });
    }

    fn start_attribution(&mut self, _: usize) {
        self.open_block(Block::Attribution {
            inlines: Vec::new(),
            span: NONE,
        });
    }

    fn start_list(&mut self, marker: ListMarker, _: usize) {
        self.open_block(Block::List {
            marker,
            items: Vec::new(),
            span: NONE,
        });
    }

    fn start_list_item(&mut self, _: usize) {
        self.stack.push(Open::Item(ListItem {
            children: Vec::new(),
            span: NONE,
        }));
    }

    fn start_definition_list(&mut self, _: usize) {
        self.open_block(Block::DefinitionList {
            items: Vec::new(),
            span: NONE,
        });
    }

    fn start_definition_item(&mut self, _: usize) {
        self.stack.push(Open::Definition(DefinitionItem {
            term: Vec::new(),
            classifiers: Vec::new(),
            children: Vec::new(),
            span: NONE,
        }));
    }

    fn start_definition_term(&mut self, _: usize) {
        self.part(TagEnd::DefinitionTerm);
    }

    fn start_classifier(&mut self, _: usize) {
        self.part(TagEnd::Classifier);
    }

    fn start_field_list(&mut self, _: usize) {
        self.open_block(Block::FieldList {
            fields: Vec::new(),
            span: NONE,
        });
    }

    fn start_field(&mut self, _: usize) {
        self.stack.push(Open::Field(Field {
            name: Vec::new(),
            children: Vec::new(),
            span: NONE,
        }));
    }

    fn start_field_name(&mut self, _: usize) {
        self.part(TagEnd::FieldName);
    }

    fn start_option_list(&mut self, _: usize) {
        self.open_block(Block::OptionList {
            items: Vec::new(),
            span: NONE,
        });
    }

    fn start_option_item(&mut self, options: Vec<Cow<'a, str>>, _: usize) {
        self.stack.push(Open::Option(OptionItem {
            options,
            children: Vec::new(),
            span: NONE,
        }));
    }

    fn start_line_block(&mut self, _: usize) {
        self.open_block(Block::LineBlock {
            lines: Vec::new(),
            span: NONE,
        });
    }

    fn start_line(&mut self, indent: usize, _: usize) {
        self.stack.push(Open::Line(Line {
            indent,
            inlines: Vec::new(),
            span: NONE,
        }));
    }

    fn start_table(&mut self, _: usize) {
        self.open_block(Block::Table {
            rows: Vec::new(),
            span: NONE,
        });
    }

    fn start_table_row(&mut self, is_header: bool, _: usize) {
        self.stack.push(Open::Row(TableRow {
            cells: Vec::new(),
            is_header,
            span: NONE,
        }));
    }

    fn start_table_cell(&mut self, colspan: usize, rowspan: usize, _: usize) {
        self.stack.push(Open::Cell(TableCell {
            children: Vec::new(),
            colspan,
            rowspan,
            span: NONE,
        }));
    }

    fn start_footnote_def(&mut self, label: Cow<'a, str>, _: usize) {
        self.open_block(Block::FootnoteDef {
            label,
            children: Vec::new(),
            span: NONE,
        });
    }

    fn start_citation_def(&mut self, label: Cow<'a, str>, _: usize) {
        self.open_block(Block::CitationDef {
            label,
            children: Vec::new(),
            span: NONE,
        });
    }

    fn start_substitution_def(&mut self, name: Cow<'a, str>, _: usize) {
        self.open_block(Block::SubstitutionDef {
            name,
            children: Vec::new(),
            span: NONE,
        });
    }

    fn start_directive(&mut self, head: DirectiveHead<'a>, _: usize) {
        self.open_block(Block::Directive {
            head,
            title: Vec::new(),
            children: Vec::new(),
            span: NONE,
        });
    }

    fn start_directive_title(&mut self, _: usize) {
        self.part(TagEnd::DirectiveTitle);
    }

    fn start_parsed_literal(&mut self, head: DirectiveHead<'a>, _: usize) {
        self.open_block(Block::ParsedLiteral {
            head,
            inlines: Vec::new(),
            span: NONE,
        });
    }

    fn start_emphasis(&mut self, _: usize) {
        self.stack
            .push(Open::Inline(Inline::Emphasis(Vec::new(), NONE)));
    }

    fn start_strong(&mut self, _: usize) {
        self.stack
            .push(Open::Inline(Inline::Strong(Vec::new(), NONE)));
    }

    fn start_role(&mut self, role: Cow<'a, str>, _: usize) {
        self.stack.push(Open::Inline(Inline::Role {
            role,
            children: Vec::new(),
            span: NONE,
        }));
    }

    fn start_link(&mut self, url: Cow<'a, str>, kind: LinkKind, _: usize) {
        self.stack.push(Open::Inline(Inline::Link {
            url,
            kind,
            children: Vec::new(),
            span: NONE,
        }));
    }

    fn start_reference(&mut self, name: Cow<'a, str>, kind: RefKind, _: usize) {
        self.stack.push(Open::Inline(Inline::Reference {
            name,
            kind,
            children: Vec::new(),
            span: NONE,
        }));
    }

    fn horizontal_rule(&mut self, marker: char, span: Span) {
        self.block(Block::HorizontalRule { marker, span });
    }

    fn literal_block(&mut self, kind: LiteralKind, content: Cow<'a, str>, span: Span) {
        self.block(Block::LiteralBlock {
            kind,
            content,
            span,
        });
    }

    fn literal_directive(&mut self, head: DirectiveHead<'a>, content: Cow<'a, str>, span: Span) {
        self.block(Block::LiteralDirective {
            head,
            content,
            span,
        });
    }

    fn target(&mut self, name: Cow<'a, str>, url: Cow<'a, str>, indirect: bool, span: Span) {
        self.block(Block::Target(Target {
            name,
            url,
            indirect,
            span,
        }));
    }

    fn comment(&mut self, content: Cow<'a, str>, span: Span) {
        self.block(Block::Comment { content, span });
    }

    fn text(&mut self, content: Cow<'a, str>, span: Span) {
        self.inline(Inline::Text(content, span));
    }

    fn soft_break(&mut self, span: Span) {
        self.inline(Inline::SoftBreak(span));
    }

    fn code(&mut self, content: Cow<'a, str>, span: Span) {
        self.inline(Inline::Code(content, span));
    }

    fn raw_role(&mut self, role: Cow<'a, str>, content: Cow<'a, str>, span: Span) {
        self.inline(Inline::RawRole {
            role,
            content,
            span,
        });
    }

    fn footnote_ref(&mut self, label: Cow<'a, str>, span: Span) {
        self.inline(Inline::FootnoteRef { label, span });
    }

    fn citation_ref(&mut self, label: Cow<'a, str>, span: Span) {
        self.inline(Inline::CitationRef { label, span });
    }

    fn substitution_ref(&mut self, name: Cow<'a, str>, reference: Option<RefKind>, span: Span) {
        self.inline(Inline::SubstitutionRef {
            name,
            reference,
            span,
        });
    }

    fn inline_target(&mut self, name: Cow<'a, str>, span: Span) {
        self.inline(Inline::InlineTarget(name, span));
    }
}

/// Decodes UTF-8 with replacement characters, and maps positions in the result
/// back to the input.
#[derive(Default)]
pub(crate) struct Decoder {
    /// (decoded offset, input offset) after each replacement.
    resync: Vec<(usize, usize)>,
    decoded: usize,
    read: usize,
}

impl Decoder {
    /// Decode the next part of the input, which must not end inside a character.
    pub fn decode<'b>(
        &mut self,
        bytes: &'b [u8],
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Cow<'b, str> {
        let text = String::from_utf8_lossy(bytes);
        if let Cow::Borrowed(s) = text {
            self.decoded += s.len();
            self.read += s.len();
            return text;
        }
        for chunk in bytes.utf8_chunks() {
            self.decoded += chunk.valid().len();
            self.read += chunk.valid().len();
            if !chunk.invalid().is_empty() {
                let start = self.read;
                self.decoded += char::REPLACEMENT_CHARACTER.len_utf8();
                self.read += chunk.invalid().len();
                self.resync.push((self.decoded, self.read));
                diagnostics.push(
                    Diagnostic::new(Severity::Warning, "invalid UTF-8 replaced")
                        .with_span(Span::new(start, self.read))
                        .with_code("rst::invalid-utf8"),
                );
            }
        }
        text
    }

    /// Forget what is only needed for positions before `offset`.
    pub fn forget_before(&mut self, offset: usize) {
        let known = self.resync.partition_point(|&(at, _)| at <= offset);
        self.resync.drain(..known.saturating_sub(1));
    }

    pub fn span(&self, span: Span) -> Span {
        if self.resync.is_empty() {
            return span;
        }
        let fix = |pos: usize| match self.resync.partition_point(|&(at, _)| at <= pos) {
            0 => pos,
            i => {
                let (at, read) = self.resync[i - 1];
                read + (pos - at)
            }
        };
        Span::new(fix(span.start), fix(span.end))
    }
}

fn run<'s, S: Sink<'s>>(input: &'s str, roles: Roles, sink: &mut S) {
    let mut machine = Machine::with_roles(roles);
    let mut cx = Cx {
        src: input,
        base: 0,
        sink,
    };
    let mut pos = bom_len(input);
    while pos < input.len() {
        pos = machine.feed_line(&mut cx, pos);
    }
    machine.finish(&mut cx);
}

/// Parse a UTF-8 document into a tree that borrows from it.
pub fn parse_with_diagnostics(input: &str) -> (RstDoc<'_>, Vec<Diagnostic>) {
    parse_with_roles(input, &Roles::default())
}

/// Parse text that uses roles declared outside of it.
pub(crate) fn parse_with_roles<'a>(input: &'a str, roles: &Roles) -> (RstDoc<'a>, Vec<Diagnostic>) {
    let mut tree = TreeBuilder::default();
    run(input, roles.clone(), &mut tree);
    (
        RstDoc {
            blocks: tree.blocks,
        },
        tree.diagnostics,
    )
}

/// Parse text that is known to be inline content.
#[cfg(feature = "rescribe")]
pub(crate) fn parse_inlines<'a>(input: &'a str, roles: &Roles) -> Vec<Inline<'a>> {
    let mut tree = TreeBuilder::default();
    tree.start_paragraph(0);
    crate::inline::parse_text(input, roles, &mut tree);
    match tree.stack.pop() {
        Some(Open::Block(Block::Paragraph { inlines, .. })) => inlines,
        _ => Vec::new(),
    }
}

/// Parse bytes into an owned tree. Invalid UTF-8 becomes U+FFFD, with a
/// diagnostic; spans still refer to `input`.
pub(crate) fn parse_bytes(input: &[u8]) -> (RstDoc<'static>, Vec<Diagnostic>) {
    let mut decoder = Decoder::default();
    let mut diagnostics = Vec::new();
    let text = decoder.decode(input, &mut diagnostics);
    let mut tree = TreeBuilder::default();
    run(&text, Roles::default(), &mut Owned(&mut tree));
    let mut doc = RstDoc {
        blocks: tree.blocks,
    };
    if !diagnostics.is_empty() {
        doc.for_each_span(|s| *s = decoder.span(*s));
    }
    diagnostics.extend(tree.diagnostics.into_iter().map(|d| {
        let span = decoder.span(d.span);
        d.with_span(span)
    }));
    (doc, diagnostics)
}

impl RstDoc<'_> {
    /// Convert into a document that borrows nothing from the parsed input.
    pub fn into_owned(self) -> RstDoc<'static> {
        let mut tree = TreeBuilder::default();
        walk(&self.blocks, &mut Owned(&mut tree));
        RstDoc {
            blocks: tree.blocks,
        }
    }
}
