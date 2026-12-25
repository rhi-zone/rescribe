use rescribe_core::{Document, Node, WarningKind};
use rescribe_std::{node, prop};
use rescribe_write_commonmark::{emit, emit_with_options};

fn t(content: &str) -> Node {
    Node::new(node::TEXT).prop(prop::CONTENT, content)
}

fn n(kind: &str, children: Vec<Node>) -> Node {
    Node::new(kind).children(children)
}

fn p(content: &str) -> Node {
    n(node::PARAGRAPH, vec![t(content)])
}

fn document(blocks: Vec<Node>) -> Document {
    Document::new().with_content(n(node::DOCUMENT, blocks))
}

/// The output, and whether there were warnings other than for extensions.
fn write(doc: &Document) -> (String, bool) {
    let result = emit(doc).unwrap();
    let warned = result
        .warnings
        .iter()
        .any(|w| !w.message.starts_with("plain CommonMark has no"));
    (String::from_utf8(result.value).unwrap(), warned)
}

#[track_caller]
fn assert_exact(blocks: Vec<Node>, expected: &str) {
    assert_eq!(write(&document(blocks)), (expected.to_string(), false));
}

#[track_caller]
fn assert_warns(blocks: Vec<Node>, expected: &str) {
    assert_eq!(write(&document(blocks)), (expected.to_string(), true));
}

/// Kinds and text, with adjacent text joined.
fn shape(n: &Node, out: &mut String) {
    let mut in_text = false;
    for child in &n.children {
        let is_text = child.kind.as_str() == node::TEXT;
        if is_text != in_text {
            out.push('"');
            in_text = is_text;
        }
        if is_text {
            out.push_str(child.props.get_str(prop::CONTENT).unwrap_or_default());
            continue;
        }
        // Some readers put code in child nodes.
        if child.kind.as_str() == node::CODE_BLOCK && !child.children.is_empty() {
            let lines = child.children.iter();
            let lines = lines.filter_map(|line| line.props.get_str(prop::CONTENT));
            out.push_str(&format!("code_block({})", lines.collect::<String>()));
            continue;
        }
        out.push_str(child.kind.as_str());
        out.push('(');
        if let Some(content) = child.props.get_str(prop::CONTENT) {
            out.push_str(content);
        }
        shape(child, out);
        out.push(')');
    }
    if in_text {
        out.push('"');
    }
}

#[track_caller]
fn assert_reads_back(blocks: Vec<Node>) {
    let doc = document(blocks);
    let (output, warned) = write(&doc);
    let again = rescribe_read_commonmark::parse(&output).unwrap().value;
    let (mut before, mut after) = (String::new(), String::new());
    shape(&doc.content, &mut before);
    shape(&again.content, &mut after);
    assert_eq!(before, after, "written as {output:?}");
    assert!(!warned, "warned about {output:?}");
}

/// Reading what is written gives the document that was written.
#[track_caller]
fn assert_round_trip(input: &str) {
    let mut doc = rescribe_read_commonmark::parse(input).unwrap().value;
    let (output, warned) = write(&doc);
    let mut again = rescribe_read_commonmark::parse(&output).unwrap().value;
    doc.content.strip_spans();
    again.content.strip_spans();
    assert_eq!(
        doc.content, again.content,
        "{input:?} written as {output:?}"
    );
    assert_eq!(
        doc.metadata, again.metadata,
        "{input:?} written as {output:?}"
    );
    assert!(!warned, "warned about {input:?}");
}

/// Text that would be markup if it weren't escaped.
const MARKUP: &[&str] = &[
    "*a*",
    "_a_",
    "**a**",
    "`a`",
    "[a](b)",
    "![a](b)",
    "[a]",
    "[a]: b",
    "[^1]: a",
    "<b>",
    "<http://a.b>",
    "# a",
    "#",
    "- a",
    "+ a",
    "1. a",
    "1) a",
    "> a",
    "~~a~~",
    "~a~",
    "$a$",
    "&amp;",
    "&#42;",
    "| a | b |",
    "===",
    ": a",
    "    a",
    " a ",
    "a\\",
    "\\*a\\*",
    "[x] a",
    "a #",
];

fn link(content: &str) -> Node {
    n(node::LINK, vec![t(content)]).prop(prop::URL, "/u")
}

fn list(ordered: bool, items: Vec<Vec<Node>>) -> Node {
    let items = items.into_iter().map(|item| n(node::LIST_ITEM, item));
    n(node::LIST, items.collect())
        .prop(prop::ORDERED, ordered)
        .prop(prop::TIGHT, true)
}

fn table(rows: Vec<Vec<Node>>) -> Node {
    let row = |cells: Vec<Node>| n(node::TABLE_ROW, cells);
    let mut rows = rows.into_iter().map(row);
    let head = n(node::TABLE_HEAD, rows.next().into_iter().collect());
    n(node::TABLE, vec![head]).children(rows)
}

fn cell(content: &str) -> Node {
    n(node::TABLE_CELL, vec![t(content)])
}

fn code_block(content: &str) -> Node {
    Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content)
}

fn raw(kind: &str, format: &str, content: &str) -> Node {
    Node::new(kind)
        .prop(prop::FORMAT, format)
        .prop(prop::CONTENT, content)
}

fn math(kind: &str, source: &str) -> Node {
    Node::new(kind).prop("math:source", source)
}

#[test]
fn text_that_looks_like_markup() {
    for text in MARKUP {
        for blocks in [
            vec![p(text)],
            vec![n(node::PARAGRAPH, vec![t("a"), t(text), t("a")])],
            vec![n(node::HEADING, vec![t(text)]).prop(prop::LEVEL, 1)],
            vec![n(node::BLOCKQUOTE, vec![p(text)])],
            vec![list(false, vec![vec![t(text)], vec![t(text)]])],
            vec![n(node::PARAGRAPH, vec![n(node::STRONG, vec![t(text)])])],
            vec![n(node::PARAGRAPH, vec![link(text)])],
            vec![code_block(&format!("{text}\n"))],
        ] {
            assert_reads_back(blocks);
        }
    }
}

#[test]
fn links_and_images_keep_urls_and_titles() {
    let link = n(node::LINK, vec![t("a")])
        .prop(prop::URL, "/b c(")
        .prop(prop::TITLE, "d \"e\"");
    let image = Node::new(node::IMAGE)
        .prop(prop::URL, "/f")
        .prop(prop::ALT, "*g*")
        .prop(prop::TITLE, "h");
    assert_exact(
        vec![n(node::PARAGRAPH, vec![link, t(" "), image])],
        "[a](</b c(> \"d \\\"e\\\"\") ![\\*g\\*](/f \"h\")\n",
    );
}

#[test]
fn list_numbers_and_markers() {
    let items = || vec![vec![t("a")], vec![t("b")]];
    let ordered = list(true, items())
        .prop(prop::START, 5)
        .prop(prop::MD_LIST_MARKER, ")");
    assert_exact(vec![ordered], "5) a\n6) b\n");
    let bullets = list(false, items()).prop(prop::MD_LIST_MARKER, "*");
    assert_exact(vec![bullets.clone()], "* a\n* b\n");
    assert_exact(vec![bullets.prop(prop::TIGHT, false)], "* a\n\n* b\n");
}

#[test]
fn everything_in_a_list_item() {
    let inner = list(false, vec![vec![t("b")]]);
    let outer = list(true, vec![vec![p("a"), inner], vec![t("c")]]);
    assert_exact(vec![outer], "1. a\n   - b\n2. c\n");
    let quote = n(node::BLOCKQUOTE, vec![p("b")]);
    let item = vec![p("a"), quote, p("c")];
    let loose = list(false, vec![item]).prop(prop::TIGHT, false);
    assert_exact(vec![loose], "- a\n\n  > b\n\n  c\n");
}

#[test]
fn paragraphs_stay_apart() {
    let quote = n(node::BLOCKQUOTE, vec![p("a"), p("b")]);
    assert_exact(vec![quote], "> a\n>\n> b\n");
    let html = raw(node::RAW_BLOCK, "html", "<div>\n");
    assert_exact(vec![html, p("a")], "<div>\n\na\n");
}

#[test]
fn inlines_where_blocks_belong() {
    let div = n(
        node::DIV,
        vec![t("a"), n(node::EMPHASIS, vec![t("b")]), p("c")],
    );
    assert_warns(vec![div], "a*b*\n\nc\n");
}

#[test]
fn heading_levels_out_of_range() {
    for (level, expected) in [(7, "###### a\n"), (-1, "# a\n")] {
        let heading = n(node::HEADING, vec![t("a")]).prop(prop::LEVEL, level);
        assert_warns(vec![heading], expected);
    }
}

#[test]
fn markup_only_html_has() {
    let water = vec![t("H"), n(node::SUBSCRIPT, vec![t("2")]), t("O")];
    assert_warns(vec![n(node::PARAGRAPH, water)], "H<sub>2</sub>O\n");
    let squared = vec![t("x"), n(node::SUPERSCRIPT, vec![t("2")])];
    assert_warns(vec![n(node::PARAGRAPH, squared)], "x<sup>2</sup>\n");
    let underlined = vec![n(node::UNDERLINE, vec![t("a")])];
    assert_warns(vec![n(node::PARAGRAPH, underlined)], "<u>a</u>\n");
}

#[test]
fn attributes_and_unknown_nodes_give_warnings() {
    let span = n(node::SPAN, vec![t("a")]).prop(prop::CLASSES, "b");
    assert_warns(vec![n(node::PARAGRAPH, vec![span])], "a\n");
    assert_warns(vec![p("a").prop(prop::STYLE_ALIGN, "center")], "a\n");
    assert_warns(vec![n("x:block", vec![p("a")])], "a\n");
    let inline = Node::new("x:inline").prop(prop::CONTENT, "b");
    assert_warns(vec![n(node::PARAGRAPH, vec![t("a "), inline])], "a b\n");
}

#[test]
fn multimarkdown_nodes_keep_their_text() {
    let citation = Node::new("mmd:citation")
        .prop("label", "Doe")
        .prop("locator", "p. 3");
    assert_warns(
        vec![n(node::PARAGRAPH, vec![citation])],
        "\\[p. 3\\]\\[#Doe\\]\n",
    );
    let reference = Node::new("mmd:cross_reference").prop("target", "Overview");
    assert_warns(
        vec![n(node::PARAGRAPH, vec![t("see "), reference])],
        "see \\[Overview\\]\n",
    );
}

#[test]
fn spans_next_to_spans() {
    let em = |children| n(node::EMPHASIS, children);
    assert_reads_back(vec![n(node::PARAGRAPH, vec![em(vec![em(vec![t("a")])])])]);
    let strong = n(node::STRONG, vec![em(vec![t("a")])]);
    assert_reads_back(vec![n(node::PARAGRAPH, vec![strong])]);
    let pair = vec![em(vec![t("a")]), em(vec![t("b")])];
    assert_reads_back(vec![n(node::PARAGRAPH, pair)]);
}

#[test]
fn markers_do_not_depend_on_options() {
    let em = n(node::EMPHASIS, vec![t("a")]).prop(prop::MD_EMPHASIS_MARKER, "_");
    let result = emit_with_options(
        &document(vec![n(node::PARAGRAPH, vec![em])]),
        &Default::default(),
    );
    assert_eq!(result.unwrap().value, b"_a_\n");
}

#[test]
fn round_trips() {
    for input in [
        "Two\n===\n\n# *One*\n\n* a\n* b\n\n3) c\n4) d\n",
        "[a][b] [b][] [b] <http://c.d> ![*e* f](g 'h')\n\n[b]: /e \"f\"\n",
        "_a_ __b__ c\\\nd  \ne ~f~ ~~g~~ `` h`i ``\n",
        "| a | b |\n| :-- | --: |\n| *c* | d\\|e |\n",
        "~~~x\ny\n~~~\n\n    z\n\n````\n```\n````\n\n***\n",
        "a[^n]\n\n[^n]: b\n\n    c\n",
        "$a_b$ c\n\n$$d$$\n",
        "- [ ] a\n- [x] b\n",
        "1. a\n\n   b\n\n   ```\n   c\n   ```\n\n2. > d\n",
        "a\n:   b\n",
        "<div>\na\n</div>\n\nb <i>c</i>\n",
        "---\n# comment\ntitle: a\nauthor:\n  name: b\ntags: [c, d]\n---\n\ne\n",
        "+++\ntitle = \"a\"\n+++\n\nb\n",
    ] {
        assert_round_trip(input);
    }
}

#[test]
fn tables() {
    let aligned = table(vec![
        vec![cell("a"), cell("b")],
        vec![cell("c|d"), cell("e")],
    ])
    .prop("column_alignments", "left,none");
    assert_exact(vec![aligned], "| a | b |\n| :-- | --- |\n| c\\|d | e |\n");
    let caption = n(node::CAPTION, vec![t("d")]);
    let wide = cell("a").prop(prop::COLSPAN, 2);
    let spanning = table(vec![vec![wide], vec![cell("b"), cell("c")]]).child(caption);
    assert_warns(vec![spanning], "d\n\n| a |  |\n| --- | --- |\n| b | c |\n");
    for text in MARKUP {
        assert_reads_back(vec![table(vec![vec![cell(text)], vec![cell(text)]])]);
    }
}

#[test]
fn footnotes() {
    let inner = n(node::FOOTNOTE_DEF, vec![p("b"), p("c")]);
    let in_place = n(node::PARAGRAPH, vec![t("a"), inner]);
    assert_exact(vec![in_place], "a[^1]\n\n[^1]: b\n\n    c\n");
    let reference = Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, "x");
    let definition = n(node::FOOTNOTE_DEF, vec![p("b")]).prop(prop::LABEL, "x");
    assert_exact(
        vec![n(node::PARAGRAPH, vec![t("a"), reference]), definition],
        "a[^x]\n\n[^x]: b\n",
    );
}

#[test]
fn math_in_text_and_on_its_own() {
    let inline = n(node::PARAGRAPH, vec![t("a "), math("math_inline", "x_1")]);
    let blocks = vec![inline, math("math_display", "y"), math("math_block", "z")];
    assert_exact(blocks, "a $x_1$\n\n$$y$$\n\n$$z$$\n");
}

#[test]
fn definition_lists() {
    let term = n(node::DEFINITION_TERM, vec![t("a")]);
    let description = n(node::DEFINITION_DESC, vec![t("b")]);
    let list = n(node::DEFINITION_LIST, vec![term, description]);
    assert_exact(vec![list], "a\n:   b\n");
}

#[test]
fn raw_formats() {
    let block = raw(node::RAW_BLOCK, "latex", "\\x");
    assert_warns(vec![block], "```latex\n\\x\n```\n");
    let inline = raw(node::RAW_INLINE, "latex", "\\x");
    assert_warns(vec![n(node::PARAGRAPH, vec![inline])], "`\\x`\n");
}

#[test]
fn metadata() {
    let mut doc = document(vec![p("a")]);
    doc.metadata.set("title", "b: \"c\"");
    doc.metadata.set("lines", "d\ne");
    doc.metadata.set("draft", true);
    let tags = ["f".into(), "g, h".into()];
    doc.metadata
        .set("tags", rescribe_core::PropValue::List(tags.to_vec()));
    let expected = "---\ndraft: true\nlines: \"d\\ne\"\ntags: [f, \"g, h\"]\n\
                    title: \"b: \\\"c\\\"\"\n---\n\na\n";
    let (output, warned) = write(&doc);
    assert_eq!(output, expected);
    assert!(!warned);
    let again = rescribe_read_commonmark::parse(&output).unwrap().value;
    assert_eq!(again.metadata, doc.metadata);
}

#[test]
fn changed_metadata_is_written() {
    let input = "---\n# comment\ntitle: a\nauthor: b\n---\n\nc\n";
    let mut doc = rescribe_read_commonmark::parse(input).unwrap().value;
    doc.metadata.set("title", "new");
    let expected = "---\nauthor: b\ntitle: new\n---\n\nc\n";
    assert_eq!(write(&doc), (expected.to_string(), true));

    let mut doc = rescribe_read_commonmark::parse(input).unwrap().value;
    doc.metadata.remove("author");
    let expected = "---\ntitle: a\n---\n\nc\n";
    assert_eq!(write(&doc), (expected.to_string(), true));
}

#[test]
fn a_reference_whose_link_changed_becomes_inline() {
    let mut doc = rescribe_read_commonmark::parse("[a]\n\n[a]: /b\n")
        .unwrap()
        .value;
    doc.content.children[0].children[0]
        .props
        .set(prop::URL, "/c");
    assert!(write(&doc).0.starts_with("[a](/c)\n"));
}

#[test]
fn says_when_there_is_no_way_to_write_it() {
    // A list of one short item reads as tight.
    let loose = list(false, vec![vec![p("a")]]).prop(prop::TIGHT, false);
    assert_warns(vec![loose], "- a\n");
}

#[test]
fn each_extension_gives_one_warning() {
    let extensions = |input: &str| {
        let doc = rescribe_read_commonmark::parse(input).unwrap().value;
        let warnings = emit(&doc).unwrap().warnings;
        let names = warnings.iter().map(|w| match &w.kind {
            WarningKind::UnsupportedNode(name) => name.clone(),
            other => panic!("unexpected {other:?}"),
        });
        names.collect::<Vec<_>>()
    };
    assert_eq!(
        extensions("# a\n\n1. *b* `c`\n\n<http://d>\n"),
        [""; 0],
        "plain CommonMark"
    );
    for (input, name) in [
        ("| a |\n| --- |\n\n| b |\n| --- |\n", "tables"),
        ("- [ ] a\n- [x] b\n", "task lists"),
        ("~~a~~ ~b~\n", "strikethrough"),
        ("---\ntitle: a\n---\n\nb\n", "front matter"),
        ("a[^1] b[^1]\n\n[^1]: c\n", "footnotes"),
        ("a\n:   b\n", "definition lists"),
        ("$a$ $$b$$\n", "math"),
    ] {
        assert_eq!(extensions(input), [name], "{input:?}");
    }
}
