//! Pull-based event iterator: the parser is the iterator.

use std::borrow::Cow;

use crate::ast::*;
#[cfg(feature = "reader-streaming")]
pub use iter::{EventIter, events};

/// A streaming event. Each `Start*` has a matching `End*`; see the AST node of the same name for
/// what the fields mean.
///
/// Consecutive `Text` events may belong to one text node: preformatted text arrives line by line.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    StartHeading {
        level: u8,
        kind: HeadingKind,
    },
    EndHeading,
    StartParagraph,
    EndParagraph,
    StartPreformatted,
    EndPreformatted,
    StartEnvironment {
        command: Environment,
    },
    /// Comes right after `StartEnvironment`, if the command line has an argument.
    StartArgument,
    EndArgument,
    EndEnvironment,
    /// Blocks before the first `StartListItem` precede the first `@item`.
    StartList {
        ordered: bool,
        marker: Option<Cow<'a, str>>,
    },
    EndList,
    StartListItem,
    EndListItem,
    StartDefinitionList {
        command: TableCommand,
        format: Cow<'a, str>,
    },
    EndDefinitionList,
    /// Contains the terms, with what stands between them, then the blocks that describe them.
    StartDefinitionItem,
    EndDefinitionItem,
    StartDefinitionTerm {
        itemx: bool,
    },
    EndDefinitionTerm,
    StartTable {
        columns: Cow<'a, str>,
    },
    EndTable,
    StartTableRow {
        is_header: bool,
    },
    EndTableRow,
    StartTableCell,
    EndTableCell,
    StartMenuEntry {
        name: Option<Cow<'a, str>>,
        node: Cow<'a, str>,
        separator: Cow<'a, str>,
    },
    EndMenuEntry,
    StartRawBlock {
        command: RawCommand,
        argument: Cow<'a, str>,
    },
    /// A line of a raw block, or several, each with its `\n`.
    RawText(Cow<'a, str>),
    EndRawBlock,
    /// A block, or part of the text when inside a paragraph.
    Conditional {
        command: Conditional,
        argument: Option<Cow<'a, str>>,
    },
    /// A block, or part of the text when inside a paragraph.
    Directive {
        name: Cow<'a, str>,
        argument: Cow<'a, str>,
    },
    /// A block, or part of the text when inside a paragraph.
    StartTextLine {
        command: Cow<'a, str>,
    },
    EndTextLine,

    Text(Cow<'a, str>),
    SoftBreak,
    LineBreak,
    StartStyled {
        style: Style,
    },
    EndStyled,
    StartCommand {
        command: ArgCommand,
    },
    /// Separates the arguments of a command.
    NextArgument,
    EndCommand,
    /// Contains blocks.
    StartNote {
        command: NoteCommand,
    },
    EndNote,
    StartAccent {
        accent: Accent,
        braced: bool,
    },
    EndAccent,
    StartGroup,
    EndGroup,
    /// `EndUnknown` follows only if `braced`.
    StartUnknown {
        name: Cow<'a, str>,
        braced: bool,
    },
    EndUnknown,
    Symbol(SymbolKind),
    Verb {
        delimiter: char,
        content: Cow<'a, str>,
    },
    Raw {
        command: RawInlineCommand,
        content: Cow<'a, str>,
    },
}

/// An event that borrows nothing.
pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    /// Convert to an owned event.
    pub fn into_owned(self) -> OwnedEvent {
        fn own(s: Cow<'_, str>) -> Cow<'static, str> {
            Cow::Owned(s.into_owned())
        }
        match self {
            Event::StartHeading { level, kind } => Event::StartHeading { level, kind },
            Event::EndHeading => Event::EndHeading,
            Event::StartParagraph => Event::StartParagraph,
            Event::EndParagraph => Event::EndParagraph,
            Event::StartPreformatted => Event::StartPreformatted,
            Event::EndPreformatted => Event::EndPreformatted,
            Event::StartEnvironment { command } => Event::StartEnvironment { command },
            Event::StartArgument => Event::StartArgument,
            Event::EndArgument => Event::EndArgument,
            Event::EndEnvironment => Event::EndEnvironment,
            Event::StartList { ordered, marker } => Event::StartList {
                ordered,
                marker: marker.map(own),
            },
            Event::EndList => Event::EndList,
            Event::StartListItem => Event::StartListItem,
            Event::EndListItem => Event::EndListItem,
            Event::StartDefinitionList { command, format } => Event::StartDefinitionList {
                command,
                format: own(format),
            },
            Event::EndDefinitionList => Event::EndDefinitionList,
            Event::StartDefinitionItem => Event::StartDefinitionItem,
            Event::EndDefinitionItem => Event::EndDefinitionItem,
            Event::StartDefinitionTerm { itemx } => Event::StartDefinitionTerm { itemx },
            Event::EndDefinitionTerm => Event::EndDefinitionTerm,
            Event::StartTable { columns } => Event::StartTable {
                columns: own(columns),
            },
            Event::EndTable => Event::EndTable,
            Event::StartTableRow { is_header } => Event::StartTableRow { is_header },
            Event::EndTableRow => Event::EndTableRow,
            Event::StartTableCell => Event::StartTableCell,
            Event::EndTableCell => Event::EndTableCell,
            Event::StartMenuEntry {
                name,
                node,
                separator,
            } => Event::StartMenuEntry {
                name: name.map(own),
                node: own(node),
                separator: own(separator),
            },
            Event::EndMenuEntry => Event::EndMenuEntry,
            Event::StartRawBlock { command, argument } => Event::StartRawBlock {
                command,
                argument: own(argument),
            },
            Event::RawText(s) => Event::RawText(own(s)),
            Event::EndRawBlock => Event::EndRawBlock,
            Event::Conditional { command, argument } => Event::Conditional {
                command,
                argument: argument.map(own),
            },
            Event::Directive { name, argument } => Event::Directive {
                name: own(name),
                argument: own(argument),
            },
            Event::StartTextLine { command } => Event::StartTextLine {
                command: own(command),
            },
            Event::EndTextLine => Event::EndTextLine,
            Event::Text(s) => Event::Text(own(s)),
            Event::SoftBreak => Event::SoftBreak,
            Event::LineBreak => Event::LineBreak,
            Event::StartStyled { style } => Event::StartStyled { style },
            Event::EndStyled => Event::EndStyled,
            Event::StartCommand { command } => Event::StartCommand { command },
            Event::NextArgument => Event::NextArgument,
            Event::EndCommand => Event::EndCommand,
            Event::StartNote { command } => Event::StartNote { command },
            Event::EndNote => Event::EndNote,
            Event::StartAccent { accent, braced } => Event::StartAccent { accent, braced },
            Event::EndAccent => Event::EndAccent,
            Event::StartGroup => Event::StartGroup,
            Event::EndGroup => Event::EndGroup,
            Event::StartUnknown { name, braced } => Event::StartUnknown {
                name: own(name),
                braced,
            },
            Event::EndUnknown => Event::EndUnknown,
            Event::Symbol(kind) => Event::Symbol(kind),
            Event::Verb { delimiter, content } => Event::Verb {
                delimiter,
                content: own(content),
            },
            Event::Raw { command, content } => Event::Raw {
                command,
                content: own(content),
            },
        }
    }

    /// Whether the event ends a block, so that a writer may pass on its output.
    #[cfg(feature = "writer-streaming")]
    pub(crate) fn ends_block(&self) -> bool {
        matches!(
            self,
            Event::EndHeading
                | Event::EndParagraph
                | Event::EndPreformatted
                | Event::EndEnvironment
                | Event::EndList
                | Event::EndDefinitionList
                | Event::EndTable
                | Event::EndRawBlock
                | Event::Conditional { .. }
                | Event::Directive { .. }
                | Event::EndTextLine
        )
    }
}

#[cfg(feature = "reader-streaming")]
mod iter {
    use std::collections::VecDeque;

    use super::Event;
    use crate::parse::{Machine, next_line};
    use crate::sink::EventSink;

    /// Iterate over the events of `input`.
    pub fn events(input: &str) -> EventIter<'_> {
        EventIter::new(input)
    }

    /// Pull parser over input that is in memory. Reads one line at a time, so it holds only the
    /// events of the current line and the parser's open constructs.
    pub struct EventIter<'a> {
        input: &'a [u8],
        pos: usize,
        machine: Machine,
        queue: VecDeque<Event<'a>>,
        finished: bool,
    }

    impl<'a> EventIter<'a> {
        pub fn new(input: &'a str) -> Self {
            Self::from_bytes(input.as_bytes())
        }

        /// Bytes that are not UTF-8 become U+FFFD.
        pub fn from_bytes(input: &'a [u8]) -> Self {
            EventIter {
                input,
                pos: 0,
                machine: Machine::default(),
                queue: VecDeque::new(),
                finished: false,
            }
        }
    }

    impl<'a> Iterator for EventIter<'a> {
        type Item = Event<'a>;

        fn next(&mut self) -> Option<Event<'a>> {
            loop {
                if let Some(event) = self.queue.pop_front() {
                    return Some(event);
                }
                if self.finished {
                    return None;
                }
                let queue = &mut self.queue;
                match next_line(self.input, self.pos) {
                    Some(line) => {
                        let start = self.pos;
                        self.pos += line.len();
                        match std::str::from_utf8(line) {
                            Ok(line) => {
                                let sink = &mut EventSink(|event| queue.push_back(event));
                                self.machine.line(line, start, sink);
                            }
                            Err(_) => {
                                let line = String::from_utf8_lossy(line);
                                let sink = &mut EventSink(|event: Event<'_>| {
                                    queue.push_back(event.into_owned());
                                });
                                self.machine.line(&line, start, sink);
                            }
                        }
                    }
                    None => {
                        self.finished = true;
                        let sink = &mut EventSink(|event| queue.push_back(event));
                        self.machine.finish(sink);
                    }
                }
            }
        }
    }
}
