//! Expectations are taken from haddock-library's `ParserSpec.hs` and from the
//! markup chapter of the Haddock documentation, unless noted otherwise.

use haddock_fmt::{
    Block, Event, HaddockDoc, Inline, OwnedEvent, Span, StreamingParser, Writer, build, events,
    parse, parse_bytes,
};

/// Compact rendering of the structure of a document.
fn show(input: &str) -> String {
    let mut out = String::new();
    blocks(&parse(input).0.blocks, &mut out);
    out
}

fn blocks(list: &[Block], out: &mut String) {
    for block in list {
        match block {
            Block::Heading { level, inlines, .. } => {
                *out += &format!("h{level}(");
                inline(inlines, out);
            }
            Block::Paragraph { inlines, .. } => {
                *out += "p(";
                inline(inlines, out);
            }
            Block::CodeBlock { content, .. } => *out += &format!("bird({content}"),
            Block::AtCodeBlock { inlines, .. } => {
                *out += "at(";
                inline(inlines, out);
            }
            Block::UnorderedList { items, .. } | Block::OrderedList { items, .. } => {
                *out += "list(";
                for item in items {
                    *out += "(";
                    blocks(&item.blocks, out);
                    *out += ")";
                }
            }
            Block::DefinitionList { items, .. } => {
                *out += "defs(";
                for item in items {
                    *out += "[";
                    inline(&item.term, out);
                    *out += "](";
                    blocks(&item.blocks, out);
                    *out += ")";
                }
            }
            Block::DocTest {
                expression, result, ..
            } => *out += &format!("test({expression}|{}", result.as_deref().unwrap_or("-")),
            Block::Property { content, .. } => *out += &format!("prop({content}"),
            Block::Since { version, .. } => *out += &format!("since({version}"),
            Block::Table { header, body, .. } => {
                *out += &format!("table[{}](", header.len());
                for row in header.iter().chain(body) {
                    *out += "(";
                    for cell in &row.cells {
                        *out += &format!("{}x{}:", cell.colspan, cell.rowspan);
                        inline(&cell.inlines, out);
                        *out += ";";
                    }
                    *out += ")";
                }
            }
        }
        *out += ")";
    }
}

fn inline(list: &[Inline], out: &mut String) {
    for item in list {
        match item {
            Inline::Text(text, _) => *out += text,
            Inline::Code(children, _) => wrap("code", children, out),
            Inline::Strong(children, _) => wrap("b", children, out),
            Inline::Emphasis(children, _) => wrap("i", children, out),
            Inline::Identifier { name, .. } => *out += &format!("{{id {name}}}"),
            Inline::ModuleLink { module, label, .. } => {
                wrap(
                    &format!("mod {module}"),
                    label.as_deref().unwrap_or_default(),
                    out,
                );
            }
            Inline::Link { url, label, .. } => wrap(&format!("a {url}"), label, out),
            Inline::Image { url, alt, .. } => wrap(&format!("img {url}"), alt, out),
            Inline::Anchor(name, _) => *out += &format!("{{#{name}}}"),
            Inline::MathInline(tex, _) => *out += &format!("{{math {tex}}}"),
            Inline::MathDisplay(tex, _) => *out += &format!("{{display {tex}}}"),
        }
    }
}

fn wrap(name: &str, children: &[Inline], out: &mut String) {
    *out += &format!("{{{name}");
    if !children.is_empty() {
        *out += ":";
        inline(children, out);
    }
    *out += "}";
}

const CASES: &[(&str, &str)] = &[
    // Text
    ("foo b&#97;r &#x3bb;", "p(foo bar λ)"),
    ("a \\/b\\/ \\\\ c", "p(a /b/ \\ c)"),
    ("foo\n>bar\n* baz\n= x", "p(foo\n>bar\n* baz\n= x)"),
    ("a\n \t \nb", "p(a)p(b)"),
    // Identifiers
    ("x 'foo' `Foo.bar'", "p(x {id foo} {id Foo.bar})"),
    ("don't use apostrophe's", "p(don't use apostrophe's)"),
    (
        "x ``infix`` 'foo'' ''foo'",
        "p(x {id `infix`} {id foo'} '{id foo})",
    ),
    (
        "x v'f' '(<|>)' 'F..' '()'",
        "p(x {id f} {id (<|>)} {id F..} {id ()})",
    ),
    ("'DbModule'/'DbUnitId'", "p({id DbModule}/{id DbUnitId})"),
    // Links and images
    (
        "x <http://e.com/ some link>",
        "p(x {a http://e.com/:some link})",
    ),
    ("<http://examp\\>le.com>", "p({a http://examp>le.com})"),
    ("\"x\"<u>", "p(\"x\"{a u})"),
    ("<foo bar\nbaz>", "p(<foo bar\nbaz>)"),
    ("x [some /e/](url)", "p(x {a url:some {i:e}})"),
    ("[label]\n  (url) x", "p({a url:label} x)"),
    ("x [some label]( url)", "p(x [some label]( url))"),
    ("x http://e.com/, y", "p(x {a http://e.com/}, y)"),
    (
        "![a /b/](url) <<b a z>>",
        "p({img url:a {i:b}} {img b:a z})",
    ),
    (
        "\"Foo.Bar#x-y\" \"Hello.\" \"a\"",
        "p({mod Foo.Bar#x-y} \"Hello.\" \"a\")",
    ),
    ("[l](\"M.N\") [l](\"M.\")", "p({mod M.N:l} {a \"M.\":l})"),
    // Other markup
    ("Hello #a# #b c# ##", "p(Hello {#a} #b c# ##)"),
    ("/foo\nbar/", "p(/foo\nbar/)"),
    ("x // y", "p(x // y)"),
    ("see a\\[[1](url)]", "p(see a[{a url:1}])"),
    ("/a\\/b/", "p({i:a/b})"),
    ("x @/foo/ \\@@", "p(x {code:{i:foo} @})"),
    ("____", "p(____)"),
    ("__/a/__ __bo\\__ld__", "p({b:{i:a}} {b:bo__ld})"),
    ("a \\(x^2\\) \\[y\nz\\]", "p(a {math x^2} {display y\nz})"),
    ("a\\(x\\)", "p(a(x))"),
    // Delimiters pair up regardless of what is between them.
    ("x /a @b/ c@", "p(x {i:a @b} c@)"),
    // Code blocks
    ("@foo@", "at(foo)"),
    ("@\nfoo\n\n\\@\n@", "at(foo\n\n@)"),
    ("@\nfoo", "p(@\nfoo)"),
    (" @\n hello\n\n world\n @", "at(hello\n\nworld)"),
    ("@\n  a\n@\ntext", "at(  a)p(text)"),
    (">foo\n>  bar", "bird(foo\n  bar)"),
    ("> foo\n>\n> /b/", "bird(foo\n\n/b/)"),
    // Examples and properties
    (
        ">>> fib 5\n5\n<BLANKLINE>\nx\n>>> y\n\nz",
        "test(fib 5|5\n\nx)test(y|-)p(z)",
    ),
    ("   >>> foo\n    bar\n b", "test(foo| bar\n b)"),
    ("prop> 23 == 23\nprop>  x ", "prop(23 == 23)prop(x)"),
    // Lists
    (" * one\n * two", "list((p(one))(p(two)))"),
    ("* a\n  b\n* c\nd", "list((p(a\n  b))(p(c\nd)))"),
    (
        "* a\n\n- b\n\n1. c\n\n(2) d",
        "list((p(a))(p(b)))list((p(c))(p(d)))",
    ),
    (
        "* foo\n\n    * bar\n\n        * baz\n        qux",
        "list((p(foo)list((p(bar)list((p(baz\nqux)))))))",
    ),
    (
        "* foo\n\n    * bar\n\n        * qux\nquux",
        "list((p(foo)list((p(bar))))(p(qux\nquux)))",
    ),
    (
        "     * foo\n     * bar\n\n         * quux\n\n     * baz",
        "list((p(foo))(p(bar)list((p(quux))))(p(baz)))",
    ),
    (
        "* foo\n\n    @\n    a\n\n    b\n    @",
        "list((p(foo)at(a\n\nb)))",
    ),
    ("* foo\n\n    @\n    a\n\nb", "list((p(foo)p(@\na)))p(b)"),
    ("* a\n\n\n    b", "list((p(a)))p(b)"),
    ("*", "list(())"),
    (
        "[a]: foo\n\n    [b] bar",
        "defs([a](p(foo)defs([b](p(bar)))))",
    ),
    (
        "[/foo/]: @x@\n[bar]:",
        "defs([{i:foo}](p({code:x}))[bar]())",
    ),
    ("[label](url)\n\nfoo", "p({a url:label})p(foo)"),
    // Headings
    ("= Header 1\nHello.", "h1(Header 1)p(Hello.)"),
    ("= H =\n======= x", "h1(H =)h6(= x)"),
    ("=", "p(=)"),
    // Metadata
    ("@since 0.5.0 \t \nx", "since(0.5.0)p(x)"),
    ("@since 0.5.0 foo", "p(@since 0.5.0 foo)"),
    ("@param x y", "p(@param x y)"),
    // Tables
    (
        "+---+---+\n| a | b |\n|   | c |\n+===+===+\n| d     |\n+---+---+",
        "table[1]((1x1:a;1x1:b\nc;)(2x1:d;))",
    ),
    (
        "+---+---+\n| a | b |\n|   +---+\n|   | c |\n+---+---+",
        "table[0]((1x2:a;1x1:b;)(1x1:c;))",
    ),
    (
        "+-----+-----+\n| a   | b   |\n+-----+-----+\n| x | y     |\n+-----+-----+\n\
         | c   | d   |\n+-----+-----+",
        "table[0]((1x1:a;1x1:b;)(2x1:x | y;)(1x1:c;1x1:d;))",
    ),
    // Not a table; haddock-library drops the text.
    ("+---+\n| a |", "p(+---+\n| a |)"),
    ("\n\n", ""),
];

#[test]
fn structure() {
    for (input, expected) in CASES {
        assert_eq!(show(input), *expected, "{input:?}");
    }
}

fn collect(input: &str) -> Vec<OwnedEvent> {
    events(input).map(Event::into_owned).collect()
}

fn write(events: Vec<OwnedEvent>) -> String {
    let mut writer = Writer::new(Vec::new());
    for event in events {
        writer.write_event(event);
    }
    String::from_utf8(writer.finish()).unwrap()
}

#[test]
fn round_trip_and_writers_agree() {
    for (input, _) in CASES {
        let doc = parse(input).0;
        let output = build(&doc);
        assert_eq!(write(collect(input)), output, "{input:?}");
        assert_eq!(
            parse(&output).0.strip_spans(),
            doc.strip_spans(),
            "{input:?} became {output:?}"
        );
    }
}

#[test]
fn streaming_parser_agrees_with_events() {
    for (input, _) in CASES {
        for size in [1, 2, 7] {
            let mut streamed = Vec::new();
            let mut parser = StreamingParser::new(|event| streamed.push(event));
            for chunk in input.as_bytes().chunks(size) {
                parser.feed(chunk);
            }
            parser.finish();
            assert_eq!(streamed, collect(input), "{input:?}");
        }
    }
}

fn text(s: &str) -> Inline {
    Inline::Text(s.into(), Span::NONE)
}

fn paragraph(inlines: Vec<Inline>) -> Block {
    Block::Paragraph {
        inlines,
        span: Span::NONE,
    }
}

/// Texts that look like markup, in the places where they would be.
#[test]
fn text_is_escaped() {
    for s in [
        "* a",
        "- a",
        "1. a",
        "(1) a",
        "[a] b",
        "[a](b)",
        "= a",
        "> a",
        ">>> a",
        "prop> a",
        "@since 1.2",
        "@",
        "+--+",
        " a",
        "a ",
        "a\n\nb",
        "'a'",
        "v'a'",
        "\"A\"",
        "#a#",
        "&#65;",
        "__a__",
        "_",
        "/a/",
        "\\(a\\)",
        "\\[a\\]",
        "http://a.b",
        "<a>",
        "![a](b)",
        "a\n* b\n[c] d",
        "\\",
        "a\n",
        "ab[",
        "[[",
        "[[ab",
        "ab [[ cd",
        "ab[a](b)cd",
        "ab [a] (b) [",
        "[x](\"M\")",
        "x | y",
        "|||||| ++",
        " a \n b ",
        "\na",
        "a]",
    ] {
        let link = |url: &str| Inline::Link {
            url: url.into(),
            label: vec![text("l")],
            syntax: haddock_fmt::LinkSyntax::Markdown,
            span: Span::NONE,
        };
        let module = Inline::ModuleLink {
            module: "M".into(),
            label: Some(vec![text("l")]),
            span: Span::NONE,
        };
        let image = Inline::Image {
            url: "u".into(),
            alt: vec![text("l")],
            syntax: haddock_fmt::ImageSyntax::Markdown,
            span: Span::NONE,
        };
        let cell = |s: &str, colspan| haddock_fmt::TableCell {
            inlines: vec![text(s)],
            colspan,
            rowspan: 1,
            span: Span::NONE,
        };
        let row = |cells| haddock_fmt::TableRow {
            cells,
            span: Span::NONE,
        };
        let list = |blocks| Block::UnorderedList {
            items: vec![haddock_fmt::ListItem {
                marker: haddock_fmt::ListMarker::Asterisk,
                blocks,
                span: Span::NONE,
            }],
            span: Span::NONE,
        };
        for block in [
            paragraph(vec![text(s)]),
            paragraph(vec![text(s), Inline::MathInline("x".into(), Span::NONE)]),
            paragraph(vec![text("x "), Inline::Strong(vec![text(s)], Span::NONE)]),
            paragraph(vec![text(s), link("u"), text(s), link("a]b")]),
            paragraph(vec![text(s), module]),
            paragraph(vec![text(s), image]),
            paragraph(vec![
                text(s),
                Inline::Emphasis(vec![text("["), link("u")], Span::NONE),
            ]),
            list(vec![paragraph(vec![text(s), link("u")])]),
            Block::Table {
                header: vec![],
                body: vec![
                    row(vec![cell("a", 1), cell("b", 1)]),
                    row(vec![cell(s, 2)]),
                    row(vec![cell("c", 1), cell("d", 1)]),
                ],
                span: Span::NONE,
            },
            list(vec![paragraph(vec![text(s)])]),
            list(vec![paragraph(vec![text("x")]), paragraph(vec![text(s)])]),
            Block::Heading {
                level: 1,
                inlines: vec![text(s)],
                span: Span::NONE,
            },
            Block::AtCodeBlock {
                inlines: vec![text(s)],
                fenced: true,
                span: Span::NONE,
            },
        ] {
            let doc = HaddockDoc {
                blocks: vec![block],
                span: Span::NONE,
            };
            let output = build(&doc);
            assert_eq!(parse(&output).0.strip_spans(), doc, "{output:?}");
        }
    }
}

/// Markup that would run into its surroundings becomes text.
#[test]
fn unwritable_markup_keeps_its_text() {
    let math = |tex: &str| Inline::MathInline(tex.into(), Span::NONE);
    let identifier = |name: &str| Inline::Identifier {
        namespace: None,
        open: '\'',
        name: name.into(),
        close: '\'',
        span: Span::NONE,
    };
    let link = |label| Inline::Link {
        url: "u".into(),
        label: vec![label],
        syntax: haddock_fmt::LinkSyntax::Markdown,
        span: Span::NONE,
    };
    for (inlines, expected) in [
        (
            vec![Inline::Emphasis(vec![math("a/b")], Span::NONE)],
            "p({i:a/b})",
        ),
        (
            vec![Inline::Emphasis(vec![math("a+b")], Span::NONE)],
            "p({i:{math a+b}})",
        ),
        (
            vec![text("x"), Inline::Code(vec![math("a@b")], Span::NONE)],
            "p(x{code:a@b})",
        ),
        (vec![link(math("a]b"))], "p({a u:a]b})"),
        (vec![math("a\\")], "p(a\\)"),
        (vec![math("a\nb")], "p({math a b})"),
        (vec![text("["), math("](x")], "p([{math ](x})"),
        (vec![identifier("a"), text("b' c")], "p({id a}b' c)"),
        (vec![identifier("a"), identifier("b")], "p({id a}b)"),
        (vec![identifier("a b")], "p(a b)"),
        (
            vec![Inline::Strong(vec![], Span::NONE), text("* a")],
            "p(* a)",
        ),
    ] {
        let doc = HaddockDoc {
            blocks: vec![paragraph(inlines)],
            span: Span::NONE,
        };
        let output = build(&doc);
        assert_eq!(show(&output), expected, "{output:?}");
    }
}

/// Brackets are escaped only if a link follows.
#[test]
fn brackets_are_not_escaped_needlessly() {
    let input = "see [1], [a\\] (b) and [\n";
    assert_eq!(build(&parse(input).0), input);
}

#[test]
fn writer_passes_on_long_code_blocks() {
    struct Counter<'a>(&'a std::cell::Cell<usize>);
    impl std::io::Write for Counter<'_> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.set(self.0.get() + buf.len());
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let written = std::cell::Cell::new(0);
    let mut writer = Writer::new(Counter(&written));
    writer.write_event(Event::StartAtCodeBlock { fenced: true });
    for _ in 0..1000 {
        writer.write_event(Event::Text("some code\n".into()));
    }
    assert!(written.get() > 5000);
    writer.write_event(Event::EndAtCodeBlock);
    writer.finish();
}

#[test]
fn spans_cover_the_source() {
    let input = "x /é/\r\n\n* a\n\n    b\n    'c'\n";
    let (doc, _) = parse(input);
    let source = |span: Span| &input[span.start..span.end];
    let Block::Paragraph { inlines, span } = &doc.blocks[0] else {
        panic!("{doc:?}");
    };
    assert_eq!(source(*span), "x /é/");
    assert_eq!(source(inlines[1].span()), "/é/");
    let Block::UnorderedList { items, span } = &doc.blocks[1] else {
        panic!("{doc:?}");
    };
    assert_eq!(source(*span), "* a\n\n    b\n    'c'");
    let Block::Paragraph { inlines, .. } = &items[0].blocks[1] else {
        panic!("{doc:?}");
    };
    assert_eq!(source(inlines[1].span()), "'c'");
}

#[test]
fn spans_refer_to_invalid_input() {
    let (doc, _) = parse_bytes(b"\xff\xff /a/");
    let Block::Paragraph { inlines, .. } = &doc.blocks[0] else {
        panic!("{doc:?}");
    };
    assert_eq!(inlines[1].span(), Span::new(3, 6));
}

#[test]
fn malformed_blocks_are_reported() {
    let codes = |input| {
        let (_, diagnostics) = parse(input);
        diagnostics.iter().map(|d| d.code).collect::<Vec<_>>()
    };
    assert_eq!(codes("@\nx"), ["haddock::unclosed-code-block"]);
    assert_eq!(codes("+--+\n|x |"), ["haddock::malformed-table"]);
    assert!(codes("@\nx\n@").is_empty());
}

/// Each of these repeats an opener without a closer, or nests.
#[test]
fn repeated_openers_take_linear_time() {
    for unit in [
        "\"<", "<", "<<", "[", "[a](", "![", "/", "/ ", "__ ", "@", "#", "# ", "'", "'a", "'(",
        "&#", "\\(", "\\[", "@\n", "@\n\n", "* ", "[a]\n", "+--+\n", "http://", "\"A", "`",
    ] {
        let input = unit.repeat(200_000);
        let output = build(&parse(&input).0);
        assert_eq!(write(collect(&input)), output);
    }
    let nested: String = (0..500)
        .map(|depth| format!("{}* a\n\n", "    ".repeat(depth)))
        .collect();
    let doc = parse(&nested).0;
    assert_eq!(parse(&build(&doc)).0.strip_spans(), doc.strip_spans());
}
