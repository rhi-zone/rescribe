use super::*;

fn blocks(input: &str) -> Vec<Block> {
    parse_str(input).0.strip_spans().blocks
}

fn inlines(input: &str) -> Vec<Inline> {
    match blocks(input).remove(0) {
        Block::Paragraph { inlines, .. } => inlines,
        other => panic!("expected a paragraph, got {other:?}"),
    }
}

fn text(s: &str) -> Inline {
    Inline::text(s)
}

fn bold(children: Vec<Inline>) -> Inline {
    Inline::Bold {
        tag: None,
        children,
        span: Span::NONE,
    }
}

fn italic(children: Vec<Inline>) -> Inline {
    Inline::Italic {
        tag: None,
        children,
        span: Span::NONE,
    }
}

const ROUNDTRIP: &[&str] = &[
    "",
    "a\nb\n\nc",
    " zqv\nda\"}qwlda",
    " a ''b''\n c\n \n\n d",
    "<blockquote>\nẞßx is a y.\n</blockquote>",
    "== a === \nx\n=====\n==  ==",
    "== a == <!-- c -->",
    "* a\n** b\n*# c\n*\n** d\n* e\n<!-- c -->\n* f",
    "* a\n*\n** x",
    "**** deep",
    "; t [http://x.y:80 u:v] : d\n: e\n:: f\n;g",
    ":::* a\n: {|\n| a\n|}",
    "* a <div>b</div> c\n* d <pre>x</pre>",
    "{| class=x\n|+ id=y | cap ''i''\nmore\n! a !! b=1 | c\n|- style=z\n| [[l|t]] || e\nf\n* g\n| h\n|}rest",
    "{|\n|-\n|-\n| a\n{|\n| n\n|}\n|}",
    "{|\nstray\n<!-- c -->\n|-\n<!-- d -->\n| x",
    "{|\n| <div>a</div> b || c\n| <pre>q</pre> || r\n|}",
    "'''''x'''''  '''''a'' b''' '''''a''' b''",
    "''a '''b'' c''' '''a ''b''' c''",
    "l'''amour'' x '''open\n''''four'''' ''''''six",
    "''a'''''b''' ''i'' ' '' '",
    "[[a]]s [[b|c]]d [[e|f [[g]] h]] [[File:x y.png|thumb|100px|cap [[k]] ''z'']]",
    "[[File:a.png]] [[Image:b.png|left]] [[:File:c.png]] [[a|]] [[ ]] [[a",
    "http://x.y/z, (http://q.r/a_(b)) [http://u v] [http://w] [//p q] [http://un",
    "&amp;lt; &lt;b&gt; &nbsp; &bogus; &#39;&#39;",
    "a<ref name=\"n\" group=g>f ''g''\n\nh</ref> <ref name=n/> <ref>open",
    "{{a|{{b}}\n|c}} {{{1|d}}} {{{{e}}}} {{open {{f}}",
    "<code>x ''y'' <nowiki>[[z]]</nowiki></code> <nowiki/> <nowiki>&lt;</nowiki> <math>a|b</math>",
    "<b>a</b> <span class=\"q\">b</span> <s>c</s> <u>d <sub>e</u> <br clear=all> </sup>",
    "<ul><li>a<li>b</ul>\n<div>\n* x\n</div> </div>",
    "<syntaxhighlight lang=\"c\" line>\nx <b>\n\ny\n</syntaxhighlight>",
    "<gallery>\nFile:a|b\n</gallery>\n----\n----- x\n<hr>",
    "__TOC__\n\n__nope__ #x\n#REDIRECT [[y]]",
    "#REDIRECT [[y z]] more",
    "<!-- unclosed\n\nx",
    "<div><!-- a --></div> <!-- b -->\n* <!-- c -->\n* <!-- d --><div>e</div>",
    "; <div></span> a : b\n* c",
    "[[a|b<ref>[[c]]</ref>]] [[File:a.png|cap|]] http://x.y[[ http://x.y''b''",
    "'''<span class=x>Note:''' text</span> ''a <span>b\nc</span> d'' e",
    "<b>a <i>b</b> c</i> <u>a <sub>b</u> c</sub> <span><b>x</span></b> y",
    "'''a [http://x b''' c] d ''[[e|<b>f]] g</b>''",
    "'''''open\n* '''''open\n; '''a: b''' : c\n; ''a : b\n",
    "* l'''a'' b c'''d'''\n l'''a'' b c'''d'''",
    "'''a</b> b''' <b>'''x'''</b> <sub>u\n\n</code>v ''w'''",
    "{|\n|+ a || b\n| c\n|+ d\n| e\n|-\n| f\n|+ g\n|}",
    "<b>x<ref>y</b></ref> z",
    "[[a|''b\nc'']] ''d [[e|f\ng]] h''",
    "{|\n| '''''a || b\n|}",
    "[http://x a [[b]] c] [[a|b [[c|d]] e]] [[[a]]] [[File:a.png|link=[[b]]|c]]",
];

#[test]
fn emit_then_parse_is_identity() {
    for input in ROUNDTRIP {
        let first = parse_str(input).0.strip_spans();
        let out = String::from_utf8(first.emit()).unwrap();
        let second = parse_str(&out).0.strip_spans();
        assert_eq!(first, second, "input {input:?}\nemitted {out:?}");
    }
}

#[test]
fn quotes_follow_mediawiki() {
    assert_eq!(
        inlines("'''''x'''''"),
        [italic(vec![bold(vec![text("x")])])]
    );
    assert_eq!(
        inlines("'''''a'' b'''"),
        [bold(vec![italic(vec![text("a")]), text(" b")])]
    );
    assert_eq!(
        inlines("l'''amour''"),
        [text("l'"), italic(vec![text("amour")])]
    );
    assert_eq!(inlines("'''open"), [bold(vec![text("open")])]);
}

#[test]
fn adjacent_emphasis_is_separated() {
    let doc = MediawikiDoc {
        blocks: vec![Block::Paragraph {
            inlines: vec![
                bold(vec![italic(vec![text("a")])]),
                bold(vec![text("'b")]),
                italic(vec![text("c")]),
            ],
            span: Span::NONE,
        }],
        span: Span::NONE,
    };
    let out = String::from_utf8(doc.emit()).unwrap();
    assert_eq!(out, "'''''a''<nowiki/>'''<nowiki/>'''&#39;b'''''c''\n");
}

#[test]
fn unclosed_constructs_are_text_with_a_diagnostic() {
    let (doc, diagnostics) = parse_str("a {{b\n\nc <ref>d");
    assert_eq!(doc.blocks.len(), 2);
    assert_eq!(diagnostics.len(), 2);
    assert_eq!(inlines("a <ref>b"), [text("a <ref>b")]);
}

#[test]
fn spans_cover_whole_constructs() {
    let input = "x\r\n\r\n* é '''b''' [[p|q]]s";
    let (doc, _) = parse_str(input);
    let Block::List { items, span, .. } = &doc.blocks[1] else {
        panic!("expected a list");
    };
    assert_eq!(&input[span.start..span.end], "* é '''b''' [[p|q]]s");
    let Block::Paragraph { inlines, .. } = &items[0].blocks[0] else {
        panic!("expected a paragraph");
    };
    let pieces: Vec<&str> = inlines
        .iter()
        .map(|i| &input[i.span().start..i.span().end])
        .collect();
    assert_eq!(pieces, ["é ", "'''b'''", " ", "[[p|q]]s"]);
}

/// The inlines of each paragraph, compactly: `b(..)` for bold and so on.
fn shape(input: &str) -> String {
    fn walk(inlines: &[Inline], out: &mut String) {
        for i in inlines {
            let (name, children) = match i {
                Inline::Text { text, .. } => {
                    out.push_str(text);
                    continue;
                }
                Inline::SoftBreak { .. } => {
                    out.push('/');
                    continue;
                }
                Inline::RawInline { content, .. } => {
                    out.push_str(&format!("raw({content})"));
                    continue;
                }
                Inline::Bold { children, .. } => ("b", children),
                Inline::Italic { children, .. } => ("i", children),
                Inline::Underline { children, .. } => ("u", children),
                Inline::Subscript { children, .. } => ("sub", children),
                Inline::Html { children, .. } => ("html", children),
                Inline::Link { children, .. } => ("a", children),
                other => panic!("unexpected {other:?}"),
            };
            out.push_str(name);
            out.push('(');
            walk(children, out);
            out.push(')');
        }
    }
    let mut out = String::new();
    for b in blocks(input) {
        let Block::Paragraph { inlines, .. } = b else {
            panic!("expected paragraphs");
        };
        walk(&inlines, &mut out);
    }
    out
}

#[test]
fn apostrophes_pair_by_line_across_tags() {
    for (input, expected) in [
        (
            "'''<span>Note:''' text</span>",
            "b(html(Note:)) textraw(</span>)",
        ),
        ("''a <span>b\nc</span> d", "i(a html(b))/craw(</span>) d"),
        ("'''a [http://x b''' c] d", "b(a a(b))a( c) d"),
        ("'''''open", "b(i(open))"),
        ("'''''a'' b", "b(i(a) b)"),
        ("'''''a''' b", "i(b(a) b)"),
        ("''''four''''", "'b(four')"),
        ("''''''six''''''", "'i(b(six'))"),
        ("[[a|''b]] c''", "a(i(b)) c''"),
    ] {
        assert_eq!(shape(input), expected, "input {input:?}");
    }
}

#[test]
fn misnested_tags_nest_as_html_repairs_them() {
    for (input, expected) in [
        ("<u>a <sub>b</u> c</sub>", "u(a sub(b)) craw(</sub>)"),
        ("<b>a <i>b</b> c</i> d", "b(a i(b))i( c) d"),
        ("<span><b>x</span></b> y", "html(b(x)) y"),
        ("<sub>open", "sub(open)"),
        ("a</b>", "araw(</b>)"),
    ] {
        assert_eq!(shape(input), expected, "input {input:?}");
        assert!(
            !parse_str(input).1.is_empty(),
            "no diagnostic for {input:?}"
        );
    }
}

#[test]
fn list_marker_counts_for_one_letter_words() {
    let Block::List { items, .. } = &blocks("* l'''a'' b c'''d'''")[0] else {
        panic!("expected a list");
    };
    let Block::Paragraph { inlines, .. } = &items[0].blocks[0] else {
        panic!("expected a paragraph");
    };
    assert_eq!(inlines[0], text("l'"));
}

#[test]
fn colon_in_bold_does_not_end_the_term() {
    let Block::DefinitionList { items, .. } = &blocks("; '''a: b''' : c")[0] else {
        panic!("expected a definition list");
    };
    assert_eq!(items.len(), 2);
    let expected = Block::Paragraph {
        inlines: vec![bold(vec![text("a: b")])],
        span: Span::NONE,
    };
    assert_eq!(items[0].blocks, [expected]);
}

#[test]
fn every_caption_is_a_caption() {
    let Block::Table { captions, rows, .. } = &blocks("{|\n|+ a\n| b\n|+ c\n|}")[0] else {
        panic!("expected a table");
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(captions.iter().map(|c| c.row).collect::<Vec<_>>(), [0, 1]);
}

fn written(inlines: Vec<Inline>) -> String {
    let doc = MediawikiDoc {
        blocks: vec![Block::Paragraph {
            inlines,
            span: Span::NONE,
        }],
        span: Span::NONE,
    };
    String::from_utf8(doc.emit()).unwrap()
}

#[test]
fn writer_pairs_apostrophes_by_line() {
    let strike = |children| Inline::Strikeout {
        tag: HtmlTag::new("s"),
        children,
        span: Span::NONE,
    };
    let span = |children| Inline::Html {
        tag: HtmlTag::new("span"),
        children,
        span: Span::NONE,
    };
    let soft = || Inline::SoftBreak { span: Span::NONE };
    assert_eq!(
        written(vec![bold(vec![
            text("a "),
            strike(vec![bold(vec![text("b")])]),
            text(" c")
        ])]),
        "'''a <s><b>b</b></s> c'''\n"
    );
    assert_eq!(
        written(vec![italic(vec![span(vec![text("b"), soft(), text("c")])])]),
        "''<span>b c</span>''\n"
    );
    assert_eq!(
        written(vec![bold(vec![text("a"), soft()]), text("b")]),
        "'''a '''b\n"
    );
}

/// Text is the same however it is divided into events.
#[test]
fn text_events_may_split_anywhere() {
    let more = [
        "&amp;amp; &lt;br> http&#58;//x.org &#95;_TOC__ [&#47;/x y]",
        "&#123;| x\n\n&#45;---\n\n[[File:a.png|&#116;humb]] http://x.y, z",
    ];
    for input in ROUNDTRIP.iter().chain(&more) {
        let all: Vec<_> = events(input).collect();
        let mut whole = Writer::new(Vec::new());
        all.iter().for_each(|e| whole.write_event(e.clone()));
        let whole = whole.finish();
        let longest = all.iter().map(|e| match e {
            Event::Text(t) => t.len(),
            _ => 0,
        });
        for at in 1..longest.max().unwrap_or(0) {
            let mut w = Writer::new(Vec::new());
            for e in &all {
                match e {
                    Event::Text(t) if at < t.len() && t.is_char_boundary(at) => {
                        w.write_event(Event::Text(t[..at].into()));
                        w.write_event(Event::Text(t[at..].into()));
                    }
                    e => w.write_event(e.clone()),
                }
            }
            let split = w.finish();
            assert_eq!(
                String::from_utf8_lossy(&whole),
                String::from_utf8_lossy(&split),
                "split at {at}"
            );
        }
    }
}

#[test]
fn deep_nesting_is_bounded() {
    let n = 20_000;
    for input in [
        "<code>".repeat(n),
        "<b><i><u><s><sub></b></i></u></s>".repeat(n),
        "<b>".repeat(60) + &"<sub>x</b><b>".repeat(n),
        "<u>".repeat(n) + &"</u>".repeat(n),
        "<div>".repeat(n),
        "*".repeat(n),
        "{{".repeat(n),
        "{{".repeat(n) + &"}}".repeat(n),
        "[[a|".repeat(n) + &"]]".repeat(n),
        "[http://a ".repeat(n),
        "{|\n|\n".repeat(n),
        "'''''a".repeat(n),
        "<nowiki>".repeat(n),
        "<ref>".repeat(n),
        "; [".repeat(n),
    ] {
        let (doc, _) = parse_str(&input);
        doc.emit();
    }
}
