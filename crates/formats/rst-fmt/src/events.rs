//! Events, the pull iterator that produces them, and the walk that turns a tree
//! into them.

use crate::ast::*;
use crate::block::{Cx, Machine};
use crate::parse::Decoder;
use crate::sink::{EventSink, Owned, Sink};
use rescribe_format_api::{Diagnostic, Span};
use std::borrow::Cow;
use std::collections::VecDeque;

pub use crate::sink::{Tag, TagEnd};

/// A streaming event with its place in the input.
///
/// The span of [`EventKind::End`] covers the whole element. That of
/// [`EventKind::Start`] is empty and marks where the element begins, since its
/// end is not known yet. Spans are byte ranges of the input as it was given,
/// also where invalid UTF-8 had to be replaced.
#[derive(Debug, Clone, PartialEq)]
pub struct Event<'a> {
    pub kind: EventKind<'a>,
    pub span: Span,
}

/// What an [`Event`] reports.
///
/// References and substitutions are reported by name, and definitions as
/// [`EventKind::Target`] / [`Tag::SubstitutionDef`] where they occur. A
/// definition may follow its uses, so a consumer that needs resolved URLs
/// collects both.
#[derive(Debug, Clone, PartialEq)]
pub enum EventKind<'a> {
    Start(Tag<'a>),
    End(TagEnd),
    HorizontalRule {
        marker: char,
    },
    LiteralBlock {
        kind: LiteralKind,
        content: Cow<'a, str>,
    },
    LiteralDirective {
        head: DirectiveHead<'a>,
        content: Cow<'a, str>,
    },
    Target {
        name: Cow<'a, str>,
        url: Cow<'a, str>,
        indirect: bool,
    },
    Comment(Cow<'a, str>),
    Text(Cow<'a, str>),
    SoftBreak,
    Code(Cow<'a, str>),
    RawRole {
        role: Cow<'a, str>,
        content: Cow<'a, str>,
    },
    FootnoteRef {
        label: Cow<'a, str>,
    },
    CitationRef {
        label: Cow<'a, str>,
    },
    SubstitutionRef {
        name: Cow<'a, str>,
        reference: Option<RefKind>,
    },
    InlineTarget(Cow<'a, str>),
}

/// An event that borrows nothing.
pub type OwnedEvent = Event<'static>;

/// An event for the writer, which has no use for a position.
impl<'a> From<EventKind<'a>> for Event<'a> {
    fn from(kind: EventKind<'a>) -> Self {
        Event {
            kind,
            span: Span::NONE,
        }
    }
}

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        Event {
            kind: self.kind.into_owned(),
            span: self.span,
        }
    }
}

fn own(c: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(c.into_owned())
}

impl DirectiveHead<'_> {
    pub fn into_owned(self) -> DirectiveHead<'static> {
        DirectiveHead {
            name: own(self.name),
            argument: own(self.argument),
            options: self
                .options
                .into_iter()
                .map(|o| DirectiveOption {
                    name: own(o.name),
                    value: own(o.value),
                })
                .collect(),
        }
    }

    fn reborrow(&self) -> DirectiveHead<'_> {
        DirectiveHead {
            name: Cow::Borrowed(&self.name),
            argument: Cow::Borrowed(&self.argument),
            options: self
                .options
                .iter()
                .map(|o| DirectiveOption {
                    name: Cow::Borrowed(&o.name),
                    value: Cow::Borrowed(&o.value),
                })
                .collect(),
        }
    }
}

impl EventKind<'_> {
    pub fn into_owned(self) -> EventKind<'static> {
        use EventKind::*;
        match self {
            Start(t) => Start(t.into_owned()),
            End(t) => End(t),
            HorizontalRule { marker } => HorizontalRule { marker },
            LiteralBlock { kind, content } => LiteralBlock {
                kind,
                content: own(content),
            },
            LiteralDirective { head, content } => LiteralDirective {
                head: head.into_owned(),
                content: own(content),
            },
            Target {
                name,
                url,
                indirect,
            } => Target {
                name: own(name),
                url: own(url),
                indirect,
            },
            Comment(c) => Comment(own(c)),
            Text(c) => Text(own(c)),
            SoftBreak => SoftBreak,
            Code(c) => Code(own(c)),
            RawRole { role, content } => RawRole {
                role: own(role),
                content: own(content),
            },
            FootnoteRef { label } => FootnoteRef { label: own(label) },
            CitationRef { label } => CitationRef { label: own(label) },
            SubstitutionRef { name, reference } => SubstitutionRef {
                name: own(name),
                reference,
            },
            InlineTarget(c) => InlineTarget(own(c)),
        }
    }
}

/// Pull iterator over the events of an in-memory document. Each call to `next`
/// reads only as many lines as the next event needs: usually one block, or for
/// an indented body everything up to its end, where its indentation is known.
pub struct EventIter<'a> {
    /// Owned only when invalid UTF-8 had to be replaced.
    input: Cow<'a, str>,
    decoder: Decoder,
    pos: usize,
    machine: Machine,
    queue: VecDeque<Event<'a>>,
    diagnostics: Vec<Diagnostic>,
    done: bool,
}

impl<'a> EventIter<'a> {
    pub(crate) fn new(input: &'a [u8]) -> Self {
        let mut decoder = Decoder::default();
        let mut diagnostics = Vec::new();
        let input = decoder.decode(input, &mut diagnostics);
        EventIter {
            pos: crate::block::bom_len(&input),
            input,
            decoder,
            machine: Machine::new(),
            queue: VecDeque::new(),
            diagnostics,
            done: false,
        }
    }

    /// Problems found in the part of the input read so far. Replaced invalid
    /// UTF-8 is reported from the start.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }
}

/// Feed the line at `pos`, or the end of the input; returns whether it was the
/// end.
fn advance<'s, S: Sink<'s>>(
    machine: &mut Machine,
    input: &'s str,
    pos: &mut usize,
    sink: &mut S,
) -> bool {
    let mut cx = Cx {
        src: input,
        base: 0,
        sink,
    };
    if *pos < input.len() {
        *pos = machine.feed_line(&mut cx, *pos);
        false
    } else {
        machine.finish(&mut cx);
        true
    }
}

impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        while self.queue.is_empty() && !self.done {
            let known = self.diagnostics.len();
            let (machine, pos, queue) = (&mut self.machine, &mut self.pos, &mut self.queue);
            let diagnostics = &mut self.diagnostics;
            self.done = match &self.input {
                Cow::Borrowed(s) => {
                    let emit = |event: Event<'a>| queue.push_back(event);
                    advance(machine, s, pos, &mut EventSink { emit, diagnostics })
                }
                Cow::Owned(s) => {
                    let emit = |event: OwnedEvent| queue.push_back(event);
                    let mut sink = EventSink { emit, diagnostics };
                    advance(machine, s, pos, &mut Owned(&mut sink))
                }
            };
            for d in &mut self.diagnostics[known..] {
                d.span = self.decoder.span(d.span);
            }
        }
        let mut event = self.queue.pop_front()?;
        event.span = self.decoder.span(event.span);
        Some(event)
    }
}

/// Events of a UTF-8 document.
pub fn events(input: &str) -> EventIter<'_> {
    EventIter::new(input.as_bytes())
}

enum Work<'b, 'a> {
    Blocks(std::slice::Iter<'b, Block<'a>>),
    Items(std::slice::Iter<'b, ListItem<'a>>),
    Definitions(std::slice::Iter<'b, DefinitionItem<'a>>),
    Fields(std::slice::Iter<'b, Field<'a>>),
    Options(std::slice::Iter<'b, OptionItem<'a>>),
    Rows(std::slice::Iter<'b, TableRow<'a>>),
    Cells(std::slice::Iter<'b, TableCell<'a>>),
    End(TagEnd, Span),
}

fn b<'b>(c: &'b Cow<'_, str>) -> Cow<'b, str> {
    Cow::Borrowed(c)
}

/// Report `blocks` to a sink. An explicit stack keeps deep block nesting off
/// the call stack.
pub(crate) fn walk<'b, S: Sink<'b>>(blocks: &'b [Block<'_>], sink: &mut S) {
    let mut stack = vec![Work::Blocks(blocks.iter())];
    while let Some(work) = stack.last_mut() {
        // The children of the next element, and what ends it.
        let entered = match work {
            Work::End(tag, span) => {
                sink.end(*tag, *span);
                None
            }
            Work::Blocks(it) => match it.next() {
                None => None,
                Some(block) => match walk_block(block, sink) {
                    None => continue,
                    entered => entered,
                },
            },
            Work::Items(it) => it.next().map(|i| {
                sink.start_list_item(i.span.start);
                (
                    Work::Blocks(i.children.iter()),
                    Work::End(TagEnd::ListItem, i.span),
                )
            }),
            Work::Definitions(it) => it.next().map(|i| {
                let at = i.span.start;
                sink.start_definition_item(at);
                sink.start_definition_term(at);
                inlines(sink, &i.term);
                sink.end(TagEnd::DefinitionTerm, i.span);
                for c in &i.classifiers {
                    sink.start_classifier(at);
                    inlines(sink, c);
                    sink.end(TagEnd::Classifier, i.span);
                }
                (
                    Work::Blocks(i.children.iter()),
                    Work::End(TagEnd::DefinitionItem, i.span),
                )
            }),
            Work::Fields(it) => it.next().map(|i| {
                sink.start_field(i.span.start);
                sink.start_field_name(i.span.start);
                inlines(sink, &i.name);
                sink.end(TagEnd::FieldName, i.span);
                (
                    Work::Blocks(i.children.iter()),
                    Work::End(TagEnd::Field, i.span),
                )
            }),
            Work::Options(it) => it.next().map(|i| {
                sink.start_option_item(i.options.iter().map(b).collect(), i.span.start);
                (
                    Work::Blocks(i.children.iter()),
                    Work::End(TagEnd::OptionItem, i.span),
                )
            }),
            Work::Rows(it) => it.next().map(|r| {
                sink.start_table_row(r.is_header, r.span.start);
                (
                    Work::Cells(r.cells.iter()),
                    Work::End(TagEnd::TableRow, r.span),
                )
            }),
            Work::Cells(it) => it.next().map(|c| {
                sink.start_table_cell(c.colspan, c.rowspan, c.span.start);
                (
                    Work::Blocks(c.children.iter()),
                    Work::End(TagEnd::TableCell, c.span),
                )
            }),
        };
        match entered {
            Some((children, end)) => {
                stack.push(end);
                stack.push(children);
            }
            None => {
                stack.pop();
            }
        }
    }
}

/// Report a block, or the start of one that has child blocks.
fn walk_block<'b, 'a, S: Sink<'b>>(
    block: &'b Block<'a>,
    sink: &mut S,
) -> Option<(Work<'b, 'a>, Work<'b, 'a>)> {
    let span = block.span();
    let at = span.start;
    let (children, tag) = match block {
        Block::Paragraph { inlines: i, .. } => {
            sink.start_paragraph(at);
            inlines(sink, i);
            sink.end(TagEnd::Paragraph, span);
            return None;
        }
        Block::Attribution { inlines: i, .. } => {
            sink.start_attribution(at);
            inlines(sink, i);
            sink.end(TagEnd::Attribution, span);
            return None;
        }
        Block::Heading {
            level,
            adornment,
            inlines: i,
            ..
        } => {
            sink.start_heading(*level, *adornment, at);
            inlines(sink, i);
            sink.end(TagEnd::Heading, span);
            return None;
        }
        Block::ParsedLiteral {
            head, inlines: i, ..
        } => {
            sink.start_parsed_literal(head.reborrow(), at);
            inlines(sink, i);
            sink.end(TagEnd::ParsedLiteral, span);
            return None;
        }
        Block::LineBlock { lines, .. } => {
            sink.start_line_block(at);
            for l in lines {
                sink.start_line(l.indent, l.span.start);
                inlines(sink, &l.inlines);
                sink.end(TagEnd::Line, l.span);
            }
            sink.end(TagEnd::LineBlock, span);
            return None;
        }
        Block::HorizontalRule { marker, .. } => {
            sink.horizontal_rule(*marker, span);
            return None;
        }
        Block::LiteralBlock { kind, content, .. } => {
            sink.literal_block(*kind, b(content), span);
            return None;
        }
        Block::LiteralDirective { head, content, .. } => {
            sink.literal_directive(head.reborrow(), b(content), span);
            return None;
        }
        Block::Target(t) => {
            sink.target(b(&t.name), b(&t.url), t.indirect, span);
            return None;
        }
        Block::Comment { content, .. } => {
            sink.comment(b(content), span);
            return None;
        }
        Block::Blockquote { children, .. } => {
            sink.start_blockquote(at);
            (Work::Blocks(children.iter()), TagEnd::Blockquote)
        }
        Block::List { marker, items, .. } => {
            sink.start_list(*marker, at);
            (Work::Items(items.iter()), TagEnd::List)
        }
        Block::DefinitionList { items, .. } => {
            sink.start_definition_list(at);
            (Work::Definitions(items.iter()), TagEnd::DefinitionList)
        }
        Block::FieldList { fields, .. } => {
            sink.start_field_list(at);
            (Work::Fields(fields.iter()), TagEnd::FieldList)
        }
        Block::OptionList { items, .. } => {
            sink.start_option_list(at);
            (Work::Options(items.iter()), TagEnd::OptionList)
        }
        Block::Table { rows, .. } => {
            sink.start_table(at);
            (Work::Rows(rows.iter()), TagEnd::Table)
        }
        Block::FootnoteDef {
            label, children, ..
        } => {
            sink.start_footnote_def(b(label), at);
            (Work::Blocks(children.iter()), TagEnd::FootnoteDef)
        }
        Block::CitationDef {
            label, children, ..
        } => {
            sink.start_citation_def(b(label), at);
            (Work::Blocks(children.iter()), TagEnd::CitationDef)
        }
        Block::SubstitutionDef { name, children, .. } => {
            sink.start_substitution_def(b(name), at);
            (Work::Blocks(children.iter()), TagEnd::SubstitutionDef)
        }
        Block::Directive {
            head,
            title,
            children,
            ..
        } => {
            sink.start_directive(head.reborrow(), at);
            if !title.is_empty() {
                sink.start_directive_title(at);
                inlines(sink, title);
                sink.end(TagEnd::DirectiveTitle, span);
            }
            (Work::Blocks(children.iter()), TagEnd::Directive)
        }
    };
    Some((children, Work::End(tag, span)))
}

fn inlines<'b, S: Sink<'b>>(sink: &mut S, inlines_: &'b [Inline<'_>]) {
    for i in inlines_ {
        let span = i.span();
        let at = span.start;
        let (children, tag) = match i {
            Inline::Text(s, _) => {
                sink.text(b(s), span);
                continue;
            }
            Inline::SoftBreak(_) => {
                sink.soft_break(span);
                continue;
            }
            Inline::Code(s, _) => {
                sink.code(b(s), span);
                continue;
            }
            Inline::InlineTarget(s, _) => {
                sink.inline_target(b(s), span);
                continue;
            }
            Inline::RawRole { role, content, .. } => {
                sink.raw_role(b(role), b(content), span);
                continue;
            }
            Inline::FootnoteRef { label, .. } => {
                sink.footnote_ref(b(label), span);
                continue;
            }
            Inline::CitationRef { label, .. } => {
                sink.citation_ref(b(label), span);
                continue;
            }
            Inline::SubstitutionRef {
                name, reference, ..
            } => {
                sink.substitution_ref(b(name), *reference, span);
                continue;
            }
            Inline::Emphasis(c, _) => {
                sink.start_emphasis(at);
                (c, TagEnd::Emphasis)
            }
            Inline::Strong(c, _) => {
                sink.start_strong(at);
                (c, TagEnd::Strong)
            }
            Inline::Role { role, children, .. } => {
                sink.start_role(b(role), at);
                (children, TagEnd::Role)
            }
            Inline::Link {
                url,
                kind,
                children,
                ..
            } => {
                sink.start_link(b(url), *kind, at);
                (children, TagEnd::Link)
            }
            Inline::Reference {
                name,
                kind,
                children,
                ..
            } => {
                sink.start_reference(b(name), *kind, at);
                (children, TagEnd::Reference)
            }
        };
        inlines(sink, children);
        sink.end(tag, span);
    }
}
