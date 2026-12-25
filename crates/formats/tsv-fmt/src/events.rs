//! Pull-based event reader.

use crate::ast::LineEnding;
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
use crate::scan::{Scanner, Sink};
use std::borrow::Cow;

/// A TSV document as a flat sequence of events.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    StartDocument { bom: bool },
    StartRow,
    Cell { value: Cow<'a, str> },
    EndRow { line_ending: LineEnding },
    EndDocument,
}

pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        match self {
            Event::StartDocument { bom } => Event::StartDocument { bom },
            Event::StartRow => Event::StartRow,
            Event::Cell { value } => Event::Cell {
                value: Cow::Owned(value.into_owned()),
            },
            Event::EndRow { line_ending } => Event::EndRow { line_ending },
            Event::EndDocument => Event::EndDocument,
        }
    }
}

#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
struct Slot<'a> {
    buf: &'a [u8],
    event: Option<Event<'a>>,
}

#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
impl Sink for Slot<'_> {
    fn start_document(&mut self, bom: bool) {
        self.event = Some(Event::StartDocument { bom });
    }

    fn start_row(&mut self, _start: usize) {
        self.event = Some(Event::StartRow);
    }

    fn field(&mut self, start: usize, end: usize) {
        self.event = Some(Event::Cell {
            value: String::from_utf8_lossy(&self.buf[start..end]),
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
pub(crate) fn next_event<'a>(scanner: &mut Scanner, buf: &'a [u8], eof: bool) -> Option<Event<'a>> {
    let mut slot = Slot { buf, event: None };
    scanner.advance(buf, eof, &mut slot);
    slot.event
}

/// Iterator over the events of an in-memory document, in constant memory.
#[cfg(feature = "reader-streaming")]
pub struct EventIter<'a> {
    input: &'a [u8],
    scanner: Scanner,
}

#[cfg(feature = "reader-streaming")]
impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        next_event(&mut self.scanner, self.input, true)
    }
}

#[cfg(feature = "reader-streaming")]
impl std::iter::FusedIterator for EventIter<'_> {}

/// Iterate over the events of a TSV document.
#[cfg(feature = "reader-streaming")]
pub fn events<I: AsRef<[u8]> + ?Sized>(input: &I) -> EventIter<'_> {
    EventIter {
        input: input.as_ref(),
        scanner: Scanner::new(),
    }
}
