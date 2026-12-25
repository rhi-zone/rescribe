//! Pull-based event reader.

#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
use crate::lex::Text;
#[cfg(feature = "reader-streaming")]
use crate::scan::Scanner;
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
use crate::scan::Sink;
use std::borrow::Cow;
#[cfg(feature = "reader-streaming")]
use std::collections::VecDeque;

/// A native format document as a flat sequence of events.
///
/// Every `Key` is followed by one value: a scalar, or everything from
/// `StartList` or `StartMap` to its end. A node's properties come before its
/// children.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    StartDocument { bom: bool },
    EndDocument,
    StartMetadata,
    EndMetadata,
    StartResources,
    EndResources,
    StartResource,
    EndResource,
    StartNode { kind: Cow<'a, str> },
    EndNode,
    Key(Cow<'a, str>),
    String(Cow<'a, str>),
    Int(i64),
    Float(f64),
    Bool(bool),
    StartList,
    EndList,
    StartMap,
    EndMap,
}

pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        fn own(text: Cow<'_, str>) -> Cow<'static, str> {
            Cow::Owned(text.into_owned())
        }
        match self {
            Event::StartNode { kind } => Event::StartNode { kind: own(kind) },
            Event::Key(key) => Event::Key(own(key)),
            Event::String(value) => Event::String(own(value)),
            Event::StartDocument { bom } => Event::StartDocument { bom },
            Event::EndDocument => Event::EndDocument,
            Event::StartMetadata => Event::StartMetadata,
            Event::EndMetadata => Event::EndMetadata,
            Event::StartResources => Event::StartResources,
            Event::EndResources => Event::EndResources,
            Event::StartResource => Event::StartResource,
            Event::EndResource => Event::EndResource,
            Event::EndNode => Event::EndNode,
            Event::Int(value) => Event::Int(value),
            Event::Float(value) => Event::Float(value),
            Event::Bool(value) => Event::Bool(value),
            Event::StartList => Event::StartList,
            Event::EndList => Event::EndList,
            Event::StartMap => Event::StartMap,
            Event::EndMap => Event::EndMap,
        }
    }
}

/// Turns constructs into events and passes them on.
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
pub(crate) struct EventSink<'a, F> {
    pub buf: &'a [u8],
    pub deliver: F,
}

#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
impl<'a, F: FnMut(Event<'a>)> Sink for EventSink<'a, F> {
    fn start_document(&mut self, bom: bool) {
        (self.deliver)(Event::StartDocument { bom });
    }

    fn end_document(&mut self) {
        (self.deliver)(Event::EndDocument);
    }

    fn start_metadata(&mut self, _start: usize) {
        (self.deliver)(Event::StartMetadata);
    }

    fn end_metadata(&mut self, _end: usize) {
        (self.deliver)(Event::EndMetadata);
    }

    fn start_resources(&mut self, _start: usize) {
        (self.deliver)(Event::StartResources);
    }

    fn end_resources(&mut self, _end: usize) {
        (self.deliver)(Event::EndResources);
    }

    fn start_resource(&mut self, _start: usize) {
        (self.deliver)(Event::StartResource);
    }

    fn end_resource(&mut self, _end: usize) {
        (self.deliver)(Event::EndResource);
    }

    fn start_node(&mut self, kind: Text, _start: usize) {
        (self.deliver)(Event::StartNode {
            kind: kind.decode(self.buf),
        });
    }

    fn end_node(&mut self, _end: usize) {
        (self.deliver)(Event::EndNode);
    }

    fn key(&mut self, key: Text, _start: usize) {
        (self.deliver)(Event::Key(key.decode(self.buf)));
    }

    fn string(&mut self, value: Text, _end: usize) {
        (self.deliver)(Event::String(value.decode(self.buf)));
    }

    fn int(&mut self, value: i64, _end: usize) {
        (self.deliver)(Event::Int(value));
    }

    fn float(&mut self, value: f64, _end: usize) {
        (self.deliver)(Event::Float(value));
    }

    fn bool(&mut self, value: bool, _end: usize) {
        (self.deliver)(Event::Bool(value));
    }

    fn start_list(&mut self) {
        (self.deliver)(Event::StartList);
    }

    fn end_list(&mut self, _end: usize) {
        (self.deliver)(Event::EndList);
    }

    fn start_map(&mut self) {
        (self.deliver)(Event::StartMap);
    }

    fn end_map(&mut self, _end: usize) {
        (self.deliver)(Event::EndMap);
    }
}

/// Iterator over the events of an in-memory document. Memory use is
/// proportional to nesting depth.
#[cfg(feature = "reader-streaming")]
pub struct EventIter<'a> {
    input: &'a [u8],
    scanner: Scanner,
    /// One token can end one construct and begin others.
    queue: VecDeque<Event<'a>>,
}

#[cfg(feature = "reader-streaming")]
impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        while self.queue.is_empty() {
            let queue = &mut self.queue;
            let mut sink = EventSink {
                buf: self.input,
                deliver: |event| queue.push_back(event),
            };
            if !self.scanner.advance(self.input, true, &mut sink) {
                break;
            }
        }
        self.queue.pop_front()
    }
}

#[cfg(feature = "reader-streaming")]
impl std::iter::FusedIterator for EventIter<'_> {}

/// Iterate over the events of a native format document. Malformed input gives
/// the same constructs as in [`parse()`](crate::parse()), which also reports it.
#[cfg(feature = "reader-streaming")]
pub fn events<I: AsRef<[u8]> + ?Sized>(input: &I) -> EventIter<'_> {
    EventIter {
        input: input.as_ref(),
        scanner: Scanner::new(),
        queue: VecDeque::new(),
    }
}
