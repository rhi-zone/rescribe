//! Expected results follow DokuWiki's `inc/Parsing` patterns and `wiki:syntax`.

use dokuwiki::{
    Align, Block, DokuwikiDoc, Emit, Event, Image, Inline, LinkLabel, LinkSyntax, ListItem,
    OwnedEvent, Parse, Parsed, Separator, Severity, Span, SpannedParser, StreamingParser,
    TableCell, TableRow, Writer, parse,
};

const SAMPLES: &[&str] = &[
    "",
    "\n\n",
    "Hello **bold //both// ** x** //it// __u__ ''mono **b**''\n",
    "**open\n\nnext** para\n",
    "**a //b** c// d\n",
    "***a*** ''' '' ____ (( [[ {{ %% <code> <nowiki> <sub>",
    "== five ==\n====== one ======\n=== a ===== b ===\n=====\n== **x** ==\r\n",
    "  * a\n    * b\n      - c\n   * d\n  - e\n\ttext\n",
    "  * a\n^ no table ^\n\n\t* tab\n\t\t- deeper\n",
    "  * **a\n  * b** c\n  * <code - f.txt>\nx\n</code> after\n",
    "^ H1 ^ H2 ^ H3 ^\n| a || b |\n|  r|l  |  c  |\n| ::: | x\\\\ y |  |\n",
    "| unclosed | row\n^\n|\n",
    "| **a | b** | [[x|y]] | %%|%% |\n",
    "> a\n>> **b\n>> c**\n> d\n>\n> e\n\n> f\n>   * l\n>   * m\n> | t |\n",
    "> <code>\n> x\n>  > y\n> </code>\n",
    "para\n  pre **x**\n  * still pre\n\n  \n  * dash\n b\n",
    "a\n<code>\nb\n</code>\nc\n",
    "a <code php [enable_line_numbers=\"true\"]>\n\n b\n\n</code> c\n<file py a b.py>x</file>\n",
    "<html><b>x</b></html> y\n\n<HTML>\n<p>\n</HTML>\n<php>1</php>\n",
    "[[a]] [[ b | c ]] [[a|]] [[u|{{ i.png?20x30&right |t}}]] [[x]]] [[y\nz]]\n",
    "{{a.png}} {{ a.png}} {{a.png |T|U}} {{ a?b?c }} {{}} {{rss>http://x/y 5 date}}\n",
    "http://e.org/a_b. (www.e.org), ftp.e.org/x; <a@b.org> \\\\srv\\share\\d x\\\\ y\\\\\nz\n",
    "-> <- <-> => <= <=> >> << -- --- ... (c) (tm) (r) 640x480 :-) FIXME LOLx ~~NOTOC~~\n",
    "x ((note **b** ((in)) y)) z)) ((multi\n\n> para)) w\n",
    " > a\n | b |\n ---- \n ^_^\n >> c\n----\n-----  \n---- x\n",
    "\u{e9}**\u{fc}** \u{65e5}\u{672c}//\u{8a9e}// \u{1f600}\r\nnext\r\n\r\n%%a\r\nb%%\r\n",
    "<nowiki>%% x</nowiki> %%a%%%b %%%% 100%% end",
    "<code>x</code> == y ==\n== z ==\n",
    "^ H |\n| x |\n\n^ a | b ^\n| c |\n\n^ A ^ B ^\n| ::: | x |\n",
    "((x\n  * one\n    * two\n\n| a | b |\n> q ))\n>> r\n----\n  code ))\n\n  more\n))y\n",
    "((\n  * a\n\n\nb\n\n  * c\n)) ((a\n  \nb\n  \n  * c\n))\n",
    "((a\n  * b)) c\n))d\n",
    "((a\n  * b)) c\n",
    "**a ((x\n  * b)) c** d\n)) e** f\n",
    "| ((x\n| n ^\n  * l\n)) | b |\n  dropped\n| c |\n",
    "  * i ((\n  - o\n)) t\n  * j\n",
    "> ((q\n>   * l\n> ))\n",
];

fn stripped(input: &str) -> DokuwikiDoc {
    parse(input).0.strip_spans()
}

fn stream(input: &[u8], chunk: usize) -> Vec<OwnedEvent> {
    let mut events = Vec::new();
    let mut parser = StreamingParser::new(|event: OwnedEvent| events.push(event));
    for chunk in input.chunks(chunk) {
        parser.feed(chunk);
    }
    parser.finish();
    events
}

#[test]
fn emitted_text_parses_to_the_same_tree() {
    for input in SAMPLES {
        let doc = stripped(input);
        let emitted = String::from_utf8(doc.emit()).unwrap();
        assert_eq!(doc, stripped(&emitted), "{input:?}\nemitted {emitted:?}");
    }
}

#[test]
fn reader_and_writer_apis_agree() {
    for input in SAMPLES {
        let events: Vec<_> = dokuwiki::events(input).map(Event::into_owned).collect();
        for chunk in [1, 2, 3, 7, 1000] {
            assert_eq!(
                events,
                stream(input.as_bytes(), chunk),
                "{input:?} by {chunk}"
            );
        }
        let mut writer = Writer::new(Vec::new());
        for event in events {
            writer.write_event(event);
        }
        assert_eq!(writer.finish(), stripped(input).emit(), "{input:?}");
    }
}

#[test]
fn events_have_spans() {
    for input in SAMPLES {
        let mut iter = dokuwiki::events(input);
        let mut items = Vec::new();
        while let Some((event, span)) = iter.next_with_span() {
            assert!(
                span.start <= span.end && input.get(span.start..span.end).is_some(),
                "{input:?}: {event:?} at {span:?}"
            );
            items.push((event.into_owned(), span));
        }
        let diagnostics = iter.take_diagnostics();
        assert_eq!(diagnostics, parse(input).1, "{input:?}");
        for chunk in [1, 7, 1000] {
            let (mut events, mut found) = (Vec::new(), Vec::new());
            let mut parser = SpannedParser::new(|parsed: Parsed| match parsed {
                Parsed::Event(event, span) => events.push((event, span)),
                Parsed::Diagnostic(diagnostic) => found.push(diagnostic),
            });
            for chunk in input.as_bytes().chunks(chunk) {
                parser.feed(chunk);
            }
            parser.finish();
            assert_eq!(items, events, "{input:?} by {chunk}");
            assert_eq!(diagnostics, found, "{input:?} by {chunk}");
        }
    }
    let input = "x\n\n> a **b\n> c**\n";
    let mut iter = dokuwiki::events(input);
    let bold = std::iter::from_fn(|| iter.next_with_span())
        .find(|(event, _)| *event == Event::EndBold)
        .map(|(_, span)| &input[span.start..span.end]);
    assert_eq!(bold, Some("**b\n> c**"));
}

#[test]
fn footnotes_hold_blocks() {
    let doc = stripped("((x\n  * one\n| t |\n> q))\n----\n  code\ny)) z");
    let [Block::Paragraph { inlines, .. }] = doc.blocks.as_slice() else {
        panic!("{doc:?}");
    };
    let [Inline::Footnote(content, _), Inline::Text(after, _)] = inlines.as_slice() else {
        panic!("{inlines:?}");
    };
    assert_eq!(after, " z");
    let kinds: Vec<_> = content
        .iter()
        .map(|inline| match inline {
            Inline::Text(s, _) => s.as_str(),
            Inline::Embedded(block) => match **block {
                Block::List { .. } => "list",
                Block::Table { .. } => "table",
                Block::Blockquote { .. } => "quote",
                Block::HorizontalRule(_) => "rule",
                Block::Preformatted { .. } => "code",
                _ => "?",
            },
            _ => "?",
        })
        .collect();
    // The list takes the line end before `| t |` with it, so that isn't a table.
    assert_eq!(kinds, ["x", "list", "| t |", "quote", "rule", "code", "y"]);
}

#[test]
fn table_heads_count_every_separator() {
    let heads = |input: &str| match stripped(input).blocks.as_slice() {
        [Block::Table { rows, .. }] => rows
            .iter()
            .map(|row| (row.is_header, row.closed_by))
            .collect::<Vec<_>>(),
        blocks => panic!("{input:?}: {blocks:?}"),
    };
    let (header, data) = (Some(Separator::Header), Some(Separator::Data));
    assert_eq!(heads("^ H |\n| x |\n"), [(false, data), (false, data)]);
    assert_eq!(heads("^ a | b ^\n| c |\n"), [(true, header), (false, data)]);
    assert_eq!(heads("^ a ^ b\n"), [(true, None)]);
}

#[test]
fn indented_line_after_a_table_is_reported() {
    let (_, diagnostics) = parse("| a |\n  b\n| c |\n");
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code == "dokuwiki::indented-after-table" && d.severity == Severity::Warning)
    );
}

#[test]
fn rules_have_nothing_after_them() {
    assert!(matches!(
        stripped("----\n").blocks[..],
        [Block::HorizontalRule(_)]
    ));
    assert!(matches!(
        stripped("---- \n").blocks[..],
        [Block::Paragraph { .. }]
    ));
}

const NONE: Span = Span::NONE;

fn paragraph(inlines: Vec<Inline>) -> Block {
    Block::Paragraph {
        inlines,
        span: NONE,
    }
}

fn round_trip(blocks: Vec<Block>) -> (String, Vec<Block>) {
    let emitted = String::from_utf8(DokuwikiDoc { blocks }.emit()).unwrap();
    let blocks = stripped(&emitted).blocks;
    (emitted, blocks)
}

/// Joins text and literal text, which only differ in how they are protected.
fn simplify(inlines: &[Inline]) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::new();
    for inline in inlines {
        let (Inline::Text(s, _) | Inline::Nowiki { content: s, .. }) = inline else {
            out.push(match inline {
                Inline::Bold(c, _) => Inline::Bold(simplify(c), NONE),
                Inline::Italic(c, _) => Inline::Italic(simplify(c), NONE),
                Inline::Underline(c, _) => Inline::Underline(simplify(c), NONE),
                Inline::Strikethrough(c, _) => Inline::Strikethrough(simplify(c), NONE),
                Inline::Superscript(c, _) => Inline::Superscript(simplify(c), NONE),
                Inline::Subscript(c, _) => Inline::Subscript(simplify(c), NONE),
                Inline::Code(c, _) => Inline::Code(simplify(c), NONE),
                Inline::Footnote(c, _) => Inline::Footnote(simplify(c), NONE),
                other => other.clone(),
            });
            continue;
        };
        if s.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(Inline::Text(last, _)) => last.push_str(s),
            _ => out.push(Inline::Text(s.clone(), NONE)),
        }
    }
    out
}

/// Every construct, next to and around text that starts and ends with delimiter characters.
#[test]
fn delimiters_at_text_edges_stay_text() {
    type Wrap = fn(Vec<Inline>, Span) -> Inline;
    const FORMATS: [Wrap; 7] = [
        Inline::Bold,
        Inline::Italic,
        Inline::Underline,
        Inline::Strikethrough,
        Inline::Superscript,
        Inline::Subscript,
        Inline::Code,
    ];
    let link = |url: &str, syntax| Inline::Link {
        url: url.to_string(),
        label: None,
        syntax,
        span: NONE,
    };
    for edge in [
        "", "*", "/", "_", "'", "(", ")", "[", "]", "{", "}", "%", "<", ">", "\\", "=", "-", ".",
        ":", "~", "|", "^", "**", "//", "__", "''", "((", "))", "[[", "]]", "{{", "}}", "%%", "<<",
        ">>", "\\\\", "==", "----", "~~",
    ] {
        let text = || Inline::literal(&format!("{edge}x{edge}"), false);
        let mut nodes = vec![
            link("u", LinkSyntax::Bracket),
            link("u]", LinkSyntax::Bracket),
            link("http://e.org/a", LinkSyntax::Bare),
            link("a@b.org", LinkSyntax::Email),
            Inline::Image(Image {
                url: "i.png".to_string(),
                params: None,
                alt: None,
                align: None,
                span: NONE,
            }),
            Inline::LineBreak(NONE),
            Inline::SoftBreak(NONE),
            Inline::Nowiki {
                content: "n".to_string(),
                tag: false,
                span: NONE,
            },
            Inline::Footnote(text(), NONE),
        ];
        for source in ["->", "<=", "--", "...", "640x480"] {
            nodes.push(Inline::Entity(source.to_string(), NONE));
        }
        for source in [":-)", "FIXME"] {
            nodes.push(Inline::Smiley(source.to_string(), NONE));
        }
        for (i, outer) in FORMATS.iter().enumerate() {
            nodes.push(outer(text(), NONE));
            nodes.push(outer(vec![link("http://e.org/a", LinkSyntax::Bare)], NONE));
            for (j, inner) in FORMATS.iter().enumerate() {
                if i != j {
                    nodes.push(outer(vec![inner(text(), NONE)], NONE));
                }
            }
        }
        for node in nodes {
            let is_footnote = matches!(node, Inline::Footnote(..));
            let is_soft_break = matches!(node, Inline::SoftBreak(_));
            let mut inlines = text();
            inlines.push(node);
            inlines.extend(text());
            let expected = simplify(&inlines);

            let check = |block: Block, content: fn(&Block) -> &[Inline]| {
                let (emitted, blocks) = round_trip(vec![block]);
                assert_eq!(blocks.len(), 1, "{expected:?}\nemitted {emitted:?}");
                assert_eq!(
                    expected,
                    simplify(content(&blocks[0])),
                    "emitted {emitted:?}"
                );
            };
            check(paragraph(inlines.clone()), |block| match block {
                Block::Paragraph { inlines, .. } => inlines,
                _ => &[],
            });
            check(
                Block::Blockquote {
                    children: vec![paragraph(inlines.clone())],
                    span: NONE,
                },
                |block| match block {
                    Block::Blockquote { children, .. } => match children.as_slice() {
                        [Block::Paragraph { inlines, .. }] => inlines,
                        _ => &[],
                    },
                    _ => &[],
                },
            );
            if !is_footnote {
                check(
                    paragraph(vec![Inline::Footnote(inlines.clone(), NONE)]),
                    |block| match block {
                        Block::Paragraph { inlines, .. } => match inlines.as_slice() {
                            [Inline::Footnote(inlines, _)] => inlines,
                            _ => &[],
                        },
                        _ => &[],
                    },
                );
            }
            if is_soft_break {
                continue;
            }
            check(
                Block::List {
                    ordered: false,
                    items: vec![ListItem {
                        inlines: inlines.clone(),
                        children: Vec::new(),
                        span: NONE,
                    }],
                    span: NONE,
                },
                |block| match block {
                    Block::List { items, .. } => &items[0].inlines,
                    _ => &[],
                },
            );
            check(
                Block::Table {
                    rows: vec![TableRow {
                        cells: vec![TableCell {
                            inlines,
                            is_header: false,
                            align: None,
                            colspan: 1,
                            continues_above: false,
                            span: NONE,
                        }],
                        is_header: false,
                        closed_by: Some(Separator::Data),
                        span: NONE,
                    }],
                    span: NONE,
                },
                |block| match block {
                    Block::Table { rows, .. } if rows[0].cells.len() == 1 => {
                        &rows[0].cells[0].inlines
                    }
                    _ => &[],
                },
            );
        }
    }
}

#[test]
fn values_with_closing_delimiters_stay_whole() {
    let text = |s: &str| Inline::Text(s.to_string(), NONE);
    let code = |content: &str| Block::CodeBlock {
        language: None,
        filename: None,
        options: None,
        content: content.to_string(),
        span: NONE,
    };
    for inlines in [
        vec![Inline::Footnote(vec![text("see Foo (2001)")], NONE)],
        vec![Inline::Footnote(vec![text("f(g(x)) y")], NONE)],
        vec![Inline::Nowiki {
            content: "a%%b</nowiki>c".to_string(),
            tag: false,
            span: NONE,
        }],
        vec![Inline::Bold(vec![text(" a ")], NONE)],
        vec![Inline::Bold(Vec::new(), NONE), text("x")],
    ] {
        let expected = simplify(&inlines);
        let (emitted, blocks) = round_trip(vec![paragraph(inlines)]);
        let [Block::Paragraph { inlines, .. }] = blocks.as_slice() else {
            panic!("{emitted:?}");
        };
        assert_eq!(expected, simplify(inlines), "emitted {emitted:?}");
    }

    let link = Inline::Link {
        url: "a|b]]c".to_string(),
        label: Some(LinkLabel::Text("d]]e".to_string(), NONE)),
        syntax: LinkSyntax::Bracket,
        span: NONE,
    };
    let (emitted, _) = round_trip(vec![paragraph(vec![link, text("x")])]);
    assert_eq!(emitted, "[[a%7Cb%5D%5Dc|d] ]e]]x\n");

    let (emitted, blocks) = round_trip(vec![code("a</code>b")]);
    assert!(
        matches!(&blocks[..], [Block::FileBlock { content, .. }] if content == "a</code>b"),
        "{emitted:?}"
    );
    let both = "a</code>\n</file>b";
    let (emitted, blocks) = round_trip(vec![code(both)]);
    assert!(
        matches!(&blocks[..], [Block::Preformatted { content, .. }] if content == both),
        "{emitted:?}"
    );
    let item = |content: &str| Block::List {
        ordered: false,
        items: vec![ListItem {
            inlines: vec![Inline::Embedded(Box::new(code(content)))],
            children: Vec::new(),
            span: NONE,
        }],
        span: NONE,
    };
    let (emitted, blocks) = round_trip(vec![item(both)]);
    let [Block::List { items, .. }] = blocks.as_slice() else {
        panic!("{emitted:?}");
    };
    assert_eq!(
        dokuwiki::collect_inline_text(&items[0].inlines),
        both,
        "{emitted:?}"
    );
}

#[test]
fn a_format_inside_itself_is_written_once() {
    let text = |s: &str| Inline::Text(s.to_string(), NONE);
    let inner = Inline::Bold(vec![text("c")], NONE);
    let note = Inline::Footnote(vec![text("b "), inner, text(" d")], NONE);
    let (emitted, _) = round_trip(vec![paragraph(vec![Inline::Bold(
        vec![text("a"), note],
        NONE,
    )])]);
    assert_eq!(emitted, "**a((b c d))**\n");
}

#[test]
fn code_in_a_quote_stays_in_it() {
    let code = Block::CodeBlock {
        language: None,
        filename: None,
        options: None,
        content: ">>> x\n> y".to_string(),
        span: NONE,
    };
    let (emitted, blocks) = round_trip(vec![Block::Blockquote {
        children: vec![code],
        span: NONE,
    }]);
    let [Block::Blockquote { children, .. }] = blocks.as_slice() else {
        panic!("{emitted:?}");
    };
    assert!(
        matches!(&children[..], [Block::CodeBlock { content, .. }] if content == " >>> x\n > y"),
        "{emitted:?}"
    );
}

#[test]
fn markers_without_partners_are_text() {
    for input in [
        "** a **",
        "a ** b",
        "**a\n\nb**",
        "((a",
        "[[a",
        "{{a",
        "%%a",
        "<code>a",
    ] {
        let Block::Paragraph { inlines, .. } = &parse(input).0.blocks[0] else {
            panic!("{input:?}");
        };
        assert!(
            inlines.iter().all(|i| matches!(i, Inline::Text(..))),
            "{input:?}: {inlines:?}"
        );
    }
}

#[test]
fn a_format_must_close_before_the_one_around_it() {
    let doc = stripped("**a //b** c//");
    let text = |s: &str| Inline::Text(s.to_string(), Span::NONE);
    assert_eq!(
        doc.blocks,
        [Block::Paragraph {
            inlines: vec![Inline::Bold(vec![text("a //b")], Span::NONE), text(" c//")],
            span: Span::NONE,
        }]
    );
}

#[test]
fn headlines_are_plain_text() {
    let doc = stripped("==== a **b** ===\n");
    assert_eq!(
        doc.blocks,
        [Block::Heading {
            level: 3,
            text: "a **b**".to_string(),
            span: Span::NONE,
        }]
    );
}

#[test]
fn table_cells() {
    let (doc, _) = parse("^ H ^ I ^ J ^\n|  a|b  |  c  |\n| d || ::: |\n");
    let [Block::Table { rows, .. }] = doc.blocks.as_slice() else {
        panic!("{doc:?}");
    };
    assert_eq!(
        rows.iter().map(|r| r.is_header).collect::<Vec<_>>(),
        [true, false, false]
    );
    assert_eq!(
        rows[1].cells.iter().map(|c| c.align).collect::<Vec<_>>(),
        [Some(Align::Right), Some(Align::Left), Some(Align::Center)]
    );
    assert_eq!(rows[2].cells.len(), 2);
    assert_eq!(rows[2].cells[0].colspan, 2);
    assert!(rows[2].cells[1].continues_above);
}

#[test]
fn spans_cover_delimiters_and_map_through_quote_prefixes() {
    let input = "x\n\n> a\n> **b\n> c** [[u|v]]\n";
    let (doc, _) = parse(input);
    let Block::Blockquote { children, span } = &doc.blocks[1] else {
        panic!("{doc:?}");
    };
    assert_eq!(&input[span.start..span.end], "> a\n> **b\n> c** [[u|v]]");
    let Block::Paragraph { inlines, .. } = &children[0] else {
        panic!("{children:?}");
    };
    let Inline::Bold(_, span) = &inlines[2] else {
        panic!("{inlines:?}");
    };
    assert_eq!(&input[span.start..span.end], "**b\n> c**");
    let Some(Inline::Link { span, syntax, .. }) = inlines.last() else {
        panic!("{inlines:?}");
    };
    assert_eq!(*syntax, LinkSyntax::Bracket);
    assert_eq!(&input[span.start..span.end], "[[u|v]]");
}

#[test]
fn repeated_openers_and_deep_nesting_terminate() {
    for unit in [
        "[",
        "(",
        "{",
        "%",
        ">",
        "=",
        "^",
        "|",
        "<",
        "*",
        "'",
        "\\",
        "~",
        "**a ",
        "//a**b",
        "((",
        "[[a ",
        "((x\n  * a))\n",
        "((\n> a\n",
        "{{a ",
        "<code>",
        "<sub>a",
        "> ",
        "www.",
        "<a@",
        "|| ",
    ] {
        let input = unit.repeat(20_000);
        let doc = stripped(&input);
        assert_eq!(
            doc,
            stripped(&String::from_utf8(doc.emit()).unwrap()),
            "{unit:?}"
        );
        let events: Vec<_> = dokuwiki::events(&input).map(Event::into_owned).collect();
        assert_eq!(events, stream(input.as_bytes(), 100), "{unit:?}");
    }
}

#[test]
fn events_are_delivered_as_blocks_complete() {
    let mut count = 0;
    let mut parser = StreamingParser::new(|_: OwnedEvent| count += 1);
    parser.feed(b"first paragraph\n\nsecond paragraph, not finished");
    drop(parser);
    assert!(count >= 3);
}

#[test]
fn invalid_utf8_is_replaced_and_reported() {
    let (doc, diagnostics) = DokuwikiDoc::parse(b"a\xff **b**");
    assert_eq!(diagnostics.len(), 1);
    let Block::Paragraph { inlines, .. } = &doc.blocks[0] else {
        panic!("{doc:?}");
    };
    assert!(matches!(&inlines[0], Inline::Text(s, _) if s == "a\u{fffd} "));
    assert!(matches!(
        &inlines[1],
        Inline::Bold(_, Span { start: 3, end: 8 })
    ));
}

#[test]
fn literal_text_survives() {
    for text in [
        "**a** //b// [[c]] {{d}} ((e)) %%f%% 100%%",
        "http://x.org 640x480 a -- b :-) </nowiki> <code>x</code> == y ==",
        "a|b^c",
    ] {
        let doc = DokuwikiDoc {
            blocks: vec![Block::Paragraph {
                inlines: Inline::literal(text, true),
                span: Span::NONE,
            }],
        };
        let parsed = stripped(&String::from_utf8(doc.emit()).unwrap());
        let [Block::Paragraph { inlines, .. }] = parsed.blocks.as_slice() else {
            panic!("{text:?}: {parsed:?}");
        };
        assert_eq!(dokuwiki::collect_inline_text(inlines), text);
    }
}

#[cfg(feature = "rescribe")]
#[test]
fn documents_round_trip_through_rescribe() {
    for input in SAMPLES {
        let first = dokuwiki::rescribe::parse(input).unwrap().value;
        let emitted = dokuwiki::rescribe::emit(&first).unwrap().value;
        let emitted = String::from_utf8(emitted).unwrap();
        let words = |s: &str| {
            let mut out = String::new();
            for event in dokuwiki::events(s) {
                match event {
                    Event::Text(s) | Event::Nowiki { content: s, .. } => out.push_str(&s),
                    _ => {}
                }
            }
            out.retain(|c| !c.is_whitespace());
            out
        };
        assert_eq!(
            words(input),
            words(&emitted),
            "{input:?}\nemitted {emitted:?}"
        );
    }
}

#[cfg(feature = "rescribe")]
#[test]
fn losses_are_reported() {
    use rescribe_core::{Document, Node};
    use rescribe_std::{node, prop};

    let text = || Node::new(node::TEXT).prop(prop::CONTENT, "x");
    let item = || Node::new(node::LIST_ITEM).child(text());
    let code = |content: &str| Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content);
    let strong = |child: Node| Node::new(node::STRONG).child(child);
    let list = Node::new(node::LIST).prop(prop::ORDERED, true);
    let link = Node::new(node::LINK).prop(prop::URL, "u").child(text());
    for (lossy, node) in [
        (false, list.clone().prop(prop::START, 1i64).child(item())),
        (true, list.prop(prop::START, 5i64).child(item())),
        (false, link.clone()),
        (true, link.prop(prop::TITLE, "t")),
        (
            true,
            Node::new(node::IMAGE)
                .prop(prop::URL, "u")
                .prop(prop::TITLE, "t"),
        ),
        (true, code("a</code>b")),
        (true, Node::new(node::BLOCKQUOTE).child(code("> a"))),
        (false, Node::new(node::BLOCKQUOTE).child(code("a > b"))),
        (
            true,
            strong(Node::new(node::FOOTNOTE_DEF).child(strong(text()))),
        ),
    ] {
        let root = Node::new(node::DOCUMENT).child(node.clone());
        let result = dokuwiki::rescribe::emit(&Document::new().with_content(root)).unwrap();
        assert_eq!(lossy, !result.warnings.is_empty(), "{node:?}");
    }
}
