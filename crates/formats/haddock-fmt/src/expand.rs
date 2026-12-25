//! Expands block tokens into events. Shared by the event readers.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::Range;

use crate::ast::Span;
use crate::block::{BlockTok, ListKind};
use crate::events::Event;
use crate::inline::{Container, ContainerKind, InlineTok, Scanner, sole_code};
use crate::source::{Src, example_result, join_lines};

/// A piece of a block that is yet to be turned into events.
pub(crate) enum Step<'a> {
    Event(Event<'a>),
    /// Inline markup in a range of a text.
    Inlines(Cow<'a, str>, Range<usize>),
}

impl Step<'_> {
    fn into_owned(self) -> Step<'static> {
        match self {
            Step::Event(event) => Step::Event(event.into_owned()),
            Step::Inlines(text, range) => Step::Inlines(Cow::Owned(text.into_owned()), range),
        }
    }
}

/// Split a block token into steps.
fn steps<'s>(src: Src<'s>, tok: BlockTok, mut push: impl FnMut(Step<'s>)) {
    let passage = |lines: &[Span]| {
        let text = join_lines(src, lines).0;
        let range = 0..text.len();
        Step::Inlines(text, range)
    };
    let mut event = |event| push(Step::Event(event));
    match tok {
        BlockTok::OpenList { kind, .. } => event(match kind {
            ListKind::Unordered => Event::StartUnorderedList,
            ListKind::Ordered => Event::StartOrderedList,
            ListKind::Definition => Event::StartDefinitionList,
        }),
        BlockTok::CloseList { kind, .. } => event(match kind {
            ListKind::Unordered => Event::EndUnorderedList,
            ListKind::Ordered => Event::EndOrderedList,
            ListKind::Definition => Event::EndDefinitionList,
        }),
        BlockTok::OpenItem { marker, .. } => event(Event::StartListItem { marker }),
        BlockTok::OpenDefinition { term, colon, .. } => {
            event(Event::StartDefinitionTerm { colon });
            push(passage(&[term]));
            push(Step::Event(Event::EndDefinitionTerm));
            push(Step::Event(Event::StartDefinitionDesc));
        }
        BlockTok::CloseItem { kind, .. } => event(match kind {
            ListKind::Definition => Event::EndDefinitionDesc,
            _ => Event::EndListItem,
        }),
        BlockTok::Paragraph(lines) => {
            let text = join_lines(src, &lines).0;
            if let Some(range) = sole_code(&text) {
                event(Event::StartAtCodeBlock { fenced: false });
                push(Step::Inlines(text, range));
                push(Step::Event(Event::EndAtCodeBlock));
            } else {
                event(Event::StartParagraph);
                let range = 0..text.len();
                push(Step::Inlines(text, range));
                push(Step::Event(Event::EndParagraph));
            }
        }
        BlockTok::Description(lines) => {
            event(Event::StartParagraph);
            push(passage(&lines));
            push(Step::Event(Event::EndParagraph));
        }
        BlockTok::Heading { level, title, .. } => {
            event(Event::StartHeading { level });
            push(passage(&[title]));
            push(Step::Event(Event::EndHeading));
        }
        BlockTok::Fenced { lines, .. } => {
            event(Event::StartAtCodeBlock { fenced: true });
            push(passage(&lines));
            push(Step::Event(Event::EndAtCodeBlock));
        }
        BlockTok::BirdTracks { lines, .. } => event(Event::CodeBlock {
            content: join_lines(src, &lines).0,
        }),
        BlockTok::Example {
            expression, result, ..
        } => event(Event::DocTest {
            expression: Cow::Borrowed(src.get(expression)),
            result: example_result(src, &result).map(Cow::Owned),
        }),
        BlockTok::Property { content, .. } => event(Event::Property {
            content: Cow::Borrowed(src.get(content)),
        }),
        BlockTok::Since { version, .. } => event(Event::Since {
            version: Cow::Borrowed(src.get(version)),
        }),
        BlockTok::Table { table, .. } => {
            event(Event::StartTable);
            for row in table.rows {
                push(Step::Event(Event::StartTableRow { header: row.header }));
                for cell in row.cells {
                    push(Step::Event(Event::StartTableCell {
                        colspan: cell.colspan,
                        rowspan: cell.rowspan,
                    }));
                    push(passage(&cell.lines));
                    push(Step::Event(Event::EndTableCell));
                }
                push(Step::Event(Event::EndTableRow));
            }
            push(Step::Event(Event::EndTable));
        }
    }
}

fn inline_event(tok: InlineTok<'_>) -> Event<'_> {
    match tok {
        InlineTok::Open { container, .. } => match container {
            Container::Code => Event::StartCode,
            Container::Strong => Event::StartStrong,
            Container::Emphasis => Event::StartEmphasis,
            Container::Link { url, syntax } => Event::StartLink {
                url: Cow::Owned(url),
                syntax,
            },
            Container::Image { url, syntax } => Event::StartImage {
                url: Cow::Owned(url),
                syntax,
            },
            Container::ModuleLink { module, labeled } => Event::StartModuleLink {
                module: Cow::Owned(module),
                labeled,
            },
        },
        InlineTok::Close { kind, .. } => match kind {
            ContainerKind::Code => Event::EndCode,
            ContainerKind::Strong => Event::EndStrong,
            ContainerKind::Emphasis => Event::EndEmphasis,
            ContainerKind::Link => Event::EndLink,
            ContainerKind::Image => Event::EndImage,
            ContainerKind::ModuleLink => Event::EndModuleLink,
        },
        InlineTok::Text(text, _) => Event::Text(text),
        InlineTok::Identifier(identifier, _) => Event::Identifier {
            namespace: identifier.namespace,
            open: identifier.open,
            name: Cow::Borrowed(identifier.name),
            close: identifier.close,
        },
        InlineTok::Anchor(name, _) => Event::Anchor(Cow::Borrowed(name)),
        InlineTok::MathInline(tex, _) => Event::MathInline(Cow::Borrowed(tex)),
        InlineTok::MathDisplay(tex, _) => Event::MathDisplay(Cow::Borrowed(tex)),
    }
}

/// Turns block tokens into events, scanning inline markup on demand.
#[derive(Default)]
pub(crate) struct Expander<'a> {
    steps: VecDeque<Step<'a>>,
    /// The passage being scanned.
    passage: Option<(Cow<'a, str>, Scanner)>,
    ready: VecDeque<Event<'a>>,
}

impl<'a> Expander<'a> {
    pub fn push(&mut self, src: Src<'a>, tok: BlockTok) {
        steps(src, tok, |step| self.steps.push_back(step));
    }

    #[cfg(feature = "reader-streaming")]
    pub fn push_owned(&mut self, src: Src<'_>, tok: BlockTok) {
        steps(src, tok, |step| self.steps.push_back(step.into_owned()));
    }

    pub fn next(&mut self) -> Option<Event<'a>> {
        loop {
            if let Some(event) = self.ready.pop_front() {
                return Some(event);
            }
            if let Some((text, scanner)) = &mut self.passage {
                let more = match text {
                    Cow::Borrowed(text) => {
                        let mut toks = VecDeque::new();
                        let more = scanner.advance(text, &mut toks);
                        self.ready.extend(toks.into_iter().map(inline_event));
                        more
                    }
                    Cow::Owned(text) => {
                        let mut toks = VecDeque::new();
                        let more = scanner.advance(text, &mut toks);
                        let events = toks.into_iter().map(|tok| inline_event(tok).into_owned());
                        self.ready.extend(events);
                        more
                    }
                };
                if !more {
                    self.passage = None;
                }
                continue;
            }
            match self.steps.pop_front()? {
                Step::Event(event) => return Some(event),
                Step::Inlines(text, range) => self.passage = Some((text, Scanner::new(range))),
            }
        }
    }
}
