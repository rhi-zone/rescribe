//! BBCode parser, AST, and writer.
//!
//! - [`parse`], [`emit`]: string to [`BbcodeDoc`] and back
//! - [`events`]: pull iterator of [`Event`]s, without building a tree
//! - [`StreamingParser`], [`BatchParser`], [`BatchSink`]: input in chunks
//! - [`Writer`]: events to any [`std::io::Write`]
//!
//! The `rescribe` feature (off by default) adds `crate::rescribe`, which
//! translates to and from rescribe's `Document`.
//!
//! # Dialect
//!
//! BBCode has no specification. This crate reads the tags of phpBB 3 and
//! vBulletin 3–5 plus a few that most other boards have. Where the references
//! disagree, it does what phpBB's parser
//! ([s9e/TextFormatter](https://github.com/s9e/TextFormatter)) does, except
//! where noted below.
//!
//! | Tags | Meaning |
//! |---|---|
//! | `b` `i` `u` `s` (`strike`) `sub` `sup` | formatting |
//! | `color=` `size=` `font=` | formatting; the value is required and not interpreted |
//! | `url` `url=` `email` `email=` | links; without a value the content is the target |
//! | `img` `img=WxH` `img width= height= alt= title=` `img src=` | images |
//! | `icode` (`inlinecode`), `noparse` (`nobbc`, `plain`) | verbatim inlines |
//! | `code` `code=` (`php`, `html`) `pre` | verbatim blocks |
//! | `quote` `quote=` `list` `list=` `*` `h1`–`h6` (`h=N`) `hr` | blocks |
//! | `table` `tr` `td` `th` | tables, with vBulletin's optional `="options"` |
//! | `center` `left` `right` `indent` `spoiler` `spoiler=` | blocks |
//! | `youtube` `video` `media` | [`Inline::Media`] |
//! | `highlight` `thread` `post` `attach` `attachment` `flash` | [`Inline::Span`] |
//!
//! Tag names ignore case. An alias (in parentheses) is recorded in
//! [`Tag::alias`].
//!
//! **Arguments.** Any start tag can have a value and attributes, separated by
//! whitespace, line ends included: `[tag=value name=value name]`. They are all
//! kept in [`Tag`], quotes included, whether they mean something or not. The value is the same
//! as the attribute `url`, `email`, `color`, `size`, `font`, `lang` (`code`),
//! `type` (`list`), `author` (`quote`) or `title` (`spoiler`). A value may be
//! in single or double quotes, with backslash escapes. Otherwise it runs to
//! the `]`, to a line end, or to spaces before the next `name=`. Two limits
//! are this crate's own: an unquoted value can't contain `[`, so that an
//! unfinished tag doesn't swallow the next one, and a start tag is at most
//! 8 KiB long, so that chunked parsing doesn't have to hold the input after an
//! unmatched quote.
//!
//! `[tag /]` is the same as a start tag and an end tag.
//!
//! **Content of `img`, `url`, `email` and media tags** without a target in the
//! tag is not parsed: it runs to the end tag and may contain other tags.
//! Whitespace around it is dropped. Except for that whitespace, the end tag
//! must be on the same line, so that an unclosed tag doesn't hold up chunked
//! parsing. `[img=…]` is a size if it looks like one, and the source if it
//! contains `://` or starts with `/`; anything else is kept and ignored.
//!
//! **Lines.** A line end is a line break. An empty line starts a new
//! paragraph; more of them are [`Block::BlankLines`]. One or two line ends
//! next to a block tag mean nothing. Spaces and tabs are part of the text,
//! except on a line with nothing but block tags and between two empty lines.
//! In a heading, every line end is a line break.
//!
//! **Formatting across blocks.** A formatting tag may span paragraphs, quotes
//! and list items, and may start in one block and end in another. Each
//! paragraph it reaches gets a node for it. Only the outermost 20, with at most
//! 1 KiB of arguments, reach the next paragraph; this keeps the output linear in
//! the size of the input. In misnested tags such as
//! `[b]1[i]2[/b]3[/i]` the inner one is ended and started again.
//!
//! **Unclosed tags.** Blocks end with their parent. Formatting and verbatim
//! tags run to the end of the input.
//!
//! **Not markup**, and kept as text: unknown tags; end tags without a start
//! tag; malformed start tags; `*` outside a list, `tr` and `td` outside a
//! table; block tags in a heading; `url` and `email` in a link; anything
//! nested more than 100 deep.
//!
//! **Missing parents.** Content directly in a list or table gets an item, or a
//! row and cell.
//!
//! **Formatting without text.** `[b][/b]` gives an empty node. A formatting tag
//! around nothing but a rule, a code block or an empty block is dropped.
//!
//! [`parse`] reports all of this as a [`Diagnostic`], except line ends next to
//! block tags and arguments without a meaning.
//!
//! # Writing
//!
//! BBCode has no escape character. Text that would be read as a tag is written
//! in `[noparse]`. Verbatim content that contains its own end tag is written
//! with an alias of the tag; if it contains the end tags of all aliases too, it
//! can't be expressed.

#![deny(unsafe_code)]

pub mod ast;
#[cfg(feature = "reader-batch")]
pub mod batch;
#[cfg(feature = "writer-builder")]
mod emit;
pub mod events;
#[cfg(any(feature = "reader-ast", feature = "reader-batch"))]
mod machine;
#[cfg(any(feature = "reader-ast", feature = "reader-batch"))]
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
// Parts of it serve only the readers or only the writers.
#[cfg_attr(
    not(all(feature = "reader-batch", feature = "writer-builder")),
    allow(dead_code)
)]
mod syntax;
#[cfg(feature = "writer-streaming")]
pub mod writer;

pub use ast::{
    AlignKind, Attribute, BbcodeDoc, Block, Diagnostic, Inline, ListItem, Quotes, Severity, Span,
    TableCell, TableRow, Tag, Value,
};
#[cfg(feature = "reader-batch")]
pub use batch::{BatchParser, BatchSink, StreamingParser};
#[cfg(feature = "reader-streaming")]
pub use events::EventIter;
pub use events::{Event, OwnedEvent};
pub use rescribe_format_api::{Emit, Events, Handler, Parse, StreamingParse, StreamingWrite};
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

/// Parse a BBCode string into a [`BbcodeDoc`]. Always succeeds; malformed
/// markup is reported in the diagnostics.
///
/// For bytes, use [`Parse::parse`].
#[cfg(feature = "reader-ast")]
pub fn parse(input: &str) -> (BbcodeDoc, Vec<Diagnostic>) {
    parse::parse_str(input)
}

/// Write a [`BbcodeDoc`] as a BBCode string.
#[cfg(feature = "writer-builder")]
pub fn emit(doc: &BbcodeDoc) -> String {
    emit::emit(doc)
}

/// Iterate over the events of a BBCode string.
///
/// For bytes, use [`Events::events`].
#[cfg(feature = "reader-streaming")]
pub fn events(input: &str) -> EventIter<'_> {
    events::events_str(input)
}

#[cfg(feature = "reader-ast")]
impl Parse for BbcodeDoc {
    /// Invalid UTF-8 is replaced with U+FFFD. Spans refer to `input` as given.
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

#[cfg(feature = "writer-builder")]
impl Emit for BbcodeDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self).into_bytes()
    }
}

#[cfg(feature = "reader-streaming")]
impl Events for BbcodeDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        events::events(input)
    }
}

#[cfg(feature = "reader-batch")]
impl StreamingParse for BbcodeDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl StreamingWrite for BbcodeDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}
