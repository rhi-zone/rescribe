use super::*;

fn parse(input: &str) -> PodDoc {
    PodDoc::parse(input.as_bytes()).0
}

fn codes(input: &str) -> Vec<&'static str> {
    PodDoc::parse(input.as_bytes())
        .1
        .iter()
        .map(|d| d.code)
        .collect()
}

fn text(s: &str) -> Inline {
    Inline::Text(s.into(), Span::NONE)
}

fn format(code: FormatCode, brackets: usize, inlines: Vec<Inline>) -> Inline {
    Inline::Format {
        code,
        brackets,
        inlines,
        span: Span::NONE,
    }
}

fn paragraph(inlines: Vec<Inline>) -> Block {
    Block::Paragraph {
        inlines,
        span: Span::NONE,
    }
}

fn blocks(input: &str) -> Vec<Block> {
    std::mem::take(&mut parse(input).strip_spans().blocks)
}

fn inlines(s: &str) -> Vec<Inline> {
    parse::parse_inline(s)
        .into_iter()
        .map(Inline::strip_spans)
        .collect()
}

const DOCUMENTS: &[&str] = &[
    "",
    "=head1 A B<b>\nstill the heading\n\ntext\n",
    "=pod\n\na < b > c A->b I<x>> >> C<<a>> C<< $a <=> $b >> C<<<  a >> b  >>>\n",
    "=pod\n\nB<<< example: C<< $a E<lt>=E<gt> $b >> >>> B<example: C<< $a <=> $b >>>\n",
    "=pod\n\nE<qacute> E</em> E<0x201E> E<075> Q<x> Z<> Z<pot> X<a C<b>> S<a  b>\n",
    "=pod\n\nL<a|b/\"c d\"> L</s> L<B<t>|http://x/?a=1> L<< a > b >> L<> L<a L<b>|c>\n",
    "=pod\n\nopen B<bold I<both\n\nL<a B<c\n\nL<x C<<< d\n\nE<lt\n\nC<< x\n",
    "=over\n\n=item * One\n\n=item *\n\nTwo\n\n=item\n\nThree\n\n=item odd\n\n=item 5\n\n=back\n",
    "=over 3.5\n\n=item 1.\n\nOne\n\n=item 2\n\n=item * x\n\n=back\n",
    "=over\n\n=item 1. One\n\n=item *\n\n=item 7\n\nx\n\n=back\n",
    "=over\n\nquote\n\n=item * not an item\n\n=back\n\n=over\n\n=back\n\n=over\n",
    "=over\n\n=item a\n\n=over\n\n=item *\n\nb\n\n=head1 Closes both\n",
    "=item stray\n\n=back\n\n=back\n\n=end x\n\n=foo bar\nbaz\n\n=begin\n\n=for\n",
    "=begin html\n\n<b>\n\n\n  x\n\n=begin y\n\n=end z\n\n=end y\n\n=end html\n",
    "=begin html p q\n\n=cut\n\ncode\n\n=pod\n\na\n\n=cut\ncode\n=pod\n\nb\n\n=end html\n",
    "=begin :x p\n\nB<a>\n\n=item t\n\n=end :x\n\n=for :y a\nB<b>\n\n=for :z\n\n=for q  a\n b\n",
    "#!perl\nuse strict;\n\n=pod\n\n  a\n\nb\n=cut trailing\ncode\n\n=cut\n\nmore\n",
    "=pod\n\n  a\n\tb\nc\n\n   d\n\n=pod\n\n  e\n\n=encoding utf8\n",
    "=over\n\n=cut\n\ncode\n\n=item term\n\n=cut\n\nmore\n",
    "=begin html\n\n<b>\n\n=begin a\n\nx\n\n=end b\n\n=end html\n\nText.",
    "=over\n\n=item *\n\n=begin :x\n\n=begin h\n\n=begin\na\n\n=end a\nb\n\n=cut\nq\n \t\nr\n",
    "=begin html\n\n=begin a\n\n=cut\n\ncode\n\n\n=end a\n\n=end html\nx\n\n=end html\n\ny\n",
    "=over\n\n=item *\n\n=item 404\n\n=item x * y\n\n=back\n\n=over\n\n=item 1\n\n=item * x\n\n=item 9\n\n=back\n",
    "=pod\n\n  a\n \t\n\n  b\n\nC<< >> x\n\nC<< > >>\n\nC<<  >>\n",
    "=encoding latin1\n\n=encoding latin1\n\n=encoding a b\n\n=encoding\n\nx\n",
];

#[test]
fn round_trip() {
    for input in DOCUMENTS {
        let doc = parse(input).strip_spans();
        let emitted = String::from_utf8(doc.emit()).unwrap();
        assert_eq!(
            parse(&emitted).strip_spans(),
            doc,
            "input: {input}\nemitted: {emitted}"
        );
    }
}

#[test]
fn streaming_writer_matches_emit() {
    for input in DOCUMENTS {
        let mut writer = Writer::new(Vec::new());
        for event in PodDoc::events(input.as_bytes()) {
            writer.write_event(event);
        }
        assert_eq!(
            String::from_utf8(writer.finish()).unwrap(),
            String::from_utf8(parse(input).emit()).unwrap(),
        );
    }
}

#[test]
fn deep_nesting_is_linear_and_stackless() {
    const DEPTH: usize = 100_000;
    for input in [
        format!("=pod\n\n{}x\n", "B<".repeat(DEPTH)),
        format!("=pod\n\n{}x\n", "L<".repeat(DEPTH)),
        format!("=pod\n\n{}\n", "L<a|".repeat(DEPTH)),
        format!("=pod\n\n{}x\n", "C<< ".repeat(DEPTH)),
        format!("{}x\n", "=over\n\n=item *\n\n".repeat(DEPTH)),
        "=over\n\n".repeat(DEPTH) + &"=end x\n\n".repeat(DEPTH),
        "=begin :x\n\n".repeat(DEPTH),
    ] {
        let doc = parse(&input).strip_spans();
        assert!(!doc.emit().is_empty());
        assert!(PodDoc::events(input.as_bytes()).count() > 0);
    }
}

#[test]
fn spans_cover_the_source() {
    let input = "=over\n\n=item * One B<two>\n\n=back\n\nL<a|b> E<lt>\n";
    let doc = parse(input);
    let at = |span: Span| &input[span.start..span.end];
    let Block::List { items, span, .. } = &doc.blocks[0] else {
        panic!("expected a list");
    };
    assert_eq!(at(*span), "=over\n\n=item * One B<two>\n\n=back");
    assert_eq!(at(items[0].span), "=item * One B<two>");
    let Block::Paragraph { inlines, span } = &items[0].blocks[0] else {
        panic!("expected a paragraph");
    };
    assert_eq!(at(*span), "One B<two>");
    let Inline::Format { span, .. } = &inlines[1] else {
        panic!("expected a formatting code");
    };
    assert_eq!(at(*span), "B<two>");
    let Block::Paragraph { inlines, .. } = &doc.blocks[1] else {
        panic!("expected a paragraph");
    };
    let Inline::Link { span, .. } = &inlines[0] else {
        panic!("expected a link");
    };
    assert_eq!(at(*span), "L<a|b>");
    assert_eq!(inlines[2], Inline::Entity("lt".into(), Span::new(41, 46)));
}

#[test]
fn bracket_forms() {
    assert_eq!(inlines("C<$x->y>"), {
        vec![format(FormatCode::Code, 1, vec![text("$x-")]), text("y>")]
    });
    assert_eq!(
        inlines("C<<<\n thing\n >>>"),
        vec![format(FormatCode::Code, 3, vec![text("thing")])]
    );
    assert_eq!(
        inlines("B<x C<< a >> b >>>"),
        vec![
            format(
                FormatCode::Bold,
                1,
                vec![
                    text("x "),
                    format(FormatCode::Code, 2, vec![text("a")]),
                    text(" b "),
                ]
            ),
            text(">>"),
        ]
    );
}

#[test]
fn list_kinds() {
    let kind = |input: &str| match &blocks(input)[0] {
        Block::List { ordered: true, .. } => "ordered",
        Block::List { ordered: false, .. } => "bullet",
        Block::DefinitionList { .. } => "definition",
        Block::BlockQuote { .. } => "quote",
        _ => "other",
    };
    assert_eq!(kind("=over\n\n=item *\n\n=back\n"), "bullet");
    assert_eq!(kind("=over\n\n=item\n\n=back\n"), "bullet");
    assert_eq!(kind("=over\n\n=item * text\n\n=back\n"), "bullet");
    assert_eq!(kind("=over\n\n=item 1\n\n=back\n"), "ordered");
    assert_eq!(kind("=over\n\n=item 1.\n\n=back\n"), "ordered");
    assert_eq!(kind("=over\n\n=item 1. text\n\n=back\n"), "definition");
    assert_eq!(kind("=over\n\n=item 404\n\n=back\n"), "definition");
    assert_eq!(kind("=over\n\n=item Z<>1\n\n=back\n"), "definition");
    assert_eq!(kind("=over\n\ntext\n\n=back\n"), "quote");
}

#[test]
fn data_regions_keep_their_source() {
    let input = "=begin html\n\n<b>\n\n\n  x\n\n=begin :y\n\nz\n\n=end :y\n\n=end html\n";
    let Block::RawBlock { content, .. } = &blocks(input)[0] else {
        panic!("expected a raw block");
    };
    assert_eq!(content, "<b>\n\n\n  x\n\n=begin :y\n\nz\n\n=end :y");
}

#[test]
fn charset_detection() {
    let expected = vec![paragraph(vec![text("caf\u{e9} \u{201c}")])];
    for input in [
        &b"=pod\n\ncaf\xE9 \x93\n"[..],
        &b"=pod\n\ncaf\xC3\xA9 \xE2\x80\x9C\n"[..],
        &b"\xEF\xBB\xBF=pod\n\ncaf\xC3\xA9 \xE2\x80\x9C\n"[..],
    ] {
        assert_eq!(PodDoc::parse(input).0.strip_spans().blocks, expected);
    }
}

#[test]
fn diagnostics() {
    assert_eq!(codes("=pod\n\nB<x\n"), ["pod::unterminated-code"]);
    assert_eq!(codes("=pod\n\nQ<x>\n"), ["pod::unknown-code"]);
    assert_eq!(codes("=pod\n\nE<nope>\n"), ["pod::unknown-entity"]);
    assert_eq!(codes("=pod\n\n=back\n"), ["pod::stray-back"]);
    assert_eq!(codes("=pod\n\n=nope\n"), ["pod::unknown-command"]);
    assert_eq!(codes("=pod ignored\n"), ["pod::ignored-text"]);
    assert_eq!(codes("=begin html\n"), ["pod::unclosed-region"]);
    assert!(codes("=over 4\n\n=item 1.\n\na\n\n=back\n").is_empty());
}

#[test]
fn literal_trees_are_protected() {
    let doc = PodDoc {
        blocks: vec![
            Block::CodeBlock {
                content: "print 'Hello';".into(),
                span: Span::NONE,
            },
            paragraph(vec![text("=head1 not a heading")]),
            Block::DefinitionList {
                indent: None,
                items: vec![DefinitionItem {
                    term: vec![text("1.")],
                    desc: Vec::new(),
                    span: Span::NONE,
                }],
                span: Span::NONE,
            },
        ],
        span: Span::NONE,
    };
    assert_eq!(
        String::from_utf8(doc.emit()).unwrap(),
        "=pod\n\n    print 'Hello';\n\nE<61>head1 not a heading\n\n\
         =over\n\n=item E<49>.\n\n=back\n\n=cut\n"
    );
}

#[test]
fn declared_encodings_are_applied_both_ways() {
    let text_of = |input: &[u8]| {
        let (doc, _) = PodDoc::parse(input);
        match doc.blocks.last() {
            Some(Block::Paragraph { inlines, .. }) => collect_inline_text(inlines),
            other => panic!("expected a paragraph, not {other:?}"),
        }
    };
    for (input, text) in [
        (&b"=encoding latin1\n\n\xC3\xA9\n"[..], "\u{c3}\u{a9}"),
        (b"=encoding cp1251\n\n\xCF\xF0\n", "\u{41f}\u{440}"),
        (b"=encoding UTF-8\n\n\xC3\xA9\n", "\u{e9}"),
        (b"=encoding shift_jis\n\n\x83\x5C\n", "\u{83}\\"),
        (b"=encoding latin1\n\n=encoding cp1251\n\n\xE9\n", "\u{e9}"),
        (b"caf\xE9;\n\n=encoding cp1251\n\n\xCF\n", "\u{41f}"),
        (b"# \x80\xE9\n\n=encoding latin1\n\n\xE9\n", "\u{e9}"),
        (b"# \xE2\x86\x92\n\n=encoding latin1\n\n\xE9\n", "\u{e9}"),
    ] {
        assert_eq!(text_of(input), text);
        let doc = PodDoc::parse(input).0.strip_spans();
        let bytes = doc.emit();
        assert_eq!(PodDoc::parse(&bytes).0.strip_spans(), doc);
        for line in input.split(|&b| b == b'\n') {
            let is_dropped = line == b"=encoding cp1251" && text == "\u{e9}";
            assert!(
                is_dropped || bytes.split(|&b| b == b'\n').any(|written| written == line),
                "{line:?} in {input:?}"
            );
        }
    }
}

#[test]
fn a_byte_order_mark_settles_the_encoding() {
    let input = b"\xEF\xBB\xBF=encoding latin1\n\n\xC3\xA9\n";
    let (doc, diagnostics) = PodDoc::parse(input);
    assert_eq!(diagnostics[0].code, "pod::late-encoding");
    assert_eq!(doc.emit(), "=pod\n\n\u{e9}\n\n=cut\n".as_bytes());
}

#[test]
fn undefined_bytes_are_reported_and_restored() {
    let input = b"=pod\n\n=encoding iso-8859-3\n\n\xA5\n\n=cut\n";
    let (doc, diagnostics) = PodDoc::parse(input);
    assert_eq!(diagnostics[0].code, "pod::undefined-byte");
    assert_eq!(doc.emit(), input);
}

#[test]
fn the_streaming_writer_reports_code_in_another_encoding() {
    let mut writer = Writer::new(Vec::new());
    for event in PodDoc::events(b"# \xE9\n\n=encoding latin1\n\n\xE9\n") {
        writer.write_event(event);
    }
    assert!(writer.error().is_some());
}

#[test]
fn false_declarations_are_dropped() {
    let input = b"=pod\n\n\xC3\xA9\n\n=encoding latin1\n\n\xC3\xA9\n";
    let (doc, diagnostics) = PodDoc::parse(input);
    assert_eq!(diagnostics[0].code, "pod::late-encoding");
    assert_eq!(doc.emit(), "=pod\n\n\u{e9}\n\n\u{e9}\n\n=cut\n".as_bytes());
}

#[test]
fn text_outside_the_declared_encoding() {
    let tree = |block: Block| PodDoc {
        blocks: vec![
            Block::Encoding {
                encoding: "latin1".into(),
                span: Span::NONE,
            },
            block,
        ],
        span: Span::NONE,
    };
    assert_eq!(
        tree(paragraph(vec![text("\u{e9}\u{20ac}")])).emit(),
        b"=pod\n\n=encoding latin1\n\n\xE9E<0x20AC>\n\n=cut\n"
    );
    let code = tree(Block::CodeBlock {
        content: " \u{20ac}".into(),
        span: Span::NONE,
    });
    assert_eq!(
        code.emit(),
        "=pod\n\n=encoding utf8\n\n \u{20ac}\n\n=cut\n".as_bytes()
    );
}

#[test]
fn unexpected_markers_are_text() {
    let list = &blocks("=over\n\n=item *\n\n=item 404\n\n=back\n")[0];
    let Block::List { items, .. } = list else {
        panic!("expected a list");
    };
    assert_eq!(items[1].marker, "");
    assert_eq!(items[1].blocks, [paragraph(vec![text("404")])]);
}

#[test]
fn empty_code_needs_two_spaces() {
    let code = FormatCode::Code;
    assert_eq!(
        inlines("C<<  >> x"),
        [format(code, 2, Vec::new()), text(" x")]
    );
    assert_eq!(inlines("C<< >> x"), [format(code, 2, vec![text(">> x")])]);
}
