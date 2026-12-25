use super::{emit, parse};
use rescribe_core::{Document, Node, Properties};
use rescribe_std::builder::doc;
use rescribe_std::{node, prop};

fn read(input: &str) -> Vec<Node> {
    parse(input).unwrap().value.content.children
}

/// The one inline of the one paragraph in `input`.
fn read_inline(input: &str) -> Node {
    let mut blocks = read(input);
    assert_eq!(blocks.len(), 1, "{blocks:?}");
    let mut inlines = blocks.remove(0).children;
    assert_eq!(inlines.len(), 1, "{inlines:?}");
    inlines.remove(0)
}

fn document(blocks: Vec<Node>) -> Document {
    Document {
        content: Node::new(node::DOCUMENT).children(blocks),
        resources: Default::default(),
        metadata: Properties::new(),
        source: None,
    }
}

/// The output between `\input texinfo` and `@bye`, and the number of warnings.
fn write(blocks: Vec<Node>) -> (String, usize) {
    write_document(&document(blocks))
}

fn write_document(doc: &Document) -> (String, usize) {
    let result = emit(doc).unwrap();
    let output = String::from_utf8(result.value).unwrap();
    let body = output.strip_prefix("\\input texinfo\n").unwrap();
    let body = body.strip_suffix("@bye\n").unwrap();
    (body.trim().to_string(), result.warnings.len())
}

fn write_inline(inline: Node) -> (String, usize) {
    write(vec![Node::new(node::PARAGRAPH).child(inline)])
}

fn text(s: &str) -> Node {
    Node::new(node::TEXT).prop(prop::CONTENT, s)
}

fn content(node: &Node) -> &str {
    node.props.get_str(prop::CONTENT).unwrap()
}

#[test]
fn reads_blocks() {
    let kinds = [
        ("@chapter One\n", node::HEADING),
        ("Text.\n", node::PARAGRAPH),
        ("@itemize\n@item a\n@end itemize\n", node::LIST),
        ("@enumerate\n@item a\n@end enumerate\n", node::LIST),
        (
            "@table @code\n@item a\nb\n@end table\n",
            node::DEFINITION_LIST,
        ),
        ("@multitable {a}\n@item a\n@end multitable\n", node::TABLE),
        ("@example\nx\n@end example\n", node::CODE_BLOCK),
        ("@verbatim\nx\n@end verbatim\n", node::CODE_BLOCK),
        ("@quotation\nx\n@end quotation\n", node::BLOCKQUOTE),
        ("@cartouche\nx\n@end cartouche\n", node::DIV),
        ("@menu\n* A:: b\n@end menu\n", "menu"),
        ("@float Figure\nx\n@end float\n", "float"),
        ("@c comment\n", node::RAW_BLOCK),
    ];
    for (input, kind) in kinds {
        let blocks = read(input);
        assert_eq!(blocks.len(), 1, "{input}");
        assert_eq!(blocks[0].kind.as_str(), kind, "{input}");
    }
}

#[test]
fn reads_heading_levels() {
    let headings = read("@chapter A\n@section B\n@subsection C\n@subsubsection D\n");
    let levels: Vec<_> = headings
        .iter()
        .map(|h| h.props.get_int(prop::LEVEL).unwrap())
        .collect();
    assert_eq!(levels, [1, 2, 3, 4]);
}

#[test]
fn reads_title_and_text_after_bye() {
    let doc = parse("\\input texinfo\n@settitle A -- @code{b}\n\nx\n@bye\nmore\n");
    let doc = doc.unwrap().value;
    assert_eq!(doc.metadata.get_str(prop::TITLE), Some("A \u{2013} b"));
    assert_eq!(doc.content.children.len(), 1);
    let output = String::from_utf8(emit(&doc).unwrap().value).unwrap();
    assert!(output.contains("@settitle A -- @code{b}\n"), "{output}");
    assert!(output.ends_with("@bye\nmore\n"), "{output}");
}

#[test]
fn round_trip_keeps_the_document() {
    for input in [
        "@node A\n@unnumbered One@footnote{Two.}\n\nText @emph{a @code{b--c} d} -- ``e'' `f'.\n",
        "One @c comment\ntwo\n@cindex entry @code{e}\nthree @'e @v{c} @dots{} @math{a_@{} x\n",
        "A@footnote{Note:\n\n@example\ncode\n@end example\nend.} after.\n",
        "@itemize @minus\n@item a\n\nb\n@item c\n@end itemize\n",
        "@enumerate c\n@item a\n@end enumerate\n",
        "@table @code\n@item a--b\n@cindex i\n@itemx c\ntext\n@end table\n",
        "@multitable @columnfractions .5 .5\n@headitem a @tab b\n@item c @tab d\n@end multitable\n",
        "@example C\nint @var{x};\n@end example\n@display\na -- b\n@end display\n",
        "@deffn {A B} c d--e\n@deffnx {A B} f\ntext\n@end deffn\n",
        "@menu\n* A: b.  c\n* D::\n\n@detailmenu\n* E:: f\n@end detailmenu\n@end menu\n",
        "@float Figure,fig:1\n@image{a,1in,,Alt,.png}\n@caption{One.}\n@end float\n",
        "@xref{A,b,C,(m)d,E}. @uref{u,, v} @email{a@@b, c} @abbr{A, b} @anchor{x}@inforef{a,b,c}\n",
        "a\n@ifnottex\nb @emph{c\n@end ifnottex\nd} e @url{x@code{y}, , z} @url{u, b, c} @uref{u}\n",
        "@menu\n\n* A: b.  c\n\n@menu\n* D::\n@end menu\n\ntext @emph{t}\n\n@end menu\n",
        "@deftypefn {A--b C} d--e f--g @\n  h--i\n@deftypefnx A b c--d\n@end deftypefn\n@defvar a--b\n@end defvar\n",
        "@math{a @\\ b @{}\n@html\n@{a@}\n@end html\n",
        "@macro m{a}\n\\a\\\n@end macro\n@m{x} @value{y} @inlineraw{html, <b>@}</b>}\n",
        "@html\n<a href=\"mailto:x@@y.z\">\n@end html\n@tex\n@value{x}\n@end tex\n",
        "one\n@iftex\ntwo\n@end iftex\n@ifset A\nthree\n@end ifset\nfour\n",
        "@iftex\nA\n@end iftex\n@ifnottex\nB\n@end ifnottex\nC\n@ifset x\n\nD\n@end ifset\nE\n",
        "@table @asis\n@ifset A\n@item a\ntext\n@end ifset\n@item b\nc\n@end table\n",
    ] {
        let first = parse(input).unwrap().value;
        let output = String::from_utf8(emit(&first).unwrap().value).unwrap();
        let second = parse(&output).unwrap().value;
        assert_eq!(
            second.content, first.content,
            "input {input:?}\noutput {output:?}"
        );
    }
}

#[test]
fn round_trip_keeps_conditionals_in_a_paragraph() {
    let input = "@iftex\nA\n@end iftex\n@ifnottex\nB\n@end ifnottex\nC";
    assert_eq!(write(read(input)).0, input);
}

#[test]
fn balanced_conditional_is_one_node() {
    let blocks =
        read("@ifhtml\nA\n\nB\n@end ifhtml\n\n@ifset X\n@itemize\n@end itemize\n@end ifset\n");
    assert_eq!(blocks.len(), 2, "{blocks:?}");
    assert_eq!(blocks[0].props.get_str(prop::FORMAT), Some("ifhtml"));
    assert_eq!(content(&blocks[0]), "A\n\nB");
    assert_eq!(blocks[1].kind.as_str(), node::DIV);
    assert_eq!(blocks[1].children.len(), 1);
}

#[test]
fn reads_ascii_conventions_outside_code() {
    assert_eq!(
        content(&read_inline("``q'' `s' a--b---c don't ----\n")),
        "\u{201c}q\u{201d} \u{2018}s\u{2019} a\u{2013}b\u{2014}c don\u{2019}t \u{2014}-"
    );
    assert_eq!(content(&read_inline("@code{``a--b''}\n")), "``a--b''");
    let blocks = read("@example\na--b\n@end example\n");
    assert_eq!(content(&blocks[0]), "a--b");
}

#[test]
fn writes_literal_ascii_so_that_it_stays() {
    for literal in [
        "'",
        "it's",
        "'''a'",
        "a---b",
        "--",
        "x''y",
        "``z",
        "\u{2013}-",
        "-\u{2013}",
        "\u{2019}\u{201d}",
    ] {
        let (output, _) = write_inline(text(literal));
        let nodes = read(&output);
        let read_back: String = nodes[0].children.iter().map(content).collect();
        assert_eq!(read_back, literal, "{output}");
    }
    let quoted = write_inline(text("\u{201c}a\u{201d} \u{2014} b")).0;
    assert_eq!(quoted, "``a'' --- b");
    let code = Node::new(node::CODE).prop(prop::CONTENT, "a--b");
    assert_eq!(write_inline(code).0, "@code{a--b}");
}

#[test]
fn raw_content_is_unescaped_and_escaped() {
    let html = "<a href=\"mailto:u@example.com\">";
    let source = "@html\n<a href=\"mailto:u@@example.com\">\n@end html";
    let blocks = read(source);
    assert_eq!(content(&blocks[0]), html);
    let raw = Node::new(node::RAW_BLOCK)
        .prop(prop::FORMAT, "html")
        .prop(prop::CONTENT, html);
    assert_eq!(write(vec![raw]), (source.to_string(), 0));

    let raw = Node::new(node::RAW_INLINE)
        .prop(prop::FORMAT, "html")
        .prop(prop::CONTENT, "} a@b {c}");
    let (output, _) = write_inline(raw.clone());
    assert_eq!(output, "@inlineraw{html, @} a@@b {c}}");
    assert_eq!(read_inline(&output), raw);

    let math = Node::new("math_inline").prop("math:source", "\\left\\{ a^{b}");
    let (output, _) = write_inline(math.clone());
    assert_eq!(output, "@math{\\left@{ a^{b}}");
    assert_eq!(read_inline(&output), math);
}

#[test]
fn commands_in_raw_content_are_reported() {
    let result = parse("@html\n@value{X}\n@end html\n").unwrap();
    assert_eq!(result.warnings.len(), 1);
}

#[test]
fn image_extension_is_its_own_argument() {
    let image = |url: &str| Node::new(node::IMAGE).prop(prop::URL, url);
    assert_eq!(write_inline(image("foo.png")).0, "@image{foo, , , , .png}");
    assert_eq!(
        write_inline(image("a.b/foo").prop(prop::ALT, "x, y")).0,
        "@image{a.b/foo, , , x@comma{} y}"
    );
    let node = read_inline("@image{foo, , , Alt, .png}\n");
    assert_eq!(node.props.get_str(prop::URL), Some("foo.png"));
    assert_eq!(node.props.get_str(prop::ALT), Some("Alt"));
}

#[test]
fn changed_nodes_are_not_written_from_their_source() {
    let change = |input: &str, name: &str, value: &str| {
        let mut node = read_inline(input);
        node.props.set(name, value);
        write_inline(node).0
    };
    assert_eq!(
        change("@image{a, 1in, , Alt, .png}\n", prop::URL, "b.jpg"),
        "@image{b, 1in, , Alt, .jpg}"
    );
    assert_eq!(change("@uref{a, , b}\n", prop::URL, "c"), "@uref{c, , b}");
    assert_eq!(
        change("@email{a@@b, c}\n", prop::CONTENT, "d"),
        "@email{a@@b, d}"
    );
    assert_eq!(
        change("@xref{A, b, C, m}\n", super::NODE, "D"),
        "@xref{D, b, C, m}"
    );
    assert_eq!(change("@code{a@dots{}}\n", prop::CONTENT, "b"), "@code{b}");

    let mut list = read("@enumerate 3\n@item a\n@end enumerate\n");
    list[0].props.set(prop::START, 5);
    assert!(write(list).0.starts_with("@enumerate 5\n"));
    let mut heading = read("@unnumbered A\n");
    heading[0].props.set(prop::LEVEL, 2);
    assert_eq!(write(heading).0, "@unnumberedsec A");
    let mut term = read("@defun f x\n@end defun\n");
    term[0].children[0].children = vec![text("g y")];
    assert_eq!(write(term).0, "@defun g y\n@end defun");
}

#[test]
fn unwritten_content_is_reported() {
    let note = Node::new(node::FOOTNOTE_DEF)
        .prop(prop::LABEL, "1")
        .child(Node::new(node::PARAGRAPH).child(text("Note.")));
    // Without a reference, the note is written where it stands.
    assert!(write(vec![note.clone()]).0.contains("@footnote{Note.}"));
    let reference = Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, "1");
    let paragraph = Node::new(node::PARAGRAPH).child(text("A")).child(reference);
    let output = write(vec![paragraph, note]);
    assert_eq!(output, ("A@footnote{Note.}".to_string(), 0));

    let link = Node::new(node::LINK)
        .prop(prop::URL, "u")
        .prop(prop::TITLE, "t")
        .child(text("a"));
    assert_eq!(write_inline(link), ("@uref{u, a}".to_string(), 1));

    let cell = Node::new(node::TABLE_CELL).prop(prop::COLSPAN, 2);
    let row = Node::new(node::TABLE_ROW).child(cell.child(text("a")));
    assert_eq!(write(vec![Node::new(node::TABLE).child(row)]).1, 1);

    let mut doc = document(Vec::new());
    doc.metadata.set("author", "A");
    assert_eq!(write_document(&doc).1, 1);

    let raw = Node::new(node::RAW_BLOCK)
        .prop(prop::FORMAT, "rtf")
        .prop(prop::CONTENT, "x");
    assert_eq!(write(vec![raw]).1, 1);
}

#[test]
fn writes_alignment() {
    let paragraph = |align: &str| {
        Node::new(node::PARAGRAPH)
            .prop(prop::STYLE_ALIGN, align)
            .child(text("a"))
    };
    assert_eq!(write(vec![paragraph("center")]).0, "@center a");
    assert_eq!(
        write(vec![paragraph("right")]).0,
        "@flushright\na\n@end flushright"
    );
}

#[test]
fn writes_an_empty_document() {
    let output = emit(&document(Vec::new())).unwrap().value;
    assert_eq!(output, b"\\input texinfo\n@bye\n");
}

#[test]
fn writes_blocks() {
    let doc = doc(|d| {
        d.heading(1, |h| h.text("Chapter"))
            .heading(2, |h| h.text("Section"))
            .para(|p| p.text("Hello, world!"))
            .bullet_list(|l| l.item(|i| i.text("one")).item(|i| i.text("two")))
            .ordered_list(|l| l.item(|i| i.text("first")))
            .code_block("int main() {}")
            .blockquote(|b| b.para(|p| p.text("Quoted")))
    });
    let (output, warnings) = write_document(&doc);
    assert_eq!(warnings, 0);
    for part in [
        "@chapter Chapter\n",
        "@section Section\n",
        "\nHello, world!\n",
        "@itemize @bullet\n@item one\n@item two\n@end itemize\n",
        "@enumerate\n@item first\n@end enumerate\n",
        "@example\nint main() @{@}\n@end example\n",
        "@quotation\nQuoted\n@end quotation",
    ] {
        assert!(output.contains(part), "{part:?} in {output:?}");
    }
}

#[test]
fn writes_inlines() {
    let doc = doc(|d| {
        d.para(|p| {
            p.em(|e| e.text("a"))
                .strong(|s| s.text("b"))
                .code("c")
                .link("https://example.com", |l| l.text("Example"))
                .text("Use @{braces}")
        })
    });
    assert_eq!(
        write_document(&doc).0,
        "@emph{a}@strong{b}@code{c}@uref{https://example.com, Example}Use @@@{braces@}"
    );
}

fn footnote(label: &str, children: Vec<Node>) -> Node {
    let text = Node::new(node::PARAGRAPH).children(children);
    Node::new(node::FOOTNOTE_DEF)
        .prop(prop::LABEL, label)
        .child(text)
}

fn reference(label: &str) -> Node {
    Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, label)
}

#[test]
fn each_footnote_is_written_once() {
    // Each refers twice to the next.
    let count = 30;
    let mut blocks = vec![Node::new(node::PARAGRAPH).child(reference("n0"))];
    for n in 0..count {
        let next = format!("n{}", n + 1);
        let mut children = vec![text(&format!("note {n}."))];
        if n + 1 < count {
            children.extend([reference(&next), reference(&next)]);
        }
        blocks.push(footnote(&format!("n{n}"), children));
    }
    let (output, warnings) = write(blocks);
    for n in 0..count {
        let written = output.matches(&format!("note {n}.")).count();
        assert_eq!(written, 1, "{output}");
    }
    assert!(warnings >= count - 1);
}

#[test]
fn second_reference_to_a_footnote_is_reported() {
    let paragraph = Node::new(node::PARAGRAPH).children([reference("a"), reference("a")]);
    let output = write(vec![paragraph, footnote("a", vec![text("A.")])]);
    assert_eq!(output, ("@footnote{A.}@sup{a}".to_string(), 1));
}

#[test]
fn unreachable_footnotes_are_written() {
    let itself = footnote("a", vec![text("A."), reference("a")]);
    let (output, warnings) = write(vec![itself]);
    assert!(output.contains("A."), "{output}");
    assert_eq!(warnings, 2);

    let first = footnote("a", vec![text("A."), reference("b")]);
    let second = footnote("b", vec![text("B."), reference("a")]);
    let (output, _) = write(vec![first, second]);
    assert!(output.contains("A.") && output.contains("B."), "{output}");

    // Two definitions of the same label.
    let paragraph = Node::new(node::PARAGRAPH).child(reference("a"));
    let first = footnote("a", vec![text("A.")]);
    let second = footnote("a", vec![text("B.")]);
    let (output, _) = write(vec![paragraph, first, second]);
    assert_eq!(output.matches("A.").count(), 1, "{output}");
    assert_eq!(output.matches("B.").count(), 1, "{output}");
}

#[test]
fn backslash_command_in_math_is_a_backslash() {
    let math = read_inline("@math{a @\\ b}\n");
    let source = |node: &Node| node.props.get_str("math:source").map(str::to_string);
    assert_eq!(source(&math).as_deref(), Some("a \\backslash{} b"));
    assert_eq!(write_inline(math).0, "@math{a @\\ b}");
    let display = read("@displaymath\na @\\ @{\n@end displaymath\n");
    assert_eq!(source(&display[0]).as_deref(), Some("a \\backslash{} \\{"));
    // In other languages it is only itself.
    assert_eq!(content(&read("@html\na @\\ b\n@end html\n")[0]), "a \\ b");
}

#[test]
fn end_of_a_conditional_within_braces_is_written() {
    let input = "a\n@ifnottex\nb @emph{c\n@end ifnottex\nd} e";
    assert_eq!(write(read(input)).0, input);
}

#[test]
fn text_without_structure_leaves_out_what_is_not_text() {
    let lost = |input: &str| -> Vec<String> {
        let warnings = parse(input).unwrap().warnings.into_iter();
        warnings.map(|w| format!("{:?}", w.kind)).collect()
    };
    let input = "@code{x@footnote{note}}\n";
    assert_eq!(content(&read_inline(input)), "x");
    assert!(lost(input)[0].contains("footnote"));

    let input = "@example\nx@footnote{note} y\n@end example\n";
    assert_eq!(content(&read(input)[0]), "x y");
    assert!(lost(input)[0].contains("footnote"));

    let input = "@example\n@iftex\nA\n@end iftex\n@ifnottex\nB\n@end ifnottex\n@end example\n";
    assert!(lost(input)[0].contains("conditional"));

    let input = "@code{a@inlineraw{html, <b>}@anchor{b}c}\n";
    assert_eq!(content(&read_inline(input)), "ac");
    assert!(lost(input)[0].contains("raw"));

    assert_eq!(lost("@example\nx\n@end example\n@code{y}\n"), [""; 0]);
}

#[test]
fn content_before_the_first_item_is_reported() {
    let warnings = |input: &str| parse(input).unwrap().warnings.len();
    assert_eq!(warnings("@itemize\nLead\n@item a\n@end itemize\n"), 1);
    assert_eq!(
        warnings("@table @asis\n@example\nLead\n@end example\n@item a\n@end table\n"),
        1
    );
    assert_eq!(
        warnings("@itemize\n@c comment\n@cindex entry\n@item a\n@end itemize\n"),
        0
    );
}

#[test]
fn hidden_commands_are_not_text() {
    for input in ["@hyphenation{man-u-script}\n", "@errormsg{oops}\n"] {
        assert_eq!(
            read_inline(input).kind.as_str(),
            node::RAW_INLINE,
            "{input}"
        );
    }
    for input in [
        "@documentdescription\nAbout.\n@end documentdescription\n",
        "@nodedescription About.\n",
    ] {
        assert_eq!(read(input)[0].kind.as_str(), node::RAW_BLOCK, "{input}");
        assert_eq!(write(read(input)).0, input.trim());
    }
}

#[test]
fn widened_table_gets_new_columns() {
    for columns in [
        "{a} {b}",
        "@columnfractions .5 .5",
        "{a b @{} {@code{c} {d}}",
        "a b {c} d {e}",
    ] {
        let input = format!("@multitable {columns}\n@item a @tab b\n@end multitable\n");
        let mut table = read(&input);
        let first = format!("@multitable {columns}\n");
        assert!(write(table.clone()).0.starts_with(&first), "{columns}");
        let cell = Node::new(node::TABLE_CELL).child(text("c"));
        table[0].children[0].children.push(cell);
        let (output, _) = write(table);
        assert!(
            output.starts_with("@multitable @columnfractions 0.333 0.333 0.333\n"),
            "{output}"
        );
    }
}

#[test]
fn row_headers_do_not_make_a_header_row() {
    let row = |kinds: [&str; 2]| {
        let cells = kinds.map(|kind| Node::new(kind).child(text("a")));
        Node::new(node::TABLE_ROW).children(cells)
    };
    let write_row = |kinds| write(vec![Node::new(node::TABLE).child(row(kinds))]);
    let (output, warnings) = write_row([node::TABLE_HEADER, node::TABLE_CELL]);
    assert!(output.contains("\n@item a"), "{output}");
    assert_eq!(warnings, 1);
    assert_eq!(write_row([node::TABLE_CELL, node::TABLE_HEADER]).1, 1);
    let (output, warnings) = write_row([node::TABLE_HEADER; 2]);
    assert!(output.contains("\n@headitem a"), "{output}");
    assert_eq!(warnings, 0);
}

#[test]
fn only_some_words_of_a_definition_are_code() {
    let term = |input: &str| {
        let list = read(input).remove(0);
        let mut words = String::new();
        for node in &list.children[0].children {
            let node = node.children.first().unwrap_or(node);
            words.push_str(content(node));
        }
        words
    };
    for (line, expected) in [
        ("deffn {A--b} c--d e--f", "A\u{2013}b c--d e\u{2013}f"),
        ("defun c--d e--f", "c--d e\u{2013}f"),
        ("deftypefn A--b t--t c--d e--f", "A\u{2013}b t--t c--d e--f"),
        (
            "defop A--b k--k c--d e--f",
            "A\u{2013}b k--k c--d e\u{2013}f",
        ),
        ("deftypemethod k--k t--t c--d e--f", "k--k t--t c--d e--f"),
        ("deftp A--b c--d e--f", "A\u{2013}b c--d e\u{2013}f"),
    ] {
        let command = line.split(' ').next().unwrap();
        let input = format!("@{line}\n@end {command}\n");
        assert_eq!(term(&input), expected);
        assert_eq!(write(read(&input)).0, input.trim());
    }
}

#[test]
fn changed_menu_entry_keeps_its_name() {
    let mut menu = read("@menu\n* Name: Node.  About.\n* Other::\n@end menu\n");
    menu[0].children[1].children = vec![Node::new(node::PARAGRAPH).child(text("New."))];
    let (output, _) = write(menu);
    assert_eq!(output, "@menu\n* Name: Node.  New.\n* Other::\n@end menu");
}

#[test]
fn empty_lines_removed_from_raw_text_are_reported() {
    let raw = Node::new(node::RAW_INLINE)
        .prop(prop::FORMAT, "html")
        .prop(prop::CONTENT, "<pre>a\n\nb</pre>");
    let output = write_inline(raw);
    assert_eq!(output, ("@inlineraw{html, <pre>a\nb</pre>}".to_string(), 1));
}

#[test]
fn nested_nodes_do_not_repeat_their_source() {
    fn property_size(node: &Node) -> usize {
        let own = node.props.iter().map(|(_, value)| match value {
            rescribe_core::PropValue::String(s) => s.len(),
            _ => 0,
        });
        own.sum::<usize>() + node.children.iter().map(property_size).sum::<usize>()
    }
    let n = 100;
    for input in [
        format!("{}c{}\n", "@uref{a, b, ".repeat(n), "}".repeat(n)),
        format!("{}{}", "@menu\n* A::\n".repeat(n), "@end menu\n".repeat(n)),
    ] {
        let size: usize = read(&input).iter().map(property_size).sum();
        assert!(size < 4 * input.len(), "{size} bytes for {}", input.len());
        assert_eq!(write(read(&input)).0, input.trim());
    }
}
