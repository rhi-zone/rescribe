//! Textile reader and writer.
//!
//! [`TextileDoc`] implements the `rescribe-format-api` traits:
//!
//! | Trait | Here |
//! |---|---|
//! | `Parse` | [`parse::parse`]: the whole input to an AST with spans and diagnostics |
//! | `Events` | [`events::events`]: an iterator that parses as it is advanced, borrowing from the input |
//! | `StreamingParse` | [`StreamingParser`]: input in chunks, events to a handler, holding only the unfinished construct |
//! | `Emit` | [`emit::emit`] |
//! | `StreamingWrite` | [`writer::Writer`]: events to any `io::Write` as they come |
//!
//! The syntax is that of php-textile, plus `---` for a horizontal rule and
//! RedCloth's `- term := description` lists. Typographic replacements (`--`,
//! `(c)`, quotation marks) are the renderer's business and stay as written.
//!
//! The `rescribe` feature, off by default, translates the AST to and from
//! rescribe's `Document`.

pub mod ast;
pub mod batch;
pub mod emit;
pub mod events;
mod inline;
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
mod sink;
mod syntax;
pub mod writer;

pub use ast::{
    Align, Block, BlockAttrs, DefinitionItem, DefinitionStyle, Diagnostic, Inline, ListItem,
    PhraseKind, RowGroup, RowGroupKind, Severity, Span, TableCaption, TableCell, TableRow,
    TextileDoc, VAlign,
};
pub use batch::{BatchParser, BatchSink, Handler, StreamingParser};
pub use events::{EventIter, TextileEvent};

impl rescribe_format_api::Parse for TextileDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse_bytes(input)
    }
}

impl rescribe_format_api::Emit for TextileDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self).into_bytes()
    }
}

impl rescribe_format_api::Events for TextileDoc {
    type Event<'a> = TextileEvent<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        events::events_bytes(input)
    }
}

impl rescribe_format_api::StreamingParse for TextileDoc {
    type Event = TextileEvent<'static>;
    type Parser<H: Handler<TextileEvent<'static>>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<TextileEvent<'static>>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

impl rescribe_format_api::StreamingWrite for TextileDoc {
    type Writer<W: std::io::Write> = writer::Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> writer::Writer<W> {
        writer::Writer::new(sink)
    }
}

/// Counts allocated bytes per thread, so tests running at the same time don't
/// disturb each other's measurements.
#[cfg(test)]
pub(crate) mod alloc_probe {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    struct TrackingAlloc;

    thread_local! {
        static CURRENT_BYTES: Cell<usize> = const { Cell::new(0) };
        static PEAK_BYTES: Cell<usize> = const { Cell::new(0) };
    }

    unsafe impl GlobalAlloc for TrackingAlloc {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let current = CURRENT_BYTES.get() + layout.size();
            CURRENT_BYTES.set(current);
            PEAK_BYTES.set(PEAK_BYTES.get().max(current));
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            CURRENT_BYTES.set(CURRENT_BYTES.get().saturating_sub(layout.size()));
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static GLOBAL: TrackingAlloc = TrackingAlloc;

    /// Start measuring; returns the baseline for [`peak_since_reset`].
    pub(crate) fn reset_peak() -> usize {
        let current = CURRENT_BYTES.get();
        PEAK_BYTES.set(current);
        current
    }

    pub(crate) fn peak_since_reset(baseline: usize) -> usize {
        PEAK_BYTES.get().saturating_sub(baseline)
    }
}
