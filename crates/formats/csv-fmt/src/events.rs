//! Pull-based event reader.

use crate::ast::{Delimiter, LineEnding};
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
use crate::scan::{RawField, Scanner, Sink};
use std::borrow::Cow;

/// A CSV document as a flat sequence of events.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    StartDocument {
        delimiter: Delimiter,
        bom: bool,
    },
    /// Followed directly by `EndRow` for a blank line.
    StartRow,
    Cell {
        value: Cow<'a, str>,
        quoted: bool,
    },
    EndRow {
        line_ending: LineEnding,
    },
    EndDocument,
}

pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        match self {
            Event::StartDocument { delimiter, bom } => Event::StartDocument { delimiter, bom },
            Event::StartRow => Event::StartRow,
            Event::Cell { value, quoted } => Event::Cell {
                value: Cow::Owned(value.into_owned()),
                quoted,
            },
            Event::EndRow { line_ending } => Event::EndRow { line_ending },
            Event::EndDocument => Event::EndDocument,
        }
    }
}

#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
struct Slot<'a> {
    buf: &'a [u8],
    delimiter: Delimiter,
    event: Option<Event<'a>>,
}

#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
impl Sink for Slot<'_> {
    fn start_document(&mut self, bom: bool) {
        self.event = Some(Event::StartDocument {
            delimiter: self.delimiter,
            bom,
        });
    }

    fn start_row(&mut self, _start: usize) {
        self.event = Some(Event::StartRow);
    }

    fn field(&mut self, raw: RawField) {
        let field = raw.decode(self.buf);
        self.event = Some(Event::Cell {
            value: field.value,
            quoted: field.quoted,
        });
    }

    fn end_row(&mut self, line_ending: LineEnding, _end: usize) {
        self.event = Some(Event::EndRow { line_ending });
    }

    fn end_document(&mut self) {
        self.event = Some(Event::EndDocument);
    }
}

/// `None` if more input is needed (`!eof`) or the document has ended.
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
pub(crate) fn next_event<'a>(
    scanner: &mut Scanner,
    buf: &'a [u8],
    eof: bool,
    delimiter: Delimiter,
) -> Option<Event<'a>> {
    let mut slot = Slot {
        buf,
        delimiter,
        event: None,
    };
    scanner.advance(buf, eof, &mut slot);
    slot.event
}

/// Iterator over the events of an in-memory document. Memory use is constant
/// apart from cells that need decoding.
#[cfg(feature = "reader-streaming")]
pub struct EventIter<'a> {
    input: &'a [u8],
    delimiter: Delimiter,
    scanner: Scanner,
}

#[cfg(feature = "reader-streaming")]
impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        next_event(&mut self.scanner, self.input, true, self.delimiter)
    }
}

#[cfg(feature = "reader-streaming")]
impl std::iter::FusedIterator for EventIter<'_> {}

/// Iterate over the events of comma-separated input.
#[cfg(feature = "reader-streaming")]
pub fn events<I: AsRef<[u8]> + ?Sized>(input: &I) -> EventIter<'_> {
    events_with_delimiter(input, Delimiter::COMMA)
}

/// Like [`events`], for input using another delimiter.
#[cfg(feature = "reader-streaming")]
pub fn events_with_delimiter<I: AsRef<[u8]> + ?Sized>(
    input: &I,
    delimiter: Delimiter,
) -> EventIter<'_> {
    EventIter {
        input: input.as_ref(),
        delimiter,
        scanner: Scanner::new(delimiter),
    }
}
