//! Expectations come from <https://txt2tags.org/rules.html> and the reference implementation.

use crate::*;

/// Parse a document body.
fn body(input: &str) -> Vec<Block> {
    parse_str(&format!("\n{input}")).strip_spans().blocks
}

fn inlines(input: &str) -> Vec<Inline> {
    match body(input).into_iter().next() {
        Some(Block::Paragraph { inlines, .. }) => inlines,
        other => panic!("expected a paragraph, got {other:?}"),
    }
}

fn text(s: &str) -> Inline {
    Inline::Text(s.into(), Span::NONE)
}

fn para(s: &str) -> Block {
    Block::Paragraph {
        inlines: vec![text(s)],
        span: Span::NONE,
    }
}

fn bullets(items: Vec<Vec<Block>>) -> Block {
    Block::List {
        ordered: false,
        items,
        span: Span::NONE,
    }
}

fn link(url: &str, label: &str, bare: bool) -> Inline {
    Inline::Link {
        url: url.into(),
        children: vec![text(label)],
        bare,
        span: Span::NONE,
    }
}

#[test]
fn first_three_lines_are_the_header() {
    let doc = parse_str("= A =\n\n- c\nbody");
    assert_eq!(doc.title.as_deref(), Some("= A ="));
    assert_eq!(doc.author, None);
    assert_eq!(doc.date.as_deref(), Some("- c"));
    assert_eq!(doc.strip_spans().blocks, [para("body")]);
}

#[test]
fn marks_are_greedy_and_glued() {
    let bold = |s: &str| Inline::Bold(vec![text(s)], Span::NONE);
    assert_eq!(inlines("****bold****"), [bold("**bold**")]);
    assert_eq!(inlines("*****"), [bold("*")]);
    assert_eq!(inlines("**bo **ld**"), [bold("bo **ld")]);
    for not_bold in ["****", "** bold**", "**bold **", "** bold **", "** **"] {
        assert_eq!(inlines(not_bold), [text(not_bold)]);
    }
}

#[test]
fn opaque_marks_win() {
    assert_eq!(
        inlines("**a ``b** c``"),
        [text("**a "), Inline::Code("b** c".into(), Span::NONE)]
    );
}

#[test]
fn marks_do_not_cross_lines() {
    assert_eq!(
        inlines("**a\nb**"),
        [text("**a"), Inline::SoftBreak(Span::NONE), text("b**")]
    );
}

#[test]
fn links() {
    assert_eq!(
        inlines("see http://a.com/dir/. ok"),
        [
            text("see "),
            link("http://a.com/dir/", "http://a.com/dir/", true),
            text(". ok")
        ]
    );
    assert_eq!(
        inlines("[a b www.c.com]"),
        [link("www.c.com", "a b", false)]
    );
    assert_eq!(
        inlines("user@domain.com."),
        [link("user@domain.com", "user@domain.com", true), text(".")]
    );
    assert_eq!(inlines("[a.png ]"), [text("[a.png ]")]);
}

#[test]
fn titles() {
    let level = |s: &str| match &body(s)[0] {
        Block::Heading { level, label, .. } => Some((*level, label.clone())),
        _ => None,
    };
    assert_eq!(level("  ==  T == "), Some((2, None)));
    assert_eq!(level("=T=[a-1]"), Some((1, Some("a-1".into()))));
    for not_title in ["=T==", "======T======", "=T= [a]", "=T=[a b]", "=T=[a/b]"] {
        assert_eq!(level(not_title), None, "{not_title}");
    }
}

#[test]
fn list_nesting_and_closing() {
    assert_eq!(
        body("- a\n  - b\n\n    c\n- d\n\n\ne"),
        [
            bullets(vec![
                vec![para("a"), bullets(vec![vec![para("b"), para("c")]])],
                vec![para("d")]
            ]),
            para("e")
        ]
    );
    assert_eq!(
        body("- a\n  - b\n  -\n  c"),
        [bullets(vec![vec![
            para("a"),
            bullets(vec![vec![para("b")]]),
            para("c")
        ]])]
    );
    assert_eq!(body("-a"), [para("-a")]);
    assert_eq!(body("-  a"), [para("-  a")]);
}

#[test]
fn table_cells() {
    let blocks = body(" || a |  b |  c  |\n| d ||| \n| e | ``f | g``");
    let Block::Table { rows, centered, .. } = &blocks[0] else {
        panic!("expected a table");
    };
    let shape: Vec<Vec<_>> = rows
        .iter()
        .map(|r| r.cells.iter().map(|c| (c.align, c.colspan)).collect())
        .collect();
    use CellAlign::*;
    assert!(centered);
    assert_eq!(
        shape,
        [
            vec![(Left, 1), (Right, 1), (Center, 1)],
            vec![(Left, 3)],
            vec![(Left, 1), (Left, 1)]
        ]
    );
    assert_eq!(
        rows.iter().map(|r| r.border).collect::<Vec<_>>(),
        [true, true, false]
    );
    assert_eq!(body("|this|is|no|table|"), [para("|this|is|no|table|")]);
}

#[test]
fn round_trips() {
    for input in [
        "T\n\nD\n\nbody",
        "\n%!target: html\n%%%\narea\n%%%\ntext\n% c\nmore\n\n% d\n",
        "\n= T =[l]\n+ N +\n=  =\n= a\n",
        "\n``` one\n```\n\na\n```\n\"\"\" two\n''' three\n'''\nopen",
        "\n- a\n  + b\n\n    c\n  +\n  d\n\n  % e\n+ f\n  : t\n  g\n: \nx\n\n\n- z",
        "\n\t\ta\n\t% c\n\tb\n\t--------------------\n\n\tc",
        "\n| a ||  b | \n% c\n|| | d\n | e |  |  f  \n\n|  |\n| |\n",
        "\n %a\n ```\n [x y] [[i.png] #a] [  #b] %%date(%Y) %%toc\n%%toc\n",
        "\n**a //b** c// ***d** __http://a.b__ --e--``f``''g''\"\"h\"\"",
        "\none\n''' <b>\ntwo\n\"\"\"\nx\n\ny\n\"\"\"\n% c\n''' z\n\n\"\"\" own\nthree",
        "\n\tq\n''' <b>\n\tr\n\t--------------------\n''' x\n\ts\n",
        "\n- a\n''' x\n  b\n\n''' y\n  c\n\n''' z\n- d\n\n: t\n''' x\n  e\n",
        "\n[[i.png] http://a.b/]http://a.b--x-- http://a.b/**x** --http://a.b-- **//http://a.b//**",
        "\nhttp://a.\u{e9}x www.b.c%%date a@b.co. http://a.b``c@d`` http://a.b/;http://c.d",
        "\n| http://a. | http://a.\u{e9} |\n\n: http://a.b.\nx\n",
        "\n%%date(x %%date-a@b.co a@b.co-c@d.ef -a@b.co %%date.\n%%date(%Y)x %%toc x\n",
        "\n__x http://a.b__c__ __a@b.co__",
        "\nhttp://u:p@a.b/c?d=e#f, a@b.co?x=y WWW.x.y [``a]`` b.c]",
    ] {
        let doc = parse_str(input).strip_spans();
        let written = emit(&doc);
        assert_eq!(
            parse_str(&written).strip_spans(),
            doc,
            "{input:?} -> {written:?}"
        );
    }
}

#[test]
fn text_that_looks_like_markup_stays_text() {
    for s in [
        "**x**",
        "- x",
        ": x",
        "| x",
        "= x =",
        "% x",
        "```",
        "--------------------",
        "see http://a.com",
        "[a b]",
    ] {
        let doc = T2tDoc {
            blocks: vec![para(s)],
            ..Default::default()
        };
        let written = emit(&doc);
        let back = parse_str(&written).strip_spans().blocks;
        let raw = Block::Paragraph {
            inlines: vec![Inline::Verbatim(s.into(), Span::NONE)],
            span: Span::NONE,
        };
        assert!(back == [para(s)] || back == [raw], "{s:?} -> {written:?}");
    }
}

#[test]
fn spans_cover_the_source() {
    let input = "\nab **cd** [e f.g]\n";
    let doc = parse_str(input);
    let Block::Paragraph { inlines, span } = &doc.blocks[0] else {
        panic!("expected a paragraph");
    };
    assert_eq!(&input[span.start..span.end], "ab **cd** [e f.g]");
    let Inline::Bold(_, bold) = &inlines[1] else {
        panic!("expected bold");
    };
    assert_eq!(&input[bold.start..bold.end], "**cd**");
    let Inline::Link { span, .. } = &inlines[3] else {
        panic!("expected a link");
    };
    assert_eq!(&input[span.start..span.end], "[e f.g]");
}

#[test]
fn deep_and_repeated_input() {
    for s in [
        "\t",
        "[",
        "**",
        "``",
        "** a",
        "[a ",
        "http://a:",
        "a@",
        "%%date(",
        "|| ",
        "*",
    ] {
        let input = format!("\n{}x\n", s.repeat(50_000));
        let doc = parse_str(&input).strip_spans();
        assert_eq!(parse_str(&emit(&doc)).strip_spans(), doc, "{s:?}");
    }
}

/// The codes of the diagnostics, in order.
fn codes(input: &str) -> Vec<String> {
    let (_, diagnostics) = parse(input);
    diagnostics.iter().map(|d| d.code.to_string()).collect()
}

#[test]
fn raw_and_tagged_areas_stay_in_paragraphs_and_quotes() {
    let area = |s: &str| Inline::TaggedArea {
        content: s.into(),
        one_line: true,
        span: Span::NONE,
    };
    let around = Block::Paragraph {
        inlines: vec![
            text("a"),
            Inline::SoftBreak(Span::NONE),
            area("<b>"),
            Inline::SoftBreak(Span::NONE),
            text("b"),
        ],
        span: Span::NONE,
    };
    let quote = Block::Blockquote {
        children: vec![around.clone()],
        span: Span::NONE,
    };
    assert_eq!(body("a\n''' <b>\nb"), [around]);
    assert_eq!(body("\ta\n''' <b>\n\tb"), [quote]);
    assert_eq!(body("a\n``` x\nb").len(), 3);
    assert!(matches!(
        body("a\n\n\"\"\"\nx\n\"\"\"\nb")[..],
        [
            Block::Paragraph { .. },
            Block::RawBlock { .. },
            Block::Paragraph { .. }
        ]
    ));
}

#[test]
fn raw_areas_do_not_interrupt_blank_lines() {
    // Blank line, area and blank line close the list like two blank lines do.
    assert_eq!(body("- a\n\n''' x\n\nb").len(), 2);
    assert_eq!(body("- a\n\n``` x\n\nb").len(), 1);
}

#[test]
fn addresses_that_do_not_end_there_get_brackets() {
    let doc = T2tDoc {
        blocks: vec![Block::Paragraph {
            inlines: vec![link("http://a.com", "http://a.com", true), text("b")],
            span: Span::NONE,
        }],
        ..Default::default()
    };
    assert_eq!(emit(&doc), "\n[http://a.com http://a.com]b\n\n");
}

#[test]
fn header_that_looks_like_a_body_is_reported() {
    let code = "t2t::markup-in-header";
    assert_eq!(codes("= Intro =\n\nBody text\n"), [code]);
    assert_eq!(codes("```\na\nb\nc\n```\n"), [code, "t2t::unclosed-area"]);
    for line in [
        "- a",
        ": a",
        "| a |",
        "\ta",
        "% a",
        "%!target: html",
        "''' a",
    ] {
        assert_eq!(codes(&format!("{line}\n\n\nbody")), [code], "{line}");
        assert_eq!(codes(&format!("\n{line}\n\n\nbody")), [""; 0], "{line}");
    }
    assert_eq!(codes("Title\nMe\n%%mtime(%Y)\n"), ["t2t::macro-in-header"]);
    assert_eq!(codes("\u{feff}\nMe\n"), ["t2t::byte-order-mark"]);
    assert_eq!(codes("Title\nMe, 50% + you\n2026-01-01\n\nbody"), [""; 0]);
}

#[test]
fn header_has_a_span() {
    assert_eq!(
        parse_str("T\r\nMe\r\n\r\nbody").header_span,
        Some(Span::new(0, 7))
    );
    assert_eq!(parse_str("\nbody").header_span, None);
}

#[test]
fn malformed_input_is_reported() {
    for mark in ["```", "\"\"\"", "'''", "%%%"] {
        assert_eq!(codes(&format!("\n{mark}\na")), ["t2t::unclosed-area"]);
        assert_eq!(codes(&format!("\n{mark}\na\n{mark}")), [""; 0]);
    }
    for title in ["= T ==", "== T", "++ T +", "+T++[a]"] {
        assert_eq!(
            codes(&format!("\n{title}\n")),
            ["t2t::unbalanced-title"],
            "{title}"
        );
    }
    for text in ["+1", "+ a", "+a"] {
        assert_eq!(codes(&format!("\n{text}\n")), [""; 0], "{text}");
    }
}

#[test]
fn settings_that_change_the_contents_are_kept_and_reported() {
    for setting in [
        "include: a.t2t",
        " Include(html): ''a.html''",
        "preproc: 'a' 'b'",
    ] {
        let input = format!("\n%!{setting}\n");
        assert_eq!(codes(&input), ["t2t::setting-not-applied"], "{setting}");
        assert!(emit(&parse_str(&input)).contains(&format!("%!{setting}\n")));
    }
    assert_eq!(codes("\n%!target: html\n"), [""; 0]);
}

/// What a reader sees: raw text counts as text, and neighboring texts are joined.
fn outline(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::Text(s, _) | Inline::Verbatim(s, _) => out.push_str(s),
            Inline::Code(s, _) => out.push_str(&format!("<code:{s}>")),
            Inline::Bold(c, _) => mark(out, "b", c),
            Inline::Italic(c, _) => mark(out, "i", c),
            Inline::Underline(c, _) => mark(out, "u", c),
            Inline::Strikethrough(c, _) => mark(out, "s", c),
            Inline::Link { url, children, .. } => mark(out, url, children),
            other => out.push_str(&format!("{other:?}")),
        }
    }
    fn mark(out: &mut String, name: &str, children: &[Inline]) {
        out.push_str(&format!("<{name}:"));
        outline(children, out);
        out.push('>');
    }
}

fn paragraph_outline(blocks: &[Block]) -> String {
    let mut out = String::new();
    match blocks {
        [Block::Paragraph { inlines, .. }] => outline(inlines, &mut out),
        [Block::Table { rows, .. }] => {
            for cell in &rows[0].cells {
                outline(&cell.inlines, &mut out);
                out.push('|');
            }
        }
        other => panic!("expected a paragraph or table, got {other:?}"),
    }
    out
}

#[test]
fn text_next_to_markup_stays_text() {
    const NONE: Span = Span::NONE;
    let inner = || vec![text("mm")];
    let constructs = [
        Inline::Bold(inner(), NONE),
        Inline::Italic(inner(), NONE),
        Inline::Underline(inner(), NONE),
        Inline::Strikethrough(inner(), NONE),
        Inline::Code("mm".into(), NONE),
        Inline::Verbatim("mm".into(), NONE),
        link("http://e.x/y", "mm", false),
        link("http://e.x/y", "http://e.x/y", true),
    ];
    let texts = [
        "*",
        "ab*",
        "**",
        "ab**",
        "**ab",
        "ab**cd",
        "***",
        "ab *** cd",
        "/",
        "//ab",
        "ab/*",
        "_",
        "__ab",
        "-",
        "--ab",
        "a--b",
        "[",
        "ab[",
        "[[",
        "[ab",
        "ab [ cd",
        "ab[[cd",
        "]",
        "``ab",
        "`",
        "\"",
        "'",
        "''ab",
        "%",
        "http:",
        "http://",
        "www.",
        "a@",
        "é*",
        "ab",
    ];
    for construct in &constructs {
        for s in texts {
            for inlines in [
                vec![text(s), construct.clone(), text(" r")],
                vec![text("q "), construct.clone(), text(s), text(" r")],
                vec![text(s), construct.clone(), text(s), construct.clone()],
            ] {
                let mut expected = String::new();
                outline(&inlines, &mut expected);
                let paragraph = Block::Paragraph {
                    inlines: inlines.clone(),
                    span: NONE,
                };
                let cell = |inlines| TableCell {
                    inlines,
                    align: CellAlign::Left,
                    colspan: 1,
                    span: NONE,
                };
                // The row is one line, so the cells can affect each other.
                let table = Block::Table {
                    rows: vec![TableRow {
                        cells: vec![cell(vec![text(s)]), cell(inlines)],
                        is_header: false,
                        border: true,
                        comments: vec![],
                        span: NONE,
                    }],
                    centered: false,
                    span: NONE,
                };
                for (block, expected) in [
                    (paragraph, expected.clone()),
                    (table, format!("{s}|{expected}|")),
                ] {
                    let doc = T2tDoc {
                        blocks: vec![block],
                        ..Default::default()
                    };
                    let (written, losses) = emit::emit_with_losses(&doc);
                    if losses.is_empty() {
                        let back = paragraph_outline(&parse_str(&written).blocks);
                        assert_eq!(back, expected, "{written:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn what_marks_cannot_hold_is_reported() {
    let losses = |block| {
        let doc = T2tDoc {
            blocks: vec![block],
            ..Default::default()
        };
        emit::emit_with_losses(&doc)
    };
    let paragraph = |inlines| Block::Paragraph {
        inlines,
        span: Span::NONE,
    };
    let code = |s: &str| Block::CodeBlock {
        content: s.into(),
        one_line: false,
        span: Span::NONE,
    };
    let bold = Inline::Bold(vec![text("mm")], Span::NONE);
    assert_eq!(losses(paragraph(vec![text("*"), bold.clone()])).1, [""; 0]);
    assert_eq!(losses(paragraph(vec![text("**a\"\"b"), bold])).1.len(), 1);
    assert_eq!(
        losses(paragraph(vec![Inline::Code("a``b".into(), Span::NONE)]))
            .1
            .len(),
        1
    );
    assert_eq!(
        losses(paragraph(vec![Inline::Tagged("a''b".into(), Span::NONE)]))
            .1
            .len(),
        1
    );
    assert_eq!(losses(code("a\n```\nb")).1.len(), 1);
    assert_eq!(losses(code("```")), ("\n``` ```\n\n".to_string(), vec![]));
}

#[test]
fn text_that_starts_an_address_stays_text() {
    let italic = || Inline::Italic(vec![text("mm")], Span::NONE);
    let written = |inlines| {
        emit(&T2tDoc {
            blocks: vec![Block::Paragraph {
                inlines,
                span: Span::NONE,
            }],
            ..Default::default()
        })
    };
    assert_eq!(
        written(vec![text("http:"), italic()]),
        "\n\"\"http:\"\"//mm//\n\n"
    );
    // On its own, the same text needs no marks.
    assert_eq!(
        written(vec![text("http: "), italic()]),
        "\nhttp: //mm//\n\n"
    );
}

/// The outline of one paragraph, and what was reported, after writing and reading `inlines`.
fn write_and_read(inlines: Vec<Inline>) -> (String, String, Vec<&'static str>) {
    let doc = T2tDoc {
        blocks: vec![Block::Paragraph {
            inlines,
            span: Span::NONE,
        }],
        ..Default::default()
    };
    let (written, losses) = emit::emit_with_losses(&doc);
    let back = paragraph_outline(&parse_str(&written).blocks);
    (written, back, losses)
}

fn assert_kept(inlines: Vec<Inline>) {
    let mut expected = String::new();
    outline(&inlines, &mut expected);
    let (written, back, losses) = write_and_read(inlines);
    // Equal marks that touch are one mark afterwards.
    let expected = ["b", "i", "u", "s", "code"]
        .iter()
        .fold(expected, |s, name| {
            s.replace(&format!("><{name}:"), "\u{0}")
        });
    assert_eq!(
        back.replace('\u{0}', ""),
        expected.replace('\u{0}', ""),
        "{written:?}"
    );
    assert_eq!(losses, [""; 0], "{written:?}");
}

fn bold(children: Vec<Inline>) -> Inline {
    Inline::Bold(children, Span::NONE)
}

fn italic(children: Vec<Inline>) -> Inline {
    Inline::Italic(children, Span::NONE)
}

fn struck(children: Vec<Inline>) -> Inline {
    Inline::Strikethrough(children, Span::NONE)
}

#[test]
fn split_text_does_not_start_a_block() {
    let bar = "=".repeat(20);
    for parts in [
        vec!["-", " ", "x"],
        vec!["+", " ", "x"],
        vec![":", " ", "x"],
        vec!["|", " ", "x"],
        vec!["|", "|", " ", "x"],
        vec!["=", " ", "x", " ", "="],
        vec!["+", "x", "+"],
        vec!["%", "%", "toc"],
        vec!["%", " ", "x"],
        vec!["``", "`", " x"],
        vec!["__", &bar],
        vec!["**", "x", "**"],
        vec!["[", "x", " ", "#y", "]"],
    ] {
        assert_kept(parts.into_iter().map(text).collect());
    }
}

#[test]
fn text_and_marks_do_not_make_a_block_together() {
    let x = || vec![text("x")];
    assert_kept(vec![text("="), bold(x()), text("=")]);
    assert_kept(vec![text("+"), bold(x()), text("+")]);
    assert_kept(vec![text("- "), bold(x())]);
    assert_kept(vec![text(": "), italic(x())]);
    assert_kept(vec![text("| "), italic(x())]);
    assert_kept(vec![struck(vec![text(&"=".repeat(16))])]);
    assert_kept(vec![Inline::Underline(
        vec![text(&"-".repeat(30))],
        Span::NONE,
    )]);
}

#[test]
fn split_text_stays_in_list_items_and_quotes() {
    let parts = |parts: &[&str]| Block::Paragraph {
        inlines: parts.iter().map(|s| text(s)).collect(),
        span: Span::NONE,
    };
    let dash = || parts(&["-", " ", "x"]);
    let list = bullets(vec![vec![para("a"), dash()], vec![dash()]]);
    let quote = Block::Blockquote {
        children: vec![dash()],
        span: Span::NONE,
    };
    let doc = |block| T2tDoc {
        blocks: vec![block],
        ..Default::default()
    };
    assert_eq!(emit(&doc(list)), "\n- a\n\n  \"\"- x\"\"\n- - x\n\n\n");
    assert_eq!(emit(&doc(quote)), "\n\t- x\n\n");
}

#[test]
fn neighboring_marks_with_the_same_mark_inside_are_joined() {
    let written = |a, b| write_and_read(vec![bold(vec![a]), bold(vec![b])]).0;
    let code = |s: &str| Inline::Code(s.into(), Span::NONE);
    let raw = |s: &str| Inline::Verbatim(s.into(), Span::NONE);
    let em = |s: &str| italic(vec![text(s)]);
    assert_eq!(written(em("a"), em("b")), "\n**//ab//**\n\n");
    assert_eq!(written(code("a"), code("b")), "\n**``ab``**\n\n");
    assert_eq!(written(raw("_"), raw("//b")), "\n**\"\"_//b\"\"**\n\n");
    assert_eq!(written(em("a"), text("b")), "\n**//a//b**\n\n");
    assert_eq!(written(em("a"), code("b")), "\n**//a//``b``**\n\n");
}

#[test]
fn pairs_of_nested_marks_keep_their_text() {
    let leaf = || vec![text("a")];
    let marks: [fn(Vec<Inline>) -> Inline; 3] = [bold, italic, struck];
    for outer in marks {
        for inner in marks {
            for outer2 in marks {
                for inner2 in marks {
                    let pair = vec![outer(vec![inner(leaf())]), outer2(vec![inner2(leaf())])];
                    let (written, back, losses) = write_and_read(pair);
                    // Marks can be joined, but no mark character may be left as text.
                    assert_eq!(
                        back.matches(":a").count()
                            + back.matches("aa").count()
                            + back.matches(">a").count(),
                        2,
                        "{written:?} {back:?}"
                    );
                    assert!(!back.contains(['*', '/', '-']), "{written:?} {back:?}");
                    assert_eq!(losses, [""; 0]);
                }
            }
        }
    }
}

#[test]
fn macros_end_where_they_should() {
    let date = || Inline::Macro("date".into(), Span::NONE);
    let written = |after: Inline| {
        let (written, _, losses) = write_and_read(vec![date(), after]);
        (written, losses.len())
    };
    assert_eq!(
        written(text("(x)")),
        ("\n%%date\"\"(x)\"\"\n\n".to_string(), 0)
    );
    assert_eq!(written(text("s")), ("\n%%date\"\"s\"\"\n\n".to_string(), 0));
    assert_eq!(written(text("(x")), ("\n%%date(x\n\n".to_string(), 0));
    assert_eq!(written(text(" s")), ("\n%%date s\n\n".to_string(), 0));
    let underline = |i| Inline::Underline(vec![i], Span::NONE);
    assert_eq!(written(underline(text("x"))).1, 1);
    assert_eq!(write_and_read(vec![underline(date())]).2.len(), 1);
    let parenthesis = vec![date(), text("(x"), bold(vec![text("y)")])];
    assert_eq!(write_and_read(parenthesis).2.len(), 1);
    let toc = || Inline::Macro("toc".into(), Span::NONE);
    assert_eq!(write_and_read(vec![toc()]).2.len(), 0);
    let (written, _, losses) = write_and_read(vec![toc(), text(" x")]);
    assert_eq!((written.as_str(), losses.len()), ("\n %%toc x\n\n", 1));
}

#[test]
fn text_before_an_email_address_stays_outside() {
    let email = || link("a@b.com", "a@b.com", true);
    assert_kept(vec![text("x."), email()]);
    assert_kept(vec![text("x-"), email()]);
    assert_eq!(write_and_read(vec![text("-"), email()]).0, "\n-a@b.com\n\n");
}

#[test]
fn raw_text_that_cannot_be_joined_is_reported() {
    let raw = |s: &str| Inline::Verbatim(s.into(), Span::NONE);
    let losses = |parts: Vec<Inline>| write_and_read(parts).2.len();
    assert_eq!(losses(vec![raw("*"), raw("\""), raw("\"a''")]), 1);
    assert_eq!(losses(vec![raw("a"), raw("\""), raw("b")]), 0);
}

#[test]
fn images_and_macros_keep_text_around_them() {
    let image = || Inline::Image {
        url: "a.png".into(),
        span: Span::NONE,
    };
    let date = || Inline::Macro("date".into(), Span::NONE);
    for s in ["*", "**", "[", "ab[", "]", "%", "http:", "``ab", "x"] {
        for construct in [image(), date()] {
            for inlines in [
                vec![text(s), construct.clone(), text(" r")],
                vec![text("q "), construct, text(s), text(" r")],
            ] {
                let (mut expected, strip) = (String::new(), |i: &Inline| i.strip_spans());
                outline(
                    &inlines.iter().map(strip).collect::<Vec<_>>(),
                    &mut expected,
                );
                let doc = T2tDoc {
                    blocks: vec![Block::Paragraph {
                        inlines,
                        span: Span::NONE,
                    }],
                    ..Default::default()
                };
                let (written, losses) = emit::emit_with_losses(&doc);
                let back = paragraph_outline(&parse_str(&written).strip_spans().blocks);
                assert_eq!(back, expected, "{written:?}");
                assert_eq!(losses, [""; 0], "{written:?}");
            }
        }
    }
}
