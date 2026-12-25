use rescribe_format_api::{Emit, Parse};

use crate::*;

/// One input per construct and per way to get one wrong.
const SAMPLES: &[&str] = &[
    "",
    "one\ntwo  \n\n\nthree",
    "====== a **b** @tag ======\n== c\n=== d = ===\n== == \n==e==\n",
    "-----\n\n-----\n----\ntext\n------\n",
    "* a\n* b\n\t* c\n\t\t* d\n* e\n",
    "1. a\n1. b\n\ta. c\n\t* d\n* e\n10. f\n",
    "1. a\n\t* b\n* c\n",
    "\t* a\n\t\t* b\n* c\n",
    "[ ] a\n[*] b\n[x] c\n[>] d\n[<] e\n• f\n* \n* * g\n",
    "* a\n\n* b\n",
    "in\n\tindented\n\tmore\n        two\n   three spaces\nout\n",
    "'''\na\n\n**b**\n'''\nafter\n'''\n'''\n",
    "\t'''\n\ta\n\t\tb\nc\n\t'''\n",
    "'''\n\n'''\n\t'''\n\n\n\t'''\n{{{a:\n\n}}}\n'''\n\na\n\n'''\n",
    "'''\nopen\n\t'''\n* a\n",
    "{{{code: lang=\"py\" linenumbers=\"True\"\nx = 1\n}}}\n{{{equation:\n\\pi\n}}}\n",
    "{{{code: lang=\"py\"\nopen\n",
    "| a < | **b** |\n|:---|:-:|\n| c \\| d | //e// \\n f |\n| [[g\\|h]] |\ntext\n",
    "| a | b |\n| c | d |\n",
    "| a |\n|---|\n",
    "| a |\ntext\n",
    "| a |\n\n\n|:-|\n\n| b |\n| c |\n\n| d |\n\ntext\n",
    "| a |\n\n|--|\n\ntext\n",
    "Content-Type: text/x-zim-wiki\nA: \nB:c\n",
    "Content-Type: text/x-zim-wiki\nA:\nB: c\n\nd\n",
    "**a //b __c ~~d ''e''~~__//** H_{2}O x^{y} ''**f**''\n",
    "**a\nb** //c http://d.e// ''' ____ **** ~~\n",
    "[[a]] [[a|b]] [[a|//b//]] [[|a]] [[a|]] [[]] [[||]] [[[a]]] [[[a[b]]]\n",
    "http://a.b/c(d)). www.a.b, a_b@c.d. mailto:a@b.c file:///a/b; a@b http://a_b/\n",
    "{{a.png}} {{a.png?width=5&href=x|alt}} {{http://a/b?c=d}} {{id: name}} {{}} {{{a}}\n",
    "@a b@c (@d) **@e**\n",
    "Content-Type: text/x-zim-wiki\nWiki-Format: zim 0.6\nX: a\n b\n\n====== T ======\n",
    "a\r\nb\r\n\r\n* c\r\n'''\r\nd\r\n'''\r\n",
    "\u{feff}== é ü ==\n• ö **ß**\n",
];

fn parse(input: &str) -> ZimwikiDoc {
    ZimwikiDoc::parse(input.as_bytes()).0
}

fn events(input: &[u8]) -> Vec<OwnedEvent> {
    <ZimwikiDoc as rescribe_format_api::Events>::events(input)
        .map(Event::into_owned)
        .collect()
}

fn emit(doc: &ZimwikiDoc) -> String {
    String::from_utf8(doc.emit()).unwrap()
}

fn first_inlines(input: &str) -> Vec<Inline> {
    match parse(input).strip_spans().blocks.swap_remove(0) {
        Block::Paragraph { inlines, .. } => inlines,
        other => panic!("not a paragraph: {other:?}"),
    }
}

#[test]
fn round_trips() {
    for input in SAMPLES {
        let first = parse(input).strip_spans();
        let output = emit(&first);
        let second = parse(&output).strip_spans();
        assert_eq!(
            format!("{first:#?}"),
            format!("{second:#?}"),
            "input {input:?}, output {output:?}"
        );
    }
}

#[test]
fn readers_agree() {
    for input in SAMPLES {
        let mut walked = Vec::new();
        crate::emit::walk(&parse(input), &mut |event| walked.push(event.into_owned()));
        let pulled = events(input.as_bytes());
        assert_eq!(walked, pulled, "input {input:?}");
        for size in [1, 2, 7, 1000] {
            let mut pushed = Vec::new();
            let mut parser = StreamingParser::new(|event| pushed.push(event));
            let mut batch = BatchParser::new();
            for chunk in input.as_bytes().chunks(size) {
                parser.feed(chunk);
                batch.feed(chunk);
            }
            parser.finish();
            assert_eq!(pushed, pulled, "input {input:?} in chunks of {size}");
            assert_eq!(
                format!("{:?}", batch.finish().0),
                format!("{:?}", parse(input))
            );
        }
    }
}

#[test]
fn writers_agree() {
    for input in SAMPLES {
        let mut writer = Writer::new(Vec::new());
        for event in events::events(input) {
            writer.write_event(event);
        }
        assert_eq!(writer.finish(), parse(input).emit(), "input {input:?}");
    }
}

#[test]
fn italics_do_not_end_at_a_scheme() {
    let inlines = first_inlines("//see x:// here//\n");
    assert!(matches!(&inlines[..], [Inline::Italic(c, _)]
        if matches!(&c[..], [Inline::Text(t, _)] if t == "see x:// here")));
}

#[test]
fn urls_end_like_in_gfm() {
    // From Zim's testGFMAutolinks.
    let inlines = first_inlines("Test www.google.com/search?q=Markup+(business))) 456");
    assert!(
        matches!(&inlines[1], Inline::Link { url, autolink: true, .. }
        if url == "www.google.com/search?q=Markup+(business)")
    );
    assert!(matches!(&inlines[2], Inline::Text(t, _) if t == ")) 456"));
}

#[test]
fn link_brackets_match() {
    // From Zim's testMatchingLinkBrackets.
    let inlines = first_inlines("[[[foo]]] [[[bar[baz]]]");
    let urls: Vec<_> = inlines
        .iter()
        .filter_map(|inline| match inline {
            Inline::Link { url, .. } => Some(url.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(urls, ["foo", "bar[baz]"]);
}

#[test]
fn spans_cover_the_source() {
    let input = "x **b**\n| a |\n| c\\|d |\n";
    let doc = parse(input);
    let Block::Paragraph { inlines, span, .. } = &doc.blocks[0] else {
        panic!("not a paragraph");
    };
    assert_eq!(&input[span.start..span.end], "x **b**");
    let Inline::Bold(_, span) = &inlines[1] else {
        panic!("not bold");
    };
    assert_eq!(&input[span.start..span.end], "**b**");
    let Block::Table { rows, .. } = &doc.blocks[1] else {
        panic!("not a table");
    };
    let Inline::Text(text, span) = &rows[1].cells[0].inlines[0] else {
        panic!("not text");
    };
    assert_eq!(text, "c|d");
    assert_eq!(&input[span.start..span.end], "c\\|d");
}

#[test]
fn invalid_utf8_keeps_the_rest() {
    let (doc, diagnostics) = ZimwikiDoc::parse(b"a\xffb **c**\n");
    assert_eq!(emit(&doc), "a\u{fffd}b **c**\n\n");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].span, Span::new(1, 2));
}

#[test]
fn unclosed_block_is_reported() {
    let (_, diagnostics) = ZimwikiDoc::parse(b"'''\na\n");
    assert_eq!(diagnostics[0].code, "zimwiki::unclosed-block");
}

#[test]
fn deep_lists_do_not_overflow_the_stack() {
    let input: String = (0..3000)
        .map(|depth| "\t".repeat(depth) + "* a\n")
        .collect();
    let doc = parse(&input).strip_spans();
    assert_eq!(emit(&doc), input + "\n");
}

#[test]
fn object_attributes_are_read() {
    let pairs = object_attributes(r#"lang="a ""b""" Width=5 junk x="#);
    let expected = [("lang", "a \"b\""), ("width", "5"), ("x", "")];
    assert_eq!(
        pairs,
        expected.map(|(name, value)| (name.to_string(), value.to_string()))
    );
}

#[test]
fn writer_writes_as_it_goes() {
    struct Count<'a>(&'a std::cell::Cell<usize>);
    impl std::io::Write for Count<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.set(self.0.get() + bytes.len());
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let written = std::cell::Cell::new(0);
    let mut writer = Writer::new(Count(&written));
    writer.write_event(Event::StartParagraph { indent: 0 });
    for _ in 0..2000 {
        writer.write_event(Event::Text("0123456789".into()));
    }
    assert!(written.get() > 10_000);
}

#[cfg(feature = "rescribe")]
#[test]
fn document_round_trips() {
    for input in SAMPLES {
        let document = crate::rescribe::parse(input).unwrap().value;
        let output = crate::rescribe::emit(&document).unwrap().value;
        assert_eq!(
            String::from_utf8(output).unwrap(),
            emit(&parse(input)),
            "input {input:?}"
        );
    }
}

const NONE: Span = Span::NONE;

fn text(text: &str) -> Inline {
    Inline::Text(text.to_string(), NONE)
}

fn paragraph(inlines: Vec<Inline>) -> Block {
    Block::Paragraph {
        indent: 0,
        inlines,
        span: NONE,
    }
}

fn code(indent: usize, content: &str) -> Block {
    Block::CodeBlock {
        indent,
        content: content.to_string(),
        span: NONE,
    }
}

fn link(url: &str, children: Vec<Inline>) -> Inline {
    Inline::Link {
        url: url.to_string(),
        children,
        autolink: false,
        span: NONE,
    }
}

/// The output for `blocks`, and whether it is reported to read back
/// differently. The streaming writer must agree.
fn write(blocks: Vec<Block>) -> (String, bool) {
    let doc = ZimwikiDoc {
        blocks,
        ..ZimwikiDoc::default()
    };
    let (output, losses) = doc.emit_checked();
    let mut writer = Writer::new(Vec::new());
    crate::emit::walk(&doc, &mut |event| writer.write_event(event));
    assert_eq!(writer.finish(), output);
    (String::from_utf8(output).unwrap(), !losses.is_empty())
}

#[track_caller]
fn assert_inlines(inlines: Vec<Inline>, expected: &str, loses: bool) {
    let written = write(vec![paragraph(inlines)]);
    assert_eq!(written, (format!("{expected}\n\n"), loses));
}

#[test]
fn parsed_pages_lose_nothing() {
    for input in SAMPLES {
        let (_, mut losses) = parse(input).emit_checked();
        // What Zim ignores in an image address isn't lost by writing it.
        losses.retain(|loss| loss.code != "zimwiki::zim-differs");
        assert!(losses.is_empty(), "input {input:?}: {losses:?}");
    }
}

#[test]
fn text_that_reads_as_markup_is_reported() {
    for markup in [
        "* a",
        "1. a",
        "A. Smith",
        "[ ] a",
        "== a",
        "'''",
        "| a |\n| b |",
        "@home",
        "a ** b ** c",
        "'' x ''",
        "[[x]]",
        "{{x}}",
        "http://a.b",
        "a@b.c",
        "\ta",
        "a\n\nb",
    ] {
        let expected = match markup {
            // Closed by nothing, so it is text.
            "'''" => false,
            _ => true,
        };
        let (output, loses) = write(vec![paragraph(vec![text(markup)])]);
        assert_eq!(output, format!("{markup}\n\n"));
        assert_eq!(loses, expected, "{markup:?}");
    }
    for plain in [
        "a * b", "a ** b", "1.a", "==a", "| a |", "a/b", "[a]", "-----",
    ] {
        assert_inlines(vec![text(plain)], plain, false);
    }
}

#[test]
fn text_that_opens_a_block_with_later_text_is_reported() {
    let fence = || paragraph(vec![text("'''")]);
    assert!(write(vec![fence(), fence()]).1);
    assert!(
        write(vec![
            paragraph(vec![text("a")]),
            paragraph(vec![text("-----")])
        ])
        .1
    );
}

#[test]
fn code_that_would_close_its_block() {
    let (output, loses) = write(vec![code(0, "'''\nDoc.\n'''\nx")]);
    assert_eq!(output, "{{{code:\n'''\nDoc.\n'''\nx\n}}}\n\n");
    assert!(!loses);
    let (output, loses) = write(vec![code(1, "'''\nx\n\t'''")]);
    assert_eq!(output, "\t'''\n'''\n\tx\n\t\t'''\n\t'''\n\n");
    assert!(!loses);
    assert!(write(vec![code(0, "'''\n}}}")]).1);

    let object = |object_type: &str| Block::Object {
        indent: 0,
        object_type: object_type.to_string(),
        params: String::new(),
        content: "}}}".to_string(),
        span: NONE,
    };
    let (output, loses) = write(vec![object("code")]);
    assert_eq!((output.as_str(), loses), ("'''\n}}}\n'''\n\n", false));
    assert!(write(vec![object("diagram")]).1);
}

#[test]
fn final_colons_follow_italics() {
    let italic = |inlines| Inline::Italic(inlines, NONE);
    let bold = |inlines| Inline::Bold(inlines, NONE);
    assert_inlines(vec![italic(vec![text("Note:")])], "//Note//:", true);
    assert_inlines(vec![italic(vec![text(":")]), text("a")], ":a", true);
    assert_inlines(
        vec![italic(vec![text("a:"), text(" b")])],
        "//a: b//",
        false,
    );
    assert_inlines(
        vec![italic(vec![bold(vec![text("a:")])])],
        "//**a:**//",
        false,
    );
    assert_inlines(
        vec![bold(vec![italic(vec![text("a::")])])],
        "**//a//::**",
        true,
    );
    // Inner italics are left out, and the colons still belong to the outer.
    assert_inlines(
        vec![italic(vec![italic(vec![text("a:")]), text("b")])],
        "//a:b//",
        false,
    );
    let url = Inline::Link {
        url: "http://a.b/".to_string(),
        children: Vec::new(),
        autolink: true,
        span: NONE,
    };
    assert_inlines(vec![italic(vec![url])], "//[[http://a.b/]]//", false);
}

#[test]
fn markup_is_reopened_after_a_line_break() {
    let line_break = || Inline::LineBreak { span: NONE };
    let lines = || vec![text("a"), line_break(), text("b")];
    let bold = Inline::Bold(vec![Inline::Italic(lines(), NONE), line_break()], NONE);
    assert_inlines(vec![bold, text("c")], "**//a//**\n**//b//**\nc", false);
    assert_inlines(vec![link("u", lines())], "[[u|a]]\n[[u|b]]", false);
    assert_inlines(
        vec![Inline::Code("a\nb".to_string(), NONE)],
        "''a''\n''b''",
        false,
    );
    let cell = |inlines| TableCell {
        inlines,
        span: NONE,
    };
    let row = |inlines| TableRow {
        cells: vec![cell(inlines)],
        span: NONE,
    };
    let (output, loses) = write(vec![Block::Table {
        columns: vec![Column::default()],
        rows: vec![row(vec![text("h")]), row(vec![Inline::Bold(lines(), NONE)])],
        span: NONE,
    }]);
    assert_eq!(output, "| h |\n|-----|\n| **a**\\n**b** |\n\n");
    assert!(!loses);
    let (output, loses) = write(vec![Block::Heading {
        level: 1,
        inlines: lines(),
        span: NONE,
    }]);
    assert_eq!((output.as_str(), loses), ("====== a b ======\n\n", true));
}

#[test]
fn markup_that_cannot_nest_is_left_out() {
    let bold = |inlines| Inline::Bold(inlines, NONE);
    assert_inlines(
        vec![bold(vec![text("a "), bold(vec![text("b")]), text(" c")])],
        "**a b c**",
        false,
    );
    assert_inlines(
        vec![text("a"), bold(vec![]), Inline::Code(String::new(), NONE)],
        "a",
        false,
    );
    let inner = Inline::Subscript(vec![text("i")], NONE);
    assert_inlines(
        vec![Inline::Superscript(vec![text("y"), inner], NONE)],
        "^{yi}",
        true,
    );
    assert_inlines(
        vec![link("u", vec![text("a "), link("v", vec![])])],
        "[[u|a v]]",
        true,
    );
}

#[test]
fn edges_that_move_markup_are_reported() {
    assert_inlines(vec![Inline::Bold(vec![text("a*")], NONE)], "**a***", true);
    assert_inlines(vec![Inline::Code("a'".to_string(), NONE)], "''a'''", true);
    assert_inlines(vec![link("a|b", vec![])], "[[a|b]]", true);
    let heading = Block::Heading {
        level: 2,
        inlines: Vec::new(),
        span: NONE,
    };
    assert_eq!(write(vec![heading]), (String::new(), true));
    let row = |cell: &str| TableRow {
        cells: vec![TableCell {
            inlines: vec![text(cell)],
            span: NONE,
        }],
        span: NONE,
    };
    let table = |header| Block::Table {
        columns: vec![Column::default()],
        rows: vec![row(header), row("b")],
        span: NONE,
    };
    assert!(write(vec![table("a <")]).1);
    assert!(!write(vec![table("a")]).1);
}

fn losses(blocks: Vec<Block>) -> Vec<Diagnostic> {
    let doc = ZimwikiDoc {
        blocks,
        ..ZimwikiDoc::default()
    };
    doc.emit_checked().1
}

fn item(marker: Marker, children: Vec<Block>) -> ListItem {
    ListItem {
        marker,
        children,
        span: NONE,
    }
}

fn list(ordered: bool, items: Vec<ListItem>) -> Block {
    Block::List {
        ordered,
        indent: 0,
        items,
        span: NONE,
    }
}

#[test]
fn delimiters_in_targets_and_alt_text_are_reported() {
    let image = Inline::Image {
        url: "a.png".to_string(),
        options: None,
        alt: Some("set {x}".to_string()),
        span: NONE,
    };
    assert_inlines(vec![image], "{{a.png|set {x}}}", true);
    assert_inlines(vec![link("a]]b", vec![])], "[[a]]b]]", true);
    assert_inlines(vec![link("u", vec![text("a]]b")])], "[[u|a]]b]]", true);
}

#[test]
fn image_addresses_that_zim_cuts_are_reported() {
    let image = |url: &str| {
        let image = Inline::Image {
            url: url.to_string(),
            options: None,
            alt: None,
            span: NONE,
        };
        losses(vec![paragraph(vec![image])])
    };
    let found = image("http://a.b/i.png?v=2");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].severity, Severity::Warning);
    assert!(image("i.png").is_empty());
    // Zim looks for a `?` after the first character.
    assert!(image("?i.png").is_empty());
}

#[test]
fn nested_lists_that_zim_merges_are_reported() {
    let leaf = |marker| item(marker, vec![paragraph(vec![text("a")])]);
    let number = || Marker::Number("1".to_string());
    let page = |second: Block, nested: Vec<Block>| {
        let mut children = vec![paragraph(vec![text("a")])];
        children.extend(nested);
        let first = list(true, vec![item(number(), children)]);
        let outer = vec![paragraph(vec![text("a")]), first, second];
        losses(vec![list(false, vec![item(Marker::Bullet, outer)])]).len()
    };
    let bullets = || list(false, vec![leaf(Marker::Bullet)]);
    assert_eq!(page(bullets(), vec![bullets()]), 1);
    assert_eq!(page(bullets(), vec![]), 0);
    assert_eq!(
        page(list(false, vec![leaf(Marker::UnicodeBullet)]), vec![]),
        1
    );
}

#[test]
fn small_differences_are_not_warnings() {
    let heading = Block::Heading {
        level: 1,
        inlines: vec![text("Introduction ")],
        span: NONE,
    };
    let line_break = Inline::LineBreak { span: NONE };
    let note = Inline::Italic(vec![text("Note:")], NONE);
    for block in [
        heading,
        paragraph(vec![text("  ")]),
        paragraph(vec![text("a"), line_break]),
        paragraph(vec![note]),
    ] {
        let found = losses(vec![block.clone()]);
        assert_eq!(found.len(), 1, "{block:?}");
        assert_eq!(found[0].severity, Severity::Info, "{block:?}");
    }
    for changed in ["* a", "\ta", "a\n\nb", "@a"] {
        let found = losses(vec![paragraph(vec![text(changed)])]);
        assert_eq!(found[0].severity, Severity::Warning, "{changed:?}");
    }
}

#[test]
fn differences_are_quoted_where_they_are() {
    let found = losses(vec![paragraph(vec![text("long text ** b ** end")])]);
    assert_eq!(
        found[0].message,
        "reads back differently at \"** b ** end\""
    );
    let leaf = |content| item(Marker::Bullet, vec![paragraph(vec![text(content)])]);
    let found = losses(vec![list(
        false,
        vec![leaf("a"), leaf("@b"), leaf("c"), leaf("@d"), leaf("e")],
    )]);
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].message,
        "reads back differently from \"@b\" to \"@d\""
    );
}

#[test]
fn blocks_are_checked_where_they_stand() {
    let page = |name: &str, value: &str, texts: [&str; 2]| {
        let doc = ZimwikiDoc {
            headers: vec![Header {
                name: name.to_string(),
                value: value.to_string(),
                span: NONE,
            }],
            blocks: texts.map(|t| paragraph(vec![text(t)])).into(),
            span: NONE,
        };
        doc.emit_checked().1
    };
    // The first line of the body is never a rule.
    let found = page("Content-Type", "text/x-zim-wiki", ["-----", "* a"]);
    assert_eq!(found.len(), 1, "{found:?}");
    let empty_heading = Block::Heading {
        level: 1,
        inlines: Vec::new(),
        span: NONE,
    };
    let found = losses(vec![empty_heading, paragraph(vec![text("-----")])]);
    assert_eq!(found.len(), 1, "{found:?}");
    // Headers that aren't read as such don't hide what else is lost.
    let found = page("X", "y", ["'''", "'''"]);
    assert_eq!(found.len(), 2, "{found:?}");
}

#[test]
fn long_page_headers_are_read_once() {
    const LINES: usize = 2000;
    let reads = || crate::block::LINES_READ.with(std::cell::Cell::get);
    let before = reads();
    let mut parser = StreamingParser::new(|_: OwnedEvent| {});
    parser.feed(b"Content-Type: text/x-zim-wiki\n");
    for _ in 0..LINES {
        parser.feed(b"\ta\n");
    }
    parser.finish();
    assert!(reads() - before < 10 * LINES);
}

#[cfg(feature = "rescribe")]
mod documents {
    use rescribe_core::{Document, Node, Resource, WarningKind};
    use rescribe_std::{node, prop};

    fn text(content: &str) -> Node {
        Node::new(node::TEXT).prop(prop::CONTENT, content)
    }

    fn paragraph(child: Node) -> Node {
        Node::new(node::PARAGRAPH).child(child)
    }

    /// The output and the warnings' kinds, as text since they can't be compared.
    fn write_document(document: &Document) -> (String, Vec<String>) {
        let result = crate::rescribe::emit(document).unwrap();
        let kinds = result
            .warnings
            .into_iter()
            .map(|w| format!("{:?}", w.kind))
            .collect();
        (String::from_utf8(result.value).unwrap(), kinds)
    }

    fn write(block: Node) -> (String, Vec<String>) {
        write_document(&Document::new().with_content(Node::new(node::DOCUMENT).child(block)))
    }

    fn property(name: &str) -> String {
        format!("{:?}", WarningKind::UnsupportedProperty(name.to_string()))
    }

    #[test]
    fn text_that_reads_as_markup_warns() {
        assert_eq!(write(paragraph(text("* a"))).1.len(), 1);
        assert_eq!(write(paragraph(text("a"))).1.len(), 0);
    }

    #[test]
    fn linked_images_use_the_href_option() {
        let image = Node::new(node::IMAGE)
            .prop(prop::URL, "a.png")
            .prop(prop::ALT, "x");
        let link = Node::new(node::LINK)
            .prop(prop::URL, "http://a.b/?c=d&e")
            .child(image);
        let (output, warnings) = write(paragraph(link));
        assert_eq!(output, "{{a.png?href=http://a.b/%3Fc%3Dd%26e|x}}\n\n");
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn properties_without_a_place_warn() {
        let heading = Node::new(node::HEADING)
            .prop(prop::LEVEL, 1)
            .prop(prop::ID, "x")
            .child(text("a"));
        assert_eq!(write(heading).1, [property(prop::ID)]);
        let link = Node::new(node::LINK)
            .prop(prop::URL, "u")
            .prop(prop::TITLE, "t")
            .child(text("a"));
        assert_eq!(write(paragraph(link)).1, [property(prop::TITLE)]);
        let aligned = paragraph(text("a")).prop(prop::STYLE_ALIGN, "center");
        assert_eq!(write(aligned).1, [property(prop::STYLE_ALIGN)]);
    }

    #[test]
    fn spanning_cells_keep_columns_in_place() {
        let cell = |content: &str| Node::new(node::TABLE_CELL).child(text(content));
        let header = |content: &str| Node::new(node::TABLE_HEADER).child(text(content));
        let row = |cells: Vec<Node>| {
            cells
                .into_iter()
                .fold(Node::new(node::TABLE_ROW), Node::child)
        };
        let table = Node::new(node::TABLE)
            .child(row(vec![
                header("a").prop(prop::COLSPAN, 2),
                header("b").prop(prop::ROWSPAN, 2),
            ]))
            .child(row(vec![cell("c"), cell("d")]))
            .child(row(vec![cell("e"), cell("f"), cell("g")]));
        let (output, warnings) = write(table);
        assert_eq!(
            output,
            "| a |  | b |\n|-----|-----|-----|\n| c | d |  |\n| e | f | g |\n\n"
        );
        assert_eq!(warnings.len(), 2);
    }

    #[test]
    fn checked_items_in_numbered_lists_warn() {
        let item = Node::new(node::LIST_ITEM)
            .prop(prop::CHECKED, true)
            .child(paragraph(text("a")));
        let list = Node::new(node::LIST).prop(prop::ORDERED, true).child(item);
        assert_eq!(write(list).1.len(), 1);
    }

    #[test]
    fn image_resources_are_named() {
        let mut document = Document::new();
        let id = document.embed(Resource::png(vec![1]).with_name("a.png"));
        let image = Node::new(node::IMAGE).prop(prop::RESOURCE_ID, id.as_str());
        document.content = Node::new(node::DOCUMENT).child(paragraph(image));
        let (output, warnings) = write_document(&document);
        assert_eq!(output, "{{a.png}}\n\n");
        assert_eq!(warnings, [format!("{:?}", WarningKind::ResourceFailed(id))]);
    }

    #[test]
    fn a_changed_language_replaces_the_parameter() {
        let input = "{{{code: lang=\"py\" linenumbers=\"True\"\nx\n}}}\n";
        let mut document = crate::rescribe::parse(input).unwrap().value;
        document.content.children[0].props.set(prop::LANGUAGE, "c");
        assert_eq!(
            write_document(&document).0,
            "{{{code: lang=\"c\" linenumbers=\"True\"\nx\n}}}\n\n"
        );
    }

    #[test]
    fn a_removed_language_removes_the_parameter() {
        let code = Node::new(node::CODE_BLOCK)
            .prop(prop::CONTENT, "x")
            .prop("zimwiki:object-type", "code")
            .prop("zimwiki:object-params", "lang=\"py\" linenumbers=\"True\"");
        assert_eq!(write(code).0, "{{{code: linenumbers=\"True\"\nx\n}}}\n\n");
    }

    #[test]
    fn rowspans_reach_below_short_rows() {
        let cell = |content: &str| Node::new(node::TABLE_CELL).child(text(content));
        let row = |cells: Vec<Node>| {
            cells
                .into_iter()
                .fold(Node::new(node::TABLE_ROW), Node::child)
        };
        let table = Node::new(node::TABLE)
            .child(row(vec![
                cell("a"),
                cell("b"),
                cell("c").prop(prop::ROWSPAN, 3),
            ]))
            .child(row(vec![cell("d")]))
            .child(row(vec![cell("e"), cell("f")]))
            .child(row(vec![cell("g"), cell("h"), cell("i")]));
        assert_eq!(
            write(table).0,
            "|  |  |  |\n|-----|-----|-----|\n| a | b | c |\n| d |  |  |\n\
             | e | f |  |\n| g | h | i |\n\n"
        );
    }

    #[test]
    fn nested_tables_grow_linearly() {
        let row_of = |cells: Vec<Node>| {
            let row = cells
                .into_iter()
                .fold(Node::new(node::TABLE_ROW), Node::child);
            Node::new(node::TABLE).child(row)
        };
        // Not too deep, so that this fails rather than run out of memory.
        const DEPTH: usize = 12;
        let cell = |content: &str| Node::new(node::TABLE_CELL).child(paragraph(text(content)));
        let mut table = row_of(vec![cell("a"), cell("b")]);
        for _ in 0..DEPTH {
            table = row_of(vec![cell("a").child(table), cell("b")]);
        }
        let (output, warnings) = write(table);
        assert!(output.len() < 50 * (DEPTH + 1), "{output}");
        assert_eq!(output.matches('a').count(), DEPTH + 1);
        assert!(output.contains("a \\| b"), "{output}");
        assert!(warnings.len() > DEPTH);
    }

    #[test]
    fn blocks_in_cells_become_lines() {
        let item = |content: &str| Node::new(node::LIST_ITEM).child(paragraph(text(content)));
        let nested = Node::new(node::LIST).child(item("b"));
        let list = Node::new(node::LIST).child(item("a").child(nested));
        let code = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, "c\nd");
        let cell = Node::new(node::TABLE_CELL).child(list).child(code);
        let header = Node::new(node::TABLE_HEADER).child(text("h"));
        let table = Node::new(node::TABLE)
            .child(Node::new(node::TABLE_ROW).child(header))
            .child(Node::new(node::TABLE_ROW).child(cell));
        assert_eq!(
            write(table).0,
            "| h |\n|-----|\n| * a\\n\\t* b\\n''c''\\n''d'' |\n\n"
        );
    }

    fn linked(url: &str, children: Vec<Node>) -> Node {
        let link = Node::new(node::LINK).prop(prop::URL, url);
        paragraph(children.into_iter().fold(link, Node::child))
    }

    #[test]
    fn linked_images_with_a_query_or_blank_text() {
        let image = |url: &str| Node::new(node::IMAGE).prop(prop::URL, url);
        let (output, warnings) = write(linked("http://a.b", vec![image("x.svg?style=flat")]));
        assert_eq!(output, "{{x.svg?style=flat&href=http://a.b}}\n\n");
        assert_eq!(warnings.len(), 1);
        let (output, _) = write(linked("u", vec![text(" "), image("a.png"), text(" ")]));
        assert_eq!(output, " {{a.png?href=u}} \n\n");
        // With other content, the image can't be written.
        assert!(
            !write(linked("u", vec![text("a"), image("a.png")]))
                .1
                .is_empty()
        );
    }

    #[test]
    fn raw_zimwiki_is_written_without_warnings() {
        let block = Node::new(node::RAW_BLOCK)
            .prop(prop::FORMAT, "zimwiki")
            .prop(prop::CONTENT, "* a\n* **b**\n");
        assert_eq!(write(block), ("* a\n* **b**\n\n".to_string(), vec![]));
        let inline = Node::new(node::RAW_INLINE)
            .prop(prop::FORMAT, "zimwiki")
            .prop(prop::CONTENT, "**b**");
        assert_eq!(write(paragraph(inline)), ("**b**\n\n".to_string(), vec![]));
    }

    #[test]
    fn small_differences_are_minor() {
        let severity = |content: &str| {
            let heading = Node::new(node::HEADING).child(text(content));
            let document = Document::new().with_content(Node::new(node::DOCUMENT).child(heading));
            crate::rescribe::emit(&document).unwrap().warnings[0].severity
        };
        assert_eq!(severity("a "), rescribe_core::Severity::Minor);
        assert_eq!(severity("@a"), rescribe_core::Severity::Major);
    }
}
