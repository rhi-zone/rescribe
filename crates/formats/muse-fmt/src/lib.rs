//! Muse markup parser, AST, and writer.
//!
//! Covers the markup of both the Emacs Muse manual and the
//! [Text::Amuse](https://amusewiki.org/library/manual) manual.
//!
//! # Where the two differ
//!
//! Markup that only one of them has is read, unless noted here. Where the same
//! input means different things, this is what applies:
//!
//! | Input | Followed | Meaning, and what the other one does |
//! |---|---|---|
//! | `#title T`, then `more` on the next line | Text::Amuse | Continues the value; in Emacs Muse it starts the body |
//! | `* Heading`, then more on the next line | Text::Amuse | Continues the heading; in Emacs Muse it is a paragraph |
//! | `#name` on the line below a heading | Text::Amuse | An anchor of the heading; in Emacs Muse, one of the text after it |
//! | `#a_1` | Text::Amuse | Text, as anchors are letters, digits and `-`; Emacs Muse takes anything up to a space |
//! | Indentation by one column | Text::Amuse | Nothing; a quote in Emacs Muse |
//! | Indentation by 20 columns or more | Text::Amuse | Right-aligned; centered in Emacs Muse |
//! | `Term :: text` without indentation | Emacs Muse | A definition; text in Text::Amuse |
//! | ` a. item`, ` iv. item` | Text::Amuse | List items; text in Emacs Muse |
//! | ` 1. x`, then ` 5. y` | Text::Amuse | 5 starts a new list, though 1 would continue it; Emacs Muse ignores the numbers |
//! | A list marker in column 9 or later, outside a list | Text::Amuse | Text; a list item in Emacs Muse |
//! | Blank lines between items | Text::Amuse | Never end a list, however many |
//! | `\| a \| b \|` | Emacs Muse | Bars need a space or the line's edge on both sides, and no indentation; Text::Amuse needs indentation or a bar at the start, and no spaces |
//! | Bars at the start of every row | Text::Amuse | The table's edge; an empty first cell in Emacs Muse |
//! | `\| :--- \| --- 30 --- \|` | Text::Amuse | Column alignment or width; data in Emacs Muse |
//! | `{{{`, `}}}`, `<<<`, `>>>`, `{1}`, `* * * * *` | Text::Amuse | Example, text direction, secondary footnote, page break; text in Emacs Muse |
//! | `_text_` | Emacs Muse | Underline; text in Text::Amuse |
//! | `<ruby>a\|b</ruby>` | Text::Amuse | An annotation; Ruby code in Emacs Muse, as it is here without the `\|` |
//! | `<quote>a</quote>` on one line | Text::Amuse | Text, with a diagnostic, as block tags need their own lines; a quote in Emacs Muse |
//! | `code</example>` | Emacs Muse | Ends the block, like other uninterpreted blocks; Text::Amuse needs the tag on its own line |
//! | `<lisp>`, `<command>`, `<perl>`, `<php>`, `<python>`, `<markup>`, `<include file="">`, `<contents>` | Emacs Muse | Kept as source, with a diagnostic, and never run; text in Text::Amuse |
//! | Bare URLs and email addresses, `...`, `--`, `Footnotes:` | Text::Amuse | Text; Emacs Muse links or replaces them |
//! | `#disable-tables t` and other settings | neither | Kept as directives, without effect |
//!
//! Two rules are this crate's own. Block tags and uninterpreted blocks that are
//! never closed run to the end of the document, with a diagnostic. Nesting is
//! limited to 100 levels.
//!
//! ```
//! use muse_fmt::MuseDoc;
//! use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};
//!
//! let input = b"* Title\n\nSome *text*.\n";
//!
//! // Whole tree
//! let (doc, diagnostics) = MuseDoc::parse(input);
//! assert!(diagnostics.is_empty());
//! assert_eq!(doc.emit(), input);
//!
//! // Pull iterator, for input that is in memory
//! let mut writer = MuseDoc::writer(Vec::new());
//! for event in MuseDoc::events(input) {
//!     writer.write_event(event);
//! }
//! assert_eq!(writer.finish(), input);
//!
//! // Callbacks, for input that arrives in chunks
//! let mut parser = MuseDoc::streaming_parser(|event| println!("{event:?}"));
//! parser.feed(b"* Ti");
//! parser.feed(b"tle\n");
//! parser.finish();
//! ```

pub mod ast;
#[cfg(feature = "reader-batch")]
pub mod batch;
#[cfg(feature = "writer-builder")]
pub mod emit;
pub mod events;
#[cfg_attr(not(feature = "reader-ast"), allow(dead_code))]
mod inline;
#[cfg_attr(not(feature = "reader-ast"), allow(dead_code))]
mod machine;
#[cfg(feature = "reader-ast")]
pub mod parse;
#[cfg(feature = "writer-streaming")]
mod render;
#[cfg(feature = "rescribe")]
pub mod rescribe;
#[cfg_attr(not(feature = "writer-streaming"), allow(dead_code))]
mod scan;
#[cfg_attr(not(feature = "reader-ast"), allow(dead_code))]
mod sink;
#[cfg(feature = "writer-streaming")]
pub mod writer;

pub use ast::*;
#[cfg(feature = "reader-batch")]
pub use batch::{BatchParser, StreamingParser};
pub use events::{EventIter, MuseEvent, OwnedMuseEvent};
pub use rescribe_format_api::{Emit, Events, Handler, Parse, StreamingParse, StreamingWrite};
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl Parse for MuseDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

#[cfg(feature = "reader-streaming")]
impl Events for MuseDoc {
    type Event<'a> = MuseEvent<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        events::events(input)
    }
}

#[cfg(feature = "writer-builder")]
impl Emit for MuseDoc {
    fn emit(&self) -> Vec<u8> {
        emit::build(self).into_bytes()
    }
}

#[cfg(feature = "reader-batch")]
impl StreamingParse for MuseDoc {
    type Event = OwnedMuseEvent;
    type Parser<H: Handler<OwnedMuseEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedMuseEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl StreamingWrite for MuseDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}

#[cfg(all(test, feature = "read", feature = "write"))]
mod tests;
