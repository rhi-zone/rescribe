//! Fountain screenplay parser, AST, and writer, following the syntax defined at
//! <https://fountain.io/syntax>.
//!
//! Underscores inside a word underline, as in the original Markdown but not in
//! CommonMark: `john_doe_smith` is `john`, an underlined `doe`, and `smith`.
//!
//! The optional `rescribe` feature (default off) adds
//! `fountain_fmt::rescribe::{parse, emit}`, which translate [`FountainDoc`] to
//! and from rescribe's `Document` IR.

pub mod ast;
pub mod batch;
mod block;
pub mod emit;
pub mod events;
mod inline;
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
mod scan;
pub mod writer;

pub use ast::{Block, BlockKind, Diagnostic, FountainDoc, Inline, Severity, Span, TitleField};
pub use batch::{BatchParser, BatchSink, Handler, StreamingParser};
pub use emit::visit_events;
pub use events::{Event, EventIter, OwnedEvent};
pub use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};
pub use writer::Writer;

/// Parse a Fountain string into a [`FountainDoc`].
///
/// All input is accepted. A note or boneyard without a closer is kept as text
/// and reported as a [`Diagnostic`].
pub fn parse(input: &str) -> (FountainDoc, Vec<Diagnostic>) {
    parse::parse(input)
}

/// Build a Fountain string from a [`FountainDoc`].
pub fn build(doc: &FountainDoc) -> String {
    emit::emit(doc)
}

/// Iterate over the events of `input`. Text borrows from `input` unless it
/// contained escapes.
pub fn events(input: &str) -> EventIter<'_> {
    events::events(input)
}

impl Parse for FountainDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(&String::from_utf8_lossy(input))
    }
}

impl Emit for FountainDoc {
    fn emit(&self) -> Vec<u8> {
        build(self).into_bytes()
    }
}

impl Events for FountainDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> Self::EventIter<'_> {
        EventIter::new(String::from_utf8_lossy(input))
    }
}

impl StreamingParse for FountainDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

impl StreamingWrite for FountainDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Inputs that cover every construct, and lines whose meaning depends on
    /// the lines around them.
    const SAMPLES: &[&str] = &[
        "",
        "\n\n",
        "Title:\n    _**BRICK & STEEL**_\n    _**FULL RETIRED**_\nCredit: Written by\nRevision: 2\n\nEXT. PATIO - DAY\n",
        "Title: x\nbody line\n",
        "FADE IN:\n\nINT. HOUSE - DAY #1-A.#\n\nHe sits.\n",
        "\n  \n\nTitle: x\nRevision: 2\n\nHe sits.\n",
        "\n\nRevision: not a title page\n   a\nb\n",
        "INT. HOUSE\nHe sits.\n\nInt. monologue, he thinks.\nThen he sits.\n",
        "INT. X\n[[n]]\n\nEXT. X\n> y\n\nINT. X\n/*b*/# s\nINT. X\n/*b*/!s\n",
        "INT. X #1# [[check]]\n\n.Y #2#/*b*/ [[n]]\n\nINT. X #1\\# [[n]]\n\n.1 [[n]]\n",
        "CUT TO: [[why?]]\n\nCUT TO: [[n]] \n\nJOHN ^ [[n]]\nhi\n\nJOHN \\^ [[n]]\nhi\n",
        "JOHN\n/*x*/~la\n/*x*/(beat)\n/*x*/ hi\n~la\n/*x*/# s\n",
        "ext. brick's pool - day\n\n...where it is parked\n\n.SNIPER POV\n",
        "INT./EXT. CAR - NIGHT\r\n\r\n    Scott --\r\n    Jacob  \r\n",
        "STEEL\n(beer raised)\nTo retirement.\nTen.\n  \nFour.\n\nBRICK (on the radio) ^\nScrew it.\n",
        "@McCLANE\nYippie!\n~a lyric\nmore\n\n~another\n~one\n",
        "@Alone\n\nJOHN\n\nJOHN\n  \nx\n",
        "CUT TO:\n\nCUT TO: \n\n> burn to White.\n\n> THE END <\n> TWO <\n><\n",
        "CUT TO:\n/*\nINT. GARAGE - DAY\n\nJOHN\nhi\n*/\nEXT. MANSION - DAY\n",
        "/* a */ /* b */ INT. HOUSE - DAY\n\n/* c */ He /* d\n\ne */ walks\n/* f */\nJOHN\nhi\n",
        "JACK[[who?]] and [[This needs work.\nOr coffee.\n  \nDefinitely.]] He looks.\n\n[[alone]]\n",
        "[[never closed\n\nmore ]] text\n",
        "/* never *closed*\n\nJOHN\nhi\n",
        "# Act\n\n= Synopsis\nINT. HOUSE - DAY\n### Beat\n===\n=====\n=== x\n#\n=\n",
        "!SCANNING THE AISLES\nWhere?\n!# not a section\n!\n!  indented\n",
        "\\# not a section\n\\@home \\> x\n\\!y\n",
        "*i* **b** ***bi*** _u *i* u_ _**x**_\n\ncode **\\*9765\\***\n",
        "He dialed *69 and then *23, and\n\nHe dialed *69 and then 23*, and\n\nshare *a look\nBAD.*\n",
        "a*b**c*d**e_f_g__h__ *** ** * **x*y** *a *b* c* ****q****\n",
        "tail \\ \\\\ / [ [[\n\n\\/* x */ \\[[y]]\n",
        ">\n@\n@^\n.\n..x\n!\n~\n(\n)\n[[]]\n/**/\n",
        "\u{feff}Title: BOM\n\n\u{0130}\u{00c9} \u{65e5}\u{672c}\n\u{65e5}\u{672c}\n",
        "a\rb\r\r\nc",
        "> X < [[note]]\n> Y </*b*/ [[n]]\n> a \\< [[n]]\n> [[<]]\n> b [[ <\n",
    ];

    fn roundtrip(input: &str) {
        let (doc, _) = parse(input);
        let emitted = build(&doc);
        let (again, _) = parse(&emitted);
        assert_eq!(
            doc.strip_spans(),
            again.strip_spans(),
            "input {input:?} emitted {emitted:?}"
        );
    }

    #[test]
    fn emitted_text_parses_to_the_same_document() {
        for input in SAMPLES {
            roundtrip(input);
            roundtrip(input.trim_end());
        }
    }

    #[test]
    fn emitted_text_of_every_marker_combination_parses_to_the_same_document() {
        const LINES: &[&str] = &[
            "",
            "  ",
            "plain",
            "JOHN",
            "INT. X",
            "CUT TO:",
            "(beat)",
            ">x",
            ">x<",
            ".x",
            "@x",
            "!x",
            "~x",
            "#x",
            "=x",
            "===",
            "[[n]]",
            "/*b*/",
            "/*b*/X",
            "/*b*/~x",
            "/*b*/(x)",
            "INT. X #1# [[n]]",
            "JOHN ^ [[n]]",
            "CUT TO: [[n]]",
            "Title: x",
            "Foo: x",
        ];
        for a in LINES {
            for b in LINES {
                for c in LINES {
                    roundtrip(&format!("{a}\n{b}\n{c}\n"));
                    roundtrip(&format!("{a}\n\n{b}\n{c}"));
                }
            }
        }
    }

    /// Every marker with non-ASCII text on each side, including a no-break space
    /// and text whose uppercase has another length.
    fn non_ascii_samples() -> Vec<String> {
        const TEXTS: &[&str] = &[
            "\u{130}\u{e9}",
            "\u{1e9e}\u{df}",
            "\u{a0}x\u{a0}",
            "\u{1f469}\u{200d}\u{1f467}",
            "\u{65e5}",
        ];
        const MARKERS: &[&str] = &[
            "", ".", "!", "@", ">", "<", "~", "#", "=", "===", "^", "(", ")", "[[", "]]", "/*",
            "*/", "*", "**", "_", "\\", ":", " TO:", "INT. ", "INT", "#1#", "Title:", " ", "  ",
            "\t", "\r", "\n", "\n\n",
        ];
        let mut samples = Vec::new();
        for text in TEXTS {
            for a in MARKERS {
                samples.push(format!("{a}{text}{a}{text}"));
                for b in MARKERS {
                    samples.push(format!("{a}{text}{b}\n{text}\n"));
                    samples.push(format!("{text}{a}{text}{b}{text}"));
                }
            }
        }
        samples
    }

    #[test]
    fn non_ascii_text_beside_markers_roundtrips() {
        for input in non_ascii_samples() {
            roundtrip(&input);
        }
    }

    #[test]
    fn readers_agree() {
        for input in SAMPLES
            .iter()
            .map(|s| s.to_string())
            .chain(non_ascii_samples())
        {
            let input = input.as_str();
            let (doc, _) = parse(input);
            let mut projected = Vec::new();
            visit_events(&doc, |event| projected.push(event));
            let pulled: Vec<_> = events(input).collect();
            assert_eq!(projected, pulled, "events of {input:?}");

            for size in 1..8 {
                let mut streamed = Vec::new();
                let mut parser = StreamingParser::new(|event: OwnedEvent| streamed.push(event));
                for chunk in input.as_bytes().chunks(size) {
                    parser.feed(chunk);
                }
                parser.finish();
                assert_eq!(streamed, pulled, "chunks of {size} of {input:?}");
            }
        }
    }

    #[test]
    fn streaming_parser_decodes_like_from_utf8_lossy() {
        let input = b"caf\xc3\xa9 \xff \xe6\x97 x \xe6\x97";
        let expected: Vec<_> = FountainDoc::events(input).collect();
        let mut streamed = Vec::new();
        let mut parser = StreamingParser::new(|event: OwnedEvent| streamed.push(event));
        for byte in input {
            parser.feed(std::slice::from_ref(byte));
        }
        parser.finish();
        assert_eq!(streamed, expected);
    }

    #[test]
    fn streaming_parser_delivers_completed_blocks() {
        let seen = std::cell::RefCell::new(Vec::new());
        let mut parser = StreamingParser::new(|event: OwnedEvent| seen.borrow_mut().push(event));
        parser.feed(b"INT. OFFICE - DAY\n\nJohn sits.\n\n");
        assert_eq!(seen.borrow().last(), Some(&Event::EndAction));
        parser.finish();
    }

    #[test]
    fn streaming_parser_delivers_lines_of_an_unfinished_block() {
        let seen = std::cell::RefCell::new(Vec::new());
        let mut parser = StreamingParser::new(|event: OwnedEvent| seen.borrow_mut().push(event));
        parser.feed(b"He walks.\nHe *sits*.\n");
        assert_eq!(seen.borrow().last(), Some(&Event::Text(".".into())));
        parser.feed(b"\n@JOHN\nOne.\nTwo.\n");
        assert_eq!(seen.borrow().last(), Some(&Event::Text("Two.".into())));
        parser.finish();
    }

    #[test]
    fn scene_heading_needs_an_empty_line_below() {
        for input in [
            "INT. HOUSE - DAY\nHe sits.\n",
            "Int. monologue, he thinks.\nThen he sits.\n",
        ] {
            let (doc, _) = parse(input);
            assert_eq!(doc.blocks.len(), 1, "{input:?}");
            assert_eq!(ast::plain_text(content(&doc.blocks[0])), input.trim_end());
        }
        for input in ["INT. HOUSE", "int. house\n\nHe sits.\n", "I/E CAR\n[[n]]\n"] {
            let (doc, _) = parse(input);
            assert!(
                matches!(doc.blocks[0].kind, BlockKind::SceneHeading { .. }),
                "{input:?}"
            );
        }
    }

    #[test]
    fn underscores_inside_a_word_underline() {
        let (doc, _) = parse("john_doe_smith john\\_doe\\_smith");
        let content = content(&doc.blocks[0]);
        assert!(matches!(&content[0], Inline::Text { text, .. } if text == "john"));
        let Inline::Underline { content: inner, .. } = &content[1] else {
            panic!("{content:?}");
        };
        assert_eq!(ast::plain_text(inner), "doe");
        assert!(matches!(&content[2], Inline::Text { text, .. } if text == "smith john_doe_smith"));
        assert_eq!(content.len(), 3);
    }

    #[test]
    fn notes_may_follow_a_closer() {
        let (doc, _) = parse("INT. X #1# [[a]]\n\nCUT TO: [[b]]\n\nJOHN ^ [[c]]\nhi\n");
        let BlockKind::SceneHeading {
            content,
            number,
            trailing,
            ..
        } = &doc.blocks[0].kind
        else {
            panic!("{:?}", doc.blocks[0]);
        };
        assert_eq!(ast::plain_text(content), "INT. X");
        assert_eq!(number.as_deref(), Some("1"));
        assert!(matches!(&trailing[1], Inline::Note { text, .. } if text == "a"));
        assert!(matches!(doc.blocks[1].kind, BlockKind::Transition { .. }));
        assert!(matches!(
            doc.blocks[2].kind,
            BlockKind::Character { dual: true, .. }
        ));
    }

    #[test]
    fn empty_lines_may_precede_the_title_page() {
        let (doc, _) = parse("\n\nTitle: x\n\nHe sits.\n");
        assert_eq!(doc.leading_blank_lines, 2);
        assert_eq!(doc.title_page[0].value, "x");
        assert_eq!(doc.blocks.len(), 1);

        let (doc, _) = parse("\n\nFADE IN:\n");
        assert_eq!(doc.leading_blank_lines, 0);
        assert_eq!(doc.blocks[0].blank_lines, 2);
    }

    #[test]
    fn markers_after_a_boneyard_work_in_dialogue() {
        let (doc, _) = parse("JOHN\n/*x*/~la\n/*x*/(beat)\n");
        assert!(matches!(doc.blocks[2].kind, BlockKind::Lyric { .. }));
        assert!(matches!(
            doc.blocks[4].kind,
            BlockKind::Parenthetical { .. }
        ));
    }

    #[test]
    fn deep_emphasis_is_capped() {
        let input = format!("{}x{}", "*a _b ".repeat(50_000), " c_ d*".repeat(50_000));
        let (doc, diagnostics) = parse(&input);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(
            ast::plain_text(content(&doc.blocks[0]))
                .matches('x')
                .count(),
            1
        );
    }

    fn content(block: &Block) -> &[Inline] {
        match &block.kind {
            BlockKind::Action { content, .. } | BlockKind::Dialogue { content } => content,
            other => panic!("unexpected block {other:?}"),
        }
    }

    #[test]
    fn spans_cover_the_construct() {
        let input = "> FADE.\n\nHe **runs**.";
        let (doc, _) = parse(input);
        assert_eq!(doc.blocks[0].span, Span::new(0, 7));
        assert_eq!(doc.blocks[1].span, Span::new(9, input.len()));
        let Inline::Bold { span, .. } = &content(&doc.blocks[1])[1] else {
            panic!("expected bold");
        };
        assert_eq!(&input[span.start..span.end], "**runs**");
    }

    #[test]
    fn unclosed_syntax_is_kept_as_text() {
        let (doc, diagnostics) = parse("/* never closed");
        assert_eq!(ast::plain_text(content(&doc.blocks[0])), "/* never closed");
        assert_eq!(diagnostics[0].code, "fountain::unclosed-boneyard");

        let (doc, diagnostics) = parse("a [[note\n\nmore ]]");
        assert_eq!(ast::plain_text(content(&doc.blocks[0])), "a [[note");
        assert_eq!(diagnostics[0].code, "fountain::unclosed-note");
    }

    #[test]
    fn built_blocks_get_the_prefixes_they_need() {
        let action = |text: &str| BlockKind::Action {
            content: vec![Inline::text(text)],
            forced: false,
        };
        let doc = FountainDoc {
            blocks: vec![
                Block::adjacent(action("Title: not a title page")),
                Block::adjacent(action("INT. HOUSE")),
                Block::new(action("# 1")),
                Block::new(BlockKind::Character {
                    content: vec![Inline::text("John")],
                    forced: false,
                    dual: false,
                    trailing: Vec::new(),
                }),
                Block::adjacent(BlockKind::Dialogue {
                    content: vec![Inline::text("*hi*")],
                }),
                Block::new(BlockKind::Transition {
                    content: vec![Inline::text("Fade.")],
                    forced: false,
                }),
            ],
            ..FountainDoc::default()
        };
        assert_eq!(
            build(&doc),
            "!Title: not a title page\n\n!INT. HOUSE\n\n\\# 1\n\n@John\n\\*hi\\*\n\n> Fade.\n"
        );
    }

    #[test]
    fn built_blocks_stay_what_they_are() {
        let text = |text: &str| vec![Inline::text(text)];
        let action = |lines: [&str; 2]| BlockKind::Action {
            content: vec![
                Inline::text(lines[0]),
                Inline::LineBreak { span: Span::NONE },
                Inline::text(lines[1]),
            ],
            forced: false,
        };
        let doc = FountainDoc {
            blocks: vec![
                Block::adjacent(action(["Foo: x", "Title: y"])),
                Block::new(BlockKind::SceneHeading {
                    content: text("INT. X"),
                    number: Some("1".to_string()),
                    trailing: Vec::new(),
                    forced: false,
                }),
                Block::adjacent(action(["JOHN", "sits"])),
                Block::new(BlockKind::Character {
                    content: text("JOHN"),
                    forced: false,
                    dual: false,
                    trailing: Vec::new(),
                }),
                Block::new(BlockKind::Dialogue {
                    content: text("hi"),
                }),
            ],
            ..FountainDoc::default()
        };
        assert_eq!(
            build(&doc),
            "!Foo: x\nTitle: y\n\nINT. X #1#\n\n!JOHN\nsits\n\nJOHN\nhi\n"
        );
    }

    #[test]
    fn writer_releases_lines_of_an_unfinished_block() {
        struct Sink<'a>(&'a std::cell::RefCell<Vec<u8>>);
        impl std::io::Write for Sink<'_> {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.borrow_mut().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let out = std::cell::RefCell::new(Vec::new());
        let mut writer = Writer::new(Sink(&out));
        writer.write_event(Event::StartAction { forced: false });
        writer.write_event(Event::Text("JOHN".into()));
        writer.write_event(Event::LineBreak);
        assert_eq!(*out.borrow(), b"!JOHN\n");
        writer.write_event(Event::Text("sits".into()));
        writer.write_event(Event::LineBreak);
        assert_eq!(*out.borrow(), b"!JOHN\nsits\n");
    }

    #[test]
    fn writer_does_not_wait_for_finish() {
        let mut out = Vec::new();
        let mut writer = Writer::new(&mut out);
        for event in events("INT. OFFICE - DAY\n\nJohn sits.\n") {
            writer.write_event(event);
        }
        drop(writer);
        assert_eq!(out, b"INT. OFFICE - DAY\n\nJohn sits.\n");
    }
}
