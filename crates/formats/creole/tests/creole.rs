//! Behavior required by the Creole 1.0 specification and Creole Additions,
//! and properties every input must satisfy.

use creole::{
    Block, CreoleDoc, Emit, Event, Inline, LinkSyntax, OwnedEvent, Span, StreamingParser, Writer,
    events, parse, parse_bytes,
};

const S: Span = Span::NONE;

fn text(s: &str) -> Inline {
    Inline::Text(s.into(), S)
}

fn blocks(input: &str) -> Vec<Block> {
    parse(input).0.strip_spans().blocks
}

fn para(input: &str) -> Vec<Inline> {
    match blocks(input).as_slice() {
        [Block::Paragraph { inlines, .. }] => inlines.clone(),
        other => panic!("expected one paragraph, got {other:?}"),
    }
}

fn emitted(input: &str) -> String {
    String::from_utf8(parse(input).0.emit()).unwrap()
}

#[test]
fn bold_and_italics() {
    assert_eq!(
        para("//This is **also** good.//"),
        [Inline::Italic(
            vec![
                text("This is "),
                Inline::Bold(vec![text("also")], S),
                text(" good."),
            ],
            S
        )]
    );
    // Unclosed italics end with the paragraph.
    assert_eq!(
        para("But, should //not be..."),
        [
            text("But, should "),
            Inline::Italic(vec![text("not be...")], S)
        ]
    );
    assert_eq!(
        para("//be\nable// to"),
        [
            Inline::Italic(vec![text("be"), Inline::SoftBreak(S), text("able")], S),
            text(" to"),
        ]
    );
}

#[test]
fn headings() {
    for (input, level, content) in [
        ("== Level 2 =", 2, "Level 2"),
        ("  === Also level 3", 3, "Also level 3"),
        ("=== **not** //parsed// ===", 3, "**not** //parsed//"),
        ("= a = b =", 1, "a = b"),
    ] {
        let expected = Block::Heading {
            level,
            inlines: vec![text(content)],
            span: S,
        };
        assert_eq!(blocks(input), [expected], "{input}");
    }
    assert!(matches!(
        blocks("======= seven")[..],
        [Block::Paragraph { .. }]
    ));
}

#[test]
fn links() {
    let link = |url: &str, children: Vec<Inline>, syntax| Inline::Link {
        url: url.into(),
        children,
        syntax,
        span: S,
    };
    use LinkSyntax::*;
    assert_eq!(
        para("[[Weird Stuff|**Weird** //Stuff//]]"),
        [link(
            "Weird Stuff",
            vec![text("**Weird** //Stuff//")],
            Bracketed
        )]
    );
    assert_eq!(
        para("http://www.rawlink.org/, http://www.another.rawlink.org"),
        [
            link("http://www.rawlink.org/", vec![], Free),
            text(", "),
            link("http://www.another.rawlink.org", vec![], Free),
        ]
    );
    assert_eq!(para("~http://a.b/~c"), [text("http://a.b/~c")]);
    assert_eq!(para("a [[b c"), [text("a [[b c")]);
    assert_eq!(
        para("//http://a.b/c//"),
        [Inline::Italic(vec![link("http://a.b/c", vec![], Free)], S)]
    );
}

#[test]
fn nowiki() {
    let code = |content: &str| {
        vec![Block::CodeBlock {
            content: content.into(),
            span: S,
        }]
    };
    assert_eq!(blocks("{{{\na\n  }}}\n}}}\n"), code("a\n }}}\n"));
    // Only spaces mark an escaped closer, so a tab before it is content.
    for input in ["{{{\n\t}}}\n}}}\n", "{{{\n }}}  \n  }}}\t\n}}}\n"] {
        let doc = parse(input).0.strip_spans();
        let again = parse_bytes(&doc.emit()).0.strip_spans();
        assert_eq!(again, doc, "{input:?}");
    }
    assert_eq!(blocks("{{{\n\t}}}\n}}}\n"), code("\t}}}\n"));
    assert_eq!(
        blocks("{{{\nUse {{{x}}} here\n}}}"),
        code("Use {{{x}}} here\n")
    );
    // Only braces on a line of their own make a block.
    assert_eq!(para("{{{a}}}"), [Inline::Code("a".into(), S)]);
    assert_eq!(
        para("{{{if (a>b) { b = a; }}}}"),
        [Inline::Code("if (a>b) { b = a; }".into(), S)]
    );
}

#[test]
fn lists() {
    // `**` is an item right below another item and bold elsewhere.
    assert_eq!(emitted("* a\n** b\n* c"), "* a\n** b\n* c\n\n");
    assert_eq!(
        para("**a** b"),
        [Inline::Bold(vec![text("a")], S), text(" b")]
    );
    // Skipped levels don't show in the tree.
    assert_eq!(blocks("* a\n*** b\n** c"), blocks("* a\n** b\n** c"));
}

#[test]
fn additions_inline() {
    assert_eq!(
        para("##m## ^^p^^ ,,b,, __u__"),
        [
            Inline::Monospace(vec![text("m")], S),
            text(" "),
            Inline::Superscript(vec![text("p")], S),
            text(" "),
            Inline::Subscript(vec![text("b")], S),
            text(" "),
            Inline::Underline(vec![text("u")], S),
        ]
    );
    // Without a list to continue, `##` at the start of a line isn't an item.
    assert_eq!(
        para("##a\nb//c//##"),
        [Inline::Monospace(
            vec![
                text("a"),
                Inline::SoftBreak(S),
                text("b"),
                Inline::Italic(vec![text("c")], S),
            ],
            S
        )]
    );
    assert_eq!(
        para("<<toc **depth**>> <<<x>>>"),
        [
            Inline::Plugin("toc **depth**".into(), S),
            text(" "),
            Inline::Placeholder("x".into(), S),
        ]
    );
    assert_eq!(para("a << b"), [text("a << b")]);
}

#[test]
fn arrow_links() {
    let link = |url: &str, description: &str| Inline::Link {
        url: url.into(),
        children: vec![text(description)],
        syntax: LinkSyntax::Arrow,
        span: S,
    };
    assert_eq!(para("[[Go home -> Home]]"), [link("Home", "Go home")]);
    assert_eq!(para("[[a->b->http://c.d]]"), [link("http://c.d", "a->b")]);
    assert_eq!(emitted("[[a->b]]"), "[[a -> b]]\n\n");
    // With a pipe, what is before it is the target.
    assert_eq!(emitted("[[a->b|c]]"), "[[a->b|c]]\n\n");
}

#[test]
fn link_targets_change_only_when_they_must() {
    for input in ["[[.http:]|x]]", "[[a]|]]", "{{a}|b}}", "[[a -> [b]]"] {
        let doc = parse(input).0.strip_spans();
        let again = parse_bytes(&doc.emit()).0.strip_spans();
        assert_eq!(again, doc, "{input}");
    }
}

/// What follows a free-standing URL must not become part of it.
#[test]
fn text_after_a_free_url() {
    for input in [
        "**http://x.y~**",
        ",,http://x.y~,,",
        "http://x.y~,b",
        "http://x.y.~,b",
        "http://x.y,,,",
        "http://x.y,, a,, b",
        "##http://x.y~#b##",
        "http://x.y).",
        "##//ftp://q/~rhttp:",
        "//ftp://q/http:// a",
        "ftp://q/~r.)~)}}",
        "ftp://r~,:,,",
        "##http://#",
        "##**http://y##",
        "**http://y,,**",
        "**http://y**,,b",
        ",,http://y,,,,b",
        "a\n[[b|c]]",
        "[[a->b] ]]",
    ] {
        let doc = parse(input).0.strip_spans();
        let again = parse_bytes(&doc.emit()).0.strip_spans();
        assert_eq!(again, doc, "{input}");
    }
    assert_eq!(emitted("//http://a.b/c///"), "//http://a.b/c///\n\n");
    let slash = Inline::Link {
        url: "http://a.b/c/".into(),
        children: vec![],
        syntax: LinkSyntax::Free,
        span: S,
    };
    assert_eq!(para("//http://a.b/c///"), [Inline::Italic(vec![slash], S)]);
    // A URL ending in `http` doesn't keep `//` from closing italics.
    assert!(matches!(
        &para("//ftp://q/http:// a")[..],
        [Inline::Italic(..), Inline::Text(..)]
    ));
    let mut writer = Writer::new(Vec::new());
    for event in [
        Event::StartParagraph,
        Event::StartLink {
            url: "http://x.y".into(),
            syntax: LinkSyntax::Free,
        },
        Event::EndLink,
        Event::Text("z".into()),
        Event::EndParagraph,
    ] {
        writer.write_event(event);
    }
    assert_eq!(writer.finish(), b"[[http://x.y]]z\n\n");
}

/// A list directly after a definition ends the description, which has no
/// paragraph of its own to end.
#[test]
fn list_after_definition() {
    let events: Vec<_> = events(";a:b\n*c").collect();
    let ends = events.iter().filter(|e| **e == Event::EndParagraph).count();
    assert_eq!(ends, 1, "{events:?}");
}

#[test]
fn additions() {
    assert_eq!(
        emitted("; One\n: first\n; Two: second\nsame"),
        "; One\n: first\n; Two: second\nsame\n\n"
    );
    assert_eq!(
        emitted("Normal.\n:Indented\nlines.\n::More."),
        "Normal.\n\n: Indented\nlines.\n:: More.\n\n"
    );
}

#[test]
fn spans_cover_the_construct() {
    let input = "x **b\u{e9}** ~* [[u|d]]\r\n\r\n* i\r\n";
    let (doc, _) = parse(input);
    let slice = |s: Span| &input[s.start..s.end];
    let Block::Paragraph { inlines, span } = &doc.blocks[0] else {
        panic!()
    };
    assert_eq!(slice(*span), "x **b\u{e9}** ~* [[u|d]]");
    let parts: Vec<_> = inlines.iter().map(|i| slice(i.span())).collect();
    assert_eq!(parts, ["x ", "**b\u{e9}**", " ~* ", "[[u|d]]"]);
    assert_eq!(slice(doc.blocks[1].span()), "* i");

    // Offsets count original bytes even after invalid UTF-8.
    let (doc, diagnostics) = parse_bytes(b"\xff\xff **b**");
    let Block::Paragraph { inlines, .. } = &doc.blocks[0] else {
        panic!()
    };
    assert_eq!(inlines[1].span(), Span::new(3, 8));
    assert_eq!(diagnostics[0].code, "creole::invalid-utf8");
}

#[test]
fn writer_keeps_text_as_text() {
    for s in [
        "* a",
        "= a",
        "| a",
        "# a",
        "> a",
        "; a",
        ": a",
        "----",
        "**a**",
        "//a//",
        "a\\\\b",
        "~",
        "~a",
        "[[a]]",
        "{{a}}",
        "{{{a}}}",
        "<<<a>>>",
        "<<a>>",
        "##a##",
        "a^^b^^",
        "a,,b,,",
        "a__b__",
        "[[a -> b]]",
        "#",
        "http://a.b",
        "http://a.b/~c d",
        "***",
        "a*",
    ] {
        let doc = CreoleDoc {
            blocks: vec![Block::Paragraph {
                inlines: vec![text(s)],
                span: S,
            }],
        };
        let out = doc.emit();
        assert_eq!(
            parse_bytes(&out).0.strip_spans(),
            doc,
            "{}",
            String::from_utf8_lossy(&out)
        );
    }
}

/// Deterministic inputs dense in markup.
fn garbage(seed: u64) -> impl Iterator<Item = String> {
    const PARTS: &[&str] = &[
        "**",
        "//",
        "{{{",
        "}}}",
        "[[",
        "]]",
        "{{",
        "}}",
        "|",
        "|=",
        "\\\\",
        "~",
        "=",
        "==",
        "*",
        "#",
        ";",
        ":",
        ">",
        "----",
        "<<<",
        ">>>",
        "\n",
        "\n",
        "\n\n",
        "\r\n",
        " ",
        " ",
        "a",
        "b c",
        "\u{e9}",
        "http://x.y",
        "http:",
        "ftp://q/~r",
        ".",
        ")",
        "}",
        "]",
        "-",
        "->",
        "<",
        "##",
        "^^",
        ",,",
        "__",
        ",",
        "<<",
        ">>",
        "\n{{{\n",
        "\n}}}\n",
        "\n  }}}\n",
        "\t",
    ];
    let mut state = 0x2545_f491_4f6c_dd1du64 ^ seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (0..20_000).map(move |n| {
        let mut out = String::new();
        for _ in 0..n % 24 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            out.push_str(PARTS[(state % PARTS.len() as u64) as usize]);
        }
        out
    })
}

/// Seeds for [`garbage`]. `CREOLE_SEEDS=100..200` tries others.
fn seeds() -> std::ops::Range<u64> {
    let Ok(range) = std::env::var("CREOLE_SEEDS") else {
        return 0..1;
    };
    let (from, to) = range.split_once("..").expect("CREOLE_SEEDS is FROM..TO");
    from.parse().unwrap()..to.parse().unwrap()
}

/// Remove whatever isn't needed for `fails` to hold.
fn shrink(input: &str, fails: impl Fn(&str) -> bool) -> String {
    let mut chars: Vec<char> = input.chars().collect();
    let mut size = chars.len();
    while size > 0 {
        let mut at = 0;
        let mut removed = false;
        while at < chars.len() {
            let mut shorter = chars.clone();
            shorter.drain(at..(at + size).min(chars.len()));
            if fails(&shorter.iter().collect::<String>()) {
                chars = shorter;
                removed = true;
            } else {
                at += size;
            }
        }
        if !removed {
            size /= 2;
        }
    }
    chars.into_iter().collect()
}

#[test]
fn emit_then_parse_is_identity() {
    let round_trip = |input: &str| {
        let doc = parse(input).0.strip_spans();
        let out = String::from_utf8(doc.emit()).unwrap();
        let again = parse(&out).0.strip_spans();
        (doc, out, again)
    };
    let fails = |input: &str| {
        let (doc, _, again) = round_trip(input);
        doc != again
    };
    let mut count = 0;
    let mut shrunk = std::collections::BTreeSet::new();
    for input in seeds().flat_map(garbage).filter(|input| fails(input)) {
        count += 1;
        if shrunk.len() < 20 {
            shrunk.insert(shrink(&input, fails));
        }
    }
    let report: String = shrunk
        .iter()
        .map(|input| {
            let (doc, out, again) = round_trip(input);
            format!("\n{input:?}\n  emitted: {out:?}\n  before: {doc:?}\n  after:  {again:?}\n")
        })
        .collect();
    assert_eq!(count, 0, "failing inputs, some of them shrunk:\n{report}");
}

#[test]
fn all_apis_agree() {
    for input in seeds().flat_map(garbage) {
        let doc = parse(&input).0;
        let pulled: Vec<Event<'_>> = events(&input).collect();
        let walked: Vec<Event<'_>> = creole::DocEvents::new(&doc).collect();
        assert_eq!(pulled, walked, "{input:?}");

        for size in [1, 3, 7] {
            let mut pushed: Vec<OwnedEvent> = Vec::new();
            let mut parser = StreamingParser::new(|e| pushed.push(e));
            input.as_bytes().chunks(size).for_each(|c| parser.feed(c));
            parser.finish();
            assert_eq!(pushed, pulled, "{input:?} in chunks of {size}");
        }

        let mut writer = Writer::new(Vec::new());
        pulled.into_iter().for_each(|e| writer.write_event(e));
        assert_eq!(writer.finish(), doc.emit(), "{input:?}");
    }
}

#[test]
fn streaming_parser_delivers_complete_lines() {
    let mut seen = Vec::new();
    let mut parser = StreamingParser::new(|e: OwnedEvent| seen.push(e));
    parser.feed(b"some **text\nunfinished");
    drop(parser);
    assert_eq!(
        seen,
        [
            Event::StartParagraph,
            Event::Text("some ".into()),
            Event::StartBold,
            Event::Text("text".into()),
        ]
    );
}

#[test]
fn preformatted_lines_stream() {
    let mut seen = Vec::new();
    let mut parser = StreamingParser::new(|e: OwnedEvent| seen.push(e));
    parser.feed(b"{{{\none\ntwo\nunfin");
    drop(parser);
    assert_eq!(
        seen,
        [
            Event::StartCodeBlock,
            Event::Text("one\n".into()),
            Event::Text("two\n".into()),
        ]
    );

    // However the writer gets the content, lines are written whole.
    let mut writer = Writer::new(Vec::new());
    writer.write_event(Event::StartCodeBlock);
    for piece in ["a", "b\n}}", "}", "\nc"] {
        writer.write_event(Event::Text(piece.into()));
    }
    writer.write_event(Event::EndCodeBlock);
    assert_eq!(writer.finish(), b"{{{\nab\n }}}\nc\n}}}\n\n");
}

#[test]
fn hostile_nesting_and_repetition() {
    for part in [
        "**//",
        "[[",
        "{{",
        "{{{",
        "[[a|",
        "[[a|~]]",
        "{{a|",
        "|{{{",
        "<<<",
        "<<",
        "[[a->",
        "##^^,,__",
        "http://a,~",
        ">",
        "*",
        "~",
        "http://a)",
        "\\",
    ] {
        let input = part.repeat(50_000);
        let doc = parse(&input).0.strip_spans();
        assert_eq!(parse_bytes(&doc.emit()).0.strip_spans(), doc, "{part}");
    }
    let deep: String = (1..500).map(|n| "*".repeat(n) + " a\n").collect();
    let doc = parse(&deep).0.strip_spans();
    assert_eq!(parse_bytes(&doc.emit()).0.strip_spans(), doc);
}
