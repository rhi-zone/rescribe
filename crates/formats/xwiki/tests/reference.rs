//! Behavior taken from the reference implementation: the test suite of
//! `xwiki-rendering-syntax-xwiki20` (which `xwiki/2.1` shares) and the grammar
//! `XWiki21Scanner.jj`.

use xwiki::emit::build;
use xwiki::{Block, Event, Inline, OwnedEvent, Span, StreamingParser, XwikiDoc, parse};

/// Compact rendering of the events, for comparison.
fn outline(source: &str) -> String {
    let mut out = Vec::new();
    for event in xwiki::events(source) {
        let s = format!("{event:?}");
        out.push(match event {
            Event::Text(t) => format!("{t:?}"),
            _ => s
                .replace("Start", "+")
                .replace("End", "-")
                .replace(" { params: [] }", "")
                .replace(", params: []", ""),
        });
    }
    out.join(" ")
}

fn check(source: &str, expected: &str) {
    assert_eq!(outline(source), expected, "source: {source:?}");
}

const SAMPLES: &[&str] = &[
    "",
    "\n\n\n",
    "a\n\n\n\nb\n\n\n",
    "This is **bold** but this is *not*",
    "This is **bold ** not bold** bold",
    "**This is bold and not a list",
    "This is ***bold***",
    "This is ***** not bold",
    "~*~* x",
    "**a//b**c//d",
    "**a\nb//c\n**d//",
    "** a** x\n* b",
    "|=heading 1|=heading 2\n|value 1|value 2",
    "|a|b|",
    "!=a!=b\n!!c!!d",
    "|not table~|\n|not table~|=\n|not table~!!\n|not table~!=",
    "|(%%)(% style=\"background-color:red\" %)Some(%%) text|first line\nsecond line",
    "|(%%)(% class=\"content-wrapper\" %)\n(((\nSome text\n)))",
    "|(((\n(% style=\"color: rgb(6,125,23);\" %)hello\n(%%)~!!!! same cell\n)))",
    "(% class=\"row\" %)|(% class=\"cell\" %)a|(% x=\"y\" %)(((b)))c",
    "(((\n\n\n\n)))\n\n(((\n\n\nContent\n\n\n* List\n\n\n\n)))",
    "((( (((a))) b )))\n)))",
    "* Item\n~= Test",
    "* one (% style=\"color: red\" %)end\n** two",
    "* a\n(% x=\"1\" %)\n* b\n(% y=\"2\" %)\n** c\n*** d\n*1. e\n1. f",
    "* a\n(((\ng\n)))\nb\n** c",
    "***1. deep\n* x",
    "; title1\n: definition1\n:; title2\n:: definition2\n; title3\n: definition3",
    ">line1\n>>line2\n>>>line3\n>>line4\nafter",
    ">\n>a",
    "= Title level 1\n== Title level 2 ==\n=== ===\n= a = b = c",
    "=$= zqpswe 3 ===\n==== zqqswe 4 ====\n ==== zqrswe 5 =====\n====== zqsswe 6 ='====\n",
    "= a~=b (((c))) d =",
    "----\ntext\n-----",
    "[[reference||parameter=\"v~~al~]]u~\"e\"]]\n[[image:reference||parameter=\"v~~al~]]u~\"e\"]]",
    "[[~]~]~|~|\"reference]]\n[[image:~]~]~|~|\"reference]]",
    "[[Link label>>https://www.xwiki.org||data-foo=\"bar~]~]]]\"]]",
    "[[This **is some** caption ~[~[Example~>~>https://www.example.com~]~]\n\n* With a list>>image:image.png]]",
    "**[[//a// **b** | c>>u]] d**",
    "[[image:image.png>>https://xwiki.org]] [[[[image:x]]>>u]]",
    "[[\n\n{{info}}Type here.{{/info}}>>https://www.xwiki.org/]]",
    "http://example.com/a?b=c#d, mailto:a@b.c image:x.png attach:y.txt",
    "http://a[[b http://a{{ c **http://b\n\n**image:c.png\n\nd",
    "(% a=\"b %)something",
    "(% a=~~%) %)something",
    "(% a=\"b\" %)\npara\n\n(% c=\"d\" %)\n\n\npara (% e=\"f\" %)",
    "(% a=\"b\" %)\n= heading =\n(% a=\"b\" %)\n* list",
    "(%%)\n{{toc/}}\n\n****{{toc/}}",
    "a(%%)b****c",
    "* a\n(%%)\nb",
    "{{toc/}}\ntext\n\n{{a}}\n{{a}}x{{/a}}\n{{/a}}\n\n{{b c=\"}}\" /}} z",
    "{{code language=\"rust\" title=\"t\"}}\nfn main() {}\n{{/code}}",
    "{{a}} {{a}} x",
    "((( **x {{{ a {{{ b",
    "This is {{{ver**bat**im}}}\n\n{{{\n~{~{~{ a ~}~}~}\n}}}",
    "line one\\\\ line two\\\\\nthree",
    "image: x http:// ~",
    "a  \n   b\r\nc\rd",
    "  (% a %) b {% %} ( ( (( )) [ [ [[ ]] { { {{ }}",
    "1. x\n\n~1. x\n\n1.x\n\n a ~ b",
    "caf\u{e9}://x ~\u{e9}",
    "(% a=\"b\" %)start of line(%%) c",
    "(% a=\"b\" %)**c** (% d=\"e\" %)(((f)))",
    "a (% a=\"b\" %)c(%%) d\r\n\r\n{{code language=\"x\"}}\r\ny\r\n{{/code}}\r\n",
    "* \n** b\n* \n** c",
    "======= x =======",
];

#[test]
fn formats() {
    check(
        "This is **bold** but this is *not*",
        r#"+Paragraph "This is " +Bold "bold" -Bold " but this is *not*" -Paragraph"#,
    );
    check(
        "This is **bold ** not bold** bold",
        r#"+Paragraph "This is " +Bold "bold " -Bold " not bold" +Bold " bold" -Bold -Paragraph"#,
    );
    check(
        "This is ***bold***",
        r#"+Paragraph "This is " +Bold "*bold" -Bold "*" -Paragraph"#,
    );
    check(
        "This is ***** not bold",
        r#"+Paragraph "This is * not bold" -Paragraph"#,
    );
    check(
        "**a//b**c//",
        r#"+Paragraph +Bold "a" +Italic "b" -Italic -Bold +Italic "c" -Italic -Paragraph"#,
    );
    check(
        "H,,2,,O",
        r#"+Paragraph "H" +Subscript "2" -Subscript "O" -Paragraph"#,
    );
}

#[test]
fn escapes_in_references() {
    check(
        "[[reference||parameter=\"v~~al~]]u~\"e\"]]",
        concat!(
            r#"+Paragraph +Link { url: "reference", params: [("parameter", "v~al]]u\"e")], "#,
            "freestanding: false } -Link -Paragraph"
        ),
    );
}

#[test]
fn list_ends_format_before_nested_list() {
    check(
        "* one (% style=\"color: red\" %)end\n** two",
        concat!(
            r#"+List { ordered: false } +ListItem +Paragraph "one " "#,
            r#"+Format { params: [("style", "color: red")] } "end" -Format -Paragraph "#,
            r#"+List { ordered: false } +ListItem +Paragraph "two" -Paragraph -ListItem -List "#,
            "-ListItem -List"
        ),
    );
}

#[test]
fn trailing_pipe_starts_a_cell() {
    let (doc, _) = parse("|a|b|");
    let Block::Table { rows, .. } = &doc.blocks[0] else {
        panic!("expected a table: {doc:?}");
    };
    assert_eq!(rows[0].cells.len(), 3);
}

#[test]
fn macro_is_inline_if_text_follows() {
    check(
        "{{toc/}}\n\n{{toc/}}\ntext",
        concat!(
            r#"MacroBlock { name: "toc", params: "", content: None, closed: true } +Paragraph "#,
            r#"MacroInline { name: "toc", params: "", content: None, closed: true } "#,
            r#"SoftBreak "text" -Paragraph"#
        ),
    );
}

#[test]
fn round_trip() {
    for source in SAMPLES {
        let doc = parse(source).0.strip_spans();
        let (emitted, diagnostics) = xwiki::emit::emit_with_diagnostics(&doc);
        assert_eq!(diagnostics, [], "source: {source:?}");
        let emitted = String::from_utf8(emitted).expect("UTF-8");
        let again = parse(&emitted).0;
        assert_eq!(
            doc.blocks,
            again.strip_spans().blocks,
            "source: {source:?}\nemitted: {emitted:?}"
        );
    }
}

#[test]
fn readers_agree() {
    for source in SAMPLES {
        let events: Vec<OwnedEvent> = xwiki::events(source).map(Event::into_owned).collect();
        for size in [1, 2, 3, 7, 64] {
            let mut streamed = Vec::new();
            let mut parser = StreamingParser::new(|e: OwnedEvent| streamed.push(e));
            for chunk in source.as_bytes().chunks(size) {
                parser.feed(chunk);
            }
            parser.finish();
            assert_eq!(events, streamed, "source: {source:?}, chunks of {size}");
        }
        let collected = xwiki::events::collect_doc_from_events(events);
        assert_eq!(
            collected.strip_spans().blocks,
            parse(source).0.strip_spans().blocks,
            "source: {source:?}"
        );
    }
}

#[test]
fn writer_matches_emit() {
    for source in SAMPLES {
        let mut writer = xwiki::Writer::new(Vec::new());
        for event in xwiki::events(source) {
            writer.write_event(event);
        }
        let written = String::from_utf8(writer.finish()).expect("UTF-8");
        assert_eq!(written, build(&parse(source).0), "source: {source:?}");
    }
}

#[test]
fn depth_and_repetition() {
    let n = 50_000;
    for unit in [
        "(((",
        "[[",
        "{{a ",
        "{{a \"",
        "{{{",
        "(%",
        "**",
        "//**",
        ">",
        "*",
        "|",
        "= ",
        "((( * a\n",
        "[[image:",
        "[[a [[image:x]]",
        "a-",
        "a:",
        "~",
        "{{a}}",
        ")))",
        "|(((",
    ] {
        let source = format!("{} x\n", unit.repeat(n));
        let (doc, _) = parse(&source);
        assert_eq!(doc.span.end, source.len());
        let emitted = build(&doc);
        assert!(emitted.len() < 4 * source.len(), "{unit:?} grows");
        drop::<XwikiDoc>(doc.strip_spans());
        assert!(xwiki::events(&source).count() > 0);
    }
}

#[test]
fn parameters_at_line_start_apply_to_text() {
    check(
        "(% a=\"b\" %)c(%%) d",
        concat!(r#"+Paragraph +Format { params: [("a", "b")] } "c" -Format " d" -Paragraph"#),
    );
}

#[test]
fn spans_of_blank_lines() {
    let span = |source: &str| {
        let (doc, _) = parse(source);
        doc.blocks.iter().find_map(|b| match b {
            Block::EmptyLines { count, span } => Some((*count, *span)),
            _ => None,
        })
    };
    assert_eq!(span("a\r\n\r\n\r\nb"), Some((1, Span::new(5, 7))));
    assert_eq!(span("a\n\n\n\nb"), Some((2, Span::new(3, 5))));
    assert_eq!(span("a\n\n\n\n"), Some((3, Span::new(2, 5))));
    assert_eq!(span("= a =\n\n\nb"), Some((1, Span::new(7, 8))));
}

#[test]
fn normalizations_are_reported() {
    for (source, code) in [
        ("======= x =======", "xwiki::heading-level"),
        ("a (%%)b", "xwiki::empty-format"),
        ("a **b", "xwiki::unclosed-format"),
        ("a ****b", "xwiki::empty-format"),
    ] {
        let codes: Vec<_> = parse(source).1.iter().map(|d| d.code).collect();
        assert_eq!(codes, [code], "source: {source:?}");
    }
    assert_eq!(parse("a **b** (% c=\"d\" %)e").1, []);
}

#[test]
fn every_reader_gives_the_diagnostics() {
    let source = "a ****b\n\n{{{c";
    let expected = parse(source).1;
    assert_eq!(expected.len(), 2);

    let mut events = xwiki::events(source);
    events.by_ref().for_each(drop);
    assert_eq!(events.take_diagnostics(), expected);

    let mut parser = StreamingParser::new(|_: OwnedEvent| {});
    let mut found = Vec::new();
    for chunk in source.as_bytes().chunks(3) {
        parser.feed(chunk);
        found.extend_from_slice(parser.diagnostics());
    }
    found.extend(parser.finish_with_diagnostics());
    assert_eq!(found, expected);
}

/// Content that the closer would join, or that swallows it.
const AWKWARD: &[&str] = &[
    "\\textbf{x}",
    "a~",
    "a~}",
    "~{{{",
    "}}}",
    "{{{",
    "{{The TeX}book}",
    "x{{/code}}y",
    "{{code}}",
    "{{code}}~",
    "* ## ** //",
];

fn text_of(blocks: &[Block]) -> String {
    let mut text = String::new();
    for block in blocks {
        match block {
            Block::CodeBlock { content, .. } | Block::VerbatimBlock { content, .. } => {
                text.push_str(content);
            }
            Block::Paragraph { inlines, .. } => {
                for inline in inlines {
                    match inline {
                        Inline::Macro {
                            content: Some(content),
                            ..
                        } => text.push_str(content),
                        inline => text.push_str(&xwiki::emit::collect_inline_text(
                            std::slice::from_ref(inline),
                        )),
                    }
                }
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    text
}

#[test]
fn preformatted_content_survives() {
    let span = Span::NONE;
    let paragraph = |inlines| Block::Paragraph {
        inlines,
        params: Vec::new(),
        span,
    };
    for &content in AWKWARD {
        let blocks = [
            Block::VerbatimBlock {
                content: content.into(),
                params: Vec::new(),
                closed: true,
                span,
            },
            Block::CodeBlock {
                content: content.into(),
                language: None,
                params: Vec::new(),
                closed: true,
                span,
            },
            paragraph(vec![
                Inline::Verbatim {
                    content: content.into(),
                    closed: true,
                    span,
                },
                Inline::Text(" b".into(), span),
            ]),
        ];
        for block in blocks {
            let expected = text_of(std::slice::from_ref(&block)) + "after";
            let doc = XwikiDoc {
                blocks: vec![block, paragraph(vec![Inline::Text("after".into(), span)])],
                span,
            };
            let emitted = build(&doc);
            assert_eq!(text_of(&parse(&emitted).0.blocks), expected, "{emitted:?}");
        }
    }
}

#[test]
fn unwritable_macros_are_reported() {
    let doc = |content: &str| XwikiDoc {
        blocks: vec![Block::MacroBlock {
            name: "html".into(),
            params: String::new(),
            content: Some(content.into()),
            closed: true,
            span: Span::NONE,
        }],
        span: Span::NONE,
    };
    let (_, diagnostics) = xwiki::emit::emit_with_diagnostics(&doc("<b>{{ x }}</b>"));
    assert_eq!(diagnostics, []);
    let (emitted, diagnostics) = xwiki::emit::emit_with_diagnostics(&doc("{{x y}<b>"));
    assert_eq!(diagnostics.len(), 1);
    assert!(text_of(&parse(&emitted).0.blocks).contains("{{x y}<b>"));
}
