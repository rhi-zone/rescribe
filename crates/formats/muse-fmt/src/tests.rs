use crate::*;

fn blocks(input: &str) -> Vec<Block> {
    MuseDoc::parse(input.as_bytes()).0.strip_spans().blocks
}

fn text(s: &str) -> Inline {
    Inline::Text(s.into(), Span::NONE)
}

fn para(inlines: Vec<Inline>) -> Block {
    Block::Paragraph {
        inlines,
        span: Span::NONE,
    }
}

fn inlines(input: &str) -> Vec<Inline> {
    match blocks(input).into_iter().next() {
        Some(Block::Paragraph { inlines, .. }) => inlines,
        other => panic!("expected a paragraph, got {other:?}"),
    }
}

/// Parsing what was emitted gives the same document, and the streaming writer
/// gives the same bytes.
fn roundtrip(input: &str) {
    let doc = MuseDoc::parse(input.as_bytes()).0.strip_spans();
    let out = doc.emit();
    let again = MuseDoc::parse(&out).0.strip_spans();
    let shown = String::from_utf8_lossy(&out);
    assert_eq!(again, doc, "{input:?} was written as {shown:?}");
    let mut w = MuseDoc::writer(Vec::new());
    for event in MuseDoc::events(input.as_bytes()) {
        w.write_event(event);
    }
    assert_eq!(String::from_utf8_lossy(&w.finish()), shown);
}

#[test]
fn roundtrips() {
    for input in [
        "#title A\n#author B\n\n* H\nmore\n\ntext\n",
        "#title\n\n #anchor text\n\n#next\n** H\n",
        "a *b* **c** ***d*** _e_ =f= <em>g</em> <code>h=</code> ~~ x^2^\n",
        "a * b *c d* e **f\n* a heading\n",
        "  quote\n  more\n\n      center\n\n                         right\n",
        "<quote>\n - a\n - b\n\n   c\n\n   1. d\n   2. e\n\nT :: f\n  :: g\n</quote>\n",
        " - a\n\n\n - b\n\n 1. c\n\n a. d\n\n iv. e\n",
        " -\n - - x\n   - y\n",
        "|| a || b ||\n| c | d |\n||| e ||| f |||\n|+ cap +|\n",
        "| a | b |\n| :--- | :---: |\n|  | d |\n|---+---|\n",
        "<verse>\n  a\n\n b *c*\n</verse>\n\n> d\n>   e\n>\n> f\n",
        "<example>\n  x\n\n y</example>\n\n{{{\n</example>\n}}}\n\n<src lang=\"c\">\nz\n</src>\n",
        "; one\n\n<comment>\ntwo\n</comment>\n\n<literal style=\"latex\">\n\\x\n</literal>\n",
        "x [1] {2}\n\n[1] note\n\n    more\n\n{2} other\n",
        "[[u]] [[u][d *e*]] [[a.png 50 r][cap]] [[URL:a.png]] [[u][b.png]]\n",
        "<verbatim>*a* [1] | b :: </verbatim>\n\n<verbatim>----</verbatim>\n",
        "a<sup>b</sup> <[it]>c</[it]> <<<d>>> <ruby>e|f</ruby> <class name=\"g\">h</class><br>\n",
        "----\n\n       * * * * *\n\n+---+\n| a |\n+---+\n",
        "</quote>\n\n<quote>\nunclosed\n",
        "T :: u\n     :: w\n",
        "T ::\n  - a\n  - b\n\nU :: v\n",
        "* H\n#a\n\n#b\n* I\nmore\n#c\n\n* J\n#d\n#e\n",
        " b. x\n d. y\n     3. z\n     2. w\n        iv. r\n        i. s\n a. t\n",
        "     - a\n - b\n   c\n\n       - d\n     - e\n",
        " 1.\n   - a\n 2.  - b\n\n    text\n",
        " 10. a\n   - b\n\n    text\n",
        " 25. a\n 1. b\n\n x. c\n xi. d\n\n y. e\n z. f\n a. g\n",
        "<literal style=\"a\" exact=\"t\">\nx\n</literal>\n\nb <literal exact=\"t\">c</literal>\n",
        "<lisp>\n; a\n\n* b\n</lisp> c\n\nd <python>(*e*\n  * f)</python> <ruby>g</ruby> <contents>\n",
        "  <perl>a\n   b\n  c</perl>\n",
        "| a | b |\n| --- 30 --- | --- 700 --- |\n| --- 1 --- | --- |\n",
        "                    A. Smith\n\n          - text\n\n==a =b= ==\n",
    ] {
        roundtrip(input);
    }
}

#[test]
fn a_rule_needs_blank_lines_around_it() {
    assert!(matches!(
        blocks("----\n")[..],
        [Block::HorizontalRule { .. }]
    ));
    assert_eq!(
        blocks("----\na\n"),
        [para(vec![
            text("----"),
            Inline::SoftBreak(Span::NONE),
            text("a")
        ])]
    );
}

#[test]
fn double_tilde_is_a_space() {
    assert_eq!(
        inlines("a~~b\n"),
        [text("a"), Inline::NonBreakingSpace(Span::NONE), text("b")]
    );
}

#[test]
fn unclosed_markup_is_text() {
    assert_eq!(inlines("a *b [[c <em>d\n"), [text("a *b [[c <em>d")]);
}

#[test]
fn deep_nesting_is_limited() {
    for input in [
        "<quote>\n".repeat(5000),
        " - ".repeat(5000),
        "<em>".repeat(5000) + "x" + &"</em>".repeat(5000),
        (0..500).map(|n| " ".repeat(2 * n + 1) + "- a\n").collect(),
    ] {
        roundtrip(&input);
    }
}

/// Text that looks like markup stays text, wherever it is.
#[test]
fn markup_in_text_is_escaped() {
    let snippets = [
        "=",
        "==",
        "===",
        "==ab",
        "=a=",
        "== a ==",
        "ab== a ==cd",
        "*",
        "**a**",
        "***",
        "a*",
        "_",
        "_a_",
        "__",
        "~",
        "~~",
        "~~~",
        "[[",
        "[[a]]",
        "]",
        "]]",
        "[1]",
        "[1] a",
        "{1} a",
        "<b>",
        "<em>a</em>",
        "<lisp>",
        "</quote>",
        "<quote>",
        "<verbatim>",
        "</verbatim>",
        "<<<",
        ">>>",
        "<",
        ">",
        "- a",
        "-",
        "1. a",
        "a. b",
        "iv. b",
        "a :: b",
        "::",
        ":",
        "|",
        "| a",
        "a |",
        "||",
        "+|",
        "; a",
        ";",
        "> a",
        "#a",
        "# a",
        "* a",
        "----",
        "{{{",
        "}}}",
        "+--+",
        " a ",
        "\t",
        "é=",
        "* * * * *",
        "|---|",
        "---",
        "--- 30 ---",
        "a.png",
    ];
    let bold = |children| Inline::Bold(children, MarkupSyntax::Punctuation, Span::NONE);
    let link = |children| Inline::Link {
        url: "u".into(),
        children,
        span: Span::NONE,
    };
    for s in snippets {
        let quote = |syntax| Block::Blockquote {
            children: vec![para(vec![text(s)])],
            syntax,
            span: Span::NONE,
        };
        for block in [
            para(vec![text(s)]),
            para(vec![bold(vec![text(s)])]),
            para(vec![text(s), bold(vec![text("m")]), text(s)]),
            para(vec![text(s), link(vec![text("m")]), text(s)]),
            para(vec![link(vec![text(s)])]),
            para(vec![text("m"), Inline::SoftBreak(Span::NONE), text(s)]),
            quote(BlockSyntax::Tag),
            quote(BlockSyntax::Indent),
            Block::RightBlock {
                children: vec![para(vec![text(s)])],
                syntax: BlockSyntax::Indent,
                span: Span::NONE,
            },
            Block::Heading {
                level: 1,
                anchor: None,
                inlines: vec![text(s)],
                span: Span::NONE,
            },
            Block::List {
                kind: ListKind::Bullet,
                indent: 0,
                items: vec![ListItem {
                    children: vec![para(vec![text(s)])],
                    span: Span::NONE,
                }],
                span: Span::NONE,
            },
            Block::DefinitionList {
                indent: 0,
                items: vec![DefinitionItem {
                    term: vec![text(s)],
                    descriptions: vec![vec![para(vec![text(s)])]],
                    span: Span::NONE,
                }],
                span: Span::NONE,
            },
            Block::Table {
                rows: vec![TableRow {
                    kind: RowKind::Body,
                    cells: vec![TableCell {
                        inlines: vec![text(s)],
                        span: Span::NONE,
                    }],
                    span: Span::NONE,
                }],
                span: Span::NONE,
            },
        ] {
            let doc = MuseDoc {
                blocks: vec![block],
                ..MuseDoc::default()
            };
            let out = doc.emit();
            let again = MuseDoc::parse(&out).0.strip_spans();
            assert_eq!(again, doc, "written as {:?}", String::from_utf8_lossy(&out));
        }
    }
}

#[test]
fn definitions_and_rows_can_start_with_a_tag() {
    for start in [
        "<em>a</em>",
        "<verbatim>=</verbatim>a",
        "<class name=\"b :: | c\">a</class>",
    ] {
        assert!(matches!(
            blocks(&format!("{start} :: d\n"))[..],
            [Block::DefinitionList { .. }]
        ));
        assert!(matches!(
            blocks(&format!("{start} | d\n"))[..],
            [Block::Table { .. }]
        ));
        assert!(matches!(
            blocks(&format!("{start} d\n"))[..],
            [Block::Paragraph { .. }]
        ));
        roundtrip(&format!("{start} :: d\n\n{start} | d\n\n{start} d\n"));
    }
}

#[test]
fn an_anchor_below_a_heading_is_its_anchor() {
    assert_eq!(
        blocks("*** Next section with an anchor\n#nextsection\n"),
        [Block::Heading {
            level: 3,
            anchor: Some(HeadingAnchor {
                name: "nextsection".into(),
                below: true
            }),
            inlines: vec![text("Next section with an anchor")],
            span: Span::NONE,
        }]
    );
}

/// The start and number of items of each list.
fn lists(input: &str) -> Vec<(u32, usize)> {
    blocks(input)
        .iter()
        .map(|b| match b {
            Block::List {
                kind: ListKind::Ordered { start, .. },
                items,
                ..
            } => (*start, items.len()),
            Block::List { items, .. } => (0, items.len()),
            other => panic!("expected a list, got {other:?}"),
        })
        .collect()
}

#[test]
fn item_numbers_count() {
    assert_eq!(lists(" b. a\n d. b\n"), [(2, 1), (4, 1)]);
    assert_eq!(
        lists(" 3. a\n 4. b\n 1. c\n 6. d\n 2. e\n"),
        [(3, 4), (2, 1)]
    );
}

#[test]
fn blank_lines_do_not_end_a_list() {
    assert_eq!(lists(" - a\n\n\n\n - b\n"), [(0, 2)]);
}

#[test]
fn a_far_indented_marker_is_text() {
    let doc = blocks("                    A. Smith\n");
    assert!(matches!(&doc[..], [Block::RightBlock { children, .. }]
        if *children == [para(vec![text("A. Smith")])]));
}

#[test]
fn lists_in_a_row_stay_apart() {
    let list = || Block::List {
        kind: ListKind::Bullet,
        indent: 0,
        items: vec![ListItem {
            children: vec![para(vec![text("a")])],
            span: Span::NONE,
        }],
        span: Span::NONE,
    };
    let doc = MuseDoc {
        blocks: vec![list(), list()],
        ..MuseDoc::default()
    };
    assert_eq!(String::from_utf8_lossy(&doc.emit()), " - a\n\n;\n\n - a\n");
}

#[test]
fn tags_kept_as_text_are_reported() {
    for input in [
        "<quote>a</quote>\n",
        "<class>a</class>\n",
        "<em x=\"y\">a</em>\n",
        "a <lisp>b\n",
    ] {
        assert!(!MuseDoc::parse(input.as_bytes()).1.is_empty(), "{input:?}");
    }
}

#[test]
fn evaluated_tags_are_source() {
    let source = "<lisp>(* 2 *b*)</lisp>";
    assert_eq!(
        inlines(source),
        [Inline::Evaluated {
            source: source.into(),
            span: Span::NONE
        }]
    );
    let source = "<lisp>(a\n\n; b\n* c)</lisp>";
    assert_eq!(
        blocks(source),
        [Block::Evaluated {
            source: source.into(),
            span: Span::NONE
        }]
    );
}

#[test]
fn spans_cover_the_source() {
    let input = " - a *b*\n   c\n";
    let (doc, _) = MuseDoc::parse(input.as_bytes());
    let [Block::List { items, span, .. }] = &doc.blocks[..] else {
        panic!("expected a list");
    };
    assert_eq!(&input[span.start..span.end], "- a *b*\n   c");
    let [Block::Paragraph { inlines, .. }] = &items[0].children[..] else {
        panic!("expected a paragraph");
    };
    let Inline::Italic(_, _, span) = &inlines[1] else {
        panic!("expected italics");
    };
    assert_eq!(&input[span.start..span.end], "*b*");
}

#[cfg(feature = "rescribe")]
mod ir {
    use crate::rescribe::{emit, parse};
    use rescribe_core::{Document, Node};
    use rescribe_std::{node, prop};

    fn text(s: &str) -> Node {
        Node::new(node::TEXT).prop(prop::CONTENT, s)
    }

    fn written(blocks: Vec<Node>) -> (String, usize) {
        let root = Node::new(node::DOCUMENT).children(blocks);
        let result = emit(&Document::new().with_content(root)).unwrap();
        (
            String::from_utf8(result.value).unwrap(),
            result.warnings.len(),
        )
    }

    fn paragraph(inline: Node) -> Node {
        Node::new(node::PARAGRAPH).child(inline)
    }

    #[test]
    fn muse_survives_the_ir() {
        for input in [
            "#desc a\n\n* H\n#h\n\n#i\n* I\n",
            "<div id=\"i\" dir=\"rtl\" title=\"x\">\na\n</div>\n\n<div>\nb\n</div>\n",
            "<div class=\"biblio\">\na\n</div>\n",
            " 1. a\n   - b\n\n     - c\n - d\n",
            " 3. a\n    - b\n\n 7. c\n",
            "<literal style=\"a\" exact=\"t\">\nb\n</literal>\n\n<lisp>\nc\n</lisp>\n",
            "| a | b |\n| --- 30 --- | --- 70 --- |\n| c | d |\n",
            "a <class name=\"b\"><[it]>c</[it]></class> <lisp>d</lisp>\n",
        ] {
            let ast = |s: &str| crate::parse::parse(s.as_bytes()).0.strip_spans();
            let doc = parse(input).unwrap().value;
            let out = emit(&doc).unwrap();
            let out = String::from_utf8(out.value).unwrap();
            assert_eq!(ast(&out), ast(input), "{input:?} was written as {out:?}");
        }
    }

    #[test]
    fn description_and_desc_are_kept_apart() {
        let doc = parse("#desc a\n#description b\n\nc\n").unwrap().value;
        assert_eq!(doc.metadata.get_str("desc"), Some("a"));
        assert_eq!(doc.metadata.get_str("description"), Some("b"));
    }

    #[test]
    fn alignment_is_written() {
        let centered = paragraph(text("a")).prop(prop::STYLE_ALIGN, "center");
        assert_eq!(written(vec![centered]), ("      a\n".into(), 0));
        let row = |kind: &str, align: Option<&str>| {
            let cell = Node::new(kind).child(text("a"));
            let cell = match align {
                Some(align) => cell.prop(prop::STYLE_ALIGN, align),
                None => cell,
            };
            Node::new(node::TABLE_ROW).child(cell)
        };
        let table = Node::new(node::TABLE).children([
            row(node::TABLE_HEADER, None),
            row(node::TABLE_CELL, Some("right")),
        ]);
        assert_eq!(
            written(vec![table]),
            ("|| a ||\n| ---: |\n| a |\n".into(), 0)
        );
    }

    #[test]
    fn nested_regions_keep_all_properties() {
        let div = Node::new(node::DIV)
            .prop("html:dir", "rtl")
            .prop("html:lang", "he")
            .prop(prop::CLASSES, "x")
            .child(paragraph(text("a")));
        assert_eq!(
            written(vec![div]),
            (
                "<<<\n<[he]>\n<div class=\"x\">\na\n</div>\n</[he]>\n>>>\n".into(),
                0
            )
        );
        let span = Node::new(node::SPAN)
            .prop("html:lang", "it")
            .prop(prop::CLASSES, "x")
            .child(text("a"));
        assert_eq!(
            written(vec![paragraph(span)]),
            ("<[it]><class name=\"x\">a</class></[it]>\n".into(), 0)
        );
    }

    #[test]
    fn heading_ids_are_anchors() {
        let heading = |id: &str| {
            Node::new(node::HEADING)
                .prop(prop::LEVEL, 1i64)
                .prop(prop::ID, id)
                .child(text("a"))
        };
        assert_eq!(written(vec![heading("b")]), (" #b\n* a\n".into(), 0));
        assert_eq!(written(vec![heading("b_1")]), ("* a\n".into(), 1));
    }

    #[test]
    fn losses_are_reported() {
        let raw = |kind: &str, content: &str| Node::new(kind).prop(prop::CONTENT, content);
        let list = || {
            let item = Node::new(node::LIST_ITEM).child(paragraph(text("a")));
            Node::new(node::LIST).prop(prop::ORDERED, false).child(item)
        };
        for blocks in [
            vec![paragraph(
                Node::new(node::SPAN)
                    .prop("style:color", "red")
                    .child(text("a")),
            )],
            vec![paragraph(
                Node::new(node::IMAGE)
                    .prop(prop::URL, "a.png")
                    .prop(prop::TITLE, "b"),
            )],
            vec![paragraph(text("a")).prop(prop::STYLE_ALIGN, "justify")],
            vec![paragraph(raw(node::RAW_INLINE, "a</literal>b"))],
            vec![paragraph(
                Node::new("math_inline").prop("math:source", "a</math>b"),
            )],
            vec![paragraph(
                Node::new(node::SPAN)
                    .prop("muse:ruby", "a")
                    .child(text("b|c")),
            )],
            vec![raw(node::RAW_BLOCK, "a</literal>b")],
            vec![list(), list()],
        ] {
            let shown = format!("{blocks:?}");
            assert!(written(blocks).1 > 0, "no warning for {shown}");
        }
    }
}
