//! Typst markup parser, AST, and emitter, built on `typst-syntax`.
//!
//! [`TypstDoc`] implements the traits of `rescribe-format-api`:
//!
//! - `Parse`: the whole input into an AST.
//! - `Events`: a pull iterator over the constructs of the input. It visits
//!   the syntax tree lazily and builds no AST.
//! - `StreamingParse`: chunked input, callback per event. See [`batch`] for
//!   why it holds all of its input.
//! - `Emit`: AST to markup.
//! - `StreamingWrite`: events to markup, written as they arrive.
//!
//! [`parse_str`] and [`events_str`] take `&str`.
//!
//! This is a syntactic reader: it doesn't evaluate code. The optional `eval`
//! feature runs the Typst compiler for that.
//!
//! The optional `rescribe` feature adds translation to and from rescribe's
//! `Document`.
//!
//! Each API has its own feature, all on by default: `reader-ast`,
//! `reader-streaming`, `reader-batch`, `writer-builder` and
//! `writer-streaming`.
//!
//! # Upstream limits
//!
//! These come from `typst-syntax` 0.14 and can't be avoided on top of it:
//!
//! - Its parser recurses, so deep nesting would overflow the stack. Input is
//!   parsed up to where it is nested more than [`MAX_NESTING`] levels deep; the
//!   rest is read as text, with a diagnostic. The same happens at more than
//!   that many operators or opening brackets in a row without any space, comma
//!   or semicolon.
//! - It parses a complete `&str` into a tree, so every reader holds the whole
//!   input's syntax tree, and `events()` allocates it before the first event.
//! - It finds the column of each list marker by scanning back to the start of
//!   the line, so parsing takes time quadratic in the length of a line with
//!   many nested markers (`- - - - ..`, `+ + + + ..`, `/ / / / ..`).

pub mod ast;
#[cfg(feature = "reader-batch")]
pub mod batch;
#[cfg(feature = "reader-ast")]
mod build;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch"
))]
mod depth;
#[cfg(feature = "writer-builder")]
pub mod emit;
pub mod events;
#[cfg(feature = "reader-ast")]
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
mod sink;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch"
))]
mod syntax;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch"
))]
mod walk;
#[cfg(feature = "writer-streaming")]
pub mod writer;

pub use ast::{
    Block, BlockKind, Comment, DefinitionItem, Diagnostic, Figure, Image, Inline, InlineKind,
    LinkForm, ListItem, RowKind, Severity, Span, Table, TableCell, TableRow, TypstDoc,
};
#[cfg(all(feature = "reader-batch", feature = "reader-ast"))]
pub use batch::BatchParser;
#[cfg(feature = "reader-batch")]
pub use batch::{Handler, StreamingParser};
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch"
))]
pub use depth::MAX_NESTING;
pub use events::Event;
#[cfg(feature = "reader-ast")]
pub use events::collect_doc;
pub use events::events_from_doc;
#[cfg(feature = "reader-streaming")]
pub use events::{EventIter, events_str};
#[cfg(feature = "reader-ast")]
pub use parse::parse_str;
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl rescribe_format_api::Parse for TypstDoc {
    /// Invalid UTF-8 is read as U+FFFD, with a diagnostic.
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse_bytes(input)
    }
}

#[cfg(feature = "writer-builder")]
impl rescribe_format_api::Emit for TypstDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

#[cfg(feature = "reader-streaming")]
impl rescribe_format_api::Events for TypstDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::new(walk::Walker::from_bytes(input))
    }
}

#[cfg(feature = "reader-batch")]
impl rescribe_format_api::StreamingParse for TypstDoc {
    type Event = Event<'static>;
    type Parser<H: Handler<Event<'static>>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<Event<'static>>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl rescribe_format_api::StreamingWrite for TypstDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}

#[cfg(all(test, feature = "reader-ast", feature = "reader-streaming"))]
mod tests {
    use super::*;
    use rescribe_format_api::{Events, Parse};

    const SAMPLE: &str = "= Title\n\nHello *bold* and _em_ world.\n\n- one\n  - nested\n- two\n";

    #[test]
    fn structure_and_spans() {
        let (doc, diagnostics) = parse_str(SAMPLE);
        assert!(diagnostics.is_empty());
        let source = |span: Span| &SAMPLE[span.start..span.end];
        let sources: Vec<_> = doc.blocks.iter().map(|b| source(b.span)).collect();
        assert_eq!(
            sources,
            [
                "= Title",
                "Hello *bold* and _em_ world.",
                "- one\n  - nested\n- two"
            ]
        );
        let BlockKind::Paragraph(body) = &doc.blocks[1].kind else {
            panic!("expected a paragraph");
        };
        assert_eq!(source(body[1].span), "*bold*");
    }

    #[test]
    fn events_agree_with_ast() {
        let (doc, _) = parse_str(SAMPLE);
        let events: Vec<_> = events_str(SAMPLE).collect();
        assert_eq!(events, events_from_doc(&doc));
        assert_eq!(collect_doc(events), doc.strip_spans());
    }

    #[test]
    fn text_borrows_from_the_input() {
        let text = events_str("Hello world").find_map(|e| match e {
            Event::Text(text) => Some(text),
            _ => None,
        });
        assert!(matches!(text, Some(std::borrow::Cow::Borrowed(_))));
    }

    #[test]
    fn invalid_utf8() {
        let input = b"a\xff *b*";
        let (doc, diagnostics) = TypstDoc::parse(input);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(doc.blocks[0].span, Span::new(0, input.len()));
        assert!(TypstDoc::events(input).any(|e| e == Event::StartStrong { call: false }));
    }
}
