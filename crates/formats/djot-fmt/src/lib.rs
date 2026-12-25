//! Djot parser and writer.
//!
//! The syntax is that of the [Djot syntax reference][spec]. Where that leaves
//! something open, the crate follows [djot.js], except that:
//!
//! - Only a blank line or a line with another number of `#` ends a heading.
//!   In djot.js any block does, but the reference names only the blank line.
//! - Cells of a table's separator line can be padded, as in `| --- |`. Tables
//!   are commonly written that way, and pandoc reads them so.
//! - A second caption is a paragraph. In djot.js it replaces the first, which
//!   loses text.
//! - `{%` and `%}` on lines of their own, with unindented text between them,
//!   are a comment. In djot.js they are text, but the reference lets comments
//!   in a paragraph span lines.
//! - Letters that are no well-formed roman numeral, as in `mild.`, are not a
//!   list marker. In djot.js that is 1449.
//!
//! In these cases djot.js departs from the reference, which the crate follows:
//! an unindented line ends a caption, link text can contain brackets, a
//! footnote reference can start a superscript, blanks can follow a reference
//! definition, and a caption without a table is text.
//!
//! [`DjotDoc`] implements the five traits of `rescribe-format-api`:
//!
//! ```no_run
//! use djot_fmt::{DjotDoc, Emit, Events, OwnedEvent, Parse, StreamingParse, StreamingWrite};
//!
//! let input = b"# Hello\n\nA _paragraph_.\n";
//!
//! // Whole documents
//! let (doc, diagnostics) = DjotDoc::parse(input);
//! let bytes = doc.emit();
//!
//! // Events, parsed as they are asked for
//! let mut writer = DjotDoc::writer(Vec::new());
//! for event in DjotDoc::events(input) {
//!     writer.write_event(event);
//! }
//! let bytes = writer.finish();
//!
//! // Input in chunks
//! let mut parser = DjotDoc::streaming_parser(|event: OwnedEvent| println!("{event:?}"));
//! parser.feed(input);
//! parser.finish();
//! ```
//!
//! The AST records which of several equivalent spellings the source used, so
//! that parsing what was written gives the same AST, apart from spans.
//!
//! Spans are byte ranges of the input and include an element's delimiters and
//! attributes. Containers nested more than 256 deep, counting a list and its
//! item separately, are read as text and reported.
//!
//! Invalid UTF-8 is replaced with U+FFFD. The `rescribe` feature adds
//! conversion to and from rescribe's document model.
//!
//! [spec]: https://htmlpreview.github.io/?https://github.com/jgm/djot/blob/master/doc/syntax.html
//! [djot.js]: https://github.com/jgm/djot.js

mod ast;
mod attr;
pub mod batch;
mod block;
mod emit;
mod events;
mod inline;
mod parse;
mod refs;
#[cfg(feature = "rescribe")]
pub mod rescribe;
mod sink;
pub mod writer;

pub use ast::{
    Alignment, Attr, Block, BulletStyle, DefItem, Diagnostic, DjotDoc, Fence, FenceMarker,
    FootnoteDef, Inline, LinkDef, LinkTarget, ListItem, ListKind, OrderedDelimiter, OrderedStyle,
    QuoteKind, Severity, SmartPunct, Span, TableCell, TableRow, ThematicMarker,
};
pub use batch::{BatchParser, BatchSink, StreamingParser};
pub use events::{Event, EventIter, EventOwned, OwnedEvent};
pub use parse::parse_str;
pub use refs::References;
pub use rescribe_format_api::{Emit, Events, Handler, Parse, StreamingParse, StreamingWrite};
pub use writer::Writer;

/// Iterate over the events of a document given as text.
pub fn events_str(input: &str) -> EventIter<'_> {
    EventIter::new(input.into())
}

impl Parse for DjotDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

impl Emit for DjotDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

impl Events for DjotDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::new(String::from_utf8_lossy(input))
    }
}

impl StreamingParse for DjotDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

impl StreamingWrite for DjotDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}
