//! Events and the pull parser.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::Range;

use crate::ast::{CellAlign, CommentKind, Span};
use crate::inline::{InlineSink, Leaf, Mark, Sink};
use crate::parse::{AreaKind, BlockParser, ListKind, area_content, next_line};

/// A txt2tags event. See the AST types for what the fields mean.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    StartDocument,
    EndDocument,
    /// The header area. Comes right after `StartDocument`, and only when there is a title.
    Header {
        title: Option<String>,
        author: Option<String>,
        date: Option<String>,
    },
    StartParagraph,
    EndParagraph,
    StartHeading {
        level: u8,
        numbered: bool,
        label: Option<Cow<'a, str>>,
    },
    EndHeading,
    CodeBlock {
        content: Cow<'a, str>,
        one_line: bool,
    },
    /// Inline inside a paragraph, a block anywhere else.
    RawBlock {
        content: Cow<'a, str>,
        one_line: bool,
    },
    /// Inline inside a paragraph, a block anywhere else.
    TaggedBlock {
        content: Cow<'a, str>,
        one_line: bool,
    },
    StartBlockquote,
    EndBlockquote,
    StartTable {
        centered: bool,
    },
    EndTable,
    StartTableRow {
        header: bool,
        border: bool,
    },
    EndTableRow,
    StartTableCell {
        align: CellAlign,
        colspan: usize,
    },
    EndTableCell,
    HorizontalRule {
        marks: Cow<'a, str>,
    },
    StartList {
        ordered: bool,
    },
    EndList,
    StartListItem,
    EndListItem,
    StartDefinitionList,
    EndDefinitionList,
    StartDefinitionTerm,
    EndDefinitionTerm,
    StartDefinitionDesc,
    EndDefinitionDesc,
    /// Inline inside a paragraph, between rows inside a table, a block anywhere else.
    Comment {
        content: Cow<'a, str>,
        kind: CommentKind,
    },

    Text(Cow<'a, str>),
    StartBold,
    EndBold,
    StartItalic,
    EndItalic,
    StartUnderline,
    EndUnderline,
    StartStrikethrough,
    EndStrikethrough,
    Code(Cow<'a, str>),
    Verbatim(Cow<'a, str>),
    Tagged(Cow<'a, str>),
    Macro(Cow<'a, str>),
    StartLink {
        url: Cow<'a, str>,
        bare: bool,
    },
    EndLink,
    Image {
        src: Cow<'a, str>,
    },
    LineBreak,
    SoftBreak,
}

/// An event that doesn't borrow from the input.
pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    /// Convert to an owned event.
    pub fn into_owned(self) -> OwnedEvent {
        fn own(s: Cow<'_, str>) -> Cow<'static, str> {
            Cow::Owned(s.into_owned())
        }
        match self {
            Event::Text(s) => Event::Text(own(s)),
            Event::Code(s) => Event::Code(own(s)),
            Event::Verbatim(s) => Event::Verbatim(own(s)),
            Event::Tagged(s) => Event::Tagged(own(s)),
            Event::Macro(s) => Event::Macro(own(s)),
            Event::StartHeading {
                level,
                numbered,
                label,
            } => Event::StartHeading {
                level,
                numbered,
                label: label.map(own),
            },
            Event::CodeBlock { content, one_line } => Event::CodeBlock {
                content: own(content),
                one_line,
            },
            Event::RawBlock { content, one_line } => Event::RawBlock {
                content: own(content),
                one_line,
            },
            Event::TaggedBlock { content, one_line } => Event::TaggedBlock {
                content: own(content),
                one_line,
            },
            Event::HorizontalRule { marks } => Event::HorizontalRule { marks: own(marks) },
            Event::Comment { content, kind } => Event::Comment {
                content: own(content),
                kind,
            },
            Event::StartLink { url, bare } => Event::StartLink {
                url: own(url),
                bare,
            },
            Event::Image { src } => Event::Image { src: own(src) },
            Event::Header {
                title,
                author,
                date,
            } => Event::Header {
                title,
                author,
                date,
            },
            Event::StartTable { centered } => Event::StartTable { centered },
            Event::StartTableRow { header, border } => Event::StartTableRow { header, border },
            Event::StartTableCell { align, colspan } => Event::StartTableCell { align, colspan },
            Event::StartList { ordered } => Event::StartList { ordered },
            Event::StartDocument => Event::StartDocument,
            Event::EndDocument => Event::EndDocument,
            Event::StartParagraph => Event::StartParagraph,
            Event::EndParagraph => Event::EndParagraph,
            Event::EndHeading => Event::EndHeading,
            Event::StartBlockquote => Event::StartBlockquote,
            Event::EndBlockquote => Event::EndBlockquote,
            Event::EndTable => Event::EndTable,
            Event::EndTableRow => Event::EndTableRow,
            Event::EndTableCell => Event::EndTableCell,
            Event::EndList => Event::EndList,
            Event::StartListItem => Event::StartListItem,
            Event::EndListItem => Event::EndListItem,
            Event::StartDefinitionList => Event::StartDefinitionList,
            Event::EndDefinitionList => Event::EndDefinitionList,
            Event::StartDefinitionTerm => Event::StartDefinitionTerm,
            Event::EndDefinitionTerm => Event::EndDefinitionTerm,
            Event::StartDefinitionDesc => Event::StartDefinitionDesc,
            Event::EndDefinitionDesc => Event::EndDefinitionDesc,
            Event::StartBold => Event::StartBold,
            Event::EndBold => Event::EndBold,
            Event::StartItalic => Event::StartItalic,
            Event::EndItalic => Event::EndItalic,
            Event::StartUnderline => Event::StartUnderline,
            Event::EndUnderline => Event::EndUnderline,
            Event::StartStrikethrough => Event::StartStrikethrough,
            Event::EndStrikethrough => Event::EndStrikethrough,
            Event::EndLink => Event::EndLink,
            Event::LineBreak => Event::LineBreak,
            Event::SoftBreak => Event::SoftBreak,
        }
    }
}

/// Pull parser over a complete input. It reads one line at a time, when the events of the previous
/// lines have been taken. Diagnostics only come from [`parse`](crate::parse()).
pub struct EventIter<'a> {
    input: &'a [u8],
    pos: usize,
    parser: BlockParser,
    queue: VecDeque<Event<'a>>,
    ended: bool,
}

impl<'a> EventIter<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        EventIter {
            input,
            pos: 0,
            parser: BlockParser::default(),
            queue: VecDeque::from([Event::StartDocument]),
            ended: false,
        }
    }
}

/// Where the contents of areas come from.
pub(crate) enum Areas<'s, 'a> {
    Input(&'a [u8]),
    /// For input that isn't kept: the lines so far, each with a `\n`.
    Collected(&'s mut String),
}

/// Turns what the parser finds into events.
pub(crate) struct ToEvents<'s, 'a, F: FnMut(Event<'a>)> {
    pub push: F,
    pub areas: Areas<'s, 'a>,
}

fn area_event(kind: AreaKind, content: Cow<'_, str>, one_line: bool) -> Event<'_> {
    match kind {
        AreaKind::Comment => Event::Comment {
            content,
            kind: CommentKind::Area,
        },
        AreaKind::Code => Event::CodeBlock { content, one_line },
        AreaKind::Raw => Event::RawBlock { content, one_line },
        AreaKind::Tagged => Event::TaggedBlock { content, one_line },
    }
}

impl<'a, F: FnMut(Event<'a>)> Sink<'a> for ToEvents<'_, 'a, F> {
    fn header(&mut self, fields: [Option<&str>; 3], _span: Span) {
        let [title, author, date] = fields.map(|field| field.map(str::to_string));
        (self.push)(Event::Header {
            title,
            author,
            date,
        });
    }

    fn start_paragraph(&mut self, _at: usize) {
        (self.push)(Event::StartParagraph);
    }

    fn end_paragraph(&mut self, _at: usize) {
        (self.push)(Event::EndParagraph);
    }

    fn start_heading(&mut self, level: u8, numbered: bool, label: Option<&'a str>, _at: usize) {
        (self.push)(Event::StartHeading {
            level,
            numbered,
            label: label.map(Cow::Borrowed),
        });
    }

    fn end_heading(&mut self, _at: usize) {
        (self.push)(Event::EndHeading);
    }

    fn start_quote(&mut self, _at: usize) {
        (self.push)(Event::StartBlockquote);
    }

    fn end_quote(&mut self, _at: usize) {
        (self.push)(Event::EndBlockquote);
    }

    fn start_list(&mut self, kind: ListKind, _at: usize) {
        (self.push)(match kind {
            ListKind::Bullet => Event::StartList { ordered: false },
            ListKind::Numbered => Event::StartList { ordered: true },
            ListKind::Definition => Event::StartDefinitionList,
        });
    }

    fn end_list(&mut self, kind: ListKind, _at: usize) {
        (self.push)(match kind {
            ListKind::Definition => Event::EndDefinitionList,
            _ => Event::EndList,
        });
    }

    fn start_term(&mut self, _at: usize) {
        (self.push)(Event::StartDefinitionTerm);
    }

    fn end_term(&mut self, _at: usize) {
        (self.push)(Event::EndDefinitionTerm);
    }

    fn start_item(&mut self, kind: ListKind, _at: usize) {
        (self.push)(match kind {
            ListKind::Definition => Event::StartDefinitionDesc,
            _ => Event::StartListItem,
        });
    }

    fn end_item(&mut self, kind: ListKind, _at: usize) {
        (self.push)(match kind {
            ListKind::Definition => Event::EndDefinitionDesc,
            _ => Event::EndListItem,
        });
    }

    fn start_table(&mut self, centered: bool, _at: usize) {
        (self.push)(Event::StartTable { centered });
    }

    fn end_table(&mut self, _at: usize) {
        (self.push)(Event::EndTable);
    }

    fn start_row(&mut self, header: bool, border: bool, _at: usize) {
        (self.push)(Event::StartTableRow { header, border });
    }

    fn end_row(&mut self, _at: usize) {
        (self.push)(Event::EndTableRow);
    }

    fn start_cell(&mut self, align: CellAlign, colspan: usize, _at: usize) {
        (self.push)(Event::StartTableCell { align, colspan });
    }

    fn end_cell(&mut self, _at: usize) {
        (self.push)(Event::EndTableCell);
    }

    fn rule(&mut self, marks: &'a str, _span: Span) {
        (self.push)(Event::HorizontalRule {
            marks: marks.into(),
        });
    }

    fn comment(&mut self, content: &'a str, kind: CommentKind, _span: Span) {
        (self.push)(Event::Comment {
            content: content.into(),
            kind,
        });
    }

    fn one_line_area(&mut self, kind: AreaKind, content: &'a str, _span: Span) {
        (self.push)(area_event(kind, content.into(), true));
    }

    fn area_line(&mut self, line: &str) {
        if let Areas::Collected(lines) = &mut self.areas {
            lines.push_str(line);
            lines.push('\n');
        }
    }

    fn end_area(&mut self, kind: AreaKind, content: Range<usize>, _span: Span) {
        let content = match &mut self.areas {
            Areas::Input(input) => area_content(input, content),
            Areas::Collected(lines) => {
                let mut content = std::mem::take(*lines);
                content.pop();
                Cow::Owned(content)
            }
        };
        (self.push)(area_event(kind, content, false));
    }

    fn soft_break(&mut self, _span: Span) {
        (self.push)(Event::SoftBreak);
    }
}

impl<'a, F: FnMut(Event<'a>)> InlineSink<'a> for ToEvents<'_, 'a, F> {
    fn text(&mut self, text: &'a str, _span: Span) {
        (self.push)(Event::Text(text.into()));
    }

    fn leaf(&mut self, kind: Leaf, content: &'a str, _span: Span) {
        let content = content.into();
        (self.push)(match kind {
            Leaf::Code => Event::Code(content),
            Leaf::Verbatim => Event::Verbatim(content),
            Leaf::Tagged => Event::Tagged(content),
            Leaf::Macro => Event::Macro(content),
            Leaf::Image => Event::Image { src: content },
        });
    }

    fn start_mark(&mut self, mark: Mark, _at: usize) {
        (self.push)(match mark {
            Mark::Bold => Event::StartBold,
            Mark::Italic => Event::StartItalic,
            Mark::Underline => Event::StartUnderline,
            Mark::Strikethrough => Event::StartStrikethrough,
        });
    }

    fn end_mark(&mut self, mark: Mark, _at: usize) {
        (self.push)(match mark {
            Mark::Bold => Event::EndBold,
            Mark::Italic => Event::EndItalic,
            Mark::Underline => Event::EndUnderline,
            Mark::Strikethrough => Event::EndStrikethrough,
        });
    }

    fn start_link(&mut self, url: &'a str, bare: bool, _at: usize) {
        (self.push)(Event::StartLink {
            url: url.into(),
            bare,
        });
    }

    fn end_link(&mut self, _at: usize) {
        (self.push)(Event::EndLink);
    }
}

impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        loop {
            if let Some(event) = self.queue.pop_front() {
                return Some(event);
            }
            if self.ended {
                return None;
            }
            let start = self.pos;
            if start < self.input.len() {
                let (end, next) = next_line(self.input, start);
                self.pos = next;
                let queue = &mut self.queue;
                let input = self.input;
                match String::from_utf8_lossy(&input[start..end]) {
                    Cow::Borrowed(line) => {
                        let mut sink = ToEvents {
                            push: |event| queue.push_back(event),
                            areas: Areas::Input(input),
                        };
                        self.parser.line(line, start, end, &mut sink);
                    }
                    // Invalid UTF-8 was replaced in a copy of the line.
                    Cow::Owned(line) => {
                        let mut sink = ToEvents {
                            push: |event: Event<'_>| queue.push_back(event.into_owned()),
                            areas: Areas::Input(input),
                        };
                        self.parser.line(&line, start, end, &mut sink);
                    }
                }
            } else {
                self.ended = true;
                let queue = &mut self.queue;
                let mut sink = ToEvents {
                    push: |event| queue.push_back(event),
                    areas: Areas::Input(self.input),
                };
                self.parser.finish(&mut sink);
                self.queue.push_back(Event::EndDocument);
            }
        }
    }
}

/// Parse `input` and return an iterator over its events.
pub fn events(input: &str) -> EventIter<'_> {
    EventIter::new(input.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(input: &str) -> Vec<Event<'_>> {
        events(input).collect()
    }

    #[test]
    fn header_then_body() {
        assert_eq!(
            all("T\n\nD\nbody"),
            [
                Event::StartDocument,
                Event::Header {
                    title: Some("T".into()),
                    author: None,
                    date: Some("D".into()),
                },
                Event::StartParagraph,
                Event::Text("body".into()),
                Event::EndParagraph,
                Event::EndDocument,
            ]
        );
    }

    #[test]
    fn text_is_borrowed() {
        let mut count = 0;
        for event in all("\n**a** ``b``\n\n```\nc\nd\n```\n") {
            if let Event::Text(s) | Event::Code(s) | Event::CodeBlock { content: s, .. } = event {
                assert!(matches!(s, Cow::Borrowed(_)), "{s:?}");
                count += 1;
            }
        }
        assert_eq!(count, 4);
    }

    #[test]
    fn area_line_ends_become_newlines() {
        let area = |input| match all(input).into_iter().nth(1) {
            Some(Event::CodeBlock { content, .. }) => content.into_owned(),
            other => panic!("expected a code block, got {other:?}"),
        };
        assert_eq!(area("\n```\r\na\r\n\rb\r\n```\r\n"), "a\n\nb");
        assert_eq!(area("\n```\n```\n"), "");
        assert_eq!(area("\n```\n\na\n\n"), "\na\n");
    }

    #[test]
    fn events_come_line_by_line() {
        let input = format!("\na\n\n{}", "b\n".repeat(1000));
        let mut iter = events(&input);
        iter.by_ref().take(3).for_each(drop);
        assert!(iter.pos < 10);
    }
}
