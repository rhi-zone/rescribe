//! The event type shared by the readers and the streaming writer, and the pull
//! reader [`EventIter`].

use std::borrow::Cow;

use crate::ast::FormatCode;

/// One step through a POD document. Fields mean what they mean on the
/// matching [`Block`](crate::Block) or [`Inline`](crate::Inline).
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    StartParagraph,
    EndParagraph,
    StartHeading {
        level: u32,
    },
    EndHeading,
    /// A verbatim block, given as [`Event::Literal`]s.
    StartCodeBlock,
    EndCodeBlock,
    StartList {
        ordered: bool,
        indent: Option<Cow<'a, str>>,
    },
    EndList,
    StartListItem {
        marker: Cow<'a, str>,
        /// The next event starts a paragraph written on the `=item` line.
        inline: bool,
    },
    EndListItem,
    StartDefinitionList {
        indent: Option<Cow<'a, str>>,
    },
    EndDefinitionList,
    StartDefinitionTerm,
    EndDefinitionTerm,
    /// Follows every term, even one without a description.
    StartDefinitionDesc,
    EndDefinitionDesc,
    StartBlockQuote {
        indent: Option<Cow<'a, str>>,
    },
    EndBlockQuote,
    StartRegion {
        format: Cow<'a, str>,
        parameter: Cow<'a, str>,
        is_for: bool,
    },
    EndRegion,
    /// `=begin`/`=end` data, given as [`Event::Literal`]s.
    StartRawBlock {
        format: Cow<'a, str>,
        parameter: Cow<'a, str>,
    },
    EndRawBlock,
    /// Leaf: `=for` data.
    ForBlock {
        format: Cow<'a, str>,
        content: Cow<'a, str>,
    },
    /// Leaf: `=encoding`.
    Encoding {
        encoding: Cow<'a, str>,
    },
    /// Leaf: an unrecognized or misplaced command.
    Command {
        name: Cow<'a, str>,
        text: Cow<'a, str>,
    },
    /// Text outside POD blocks, given as [`Event::Literal`]s.
    StartNonPod,
    EndNonPod,
    /// The next piece of the content of a verbatim block, a raw block or
    /// non-POD text. Pieces are to be concatenated: line breaks are included. A
    /// piece ends at the end of a line, before its line break.
    Literal(Cow<'a, str>),

    Text(Cow<'a, str>),
    StartFormat {
        code: FormatCode,
        brackets: usize,
    },
    EndFormat {
        code: FormatCode,
    },
    /// The link's text follows if `has_text`; otherwise `EndLink` does.
    StartLink {
        target: Cow<'a, str>,
        has_text: bool,
        brackets: usize,
    },
    EndLink,
    /// Leaf: the name in `E<name>`.
    Entity(Cow<'a, str>),
}

/// An event that borrows nothing.
pub type OwnedEvent = Event<'static>;

fn own(s: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(s.into_owned())
}

impl Event<'_> {
    /// Convert to an owned event.
    pub fn into_owned(self) -> OwnedEvent {
        match self {
            Event::StartParagraph => Event::StartParagraph,
            Event::EndParagraph => Event::EndParagraph,
            Event::StartHeading { level } => Event::StartHeading { level },
            Event::EndHeading => Event::EndHeading,
            Event::StartCodeBlock => Event::StartCodeBlock,
            Event::EndCodeBlock => Event::EndCodeBlock,
            Event::StartList { ordered, indent } => Event::StartList {
                ordered,
                indent: indent.map(own),
            },
            Event::EndList => Event::EndList,
            Event::StartListItem { marker, inline } => Event::StartListItem {
                marker: own(marker),
                inline,
            },
            Event::EndListItem => Event::EndListItem,
            Event::StartDefinitionList { indent } => Event::StartDefinitionList {
                indent: indent.map(own),
            },
            Event::EndDefinitionList => Event::EndDefinitionList,
            Event::StartDefinitionTerm => Event::StartDefinitionTerm,
            Event::EndDefinitionTerm => Event::EndDefinitionTerm,
            Event::StartDefinitionDesc => Event::StartDefinitionDesc,
            Event::EndDefinitionDesc => Event::EndDefinitionDesc,
            Event::StartBlockQuote { indent } => Event::StartBlockQuote {
                indent: indent.map(own),
            },
            Event::EndBlockQuote => Event::EndBlockQuote,
            Event::StartRegion {
                format,
                parameter,
                is_for,
            } => Event::StartRegion {
                format: own(format),
                parameter: own(parameter),
                is_for,
            },
            Event::EndRegion => Event::EndRegion,
            Event::StartRawBlock { format, parameter } => Event::StartRawBlock {
                format: own(format),
                parameter: own(parameter),
            },
            Event::EndRawBlock => Event::EndRawBlock,
            Event::ForBlock { format, content } => Event::ForBlock {
                format: own(format),
                content: own(content),
            },
            Event::Encoding { encoding } => Event::Encoding {
                encoding: own(encoding),
            },
            Event::Command { name, text } => Event::Command {
                name: own(name),
                text: own(text),
            },
            Event::StartNonPod => Event::StartNonPod,
            Event::EndNonPod => Event::EndNonPod,
            Event::Literal(s) => Event::Literal(own(s)),
            Event::Text(s) => Event::Text(own(s)),
            Event::StartFormat { code, brackets } => Event::StartFormat { code, brackets },
            Event::EndFormat { code } => Event::EndFormat { code },
            Event::StartLink {
                target,
                has_text,
                brackets,
            } => Event::StartLink {
                target: own(target),
                has_text,
                brackets,
            },
            Event::EndLink => Event::EndLink,
            Event::Entity(name) => Event::Entity(own(name)),
        }
    }
}

#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
pub(crate) use sink::EventSink;

#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
mod sink {
    use std::borrow::Cow;

    use super::Event;
    use crate::ast::{FormatCode, Span};
    use crate::parse::Sink;

    /// Turns the parser's output into events.
    pub(crate) struct EventSink<F>(pub F);

    impl<'a, F: FnMut(Event<'a>)> Sink<'a> for EventSink<F> {
        fn start_paragraph(&mut self, _at: usize) {
            (self.0)(Event::StartParagraph);
        }
        fn end_paragraph(&mut self, _end: usize) {
            (self.0)(Event::EndParagraph);
        }
        fn start_heading(&mut self, level: u32, _at: usize) {
            (self.0)(Event::StartHeading { level });
        }
        fn end_heading(&mut self, _end: usize) {
            (self.0)(Event::EndHeading);
        }
        fn start_list(&mut self, ordered: bool, indent: Option<String>, _at: usize) {
            (self.0)(Event::StartList {
                ordered,
                indent: indent.map(Cow::Owned),
            });
        }
        fn end_list(&mut self, _end: usize) {
            (self.0)(Event::EndList);
        }
        fn start_item(&mut self, marker: Cow<'a, str>, inline: bool, _at: usize) {
            (self.0)(Event::StartListItem { marker, inline });
        }
        fn end_item(&mut self, _end: usize) {
            (self.0)(Event::EndListItem);
        }
        fn start_definition_list(&mut self, indent: Option<String>, _at: usize) {
            (self.0)(Event::StartDefinitionList {
                indent: indent.map(Cow::Owned),
            });
        }
        fn end_definition_list(&mut self, _end: usize) {
            (self.0)(Event::EndDefinitionList);
        }
        fn start_term(&mut self, _at: usize) {
            (self.0)(Event::StartDefinitionTerm);
        }
        fn end_term(&mut self, _end: usize) {
            (self.0)(Event::EndDefinitionTerm);
            (self.0)(Event::StartDefinitionDesc);
        }
        fn end_description(&mut self, _end: usize) {
            (self.0)(Event::EndDefinitionDesc);
        }
        fn start_quote(&mut self, indent: Option<String>, _at: usize) {
            (self.0)(Event::StartBlockQuote {
                indent: indent.map(Cow::Owned),
            });
        }
        fn end_quote(&mut self, _end: usize) {
            (self.0)(Event::EndBlockQuote);
        }
        fn start_region(
            &mut self,
            format: Cow<'a, str>,
            parameter: Cow<'a, str>,
            is_for: bool,
            _at: usize,
        ) {
            (self.0)(Event::StartRegion {
                format,
                parameter,
                is_for,
            });
        }
        fn end_region(&mut self, _end: usize) {
            (self.0)(Event::EndRegion);
        }
        fn start_verbatim(&mut self, _at: usize) {
            (self.0)(Event::StartCodeBlock);
        }
        fn end_verbatim(&mut self, _end: usize) {
            (self.0)(Event::EndCodeBlock);
        }
        fn start_data(&mut self, format: &str, parameter: &str, _at: usize) {
            (self.0)(Event::StartRawBlock {
                format: Cow::Owned(format.into()),
                parameter: Cow::Owned(parameter.into()),
            });
        }
        fn end_data(&mut self, _end: usize) {
            (self.0)(Event::EndRawBlock);
        }
        fn start_non_pod(&mut self, _at: usize) {
            (self.0)(Event::StartNonPod);
        }
        fn end_non_pod(&mut self, _end: usize) {
            (self.0)(Event::EndNonPod);
        }
        fn literal(&mut self, piece: Cow<'a, str>) {
            (self.0)(Event::Literal(piece));
        }
        fn for_data(&mut self, format: Cow<'a, str>, content: Cow<'a, str>, _span: Span) {
            (self.0)(Event::ForBlock { format, content });
        }
        fn encoding(&mut self, encoding: Cow<'a, str>, _span: Span) {
            (self.0)(Event::Encoding { encoding });
        }
        fn command(&mut self, name: Cow<'a, str>, text: Cow<'a, str>, _span: Span) {
            (self.0)(Event::Command { name, text });
        }
        fn text(&mut self, text: Cow<'a, str>, _span: Span) {
            (self.0)(Event::Text(text));
        }
        fn entity(&mut self, name: Cow<'a, str>, _span: Span) {
            (self.0)(Event::Entity(name));
        }
        fn start_format(&mut self, code: FormatCode, brackets: usize, _at: usize) {
            (self.0)(Event::StartFormat { code, brackets });
        }
        fn end_format(&mut self, code: FormatCode, _end: usize) {
            (self.0)(Event::EndFormat { code });
        }
        fn start_link(
            &mut self,
            target: Cow<'a, str>,
            has_text: bool,
            brackets: usize,
            _at: usize,
        ) {
            (self.0)(Event::StartLink {
                target,
                has_text,
                brackets,
            });
        }
        fn end_link(&mut self, _end: usize) {
            (self.0)(Event::EndLink);
        }
    }
}

#[cfg(feature = "reader-streaming")]
pub use iter::EventIter;

#[cfg(feature = "reader-streaming")]
mod iter {
    use std::collections::VecDeque;

    use super::Event;
    use super::EventSink;
    use crate::parse::{Machine, Window};

    /// Pull parser over a complete input. Each step parses at most one
    /// paragraph, whose events wait in a queue until taken.
    pub struct EventIter<'a> {
        machine: Machine,
        window: Window<'a>,
        queue: VecDeque<Event<'a>>,
    }

    impl<'a> EventIter<'a> {
        pub fn new(input: &'a [u8]) -> Self {
            EventIter {
                machine: Machine::new(),
                window: Window::complete(input),
                queue: VecDeque::new(),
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
                let queue = &mut self.queue;
                let mut sink = EventSink(|event| queue.push_back(event));
                if !self.machine.step(self.window, &mut sink) {
                    return None;
                }
            }
        }
    }
}

#[cfg(all(test, feature = "reader-streaming"))]
mod tests {
    use super::*;

    fn events(input: &str) -> Vec<Event<'_>> {
        EventIter::new(input.as_bytes()).collect()
    }

    #[test]
    fn list_events() {
        let item = |marker| Event::StartListItem {
            marker: Cow::Borrowed(marker),
            inline: true,
        };
        assert_eq!(
            events("=over\n\n=item * One\n\n=item * Two\n\n=back\n"),
            vec![
                Event::StartList {
                    ordered: false,
                    indent: None
                },
                item("*"),
                Event::StartParagraph,
                Event::Text("One".into()),
                Event::EndParagraph,
                Event::EndListItem,
                item("*"),
                Event::StartParagraph,
                Event::Text("Two".into()),
                Event::EndParagraph,
                Event::EndListItem,
                Event::EndList,
            ]
        );
    }

    #[test]
    fn text_is_borrowed() {
        let evs = events("=pod\n\nHello world\n\n  code\n\n  more\n");
        assert!(matches!(&evs[1], Event::Text(Cow::Borrowed("Hello world"))));
        assert!(matches!(&evs[4], Event::Literal(Cow::Borrowed("  code"))));
        assert!(matches!(
            &evs[5],
            Event::Literal(Cow::Borrowed("\n\n  more"))
        ));
    }
}
