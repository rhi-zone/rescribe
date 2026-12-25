//! Constructs of `:help vimwiki-syntax`, and the properties every input must satisfy.

use rescribe_format_api::{Emit, Parse};
use vimwiki_fmt::*;

/// Emit `doc`, after checking that the result parses back to the same tree and that the streaming
/// writer agrees.
fn check(input: &str) -> (VimwikiDoc, String) {
    let (doc, _) = VimwikiDoc::parse(input.as_bytes());
    let emitted = String::from_utf8(doc.emit()).unwrap();
    let (again, _) = VimwikiDoc::parse(emitted.as_bytes());
    assert_eq!(
        again.strip_spans(),
        doc.clone().strip_spans(),
        "round trip of {input:?} through {emitted:?}"
    );
    let mut writer = Writer::new(Vec::new());
    for event in events::events(input) {
        writer.write_event(event);
    }
    assert_eq!(
        String::from_utf8(writer.finish()).unwrap(),
        emitted,
        "writer on {input:?}"
    );
    (doc, emitted)
}

fn blocks(input: &str) -> Vec<Block> {
    check(input).0.strip_spans().blocks
}

fn inlines(input: &str) -> Vec<Inline> {
    match blocks(input).pop() {
        Some(Block::Paragraph { inlines, .. }) => inlines,
        other => panic!("expected a paragraph, got {other:?}"),
    }
}

fn text(s: &str) -> Inline {
    Inline::Text(s.to_string(), Span::NONE)
}

fn bold(s: &str) -> Inline {
    Inline::Bold(vec![text(s)], Span::NONE)
}

fn paragraph(s: &str) -> Block {
    Block::Paragraph {
        inlines: vec![text(s)],
        span: Span::NONE,
    }
}

#[test]
fn canonical_source_is_reproduced() {
    for source in [
        "= Title =\n",
        " == Centered ==\n",
        "a\nb\n\nc\n",
        "----\n",
        "* a\n  more\n  - [o] b\n    * c\n  back\n* d\n",
        "a) x\nb) y\n",
        "# one\n# two\n",
        "* a\n\n  second paragraph\n",
        "* a\n  {{{\ncode\n  }}}\n* b\n",
        "* a\n\n{{{\ncode\n}}}\n",
        "{{{class=\"brush: python\"\ndef f():\n\n    pass\n}}}\n",
        "{{$%align%\nx &= 1\n}}$\n",
        "Term:: Definition\nOther::\n:: One\n:: Two\n",
        "| a | b |\n|---|:--:|\n| > | \\/ |\n|  | [[x|y]] |\n",
        " | centered |\n",
        "> one\n> two\n>\n> three\n> > nested\n> back\n",
        "    indented quote\n    more\n",
        "%title My books\n\n%nohtml\n\n%date\n",
        "%% note\n\n%%+ long\nnote +%%\n",
        "a\n%% note\nb\n",
        "> a\n%% note\n> b\n",
        "x %%+ y\nz +%%\nw\n",
        "= T =\n\n%%+ y\nz +%%\n",
        "1. a\n%title T\n2. b\n",
        "a\n%title T\nb\n",
        "| a |\n%date 2020-01-02\n| b |\n",
        "* a\n  %plainhtml <hr>\n* b\n",
        "x <br> H<sub>2</sub>O <div class=\"a b\"> TODO: y\n",
        "*b* _i_ ~~s~~ ^p^ ,,q,, `c` $m$ _*bi*_ *_ib_*\n",
        "[[a]] [[a|b *c*]] [[u|{{t.png}}]] {{i|alt|style=\"x\"}} {{i||class=\"x\"}}\n",
        "https://example.com/a_b_c mailto:a@b :one:two:\n",
    ] {
        assert_eq!(check(source).1, source);
    }
}

#[test]
fn delimiter_does_not_reach_past_its_next_occurrence() {
    assert_eq!(
        inlines("*a b *c* d"),
        [text("*a b "), bold("c"), text(" d")]
    );
    assert_eq!(inlines("a*b*c x_y_z"), [text("a*b*c x_y_z")]);
    assert_eq!(inlines("*a _b* c_"), [bold("a _b"), text(" c_")]);
}

#[test]
fn semicolon_definition_syntax_is_text() {
    assert!(matches!(
        blocks("; Term\n: Definition\n")[..],
        [Block::Paragraph { .. }]
    ));
}

#[test]
fn table_row_needs_its_last_bar() {
    assert!(matches!(
        blocks("| a | b\n| c |\n")[..],
        [Block::Paragraph { .. }, Block::Table { .. }]
    ));
}

#[test]
fn continuation_belongs_to_the_item_it_lines_up_with() {
    let Block::List { items, .. } = &blocks("* a\n  - b\n    more b\n  more a\n")[0] else {
        panic!("expected a list");
    };
    assert_eq!(items[0].blocks.len(), 3);
    assert_eq!(items[0].blocks[2], paragraph("more a"));
}

#[test]
fn code_keeps_blank_lines_apart() {
    for (input, expected) in [
        ("{{{\n}}}\n", ""),
        ("{{{\n\n}}}\n", "\n"),
        ("{{{\na\n\n", "a\n\n"),
    ] {
        let Block::CodeBlock { content, .. } = &blocks(input)[0] else {
            panic!("expected a code block");
        };
        assert_eq!(content, expected);
    }
}

#[test]
fn unclosed_constructs_are_reported() {
    for (input, code) in [
        ("{{{\nx\n", "vimwiki::unclosed-block"),
        ("{{$\nx\n", "vimwiki::unclosed-block"),
        ("%%+ x\n", "vimwiki::unclosed-comment"),
        ("[[x\n", "vimwiki::unclosed-link"),
        ("{{x\n", "vimwiki::unclosed-transclusion"),
    ] {
        check(input);
        let (_, diagnostics) = parse::parse(input);
        assert_eq!(diagnostics.len(), 1, "{input:?}");
        assert_eq!(diagnostics[0].code, code);
    }
}

#[test]
fn odd_input_round_trips() {
    for input in [
        " ----\nx",
        "---- ",
        "* \n* [ ]\n  x",
        "* a\n\n = h =",
        "  * a\n * b\n\t* c\n   d",
        "    * a\n  - b\n\n | t |\n\n   | u |",
        "* a\n- b\n# c\n\n* d",
        ">\n>>\n%% c\n> x",
        "> > a\n>\n> > b\nc",
        "| a \\| b | {{x|y}} |\n%% c\n| \\| |",
        "| [[a | b |",
        "::\na::::  b\n:: \n%% c\n:: d",
        "%%+%%\n",
        "%%+ a +%% b +%% c",
        "`%%+` x\n+%%",
        "{{{a}}} b {{{{c}}}",
        "==\n= =\n=  =\n= a ==\n=ab=",
        "$a`b$ ``c`` [[]] [[|a]] [[a|]] {{}}",
        "\u{feff}= h =\r\na\r\rb\r \r\n",
    ] {
        check(input);
    }
}

#[test]
fn spans_cover_the_source() {
    let source = "é *b* [[u|d]]\n\n* [X] item\n  more\n\n| a | b |\n";
    let (doc, _) = parse::parse(source);
    let slice = |span: Span| &source[span.start..span.end];
    let Block::Paragraph { inlines, span } = &doc.blocks[0] else {
        panic!("expected a paragraph");
    };
    assert_eq!(slice(*span), "é *b* [[u|d]]");
    assert!(matches!(&inlines[1], Inline::Bold(_, s) if slice(*s) == "*b*"));
    assert!(matches!(&inlines[3], Inline::Link { span, .. } if slice(*span) == "[[u|d]]"));
    let Block::List { items, .. } = &doc.blocks[1] else {
        panic!("expected a list");
    };
    assert_eq!(slice(items[0].span), "* [X] item\n  more");
    assert!(matches!(&doc.blocks[2], Block::Table { span, .. } if slice(*span) == "| a | b |"));
}

#[test]
fn invalid_utf8_keeps_the_rest_and_original_offsets() {
    let (doc, diagnostics) = VimwikiDoc::parse(b"a\xFF\xFFb *c*\n");
    assert_eq!(diagnostics[0].code, "vimwiki::invalid-utf8");
    let Block::Paragraph { inlines, span } = &doc.blocks[0] else {
        panic!("expected a paragraph");
    };
    assert_eq!(*span, Span::new(0, 8));
    assert!(matches!(&inlines[1], Inline::Bold(_, s) if *s == Span::new(5, 8)));
}

#[test]
fn deep_nesting_is_bounded() {
    let mut list = String::new();
    for depth in 0..300 {
        list.push_str(&" ".repeat(depth));
        list.push_str("* x\n");
    }
    check(&list);
    check(&format!("{} x\n", ">".repeat(5000)));
}

fn comment(s: &str) -> Inline {
    Inline::Comment {
        style: CommentStyle::Inline,
        text: s.to_string(),
        span: Span::NONE,
    }
}

#[test]
fn a_line_is_classified_without_its_comments() {
    for (input, emitted) in [
        ("= Title = %%+ c +%%\n", "= Title%%+ c +%% =\n"),
        ("| a | b | %%+ c +%%\n", "| a | b%%+ c +%% |\n"),
        ("| a | > %%+ c +%%|\n", "| a | >%%+ c +%% |\n"),
        ("%%+ c +%% * item\n", " * %%+ c +%%item\n"),
        ("%%+ c +%%T:: d\n", "%%+ c +%%T:: d\n"),
        ("----%%+ c +%%\n", "----\n\n%%+ c +%%\n"),
        ("|---|%%+ c +%%\n| a |\n", "|---|\n%%+ c +%%\n| a |\n"),
        ("%title T %%+ c +%%\n", "%title T\n\n%%+ c +%%\n"),
        ("%%+ c +%% {{{py\nx\n}}}\n", "%%+ c +%%\n\n{{{py\nx\n}}}\n"),
    ] {
        assert_eq!(check(input).1, emitted, "{input:?}");
    }
    let Block::Heading { inlines, .. } = &blocks("= Title = %%+ c +%%\n")[0] else {
        panic!("expected a heading");
    };
    assert_eq!(inlines[..], [text("Title"), comment(" c ")]);
}

#[test]
fn text_after_a_multi_line_comment_is_a_line_of_its_own() {
    let blocks = blocks("a %%+ b\nc +%% = T =\n");
    assert!(matches!(
        &blocks[..],
        [
            Block::Paragraph { .. },
            Block::Heading { centered: true, .. }
        ]
    ));
}

#[test]
fn placeholders_leave_lists_and_paragraphs_whole() {
    let list = blocks("1. a\n%title T\n2. b\n");
    assert!(matches!(&list[..], [Block::List { items, .. }] if items.len() == 2));
    assert!(matches!(
        blocks("a\n%title T\nb\n")[..],
        [Block::Paragraph { .. }]
    ));
    let list = blocks("* a\n%plainhtml <hr>\n* b\n");
    assert!(matches!(&list[..], [Block::List { items, .. }] if items.len() == 2));
}

#[test]
fn html_tags_and_keywords() {
    let tag = |s: &str| Inline::Html(s.to_string(), Span::NONE);
    assert_eq!(
        inlines("a <BR /> <b>x</b> <span> <bx> < b>"),
        [
            text("a "),
            tag("<BR />"),
            text(" "),
            tag("<b>"),
            text("x"),
            tag("</b>"),
            text(" <span> <bx> < b>"),
        ]
    );
    assert_eq!(
        inlines("TODO: aTODO TODOS _FIXED"),
        [
            Inline::Keyword("TODO".to_string(), Span::NONE),
            text(": aTODO TODOS _FIXED"),
        ]
    );
    assert_eq!(ast::html_tag("</sub>"), Some(("sub", true)));
    assert_eq!(ast::html_tag("<br />"), None);
}

#[test]
fn diagnostics_can_be_taken_from_events() {
    let mut iter = events::events("[[a\n[[b\n");
    iter.next();
    assert_eq!(iter.take_diagnostics().len(), 1);
    while iter.next().is_some() {}
    assert_eq!(iter.take_diagnostics().len(), 1);
}

#[test]
fn grid_resolves_header_alignment_and_spans() {
    let blocks = blocks("| \\/ | a | > |\n|:--|---|---|\n| b | c | d |\n| \\/ | e | f |\n");
    let Block::Table { rows, .. } = &blocks[0] else {
        panic!("expected a table");
    };
    let grid = table::grid(rows);
    assert!(grid[1].is_none());
    let row = |r: usize| grid[r].as_ref().unwrap();
    assert!(row(0).header && !row(2).header);
    assert_eq!(row(0).cells[0].literal, Some("\\/"));
    assert_eq!(row(0).cells[1].colspan, 2);
    assert_eq!(row(2).cells[0].rowspan, 2);
    assert_eq!(row(2).cells[0].align, ColumnAlign::Left);
    assert_eq!(row(3).cells.len(), 2);
    assert_eq!(row(3).cells[0].column, 1);
}

#[test]
fn misread_blocks_are_found() {
    for (block, misread) in [
        (paragraph("plain text"), false),
        (paragraph("*x*"), true),
        (paragraph("1. x"), true),
        (paragraph("= x ="), true),
    ] {
        let doc = VimwikiDoc {
            blocks: vec![paragraph("first"), block],
            span: Span::NONE,
        };
        let source = String::from_utf8(doc.emit()).unwrap();
        let expected: &[usize] = if misread { &[1] } else { &[] };
        assert_eq!(emit::misread_blocks(&doc, &source), expected, "{source:?}");
    }
}

#[test]
fn soft_break_before_a_multi_line_comment_covers_the_line_break() {
    let (doc, _) = parse::parse("a\n%%+ b\nc +%%\n");
    let Block::Paragraph { inlines, .. } = &doc.blocks[0] else {
        panic!("expected a paragraph");
    };
    assert_eq!(inlines[1], Inline::SoftBreak(Span::new(1, 2)));
}
