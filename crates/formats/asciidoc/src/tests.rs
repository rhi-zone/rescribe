use super::*;

fn blocks(input: &str) -> Vec<Block> {
    parse_str(input).0.strip_spans().blocks
}

fn text(text: &str) -> Inline {
    Inline::Text {
        text: text.into(),
        span: Span::NONE,
    }
}

fn paragraph(inlines: Vec<Inline>) -> Block {
    Block::Paragraph {
        inlines,
        attrs: None,
        span: Span::NONE,
    }
}

fn doc(blocks: Vec<Block>) -> AsciiDoc {
    AsciiDoc {
        blocks,
        span: Span::NONE,
    }
}

fn emitted(blocks: Vec<Block>) -> String {
    String::from_utf8(doc(blocks).emit()).expect("output is UTF-8")
}

/// Sources that cover the constructs of the language.
const SOURCES: &[&str] = &[
    "= Title\nJane Doe <jane@example.org>\nv1.0, 2024-01-01\n:toc:\n:x: a \\\n  b\n\nText {x}.\n",
    "== A\n\nTitle\n-----\n\n[#i.r%o]\n### C ###\n",
    "One *b* _i_ `c` #h# ^s^ ~s~ a**b**c [.x]#y# \"`q`\" '`q`'\nnext +\nline\n",
    "\\*a* \\_b_ \\{x} a -- b ... (C) -> &amp; +*x*+ ++*y*++ $$z$$ pass:q[*w*]\n",
    "https://a.org[t] https://a.org <https://a.org> link:b[t,window=_blank] a@b.org\n",
    "<<id,text>> xref:id[t] [[a]]b footnote:[x] footnote:n[y] footnote:n[] ((t)) (((a,b)))\n",
    "* a\n** b\n+\npara\n\n\n+\nto a\n* c\n\n[]\n. n\n.. m\n",
    "- [x] done\n- [ ] todo\n\nafter\n",
    "a:: b\nc::\nd::: e\nf::\n+\n----\ng\n----\n",
    "4. four\n5. five\n\n[loweralpha]\na. x\n\n<1> callout\n<2> callout\n",
    ".T\n[source,rust]\n----\nfn\n\nmain\n----\n\n```c\nx\n```\n\n literal\n  text\n\n....\nx\n....\n",
    "[quote,A,B]\n____\nq\n____\n\n[verse,A]\na\n  b\n\n[NOTE]\n====\nn\n====\n\nTIP: t\n\n--\no\n--\n",
    "====\n=====\nx\n=====\n====\n\n****\ns\n****\n\n++++\n<b>\n++++\n\n[stem]\n++++\nx\n++++\n",
    "|===\n|a |b\n\n|c |d\n|===\n\n[cols=\"1,a\"]\n|===\n|x\n|* i\n\npara\n2+^.>s|w\\|z\n|===\n",
    ",===\na,\"b \"\"c\"\"\"\n,===\n\n:===\na:b\\:c\n:===\n",
    "// c\n\n////\nd\n////\n\ninclude::x[]\n\nifdef::a[]\nb\nendif::[]\n",
    "image::a.png[Alt,10,20]\n\nvideo::v.mp4[]\n\ntoc::[]\n\n'''\n\n<<<\n\nkbd:[A] btn:[B] menu:C[D]\n",
    "[foo]\n",
    "====\nunclosed\n",
    "\u{c9} x\n\n\u{65e5}\u{672c} *b*\u{a0}_c_\u{a0}d\n\n* \u{e9}\n",
    ":url: https://a.org\n:l: https://b.org[X]\n\n{url}[t] {url}/b[t] {url} {l} image:{url}/x.png[]\n",
    "[%hardbreaks]\nFirst\na+b\n",
    "pass:c[<b>] pass:q[*w*] pass:[<i>] don't {set:x:1} {counter:n}\n",
    "> a\n>\n> * b\n> -- C, D\n\n> lazy\ncontinued\n",
    "\"a\nb\"\n-- C\n",
    "[NOTE]\n* a\n\n[subs=attributes]\n----\n{x}\n----\n",
];

/// The content as text, with formatting and links in brackets. Text is the
/// same however it is escaped.
fn outline(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        let name = match inline {
            Inline::Strong(..) => "strong".to_string(),
            Inline::Emphasis(..) => "emphasis".to_string(),
            Inline::Code(..) => "code".to_string(),
            Inline::Highlight(..) => "highlight".to_string(),
            Inline::Quoted { .. } => "quoted".to_string(),
            Inline::Link { url, .. } => format!("link {url}"),
            Inline::AttributeRef { content, .. } if !content.is_empty() => {
                out.push_str(&outline(content));
                continue;
            }
            Inline::Passthrough { children, .. } if !children.is_empty() => {
                out.push_str(&outline(children));
                continue;
            }
            _ => {
                out.push_str(&tree::plain_text(std::slice::from_ref(inline)));
                continue;
            }
        };
        out.push_str(&format!("⟨{name}:{}⟩", outline(inline.children())));
    }
    out
}

fn outline_of(source: &str) -> String {
    match blocks(source).as_slice() {
        [Block::Paragraph { inlines, .. }] => outline(inlines),
        other => panic!("expected a paragraph from {source:?}, got {other:?}"),
    }
}

/// Text that is or could become part of markup.
const LITERALS: &[&str] = &[
    "*",
    "**",
    "***",
    "ab*",
    "ab**",
    "**ab",
    "ab**cd",
    "ab ** cd",
    "ab***cd",
    "/*",
    "\u{e9}*",
    "\u{65e5}__",
    "_",
    "a__ b",
    "ab __ cd",
    "`",
    "``",
    "```",
    "ab`",
    "#",
    "C## x",
    "^",
    "~",
    "+",
    "a +",
    "++",
    "+++",
    "\\",
    "ab\\",
    "\\\\",
    "\\*",
    "]",
    "a]b",
    "[a]",
    "a^",
    "a=b",
    "a,b",
    "a\"b",
    "it's",
    "\"`",
    "'`",
    "`'",
    "<<",
    ">>",
    "a:b",
    "{x}",
    "{empty}",
    "&amp;",
    "--",
    "...",
    "(C)",
    "https://a.org",
    "a@b.org",
    "((x))",
    "footnote:[x]",
    "pass:c[x]",
];

#[test]
fn round_trips() {
    for source in SOURCES {
        let ast = parse_str(source).0;
        let (out, losses) = emit_with_diagnostics(&ast);
        assert_eq!(losses, [], "{source:?}");
        let out = String::from_utf8(out).expect("output is UTF-8");
        let again = parse_str(&out).0;
        assert_eq!(
            again.strip_spans(),
            ast.strip_spans(),
            "{source:?} -> {out:?}"
        );
    }
}

#[test]
fn events_match_the_tree() {
    for source in SOURCES {
        let events: Vec<_> = events_str(source).collect();
        assert_eq!(events, parse_str(source).0.to_events(), "{source:?}");
    }
}

#[test]
fn first_event_comes_before_the_rest_is_parsed() {
    let input = "para\n\n".repeat(1000);
    let mut events = events_str(&input);
    assert_eq!(events.nth(2), Some(Event::Text("para".into())));
}

#[test]
fn spans_cover_whole_constructs() {
    let input = "[.r]\nab *cd* e\n\n----\nx\n----\n";
    let doc = parse_str(input).0;
    let span = |span: Span| &input[span.start..span.end];
    assert_eq!(span(doc.blocks[0].span()), "[.r]\nab *cd* e");
    assert_eq!(span(doc.blocks[1].span()), "----\nx\n----");
    let Block::Paragraph { inlines, .. } = &doc.blocks[0] else {
        panic!("expected a paragraph");
    };
    assert_eq!(span(inlines[1].span()), "*cd*");
}

#[test]
fn spans_refer_to_invalid_input() {
    let (doc, diagnostics) = AsciiDoc::parse(b"\xff\xff a\n\nb\n");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(doc.blocks[1].span(), Span::new(6, 7));
}

#[test]
fn deep_nesting_is_limited() {
    let depth = 1000;
    let mut input = String::new();
    for level in 0..depth {
        input.push_str(&"=".repeat(4 + level));
        input.push('\n');
    }
    let (doc, diagnostics) = parse_str(&input);
    assert!(!diagnostics.is_empty());
    assert!(!doc.emit().is_empty());
}

#[test]
fn deep_lists_are_reported() {
    let input: String = (1..200).map(|n| format!("{} x\n", "*".repeat(n))).collect();
    let (doc, diagnostics) = parse_str(&input);
    assert!(diagnostics.iter().any(|d| d.code == "asciidoc::too-deep"));
    assert!(!doc.emit().is_empty());
}

#[test]
fn cut_repeat_counts_are_reported() {
    for input in [
        "|===\n2000*|a\n|===\n",
        "[cols=\"2000*\"]\n|===\n|a\n|===\n",
    ] {
        let (_, diagnostics) = parse_str(input);
        let codes: Vec<_> = diagnostics.iter().map(|d| d.code).collect();
        assert!(codes.contains(&"asciidoc::too-many"), "{input:?}");
    }
}

#[test]
fn constructs_without_effect_are_reported() {
    for input in [
        "{counter:n}\n",
        "{set:a:b}\n",
        "[subs=attributes]\n----\nx\n----\n",
        ":a: b\n\n[{a}]\nx\n",
    ] {
        let (_, diagnostics) = parse_str(input);
        assert_eq!(diagnostics.len(), 1, "{input:?}");
        assert_eq!(diagnostics[0].code, "asciidoc::unsupported", "{input:?}");
    }
}

#[test]
fn every_reader_reports_the_same() {
    let input = b"\xff\n\n====\nunclosed\n";
    let expected = AsciiDoc::parse(input).1;
    assert_eq!(expected.len(), 2);

    let mut parser = StreamingParser::new(|_: OwnedEvent| {});
    for byte in input {
        parser.feed(&[*byte]);
    }
    assert_eq!(parser.finish(), expected);
}

#[test]
fn attribute_values_are_parsed() {
    let entries = ":url: https://a.org\n:link: https://b.org[X]\n\n";
    for (text, expected) in [
        ("{url}[t]", "⟨link {url}:t⟩"),
        ("{url}/b[t]", "⟨link {url}/b:t⟩"),
        ("{link}", "⟨link https://b.org:X⟩"),
    ] {
        let parsed = blocks(&format!("{entries}{text}\n"));
        let Some(Block::Paragraph { inlines, .. }) = parsed.last() else {
            panic!("expected a paragraph from {text:?}");
        };
        assert_eq!(outline(inlines), expected, "{text:?}");
    }
}

#[test]
fn links_use_the_value_defined_before_them() {
    let parsed = blocks(":v: 1\n\nlink:{v}[a]\n\n:v: 2\n\nlink:{v}[b]\n");
    let resolved: Vec<_> = parsed
        .iter()
        .filter_map(|block| match block {
            Block::Paragraph { inlines, .. } => Some(&inlines[0]),
            _ => None,
        })
        .map(|inline| match inline {
            Inline::Link { resolved, .. } => resolved.as_deref(),
            other => panic!("expected a link, got {other:?}"),
        })
        .collect();
    assert_eq!(resolved, [Some("1"), Some("2")]);
}

/// Expected results are those of Asciidoctor 2.0.26.
#[test]
fn formatting_matches_asciidoctor() {
    for (source, expected) in [
        ("*a _b* c_\n", "⟨strong:a ⟨emphasis:b⟩⟩⟨emphasis: c⟩"),
        ("\\**a**\n", "⟨strong:*a⟩*"),
        ("\\**a** **b**\n", "⟨strong:*a⟩* ⟨strong:b⟩"),
        ("\\__a__\n", "⟨emphasis:_a_⟩"),
        ("\\\\**a**\n", "**a**"),
        ("don't\n", "don\u{2019}t"),
        ("don\\'t\n", "don't"),
        ("pass:c[*a*]\n", "*a*"),
        ("pass:q[*a*]\n", "⟨strong:a⟩"),
    ] {
        assert_eq!(outline_of(source), expected, "{source:?}");
    }
}

#[test]
fn quotes_without_delimiters() {
    let quote = |source: &str| match blocks(source).as_slice() {
        [
            Block::Blockquote {
                children,
                attribution,
                citation,
                ..
            },
        ] => (children.len(), attribution.clone(), citation.clone()),
        other => panic!("expected a quote from {source:?}, got {other:?}"),
    };
    let some = |text: &str| Some(text.to_string());
    assert_eq!(quote("> a\n>\n> b\n"), (2, None, None));
    assert_eq!(quote("> a\n> -- B, C\n"), (1, some("B"), some("C")));
    assert_eq!(quote("\"a\"\n-- B\n"), (1, some("B"), None));
}

#[test]
fn literal_text_stays_text_next_to_formatting() {
    type Wrap = fn(Vec<Inline>) -> Inline;
    let wraps: [Wrap; 5] = [
        |children| Inline::Strong(children, Mark::default(), Span::NONE),
        |children| Inline::Emphasis(children, Mark::default(), Span::NONE),
        |children| Inline::Code(children, Mark::default(), Span::NONE),
        |children| Inline::Highlight(children, Mark::default(), Span::NONE),
        |children| Inline::Link {
            url: "https://e.org".into(),
            resolved: None,
            children,
            target: None,
            form: LinkForm::Url,
            attrs: AttrList::default(),
            span: Span::NONE,
        },
    ];
    for literal in LITERALS {
        for wrap in wraps {
            let within = vec![text("q "), wrap(vec![text(literal)]), text(" r")];
            let before = vec![text(literal), wrap(vec![text("m")]), text(" r")];
            let after = vec![text("q "), wrap(vec![text("m")]), text(literal)];
            for inlines in [within, before, after] {
                let expected = outline(&inlines);
                let (out, losses) = emit_with_diagnostics(&doc(vec![paragraph(inlines)]));
                let out = String::from_utf8(out).expect("output is UTF-8");
                assert_eq!(outline_of(&out), expected, "{literal:?} -> {out:?}");
                assert_eq!(losses, [], "{literal:?} -> {out:?}");
            }
        }
    }
}

#[test]
fn many_literal_links_stay_text() {
    let nested = "http://a[".repeat(40) + "x" + &"]".repeat(40);
    let (out, losses) = emit_with_diagnostics(&doc(vec![paragraph(vec![text(&nested)])]));
    let out = String::from_utf8(out).expect("output is UTF-8");
    assert_eq!(outline_of(&out), nested);
    assert_eq!(losses, []);
}

#[test]
fn targets_keep_their_brackets() {
    let link = Inline::Link {
        url: "https://e.org/a[1]".into(),
        resolved: None,
        children: vec![text("t")],
        target: None,
        form: LinkForm::Url,
        attrs: AttrList::default(),
        span: Span::NONE,
    };
    let out = emitted(vec![paragraph(vec![link])]);
    assert_eq!(outline_of(&out), "⟨link https://e.org/a[1]:t⟩");
}

#[test]
fn what_cannot_be_written_is_reported() {
    let open = |children| Block::Div {
        kind: DivKind::Open,
        children,
        form: BlockForm::Delimited("--".into()),
        attrs: None,
        span: Span::NONE,
    };
    let strong = |children| Inline::Strong(children, Mark::default(), Span::NONE);
    let image = ImageData {
        url: "pic[1].png".into(),
        ..ImageData::default()
    };
    let x = || paragraph(vec![text("x")]);
    let heading = Block::Heading {
        level: 7,
        inlines: vec![text("x")],
        marker: HeadingMarker::Equals,
        attrs: None,
        span: Span::NONE,
    };
    for block in [
        open(vec![x(), open(vec![x(), x()])]),
        paragraph(vec![strong(vec![strong(vec![strong(vec![text("x")])])])]),
        paragraph(vec![Inline::Image(image, Span::NONE)]),
        heading,
    ] {
        let (out, losses) = emit_with_diagnostics(&doc(vec![block.clone()]));
        assert_eq!(losses.len(), 1, "{block:?}");
        assert!(!out.is_empty());
    }
}

#[test]
fn headings() {
    let levels: Vec<_> = blocks("= a\n\n== b\n\n====== f\n\nTitle\n~~~~~\n")
        .into_iter()
        .map(|block| match block {
            Block::Heading { level, .. } => level,
            other => panic!("expected a heading, got {other:?}"),
        })
        .collect();
    assert_eq!(levels, [1, 2, 6, 3]);
}

#[test]
fn ancestor_continuation() {
    let parsed = blocks("* a\n** b\n\n+\nc\n");
    let Block::List { items, .. } = &parsed[0] else {
        panic!("expected a list");
    };
    assert_eq!(items[0].blocks.len(), 3);
    assert_eq!(items[0].blocks[2], paragraph(vec![text("c")]));
}

#[test]
fn table_header_needs_blank_line() {
    let is_header = |input| match &blocks(input)[0] {
        Block::Table { rows, .. } => rows[0].is_header,
        other => panic!("expected a table, got {other:?}"),
    };
    assert!(is_header("|===\n|a |b\n\n|c |d\n|===\n"));
    assert!(!is_header("|===\n|a |b\n|c |d\n|===\n"));
    assert!(!is_header("|===\n\n|a |b\n\n|c |d\n|===\n"));
}

#[test]
fn writes_formatting() {
    let strong = Inline::Strong(vec![text("b")], Mark::default(), Span::NONE);
    assert_eq!(emitted(vec![paragraph(vec![strong.clone()])]), "*b*\n");
    assert_eq!(
        emitted(vec![paragraph(vec![text("a"), strong, text("c")])]),
        "a**b**c\n"
    );
}

#[test]
fn literal_text_stays_text() {
    for literal in [
        "*a*",
        "_a_",
        "a ** b ** c",
        "`x`",
        "a #b# c",
        "{empty}",
        "== x",
        "* x",
        "x:: y",
        "// x",
        "[x]",
        ".x",
        "----",
        "|===",
        "NOTE: x",
        "https://a.org",
        "a@b.org",
        "<<x>>",
        "[[x]]",
        "a +",
        "(C)",
        "a -- b",
        "x...",
        "\\*a*",
        "'''",
        ":a: b",
        "image::x[]",
        "footnote:[x]",
        "a\n----\nb",
        "+a+",
        "pass:[x]",
        "((x))",
        "&amp;",
        " x",
        "^a^",
        "~a~",
        "\"`a`\"",
        "\u{e9}*",
        "\u{65e5}\u{672c}",
        "it's",
        "> x",
        "\"a\"\n-- b",
    ] {
        let out = emitted(vec![paragraph(vec![text(literal)])]);
        let parsed = parse_str(&out).0;
        assert_eq!(parsed.blocks.len(), 1, "{literal:?} -> {out:?}");
        let Block::Paragraph { inlines, .. } = &parsed.blocks[0] else {
            panic!("expected a paragraph from {out:?}");
        };
        let only_text = inlines.iter().all(|inline| {
            matches!(
                inline,
                Inline::Text { .. }
                    | Inline::AttributeRef { .. }
                    | Inline::Symbol { .. }
                    | Inline::SoftBreak { .. }
            )
        });
        assert!(only_text, "{literal:?} -> {out:?}");
        let plain = tree::plain_text(inlines);
        assert_eq!(plain, literal, "{literal:?} -> {out:?}");
    }
}
