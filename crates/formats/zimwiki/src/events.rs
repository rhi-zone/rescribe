//! `events`: a pull iterator that parses as it is advanced.

use std::borrow::Cow;
#[cfg(feature = "reader-streaming")]
use std::collections::VecDeque;
use std::ops::Range;

use crate::ast::{Column, Marker};
#[cfg(feature = "reader-streaming")]
use crate::block::{Blocks, Window};
use crate::block::{Unit, UnitKind, place_item};
use crate::inline::{Construct, Scanner, Style};
use crate::text::Run;

/// A streaming event from a ZimWiki document. Fields mean what they mean in
/// the [AST](crate::ast).
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    Header {
        name: String,
        value: Cow<'a, str>,
    },
    StartParagraph {
        indent: usize,
    },
    EndParagraph,
    StartHeading {
        level: u8,
    },
    EndHeading,
    CodeBlock {
        indent: usize,
        content: Cow<'a, str>,
    },
    Object {
        indent: usize,
        object_type: Cow<'a, str>,
        params: Cow<'a, str>,
        content: Cow<'a, str>,
    },
    HorizontalRule,
    StartList {
        ordered: bool,
        indent: usize,
    },
    EndList,
    StartListItem {
        marker: Marker,
    },
    EndListItem,
    /// The first row that follows is the header row.
    StartTable {
        columns: Vec<Column>,
    },
    EndTable,
    StartTableRow,
    EndTableRow,
    StartTableCell,
    EndTableCell,

    Text(Cow<'a, str>),
    LineBreak,
    StartBold,
    EndBold,
    StartItalic,
    EndItalic,
    StartUnderline,
    EndUnderline,
    StartStrikethrough,
    EndStrikethrough,
    StartSuperscript,
    EndSuperscript,
    StartSubscript,
    EndSubscript,
    InlineCode(Cow<'a, str>),
    /// Nothing comes between this and its `EndLink` if the link has no label.
    StartLink {
        url: Cow<'a, str>,
        autolink: bool,
    },
    EndLink,
    InlineImage {
        url: Cow<'a, str>,
        options: Option<Cow<'a, str>>,
        alt: Option<Cow<'a, str>>,
    },
    Anchor {
        name: Cow<'a, str>,
    },
    Tag {
        name: Cow<'a, str>,
    },
}

/// An event that borrows nothing.
pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        fn own(text: Cow<'_, str>) -> Cow<'static, str> {
            Cow::Owned(text.into_owned())
        }
        match self {
            Event::Header { name, value } => Event::Header {
                name,
                value: own(value),
            },
            Event::StartParagraph { indent } => Event::StartParagraph { indent },
            Event::EndParagraph => Event::EndParagraph,
            Event::StartHeading { level } => Event::StartHeading { level },
            Event::EndHeading => Event::EndHeading,
            Event::CodeBlock { indent, content } => Event::CodeBlock {
                indent,
                content: own(content),
            },
            Event::Object {
                indent,
                object_type,
                params,
                content,
            } => Event::Object {
                indent,
                object_type: own(object_type),
                params: own(params),
                content: own(content),
            },
            Event::HorizontalRule => Event::HorizontalRule,
            Event::StartList { ordered, indent } => Event::StartList { ordered, indent },
            Event::EndList => Event::EndList,
            Event::StartListItem { marker } => Event::StartListItem { marker },
            Event::EndListItem => Event::EndListItem,
            Event::StartTable { columns } => Event::StartTable { columns },
            Event::EndTable => Event::EndTable,
            Event::StartTableRow => Event::StartTableRow,
            Event::EndTableRow => Event::EndTableRow,
            Event::StartTableCell => Event::StartTableCell,
            Event::EndTableCell => Event::EndTableCell,
            Event::Text(text) => Event::Text(own(text)),
            Event::LineBreak => Event::LineBreak,
            Event::StartBold => Event::StartBold,
            Event::EndBold => Event::EndBold,
            Event::StartItalic => Event::StartItalic,
            Event::EndItalic => Event::EndItalic,
            Event::StartUnderline => Event::StartUnderline,
            Event::EndUnderline => Event::EndUnderline,
            Event::StartStrikethrough => Event::StartStrikethrough,
            Event::EndStrikethrough => Event::EndStrikethrough,
            Event::StartSuperscript => Event::StartSuperscript,
            Event::EndSuperscript => Event::EndSuperscript,
            Event::StartSubscript => Event::StartSubscript,
            Event::EndSubscript => Event::EndSubscript,
            Event::InlineCode(text) => Event::InlineCode(own(text)),
            Event::StartLink { url, autolink } => Event::StartLink {
                url: own(url),
                autolink,
            },
            Event::EndLink => Event::EndLink,
            Event::InlineImage { url, options, alt } => Event::InlineImage {
                url: own(url),
                options: options.map(own),
                alt: alt.map(own),
            },
            Event::Anchor { name } => Event::Anchor { name: own(name) },
            Event::Tag { name } => Event::Tag { name: own(name) },
        }
    }
}

/// Parse `input` and return an event iterator.
#[cfg(feature = "reader-streaming")]
pub fn events(input: &str) -> EventIter<'_> {
    EventIter::new(input.as_bytes())
}

/// Iterator over the events of a document. Holds at most the events of one
/// line of input.
#[cfg(feature = "reader-streaming")]
pub struct EventIter<'a> {
    input: &'a [u8],
    blocks: Blocks,
    open: OpenBlocks,
    queue: VecDeque<Event<'a>>,
    finished: bool,
}

#[cfg(feature = "reader-streaming")]
impl<'a> EventIter<'a> {
    pub(crate) fn new(input: &'a [u8]) -> Self {
        EventIter {
            input,
            blocks: Blocks::default(),
            open: OpenBlocks::default(),
            queue: VecDeque::new(),
            finished: false,
        }
    }
}

#[cfg(feature = "reader-streaming")]
impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        while self.queue.is_empty() && !self.finished {
            let window = Window {
                bytes: self.input,
                base: 0,
                is_last: true,
            };
            let queue = &mut self.queue;
            let mut sink = |event| queue.push_back(event);
            match self.blocks.next(window) {
                Some(unit) => self.open.unit(unit, &mut sink),
                None => {
                    self.open.close(&mut sink);
                    self.finished = true;
                }
            }
        }
        self.queue.pop_front()
    }
}

/// The blocks an event stream has started but not ended.
#[derive(Default)]
#[cfg_attr(
    not(any(feature = "reader-streaming", feature = "reader-batch")),
    allow(dead_code)
)]
pub(crate) struct OpenBlocks {
    /// Indentation of the open paragraph.
    paragraph: Option<usize>,
    in_table: bool,
    /// Indentation and orderedness of the open lists, each with an open item.
    lists: Vec<(usize, bool)>,
}

#[cfg_attr(
    not(any(feature = "reader-streaming", feature = "reader-batch")),
    allow(dead_code)
)]
impl OpenBlocks {
    pub fn unit<'a>(&mut self, unit: Unit<'a>, sink: &mut impl FnMut(Event<'a>)) {
        match unit.kind {
            UnitKind::Blank => self.close(sink),
            UnitKind::Header { name, value } => sink(Event::Header { name, value }),
            UnitKind::Heading { level, content } => {
                self.close(sink);
                sink(Event::StartHeading { level });
                inlines(&content, sink);
                sink(Event::EndHeading);
            }
            UnitKind::Rule => {
                self.close(sink);
                sink(Event::HorizontalRule);
            }
            UnitKind::Code { indent, content } => {
                self.close(sink);
                sink(Event::CodeBlock { indent, content });
            }
            UnitKind::Object {
                indent,
                object_type,
                params,
                content,
            } => {
                self.close(sink);
                sink(Event::Object {
                    indent,
                    object_type: Cow::Owned(object_type),
                    params: Cow::Owned(params),
                    content,
                });
            }
            UnitKind::TableStart {
                columns, header, ..
            } => {
                self.close(sink);
                self.in_table = true;
                sink(Event::StartTable { columns });
                sink(Event::StartTableRow);
                for cell in header {
                    sink(Event::StartTableCell);
                    plain_text(&cell.content, sink);
                    sink(Event::EndTableCell);
                }
                sink(Event::EndTableRow);
            }
            UnitKind::TableRow { cells } => {
                sink(Event::StartTableRow);
                for cell in cells {
                    sink(Event::StartTableCell);
                    inlines(&cell.content, sink);
                    sink(Event::EndTableCell);
                }
                sink(Event::EndTableRow);
            }
            UnitKind::Line { indent, content } => {
                if self.paragraph == Some(indent) {
                    sink(Event::LineBreak);
                } else {
                    self.close(sink);
                    self.paragraph = Some(indent);
                    sink(Event::StartParagraph { indent });
                }
                inlines(&content, sink);
            }
            UnitKind::Item {
                indent,
                marker,
                content,
            } => {
                if self.lists.is_empty() {
                    self.close(sink);
                }
                let ordered = marker.is_ordered();
                let placement = place_item(self.lists.iter().copied(), indent, ordered);
                self.close_lists(placement.close, sink);
                if placement.open {
                    let list_indent = if self.lists.is_empty() { indent } else { 0 };
                    self.lists.push((indent, ordered));
                    sink(Event::StartList {
                        ordered,
                        indent: list_indent,
                    });
                } else {
                    sink(Event::EndListItem);
                }
                sink(Event::StartListItem { marker });
                if content.len() > 0 {
                    sink(Event::StartParagraph { indent: 0 });
                    inlines(&content, sink);
                    sink(Event::EndParagraph);
                }
            }
        }
    }

    /// Ends all open blocks.
    pub fn close<'a>(&mut self, sink: &mut impl FnMut(Event<'a>)) {
        if self.paragraph.take().is_some() {
            sink(Event::EndParagraph);
        }
        if std::mem::take(&mut self.in_table) {
            sink(Event::EndTable);
        }
        self.close_lists(self.lists.len(), sink);
    }

    fn close_lists<'a>(&mut self, count: usize, sink: &mut impl FnMut(Event<'a>)) {
        for _ in 0..count {
            self.lists.pop();
            sink(Event::EndListItem);
            sink(Event::EndList);
        }
    }
}

#[cfg_attr(
    not(any(feature = "reader-streaming", feature = "reader-batch")),
    allow(dead_code)
)]
fn inlines<'a>(run: &Run<'a>, sink: &mut impl FnMut(Event<'a>)) {
    let mut scanner = Scanner::new(run.as_str());
    for line in run.lines() {
        if line.start > 0 {
            sink(Event::LineBreak);
        }
        inline_region(&mut scanner, run, &line, false, sink);
    }
}

#[cfg_attr(
    not(any(feature = "reader-streaming", feature = "reader-batch")),
    allow(dead_code)
)]
fn plain_text<'a>(run: &Run<'a>, sink: &mut impl FnMut(Event<'a>)) {
    for line in run.lines() {
        if line.start > 0 {
            sink(Event::LineBreak);
        }
        if !line.is_empty() {
            sink(Event::Text(run.slice(line)));
        }
    }
}

#[cfg_attr(
    not(any(feature = "reader-streaming", feature = "reader-batch")),
    allow(dead_code)
)]
fn inline_region<'a>(
    scanner: &mut Scanner<'_>,
    run: &Run<'a>,
    region: &Range<usize>,
    in_label: bool,
    sink: &mut impl FnMut(Event<'a>),
) {
    let mut pos = region.start;
    while let Some((range, construct)) = scanner.next(pos, region, in_label) {
        if pos < range.start {
            sink(Event::Text(run.slice(pos..range.start)));
        }
        pos = range.end;
        match construct {
            Construct::Styled(style, content) => {
                let (start, end) = match style {
                    Style::Bold => (Event::StartBold, Event::EndBold),
                    Style::Italic => (Event::StartItalic, Event::EndItalic),
                    Style::Underline => (Event::StartUnderline, Event::EndUnderline),
                    Style::Strikethrough => (Event::StartStrikethrough, Event::EndStrikethrough),
                    Style::Subscript => (Event::StartSubscript, Event::EndSubscript),
                    Style::Superscript => (Event::StartSuperscript, Event::EndSuperscript),
                };
                sink(start);
                inline_region(scanner, run, &content, in_label, sink);
                sink(end);
            }
            Construct::Code(content) => sink(Event::InlineCode(run.slice(content))),
            Construct::Link { url, label } => {
                sink(Event::StartLink {
                    url: run.slice(url),
                    autolink: false,
                });
                if let Some(label) = label {
                    inline_region(scanner, run, &label, true, sink);
                }
                sink(Event::EndLink);
            }
            Construct::Autolink => {
                sink(Event::StartLink {
                    url: run.slice(range),
                    autolink: true,
                });
                sink(Event::EndLink);
            }
            Construct::Image { url, options, alt } => sink(Event::InlineImage {
                url: run.slice(url),
                options: options.map(|range| run.slice(range)),
                alt: alt.map(|range| run.slice(range)),
            }),
            Construct::Anchor(name) => sink(Event::Anchor {
                name: run.slice(name),
            }),
            Construct::Tag(name) => sink(Event::Tag {
                name: run.slice(name),
            }),
        }
    }
    if pos < region.end {
        sink(Event::Text(run.slice(pos..region.end)));
    }
}
