//! TWiki parser and writer.
//!
//! [`TwikiDoc`] implements all five `rescribe-format-api` traits. The three readers run the
//! same line-by-line block parser and inline parser and differ in what those report to: a tree
//! builder ([`parse::parse`]), a queue drained by an iterator ([`events()`]), or a callback
//! ([`StreamingParser`]).
//!
//! The syntax is the one TWiki's TextFormattingRules topic defines. Where that is silent, the
//! rendering code TWiki shares with Foswiki decides: emphasis indicators need whitespace or `(`
//! before and whitespace or punctuation after, for example.
//!
//! # Limitations
//!
//! - Variables are kept, not expanded, so markup they would produce isn't seen.
//! - A variable or multi-line cell whose end is more than 64 KiB away is text, with a diagnostic.
//! - The content of `=...=` is code, as in pandoc. TWiki renders links, emphasis and variables in
//!   it. The writer escapes those, so what it writes means the same to both.
//! - An ordered list item needs the dot after its number, as TextFormattingRules says, though
//!   TWiki's renderer also accepts `   1 item`.
//! - Nesting deeper than 48 levels is flattened, with a diagnostic for blocks.
//!
//! The optional `rescribe` feature adds translation to and from rescribe's document model.

pub mod ast;
pub mod batch;
mod block;
pub mod emit;
mod entities;
pub mod events;
mod inline;
pub mod parse;
mod render;
#[cfg(feature = "rescribe")]
pub mod rescribe;
mod scan;
mod sink;
pub mod writer;

pub use ast::{
    Block, CellAlign, CodeTag, DefinitionItem, Diagnostic, Inline, ListItem, ListStyle, Severity,
    Span, TableCell, TableRow, TwikiDoc,
};
pub use batch::{BatchParser, Handler, StreamingParser};
pub use entities::{decode_entities, encode_entities, pre_text};
pub use events::{Event, EventIter, OwnedEvent, events};
pub use inline::{escape_text, parse_attributes, wiki_word_label};
pub use render::{encode_code, tag_attributes};
pub use writer::Writer;

impl rescribe_format_api::Parse for TwikiDoc {
    /// Invalid UTF-8 is replaced by U+FFFD, with a diagnostic. Spans refer to `input` as given.
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse_bytes(input)
    }
}

impl rescribe_format_api::Events for TwikiDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        events::events(input)
    }
}

impl rescribe_format_api::Emit for TwikiDoc {
    fn emit(&self) -> Vec<u8> {
        emit::build(self)
    }
}

impl rescribe_format_api::StreamingParse for TwikiDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

impl rescribe_format_api::StreamingWrite for TwikiDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;

    fn blocks(input: &str) -> Vec<Block> {
        parse(input).0.strip_spans().blocks
    }

    fn inlines(input: &str) -> Vec<Inline> {
        match blocks(input).pop() {
            Some(Block::Paragraph { inlines, .. }) => inlines,
            other => panic!("expected a paragraph, got {other:?}"),
        }
    }

    fn text(s: &str) -> Inline {
        Inline::Text(s.into(), Span::NONE)
    }

    #[test]
    fn emphasis_needs_word_boundaries() {
        assert_eq!(inlines("a*b*c 2 * 3 * 4 *x"), [text("a*b*c 2 * 3 * 4 *x")]);
        assert_eq!(
            inlines("*a _b_ c*"),
            [Inline::Bold(
                vec![
                    text("a "),
                    Inline::Italic(vec![text("b")], Span::NONE),
                    text(" c")
                ],
                Span::NONE
            )]
        );
    }

    #[test]
    fn rule_keeps_the_text_after_it() {
        assert_eq!(blocks("--- foo").len(), 2);
    }

    #[test]
    fn dedent_between_levels_is_a_sibling() {
        let list = blocks("   * a\n         * b\n      * c\n");
        let [Block::List { items, .. }] = &list[..] else {
            panic!("{list:?}");
        };
        let [Block::List { items, .. }] = &items[0].children[..] else {
            panic!("{list:?}");
        };
        assert_eq!(items.len(), 2);
    }

    #[test]
    fn unclosed_constructs_do_not_hide_later_blocks() {
        assert_eq!(blocks("%A{ x\n| c |\n---+ h").len(), 3);
    }

    #[test]
    fn spans_cover_delimiters() {
        let input = "x *bold* y";
        let (doc, _) = parse(input);
        let Block::Paragraph { inlines, span } = &doc.blocks[0] else {
            panic!();
        };
        assert_eq!((span.start, span.end), (0, input.len()));
        let Inline::Bold(_, span) = &inlines[1] else {
            panic!();
        };
        assert_eq!(&input[span.start..span.end], "*bold*");
    }

    #[test]
    fn pathological_input_is_linear() {
        for unit in [
            "[",
            "*",
            "_a ",
            "%A{",
            "<b>",
            "<",
            "<blockquote>",
            "   * a\n",
            "| a ",
            "!",
            "<!--",
            "<verbatim>",
            "\\\n",
            "%A{\n",
            "a@",
            "MyPage.",
            "</b><b>",
            "&",
        ] {
            let input = unit.repeat(20_000);
            let (doc, _) = parse(&input);
            emit::build(&doc);
        }
    }
}
