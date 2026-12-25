//! LaTeX parser and writer that keeps every byte of its input.
//!
//! LaTeX syntax depends on definitions: whether `\foo{a}` has an argument is
//! decided by `\foo`, not by the braces. This crate reads the definitions in
//! the document (`\def`, `\newcommand`, `\newenvironment`, and their
//! variants) with TeX's scoping, and gives a command arguments only if one of
//! them is in effect. Anything else, including `\section` and `\textbf`, is a
//! [`Node::ControlSymbol`] followed by ordinary groups, with an `Info`
//! [`Diagnostic`]. There is no list of standard commands.
//!
//! With the `package-resolve` feature, `resolve::parse_with_package_resolution`
//! also takes definitions from the real `.cls` and `.sty` files a document
//! loads.
//!
//! ```
//! use latex_fmt::{LatexDoc, Node};
//! use rescribe_format_api::{Emit, Parse};
//!
//! let src = br"\newcommand{\hi}[1]{Hello, #1!} \hi{you} \emph{x}";
//! let (doc, _diagnostics) = LatexDoc::parse(src);
//! assert!(matches!(&doc.nodes[2], Node::Command { args, .. } if args.len() == 1));
//! assert!(matches!(&doc.nodes[4], Node::ControlSymbol { .. }));
//! assert_eq!(doc.emit(), src);
//! ```
//!
//! [`events()`](events::events) gives the same structure as an iterator, and
//! [`StreamingParser`](batch::StreamingParser) as callbacks for chunked input.
//! [`Writer`](writer::Writer) writes events back.
//!
//! # Limits
//!
//! - Category codes are LaTeX's defaults throughout. After `\makeatletter`,
//!   `\foo@bar` still reads as `\foo` and `@bar`. A definition of such a name
//!   defines nothing and gives a diagnostic.
//! - Only `\def`, `\newcommand`, `\newenvironment`, and their variants define
//!   anything. `\let`, `\DeclareRobustCommand`, `\NewDocumentCommand`, and
//!   packages' own definition commands don't.
//! - An argument without braces that starts with `$` is the whole formula. TeX
//!   takes only the `$`, which is an error in all but contrived macros.
//! - `events()` and `StreamingParser` don't report diagnostics.
//! - Macros with delimited parameters (`\def\a#1.{...}`) take no arguments;
//!   what they would match stays in the surrounding text.
//! - Macros are not expanded, so definitions made by calling one are missed.
//! - Nesting is limited to 255 levels, as in TeX. Deeper braces are text.
//!
//! # Features
//!
//! `reader-ast` is `parse()`, `reader-streaming` is `events()`, `reader-batch`
//! is `StreamingParser`, `writer-streaming` is `Writer`, and `writer-builder` is
//! `emit()`. All are on by default.
//!
//! The optional `rescribe` feature adds `rescribe`, the translation to and
//! from rescribe's `Document`.

pub mod ast;
#[cfg(feature = "reader-batch")]
pub mod batch;
#[cfg(feature = "writer-builder")]
pub mod emit;
pub mod events;
#[cfg(feature = "reader-ast")]
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
#[cfg(feature = "package-resolve")]
pub mod resolve;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch"
))]
mod structure;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch"
))]
pub mod tokenize;
#[cfg(feature = "writer-streaming")]
pub mod writer;

pub use ast::{Arg, ArgKind, Ast, Diagnostic, LatexDoc, Node, Severity, Span};

#[cfg(feature = "reader-ast")]
impl rescribe_format_api::Parse for LatexDoc {
    /// Invalid UTF-8 becomes U+FFFD; spans still refer to `input`.
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        if let Ok(text) = std::str::from_utf8(input) {
            return parse::parse(text);
        }
        let (text, offsets) = decode_lossy(input);
        let (mut doc, mut diagnostics) = parse::parse(&text);
        let original = |pos: usize| {
            let (decoded, original) = offsets[offsets.partition_point(|o| o.0 <= pos) - 1];
            original + (pos - decoded)
        };
        let map = |span: Span| Span::new(original(span.start), original(span.end));
        doc.map_spans(map);
        for diagnostic in &mut diagnostics {
            diagnostic.span = map(diagnostic.span);
        }
        (doc, diagnostics)
    }
}

/// Decodes like `String::from_utf8_lossy`. Also returns where stretches of
/// text start, as pairs of offsets into the result and into `input`.
#[cfg(feature = "reader-ast")]
fn decode_lossy(input: &[u8]) -> (String, Vec<(usize, usize)>) {
    let mut text = String::with_capacity(input.len());
    let mut offsets = vec![(0, 0)];
    let mut pos = 0;
    for chunk in input.utf8_chunks() {
        text.push_str(chunk.valid());
        pos += chunk.valid().len() + chunk.invalid().len();
        if !chunk.invalid().is_empty() {
            text.push(char::REPLACEMENT_CHARACTER);
            offsets.push((text.len(), pos));
        }
    }
    (text, offsets)
}

#[cfg(feature = "writer-builder")]
impl rescribe_format_api::Emit for LatexDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self).into_bytes()
    }
}

#[cfg(feature = "reader-streaming")]
impl rescribe_format_api::Events for LatexDoc {
    type Event<'a> = events::Event<'a>;
    type EventIter<'a> = events::EventIter<'a>;

    fn events(input: &[u8]) -> events::EventIter<'_> {
        events::events(input)
    }
}

#[cfg(feature = "reader-batch")]
impl rescribe_format_api::StreamingParse for LatexDoc {
    type Event = events::OwnedEvent;
    type Parser<H: rescribe_format_api::Handler<events::OwnedEvent>> = batch::StreamingParser<H>;

    fn streaming_parser<H: rescribe_format_api::Handler<events::OwnedEvent>>(
        handler: H,
    ) -> batch::StreamingParser<H> {
        batch::StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl rescribe_format_api::StreamingWrite for LatexDoc {
    type Writer<W: std::io::Write> = writer::Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> writer::Writer<W> {
        writer::Writer::new(sink)
    }
}

#[cfg(all(test, feature = "reader-ast"))]
mod tests {
    use super::*;
    use rescribe_format_api::Parse;

    #[test]
    fn spans_refer_to_undecoded_input() {
        let (doc, _) = LatexDoc::parse(b"a\xff{b}");
        assert_eq!(doc.nodes[0].span(), Span::new(0, 2));
        assert_eq!(doc.nodes[1].span(), Span::new(2, 5));
    }
}
