//! Push readers for input that arrives in chunks.
//!
//! Both hold only the unfinished input: the paragraph being read or, in verbatim
//! and non-POD text and `=begin format` data, the current line or paragraph. On
//! top of that is one entry per open list or region.
//!
//! ```
//! use pod_fmt::{OwnedEvent, StreamingParser};
//!
//! let mut events = Vec::new();
//! let mut p = StreamingParser::new(|ev: OwnedEvent| events.push(ev));
//! p.feed(b"=head1 Hel");
//! p.feed(b"lo\n\nA paragraph.\n");
//! p.finish();
//! assert_eq!(events[1], OwnedEvent::Text("Hello".into()));
//! ```

use crate::ast::{Diagnostic, PodDoc};
use crate::events::{Event, EventSink, OwnedEvent};
use crate::parse::{Builder, Machine, Sink, Window};
pub use rescribe_format_api::Handler;

/// The block parser and the input it hasn't finished with.
struct Feeder {
    machine: Machine,
    buf: Vec<u8>,
    /// Input offset of `buf[0]`.
    base: usize,
}

impl Feeder {
    fn new() -> Self {
        Feeder {
            machine: Machine::new(),
            buf: Vec::new(),
            base: 0,
        }
    }

    fn feed<S: for<'a> Sink<'a>>(&mut self, chunk: &[u8], sink: &mut S) {
        self.buf.extend_from_slice(chunk);
        self.run(false, sink);
        let consumed = self.machine.consumed();
        self.buf.drain(..consumed - self.base);
        self.base = consumed;
    }

    fn run<S: for<'a> Sink<'a>>(&mut self, eof: bool, sink: &mut S) {
        let window = Window::new(&self.buf, self.base, eof);
        while self.machine.step(window, sink) {}
    }

    /// Returns the length of the input.
    fn finish<S: for<'a> Sink<'a>>(mut self, sink: &mut S) -> usize {
        self.run(true, sink);
        self.base + self.buf.len()
    }
}

/// Chunk-driven parser that builds the tree as input arrives.
pub struct BatchParser {
    feeder: Feeder,
    builder: Builder,
}

impl Default for BatchParser {
    fn default() -> Self {
        Self::new()
    }
}

impl BatchParser {
    pub fn new() -> Self {
        BatchParser {
            feeder: Feeder::new(),
            builder: Builder::new(),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, &mut self.builder);
    }

    pub fn finish(mut self) -> (PodDoc, Vec<Diagnostic>) {
        let len = self.feeder.finish(&mut self.builder);
        self.builder.finish(len)
    }
}

/// Chunk-driven parser that passes each event to a [`Handler`] as soon as it is
/// complete.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    feeder: Feeder,
    handler: H,
}

/// [`StreamingParser`] under the name used for closures.
pub type BatchSink<F> = StreamingParser<F>;

fn event_sink<H: Handler<OwnedEvent>>(handler: &mut H) -> EventSink<impl FnMut(Event<'_>)> {
    EventSink(|event: Event<'_>| handler.handle(event.into_owned()))
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            feeder: Feeder::new(),
            handler,
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, &mut event_sink(&mut self.handler));
    }

    /// End the input, delivering the remaining events.
    pub fn finish(mut self) {
        self.feeder.finish(&mut event_sink(&mut self.handler));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alloc_probe::{CURRENT_BYTES, PEAK_BYTES};
    use rescribe_format_api::Parse;

    const INPUTS: &[&str] = &[
        "=head1 Hello\n\nA paragraph.\n",
        "=head1 Two\nlines\n\nA\r\nparagraph.\r\rAnother.\r",
        "=over\n\n=item * Outer\n\n=over 2\n\n=item 1.\n\nInner\n\n=back\n\n=back\n",
        "=pod\n\n    line one\n\n    line two\n\nAfter.\n",
        "=begin html\n\n<p>raw</p>\n\n\n  <b>\n\n=cut\n\ncode();\n\n=pod\n\nx\n\n=end html\n",
        "=begin :x param\n\nB<a>\n\n=over\n\n=item t\n\n=end :x\n",
        "use strict;\n\n=encoding utf8\n\n=for html <br/>\n\n=head1 Hi\n\ntext\n\n=cut\n\ncode\n",
        "=pod\n\ncaf\u{e9} society\n\nAnother caf\u{e9} paragraph.\n",
        "=over\n\n=cut\n\ncode\n\n=item term\n",
        "=pod\n\n=back\n\n=item stray\n\nParagraph.\n\n=stuff x\n",
        "=pod\n\nB<bold> L<t B<x>|http://x/> C<< a > b >> E<lt> I<open\n",
    ];

    #[test]
    fn chunking_does_not_matter() {
        for input in INPUTS {
            let input = input.as_bytes();
            let (doc, diagnostics) = PodDoc::parse(input);
            #[cfg(feature = "reader-streaming")]
            let events: Vec<_> = crate::EventIter::new(input)
                .map(Event::into_owned)
                .collect();
            for size in [1, 2, 3, 7, 13, input.len()] {
                let mut batch = BatchParser::new();
                let mut streamed = Vec::new();
                let mut streaming = StreamingParser::new(|ev: OwnedEvent| streamed.push(ev));
                for chunk in input.chunks(size) {
                    batch.feed(chunk);
                    streaming.feed(chunk);
                }
                streaming.finish();
                assert_eq!(batch.finish(), (doc.clone(), diagnostics.clone()));
                #[cfg(feature = "reader-streaming")]
                assert_eq!(streamed, events, "chunks of {size}");
            }
        }
    }

    #[test]
    fn delivers_before_finish() {
        let mut count = 0;
        let mut p = StreamingParser::new(|_: OwnedEvent| count += 1);
        p.feed(b"=head1 Hello\n\nA paragraph");
        drop(p);
        assert_eq!(count, 3);
    }

    #[test]
    fn long_runs_are_not_held() {
        for (start, line) in [
            ("", "my $code = 1;\n"),
            ("=pod\n\n", "    verbatim\n"),
            ("=begin html\n\n", "<p>data</p>\n\n"),
        ] {
            let mut count = 0;
            let mut p = StreamingParser::new(|_: OwnedEvent| count += 1);
            p.feed(start.as_bytes());
            for _ in 0..100 {
                p.feed(line.as_bytes());
                assert!(p.feeder.buf.len() < 2 * line.len());
            }
            drop(p);
            assert!(count >= 99, "{start:?}: {count} events");
        }
    }

    #[test]
    fn peak_memory_is_independent_of_length() {
        fn peak(sections: usize) -> usize {
            let input: String = (0..sections)
                .map(|i| format!("=head1 Section {i}\n\nParagraph {i} with B<bold> text.\n\n"))
                .collect();
            PEAK_BYTES.with(|p| p.set(0));
            let before = CURRENT_BYTES.with(|c| c.get());
            let mut p = StreamingParser::new(|ev: OwnedEvent| {
                std::hint::black_box(ev);
            });
            for chunk in input.as_bytes().chunks(64) {
                p.feed(chunk);
            }
            p.finish();
            PEAK_BYTES.with(|p| p.get()).saturating_sub(before)
        }
        assert!(peak(2000) < 2 * peak(200).max(1));
    }
}
