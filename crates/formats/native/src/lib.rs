//! Parser, AST, and emitter for rescribe's native format, a textual dump of
//! its document IR (unrelated to Pandoc's `native`).
//!
//! ```text
//! Document {
//!   content:
//!     document() [
//!       heading( { level: 1 }) [
//!         text( { content: "Title" })
//!       ]
//!     ]
//! }
//! ```
//!
//! Three readers share one state machine: [`parse()`] builds a [`NativeDoc`],
//! [`events()`] iterates over an in-memory input, and [`StreamingParser`]
//! accepts chunks. [`build()`] writes a [`NativeDoc`] and [`Writer`] writes
//! events.
//!
//! Strings use the escapes of Rust's `{:?}`. A node kind or key with other
//! characters than letters, digits and `_` is written as a string, as in
//! `"style:align": "center"`. The input's layout is not preserved.
//!
//! The optional `rescribe` feature (default off) adds
//! `crate::rescribe::{parse, emit}`, which translate [`NativeDoc`] to and from
//! rescribe's `Document` IR.

pub mod ast;
#[cfg(feature = "reader-batch")]
pub mod batch;
#[cfg(feature = "writer-builder")]
pub mod emit;
pub mod events;
#[cfg_attr(not(all(feature = "read", feature = "write")), allow(dead_code))]
mod lex;
#[cfg(feature = "reader-ast")]
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch"
))]
#[cfg_attr(not(feature = "read"), allow(dead_code))]
mod scan;
#[cfg(feature = "writer-streaming")]
pub mod writer;

pub use ast::{
    Diagnostic, NativeDoc, NativeItem, NativeNode, NativeProp, NativeResource, NativeValue,
    Severity, Span,
};
#[cfg(feature = "reader-batch")]
pub use batch::StreamingParser;
#[cfg(feature = "writer-builder")]
pub use emit::build;
pub use events::{Event, OwnedEvent};
#[cfg(feature = "reader-streaming")]
pub use events::{EventIter, events};
#[cfg(feature = "reader-ast")]
pub use parse::parse;
pub use rescribe_format_api::{Emit, Events, Handler, Parse, StreamingParse, StreamingWrite};
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl Parse for NativeDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

#[cfg(feature = "writer-builder")]
impl Emit for NativeDoc {
    fn emit(&self) -> Vec<u8> {
        emit::build_bytes(self)
    }
}

#[cfg(feature = "reader-streaming")]
impl Events for NativeDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        events::events(input)
    }
}

#[cfg(feature = "reader-batch")]
impl StreamingParse for NativeDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl StreamingWrite for NativeDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}

#[cfg(all(test, feature = "read", feature = "write"))]
mod tests {
    use super::*;

    const CANONICAL: &str = r#"Document {
  metadata: {
    title: "T"
    "dc:date": 2020
  }
  content:
    document() [
      heading( { level: 1, "style:align": "a\nb\\ \"q\"", x: 1.0 }) [
        text( { content: "Title" })
      ]
      "html:div"( { list: [1, true, {a: []}] })
    ]
  resources: [
    Resource { id: "r", mime: "image/png", size: 3 }
  ]
}
"#;

    const SAMPLES: &[&str] = &[
        CANONICAL,
        "",
        "Document {\n  content:\n  document() []\n  metadata: {}\n  resources: {}\n}\n",
        "Document { p( { a: \"\\\\\", b: -2.5e3 c: { d: [ [ ] ] } }) }",
        "plain words, no header: at \u{e9}ll \"unclosed",
        "Document { a() [ b( { k",
        "Document { a() [ b( { k: [1, }) ] } } extra",
        "Document { metadata resources: { x Resource y } content: ?? }",
        "Document { a( ? { x y: z: 1 ) }",
        "\u{feff}Document { a() }",
        "junk \"a\" } Document { content: a() }",
        "Document { a( { s: \"\\u{1f600}\\q\" }) metadata: { m: { n: 99999999999999999999 } }",
    ];

    fn stripped(input: &str) -> NativeDoc {
        parse(input).0.strip_spans()
    }

    #[test]
    fn well_formed_input_has_no_diagnostics() {
        let (doc, diagnostics) = parse(CANONICAL);
        assert_eq!(diagnostics, []);
        let heading = &doc.content().unwrap().children[0];
        assert_eq!(heading.get("level"), Some(&NativeValue::Int(1)));
        assert_eq!(heading.get("x"), Some(&NativeValue::Float(1.0)));
        assert_eq!(
            heading.get("style:align"),
            Some(&NativeValue::String("a\nb\\ \"q\"".into()))
        );
        assert_eq!(doc.metadata().count(), 2);
        let resource = doc.resources().next().unwrap();
        assert_eq!(resource.mime_type(), Some("image/png"));
        assert_eq!(resource.size(), Some(3));
    }

    #[test]
    fn canonical_text_is_written_back_unchanged() {
        assert_eq!(build(&parse(CANONICAL).0), CANONICAL);
    }

    #[test]
    fn samples_round_trip() {
        for input in SAMPLES {
            let doc = stripped(input);
            assert_eq!(stripped(&build(&doc)), doc, "{input:?}");
        }
    }

    #[test]
    fn spans_cover_the_whole_construct() {
        let input = "Document { a( { k: 1 }) [ b() ] }";
        let (doc, _) = parse(input);
        let a = doc.content().unwrap();
        let source = |span: Span| &input[span.start..span.end];
        assert_eq!(source(a.span), "a( { k: 1 }) [ b() ]");
        assert_eq!(source(a.props[0].span), "k: 1");
        assert_eq!(source(a.children[0].span), "b()");
    }

    #[test]
    fn unexpected_input_is_kept() {
        let (doc, diagnostics) = parse("Document { a() [ ?? ] }");
        let raw = &doc.content().unwrap().children[0];
        assert_eq!(raw.kind, "raw_inline");
        assert_eq!(raw.get("content"), Some(&NativeValue::String("??".into())));
        assert_eq!(diagnostics.len(), 1);
    }

    #[test]
    fn the_root_is_found_after_stray_tokens() {
        let (doc, diagnostics) = parse("junk ; Document { content: a() }");
        let kinds: Vec<_> = doc
            .items
            .iter()
            .map(|item| match item {
                NativeItem::Content(node) => node.kind.as_str(),
                _ => "",
            })
            .collect();
        assert_eq!(kinds, ["raw_inline", "raw_inline", "a"]);
        assert_eq!(doc.content().unwrap().kind, "a");
        assert!(parse("junk").0.content().is_none());
        assert_eq!(diagnostics[0].code, "native::no-header");
        assert_eq!(diagnostics.len(), 3);
    }

    #[test]
    fn a_byte_order_mark_is_kept() {
        let input = CANONICAL.replace("Document {", "\u{feff}Document {");
        let (doc, diagnostics) = parse(&input);
        assert!(doc.bom);
        assert_eq!(diagnostics, []);
        assert_eq!(build(&doc), input);
    }

    #[test]
    fn deep_nesting_does_not_overflow_the_stack() {
        let depth = 200_000;
        let nodes = format!(
            "Document {{ {}{} }}",
            "a() [ ".repeat(depth),
            "]".repeat(depth)
        );
        let values = format!(
            "Document {{ a( {{ k: {}{} }}) }}",
            "[".repeat(depth),
            "]".repeat(depth)
        );
        for input in [nodes, values] {
            let doc = parse(&input).0.strip_spans();
            assert_eq!(parse(&build(&doc)).1, []);
        }
    }

    #[test]
    fn streaming_agrees_with_events_for_every_chunk_size() {
        for input in SAMPLES {
            let expected: Vec<OwnedEvent> = events(*input).map(Event::into_owned).collect();
            for size in 1..=input.len().max(1) {
                let mut actual = Vec::new();
                let mut parser = StreamingParser::new(|e: OwnedEvent| actual.push(e));
                for chunk in input.as_bytes().chunks(size) {
                    parser.feed(chunk);
                }
                parser.finish();
                assert_eq!(actual, expected, "{input:?} in chunks of {size}");
            }
        }
    }

    #[test]
    fn writer_agrees_with_build() {
        for input in SAMPLES {
            let mut writer = Writer::new(Vec::new());
            for event in events(*input) {
                writer.write_event(event);
            }
            assert_eq!(writer.finish(), build(&parse(*input).0).into_bytes());
        }
    }
}
