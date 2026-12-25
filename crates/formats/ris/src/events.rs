//! Pull-based event reader.

use crate::ast::LineEnding;
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
use crate::scan::{RawField, Scanner, Sink, decode};
use std::borrow::Cow;

/// A RIS document as a flat sequence of events.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    StartDocument {
        bom: bool,
        line_ending: LineEnding,
    },
    /// A non-blank line outside any entry.
    Stray(Cow<'a, str>),
    StartEntry {
        entry_type: Cow<'a, str>,
    },
    /// See [`crate::RisField`].
    Field {
        tag: Cow<'a, str>,
        value: Cow<'a, str>,
    },
    EndEntry,
    EndDocument,
}

pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        fn own(text: Cow<'_, str>) -> Cow<'static, str> {
            Cow::Owned(text.into_owned())
        }
        match self {
            Event::StartDocument { bom, line_ending } => Event::StartDocument { bom, line_ending },
            Event::Stray(text) => Event::Stray(own(text)),
            Event::StartEntry { entry_type } => Event::StartEntry {
                entry_type: own(entry_type),
            },
            Event::Field { tag, value } => Event::Field {
                tag: own(tag),
                value: own(value),
            },
            Event::EndEntry => Event::EndEntry,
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
    fn start_document(&mut self, bom: bool, line_ending: LineEnding) {
        self.event = Some(Event::StartDocument { bom, line_ending });
    }

    fn stray(&mut self, start: usize, end: usize) {
        self.event = Some(Event::Stray(decode(&self.buf[start..end])));
    }

    fn start_entry(&mut self, _start: usize, type_start: usize, end: usize) {
        self.event = Some(Event::StartEntry {
            entry_type: decode(&self.buf[type_start..end]),
        });
    }

    fn field(&mut self, raw: RawField) {
        self.event = Some(Event::Field {
            tag: match raw.tag {
                Some(_) => decode(&self.buf[raw.start..raw.start + 2]),
                None => Cow::Borrowed(""),
            },
            value: decode(&self.buf[raw.value_start..raw.end]),
        });
    }

    fn end_entry(&mut self, _end: Option<usize>) {
        self.event = Some(Event::EndEntry);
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

/// Iterator over the events of an in-memory document.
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

/// Iterate over the events of a RIS document.
#[cfg(feature = "reader-streaming")]
pub fn events<I: AsRef<[u8]> + ?Sized>(input: &I) -> EventIter<'_> {
    EventIter {
        input: input.as_ref(),
        scanner: Scanner::new(),
    }
}
