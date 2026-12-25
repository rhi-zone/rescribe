//! Jira wiki markup (Atlassian's "text formatting notation") reader and writer.
//!
//! ```
//! use jira_fmt::{Emit, Events, JiraDoc, Parse, StreamingParse, StreamingWrite};
//!
//! let input = b"h1. Title\n\nSome *bold* text.\n";
//!
//! // Tree.
//! let (doc, diagnostics) = JiraDoc::parse(input);
//! assert!(diagnostics.is_empty());
//! assert_eq!(doc.emit(), input);
//!
//! // Events, parsed on demand and written one by one.
//! let mut writer = JiraDoc::writer(Vec::new());
//! for event in JiraDoc::events(input) {
//!     writer.write_event(event);
//! }
//! assert_eq!(writer.finish(), input);
//!
//! // Events of input that arrives in chunks.
//! let mut parser = JiraDoc::streaming_parser(|event| println!("{event:?}"));
//! parser.feed(b"h1. Ti");
//! parser.feed(b"tle\n");
//! parser.finish();
//! ```
//!
//! # Limits
//!
//! - Containers nested more than 200 deep and inline markup nested more than 100 deep are kept
//!   as text, with a diagnostic. A parsed tree is therefore safe to recurse over.
//! - `{color}` is modeled within one paragraph. Tags around several blocks are kept verbatim
//!   ([`Inline::Macro`]), with a diagnostic.
//! - Macros other than `code`, `noformat`, `quote`, `panel`, `color` and `anchor` aren't
//!   modeled: their tags are kept verbatim ([`Inline::Macro`]) and what is between them is read
//!   as usual. `{html}` is kept with its body, which isn't wiki markup, if it is closed.
//!
//! # Choices where implementations differ
//!
//! Jira's renderer isn't public. Where the notation help is silent, this crate follows
//! Atlassian's own parser, `@atlaskit/editor-wikimarkup-transformer`, whose comments quote some
//! of the renderer's rules:
//!
//! - Only ``- # * _ + ? ^ ~ | % { } [ ] ( ) ! @`` can be escaped with a backslash.
//! - `\\` isn't a line break if another backslash follows before the next space, so that
//!   `\\server\share` is text.
//! - Nothing in `{{monospaced}}` text is markup except escapes and character references.
//! - `--` and `---` at the start of a line are dashes unless a list is open.
//! - A block macro without a closing tag is the exception. It isn't ignored, but goes on:
//!   `{quote}` and `{panel}` to the end of their container, `{code}` and `{noformat}` to the end
//!   of the input.
//!
//! # What the writer normalizes
//!
//! Emitting and parsing again gives an equal tree, but not always the same bytes: the braced
//! form of phrase delimiters (`{*}`) is used only where the plain one wouldn't work, escapes
//! only where needed, a code block's language and a panel's title come first among the
//! parameters, and insignificant blank lines and spaces are regular.
//!
//! The `rescribe` feature adds [`rescribe`], a translation to and from rescribe's `Document`.

// The parser core is shared, so what only one API needs is unused without that API.
#![cfg_attr(
    not(all(feature = "read", feature = "write")),
    allow(dead_code, unused_imports)
)]

pub mod ast;
pub mod batch;
mod block;
#[cfg(feature = "writer-builder")]
pub mod emit;
mod entities;
pub mod events;
mod inline;
#[cfg(feature = "reader-ast")]
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
mod sink;
mod syntax;
#[cfg(feature = "writer-streaming")]
pub mod writer;

pub use ast::{
    Block, Diagnostic, Inline, JiraDoc, LinkForm, ListItem, ListMarker, Param, Severity, Span,
    TableCell, TableRow, collect_inline_text,
};
#[cfg(all(feature = "reader-batch", feature = "reader-ast"))]
pub use batch::BatchParser;
#[cfg(feature = "reader-batch")]
pub use batch::{BatchSink, Handler, StreamingParser};
pub use entities::decode_entity;
pub use events::{Event, OwnedEvent};
#[cfg(feature = "reader-streaming")]
pub use events::{EventIter, events_str};
#[cfg(feature = "reader-ast")]
pub use parse::parse_str;
pub use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};
pub use syntax::{
    emoticon_symbol, format_image_attributes, format_params, is_link_target,
    parse_image_attributes, parse_params, verbatim_tag,
};
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl Parse for JiraDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

#[cfg(feature = "writer-builder")]
impl Emit for JiraDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

#[cfg(feature = "reader-streaming")]
impl Events for JiraDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::from_bytes(input)
    }
}

#[cfg(feature = "reader-batch")]
impl StreamingParse for JiraDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl StreamingWrite for JiraDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}
