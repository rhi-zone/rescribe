use super::*;
use crate::ast::{Attribute, BlockForm, CodeFence, Delimiter, QuizItemKind, is_tight};
use std::time::{Duration, Instant};

fn parse(input: &str) -> Vec<Block> {
    parse_str(input).0.strip_spans().blocks
}

fn emit(blocks: Vec<Block>) -> String {
    let doc = MarkuaDoc {
        blocks,
        span: Span::NONE,
    };
    String::from_utf8(doc.emit()).unwrap()
}

fn paragraph(input: &str) -> Vec<Inline> {
    match parse(input).into_iter().next() {
        Some(Block::Paragraph { inlines, .. }) => inlines,
        other => panic!("{input:?} is not a paragraph: {other:?}"),
    }
}

fn text(content: &str) -> Inline {
    Inline::Text(content.to_string(), Span::NONE)
}

fn codes(input: &str) -> Vec<&'static str> {
    parse_str(input).1.iter().map(|d| d.code).collect()
}

/// Inputs whose parse must survive emitting, one construct or interaction each.
const SAMPLES: &[&str] = &[
    "",
    "a paragraph\nof two lines",
    "hard  \nbreak\\\nand another",
    "# one\n## two ##\n### \\#\n#",
    "Setext\nof two lines\n===\n\nOther\n---",
    "***\n\n---\n\n___\n\n* * *",
    "- a\n- b\n\n  c\n\n- d",
    "- a\n  - b\n\n    c\n- d",
    "7. seven\n8. eight\n\n1) one",
    "- a\n\n* b\n\n+ c",
    "- - - x\n    y",
    "-\n  ---\n-\n- -",
    "* a\n  * * *\n\n-\n  - -",
    "- # heading\n  text\n  > quote\n  ```\n  code\n  ```\n  text",
    "-     indented\n\n      code",
    "- text\n  | a |\n  |---|\n  | b |",
    "- text\n  term\n  : definition",
    "> quote\nlazy\n\n> other\n>\n> - list\n>   more",
    "A> aside\nA>\nA> more\n\nB> blurb\n\nC> center\n\nQ> why",
    "{aside}\ntext\n\n- list\n{/aside}",
    "{blurb, class: tip, #x}\n{aside}\n{/aside}\n{/blurb}",
    "{blockquote}\n> inner\n{/blockquote}",
    "{class: x, id: 'y', title: \"a \\\"b\\\"\"}\n# Heading",
    "{#id}\nparagraph\n\n^\nmore",
    "{a: b}\n\ntext",
    "{\ntitle: Book\nitalicize-underlines: false\n}\n\n_u_ *e*",
    "{italicize-underlines: false, two-space-hack: false}\n\n_u_  \nx",
    "{pagebreak}\n\n{frontmatter}\n\n{default blurb: x}\n\n{/aside}",
    "```\n```\n\n```rust a b\nfn main() {}\n\n```\n\n~~~~ x\n~~~\n~~~~",
    "    indented\n\n      code",
    "```\nunclosed\n",
    "<div>\n  *x*\n</div>\n\n<!-- a\n\nb -->\ntext\n\n<b>\nx",
    "- <div>\n\n  text",
    "| a | b |\n|:--|:-:|\n| x \\| y | `a \\| b` |\n| one |\n| 1 | 2 | 3 |",
    "|  |\n|--|\n|  |",
    "term\n: one\n: two\n\n  more\n\nother\n: three\n\nend",
    "text\nterm\n: d",
    "[^a]: note\n\n    more\n\n[^^b]: - end\n\nx[^a] y[^^b]",
    "[a]: /u 'title'\n[b c]: <x y>\ntext [a] [B  c][] [x][a] ![a]",
    "[a]: /u\n\"quoted\" text",
    "[link](/u \"t\") [](<>) [a](<b c> (d)) ![*i* mg](x_y_z)",
    "[span]{a: b} word{i: \"x\"} *em*{#y}",
    "*a **b** c* **d *e* f** ***g*** *h*_i_ __j__",
    "**a***b* *c **d***",
    "a_b_c _d_ __e__ \\_f\\_ foo__bar",
    "H~2~O x^2^ ~~gone~~ ~~~no~~~",
    "`a` `` b`c `` ` `` ` `x`$ `y`@ `z`\\$",
    "<https://a.b> <me@a.b> <b c=\"d\">x</b><!-- c -->",
    "a--b c -- d --- e ---- f... g.... \\-- \\...",
    "\\-\\-\\- x -\\-- y ...\\.... z",
    ":smile: a:b: :x::y: \\:z:",
    "The ____ of (____) a____b",
    "&amp;amp; &copy; &#32;x&#32; &#10; &nope;",
    "\\# a\n\\- b\n\\> c",
    "1\\. a\n\n1\\) b\n\n\\+ c\n\nA\\> d\n\n\\: e",
    "a\n    # b\n    - c\n    ---\n    > d\n    ```\n    {x: y}\n    ^",
    "*a&#32;* &#97;_b_ _c_&#100;",
    "{quiz, id: q}\n? One\ntwo\n\na) x\nB) y\n\n?2 fill ____\n! /re+/\n!1.5 or\n% hint\n{/quiz}",
    "a) not a quiz\n\n? nor this",
    "[a][b] [c](d [e]: f [^g]: h]: i",
    "It [is]{only: book, course} or [is not]{only: book, a: b} 10^-3^ Na^+^ x^(n+1)^ a~(b)~",
    "{quiz}\n{lines: 10}\n? Can you?\n! You *can*\n!\n! - yes\n\n? next\n! a, b\n! c\n% one\n%\n% two\n% > three\na) x\n{/quiz}",
    "{a: b, c}\n\ntext\n{: x}\nmore",
    "\u{feff}{\ntitle: Book\n}\n\ntext",
    "<b>\nx\n\n<span></span><!-- c --> d\n\n<span></span>_____",
    "> - > 1. a\n>   > b\n\nc",
];

#[test]
fn emitted_documents_parse_the_same() {
    for input in SAMPLES {
        let blocks = parse(input);
        let output = emit(blocks.clone());
        assert_eq!(parse(&output), blocks, "{input:?} became {output:?}");
        assert_eq!(emit(parse(&output)), output, "emitting {input:?} again");
    }
}

/// Every pair of samples, so that each block is next to each other one.
#[test]
fn emitted_neighbors_parse_the_same() {
    for a in SAMPLES {
        for b in SAMPLES {
            let input = format!("{a}\n\n{b}");
            let blocks = parse(&input);
            let output = emit(blocks.clone());
            assert_eq!(parse(&output), blocks, "{input:?} became {output:?}");
        }
    }
}

#[test]
fn text_survives() {
    for content in [
        " a ",
        "*a* _b_ `c` [d](e) ![f] <g> &amp; {h: i} ~j~ ^k^ \\ l",
        "# a",
        "- a",
        "12) a",
        "---",
        "- - -",
        "--",
        "-- -",
        "a...b....c",
        "A> x",
        ": x",
        ":a:",
        "a\nb\tc\t",
        "{x: y}",
        "> x",
        "<",
        "!",
        "~~~",
        "| a |",
        "\u{feff}x",
        "\u{a0}x\u{a0}",
    ] {
        let block = Block::Paragraph {
            inlines: vec![text(content)],
            span: Span::NONE,
        };
        let output = emit(vec![block.clone()]);
        assert_eq!(parse(&output), [block], "{output:?}");
    }
}

#[test]
fn formatting_survives_where_it_touches_text() {
    let em = |delimiter, children| Inline::Emphasis {
        delimiter,
        children,
        span: Span::NONE,
    };
    let strong = |children| Inline::Strong {
        delimiter: Delimiter::Asterisk,
        children,
        span: Span::NONE,
    };
    for inlines in [
        vec![
            text("a"),
            em(Delimiter::Underscore, vec![text("b")]),
            text("c"),
        ],
        vec![em(Delimiter::Asterisk, vec![text(" b ")]), text("c")],
        vec![text("a"), strong(vec![text("(b)")]), text("c")],
    ] {
        let block = Block::Paragraph {
            inlines,
            span: Span::NONE,
        };
        let output = emit(vec![block.clone()]);
        assert_eq!(parse(&output), [block], "{output:?}");
    }
    // `***a***` is the other way around.
    let output = emit(vec![Block::Paragraph {
        inlines: vec![strong(vec![em(Delimiter::Asterisk, vec![text("a")])])],
        span: Span::NONE,
    }]);
    assert_eq!(output, "**_a_**\n");
}

#[test]
fn events_match_tree() {
    for input in SAMPLES {
        let mut writer = Writer::new(Vec::new());
        for event in events_str(input) {
            writer.write_event(event);
        }
        let output = String::from_utf8(writer.finish()).unwrap();
        assert_eq!(output, emit(parse(input)), "{input:?}");
    }
}

#[test]
fn spans_cover_their_source() {
    fn inlines(input: &str, list: &[Inline], parent: Span) {
        for inline in list {
            check(input, inline.span(), parent, inline);
            match inline {
                Inline::Strong { children, .. }
                | Inline::Emphasis { children, .. }
                | Inline::Link { children, .. }
                | Inline::Image { alt: children, .. }
                | Inline::Reference { children, .. }
                | Inline::Underline(children, _)
                | Inline::Strikethrough(children, _)
                | Inline::Subscript(children, _)
                | Inline::Superscript(children, _)
                | Inline::Span(children, _) => inlines(input, children, inline.span()),
                _ => {}
            }
        }
    }
    fn blocks(input: &str, list: &[Block], parent: Span) {
        for block in list {
            let span = block.span();
            check(input, span, parent, block);
            match block {
                Block::Paragraph { inlines: list, .. }
                | Block::Heading { inlines: list, .. }
                | Block::QuizItem { inlines: list, .. } => inlines(input, list, span),
                Block::Blockquote { children, .. }
                | Block::SpecialBlock { children, .. }
                | Block::QuizHint { children, .. }
                | Block::WrittenAnswer { children, .. }
                | Block::FootnoteDefinition { children, .. } => blocks(input, children, span),
                Block::List { items, .. } => {
                    for item in items {
                        check(input, item.span, span, item);
                        blocks(input, &item.children, item.span);
                    }
                }
                Block::DefinitionList { items, .. } => {
                    for item in items {
                        check(input, item.span, span, item);
                        inlines(input, &item.term, item.span);
                        for definition in &item.definitions {
                            check(input, definition.span, item.span, definition);
                            blocks(input, &definition.children, definition.span);
                        }
                    }
                }
                Block::Table { rows, .. } => {
                    for row in rows {
                        check(input, row.span, span, row);
                        for cell in &row.cells {
                            check(input, cell.span, row.span, cell);
                            inlines(input, &cell.inlines, cell.span);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    fn check(input: &str, span: Span, parent: Span, node: &dyn std::fmt::Debug) {
        assert!(
            parent.start <= span.start && span.start < span.end && span.end <= parent.end,
            "{span:?} of {node:?} is not in {parent:?} in {input:?}"
        );
        assert!(input.get(span.start..span.end).is_some());
    }
    for input in SAMPLES {
        let doc = parse_str(input).0;
        blocks(input, &doc.blocks, doc.span);
    }
    let Block::Paragraph { inlines: list, .. } = &parse_str("x **bold** y").0.blocks[0] else {
        panic!("not a paragraph");
    };
    assert_eq!(list[1].span(), Span::new(2, 10));
}

#[test]
fn deep_and_long_inputs_are_linear() {
    let n = 100_000;
    for input in [
        "> ".repeat(n),
        "- ".repeat(n),
        "A> ".repeat(n),
        "*".repeat(n),
        "**a ".repeat(n),
        "*a_ ".repeat(n),
        "^".repeat(n),
        "^a".repeat(n),
        "[".repeat(n),
        "![a](".repeat(n),
        "[a][".repeat(n),
        "]".repeat(n),
        "`a``".repeat(n),
        "\\`".repeat(n),
        "<!-- ".repeat(n),
        "<a b=\"".repeat(n),
        "x{a: \"".repeat(n),
        "&".repeat(n),
        ":a".repeat(n),
        "{aside}\n".repeat(n),
        "a\n: b\n".repeat(n),
        "| a |\n".repeat(n),
        "[a]: b\n".repeat(n),
    ] {
        let start = Instant::now();
        let doc = parse_str(&input).0;
        let output = doc.emit();
        assert!(events_str(&input).count() > 0);
        drop(doc);
        assert!(!output.is_empty());
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "{:?}… took {:?}",
            input.chars().take(12).collect::<String>(),
            start.elapsed()
        );
    }
}

#[test]
fn first_event_needs_one_block() {
    let input = "a\n\n".repeat(1000);
    let mut events = events_str(&input);
    assert_eq!(events.next(), Some(MarkuaEvent::StartParagraph));
    assert!(matches!(
        events.next(),
        Some(MarkuaEvent::Text(std::borrow::Cow::Borrowed("a")))
    ));
}

#[test]
fn malformed_input_is_kept_and_reported() {
    assert_eq!(codes("```\na"), ["markua::unclosed-fence"]);
    assert_eq!(codes("{aside}\na"), ["markua::unclosed-block"]);
    assert_eq!(codes("{/aside}"), ["markua::unmatched-close"]);
    assert_eq!(codes("{nonsense}"), ["markua::unknown-directive"]);
    assert_eq!(codes("a\n\n{b: c}\n\nd"), ["markua::detached-attributes"]);
    assert_eq!(codes("{A: b}\nc"), ["markua::attribute-key"]);
    assert_eq!(codes("{a: b, a: c}\nd"), ["markua::duplicate-attribute"]);
    assert_eq!(codes("{a, b}{"), Vec::<&str>::new());
    assert_eq!(codes("{a: b, c}"), ["markua::malformed-braces"]);
    assert_eq!(
        parse("{a: b, c}"),
        [Block::MalformedBraces {
            content: "{a: b, c}".to_string(),
            span: Span::NONE,
        }]
    );

    let (doc, diagnostics) = MarkuaDoc::parse(b"a\xffb");
    assert_eq!(diagnostics[0].code, "markua::invalid-utf8");
    assert_eq!(doc.blocks[0].span(), Span::new(0, 3));
    assert_eq!(doc.emit(), "a\u{fffd}b\n".as_bytes());
}

#[test]
fn list_tightness() {
    let tight = |input| match &parse(input)[0] {
        Block::List { items, .. } => is_tight(items),
        other => panic!("{other:?}"),
    };
    assert!(tight("- a\n- b\n"));
    assert!(!tight("- a\n\n- b\n"));
    assert!(!tight("- a\n\n  b\n"));
    assert!(tight("- a\n  - b\n\n    c\n- d\n"));
    assert!(tight("- a\n  ```\n\n  ```\n- b\n\n"));
}

#[test]
fn attribute_lists_and_index_entries() {
    let list = |key: &str, value: &str, style| {
        vec![Attribute {
            key: key.to_string(),
            value: value.to_string(),
            style,
        }]
    };
    use crate::ast::AttributeStyle::*;
    assert_eq!(
        paragraph("word{i: \"a!b\"}"),
        [
            text("word"),
            Inline::AttributeList {
                attributes: list("i", "a!b", DoubleQuoted),
                span: Span::NONE,
            }
        ]
    );
    assert_eq!(
        parse("{#x}\n# H")[0],
        Block::AttributeList {
            attributes: list("id", "x", IdSugar),
            attached: true,
            span: Span::NONE,
        }
    );
}

#[test]
fn brace_blocks_hold_blocks() {
    let blocks = parse("{aside}\n- a\n\n```\n{/aside}\n```\n{/aside}\nb");
    let Block::SpecialBlock {
        block_type,
        form: BlockForm::Braces,
        children,
        ..
    } = &blocks[0]
    else {
        panic!("{blocks:?}");
    };
    assert_eq!(block_type, "aside");
    assert_eq!(children.len(), 2);
    assert_eq!(blocks.len(), 2);
}

#[test]
fn quiz_lines_only_in_quizzes() {
    let blocks = parse("{quiz}\n? a\nb) c\n! d\n{/quiz}\n\nb) c");
    let Block::SpecialBlock { children, .. } = &blocks[0] else {
        panic!("{blocks:?}");
    };
    assert!(matches!(
        &children[..],
        [
            Block::QuizItem {
                kind: QuizItemKind::Question(_),
                ..
            },
            Block::QuizItem {
                kind: QuizItemKind::Choice('b'),
                ..
            },
            Block::QuizAnswer { .. },
        ]
    ));
    assert!(matches!(blocks[1], Block::Paragraph { .. }));
}

#[test]
fn code_block_forms() {
    let fence = |input: &str| match &parse(input)[0] {
        Block::CodeBlock { fence, content, .. } => (*fence, content.clone()),
        other => panic!("{other:?}"),
    };
    assert_eq!(fence("```\na\n```"), (CodeFence::Backtick, "a".into()));
    assert_eq!(fence("~~~\na\n~~~"), (CodeFence::Tilde, "a".into()));
    assert_eq!(fence("    a\n\n"), (CodeFence::Indented, "a".into()));
}

fn strip_html(inlines: Vec<Inline>) -> Vec<Inline> {
    inlines
        .into_iter()
        .filter(|inline| !matches!(inline, Inline::Html(..)))
        .map(|mut inline| {
            if let Inline::Strong { children, .. }
            | Inline::Emphasis { children, .. }
            | Inline::Underline(children, _) = &mut inline
            {
                *children = strip_html(std::mem::take(children));
            }
            inline
        })
        .collect()
}

fn emphasis(delimiter: Delimiter, children: Vec<Inline>) -> Inline {
    Inline::Emphasis {
        delimiter,
        children,
        span: Span::NONE,
    }
}

fn strong(children: Vec<Inline>) -> Inline {
    Inline::Strong {
        delimiter: Delimiter::Asterisk,
        children,
        span: Span::NONE,
    }
}

/// The inlines of a paragraph after writing and reading it.
fn reread(inlines: Vec<Inline>) -> Vec<Inline> {
    paragraph(&emit(vec![Block::Paragraph {
        inlines,
        span: Span::NONE,
    }]))
}

const BREAK: Inline = Inline::LineBreak {
    backslash: true,
    span: Span::NONE,
};
const SOFT: Inline = Inline::SoftBreak(Span::NONE);

#[test]
fn line_breaks_at_edges_do_not_become_text() {
    let a = || text("a");
    let b = || text("b");
    let em = |children| emphasis(Delimiter::Asterisk, children);
    for (inlines, expected) in [
        (vec![a(), BREAK], vec![a()]),
        (vec![a(), SOFT], vec![a()]),
        (vec![a(), em(vec![b(), BREAK])], vec![a(), em(vec![b()])]),
        (
            vec![em(vec![a(), BREAK]), b()],
            vec![em(vec![a()]), BREAK, b()],
        ),
        (
            vec![a(), em(vec![SOFT, b()])],
            vec![a(), SOFT, em(vec![b()])],
        ),
        (
            vec![a(), strong(vec![em(vec![BREAK, b()])])],
            vec![
                a(),
                BREAK,
                strong(vec![emphasis(Delimiter::Underscore, vec![b()])]),
            ],
        ),
        (vec![em(vec![BREAK]), b()], vec![BREAK, b()]),
    ] {
        assert_eq!(reread(inlines.clone()), expected, "{inlines:?}");
    }
}

#[test]
fn line_breaks_in_single_lines_are_spaces() {
    let inlines = || vec![text("a"), BREAK, text("b"), SOFT];
    let heading = Block::Heading {
        level: 1,
        setext: false,
        inlines: inlines(),
        span: Span::NONE,
    };
    assert_eq!(emit(vec![heading]), "# a b\n");
    let table = Block::Table {
        alignments: vec![crate::ast::Alignment::None],
        rows: vec![TableRow {
            cells: vec![crate::ast::TableCell {
                inlines: inlines(),
                span: Span::NONE,
            }],
            span: Span::NONE,
        }],
        span: Span::NONE,
    };
    assert_eq!(emit(vec![table]), "| a b |\n| --- |\n");
}

#[test]
fn adjacent_texts_do_not_become_markup() {
    for pieces in [
        ["&", "amp;"],
        ["..", "."],
        ["-", "-"],
        [":a", ":"],
        ["!", "[x]"],
        ["<", "b>"],
        ["a_", "b_"],
    ] {
        let inlines = pieces.map(text).to_vec();
        assert_eq!(reread(inlines), [text(&pieces.concat())]);
    }
}

#[test]
fn paragraphs_that_look_like_other_blocks_stay_paragraphs() {
    let html = |html: &str| Inline::Html(html.to_string(), Span::NONE);
    let blank = Inline::Blank {
        length: 5,
        span: Span::NONE,
    };
    for inlines in [
        vec![html("<!-- c -->"), text(" b")],
        vec![html("<div>"), text("b")],
        vec![html("<b>")],
        vec![blank],
    ] {
        assert_eq!(reread(inlines.clone()).pop(), inlines.last().cloned());
    }
}

#[test]
fn neighbors_keep_their_meaning_when_underscores_underline() {
    let underline = |content| Inline::Underline(vec![text(content)], Span::NONE);
    let em = |children| emphasis(Delimiter::Asterisk, children);
    let inlines = vec![
        underline("a"),
        underline("b"),
        em(vec![text("c")]),
        em(vec![em(vec![text("d")])]),
        Inline::Underline(vec![underline("e")], Span::NONE),
        strong(vec![underline("f")]),
        text(" "),
        strong(vec![em(vec![text("g")])]),
    ];
    let output = emit(vec![
        Block::Settings {
            content: "italicize-underlines: false".to_string(),
            span: Span::NONE,
        },
        Block::Paragraph {
            inlines: inlines.clone(),
            span: Span::NONE,
        },
    ]);
    let Some(Block::Paragraph { inlines: read, .. }) = parse(&output).pop() else {
        panic!("{output:?}");
    };
    assert_eq!(strip_html(read), inlines, "{output:?}");
}

#[test]
fn symbols_next_to_delimiters() {
    for inlines in [
        vec![text("x\u{fe0f}"), strong(vec![text("(b)")])],
        vec![
            text("x\u{301}"),
            strong(vec![text("(b)")]),
            text("\u{301}y"),
        ],
        vec![text("a\u{24b6}_b\u{24b6}_ c")],
    ] {
        assert_eq!(reread(inlines.clone()), inlines);
    }
}

#[test]
fn attribute_lists_follow_something() {
    let list = Inline::AttributeList {
        attributes: vec![Attribute {
            key: "x".to_string(),
            value: "y".to_string(),
            style: crate::ast::AttributeStyle::Unquoted,
        }],
        span: Span::NONE,
    };
    for inlines in [vec![text("a "), list.clone()], vec![list.clone()]] {
        assert_eq!(strip_html(reread(inlines.clone())), inlines);
    }
    let reference = Inline::Reference {
        label: "a".to_string(),
        form: crate::ast::ReferenceForm::Shortcut,
        image: false,
        children: vec![text("a")],
        span: Span::NONE,
    };
    let read = reread(vec![reference, list.clone()]);
    assert!(matches!(&read[..], [Inline::Reference { .. }, last] if *last == list));
}

#[test]
fn only_takes_several_targets() {
    let inlines = paragraph("This applies [to both formats]{only: book, course}.");
    let Inline::AttributeList { attributes, .. } = &inlines[2] else {
        panic!("{inlines:?}");
    };
    assert_eq!(attributes[0].value, "book, course");
}

#[test]
fn settings_after_a_byte_order_mark() {
    let blocks = parse("\u{feff}{\nitalicize-underlines: false\n}\n\n_a_");
    assert!(matches!(blocks[0], Block::Settings { .. }), "{blocks:?}");
    let Block::Paragraph { inlines, .. } = &blocks[1] else {
        panic!("{blocks:?}");
    };
    assert!(matches!(inlines[..], [Inline::Underline(..)]));
}

#[test]
fn hints_and_written_answers_hold_blocks() {
    let blocks =
        parse("{quiz}\n{lines: 5}\n? a\n! b\n!\n! c\n% d\n%\n% e\n\n? f\n! g\n! h\n{/quiz}");
    let Block::SpecialBlock { children, .. } = &blocks[0] else {
        panic!("{blocks:?}");
    };
    // Without `words`, `lines` or `pages`, each line is an answer.
    let [
        Block::AttributeList { attached: true, .. },
        Block::QuizItem { .. },
        Block::WrittenAnswer {
            children: answer, ..
        },
        Block::QuizHint { children: hint, .. },
        Block::QuizItem { .. },
        Block::QuizAnswer { .. },
        Block::QuizAnswer { .. },
    ] = &children[..]
    else {
        panic!("{children:?}");
    };
    assert_eq!((answer.len(), hint.len()), (2, 2));
}
