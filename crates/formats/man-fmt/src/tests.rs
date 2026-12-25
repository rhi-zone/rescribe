use crate::events::walk;
use crate::*;

fn text(s: &str) -> Inline {
    Inline::Text(s.to_string(), Span::NONE)
}

fn bold(s: &str) -> Inline {
    Inline::Bold(vec![text(s)], Span::NONE)
}

fn soft() -> Inline {
    Inline::SoftBreak(Span::NONE)
}

fn blocks(input: &str) -> Vec<Block> {
    parse(input).0.strip_spans().blocks
}

fn implicit(inlines: Vec<Inline>) -> Block {
    Block::Paragraph {
        form: ParagraphForm::Implicit,
        indent: None,
        inlines,
        span: Span::NONE,
    }
}

const SAMPLES: &[&str] = &[
    "",
    ".",
    ".B",
    ".I\n",
    ".TP",
    ".TP\nterm",
    ".SH",
    ".SH\n\ntext\n",
    ".SH\n.B x\ntext\n",
    ".SH \\\" c\nname\n",
    ".SH a \\\" c\n",
    ".SH \"a  b\" c\n",
    ".SH\nfoo\\c\nbar\n",
    ".TH\n",
    ".\\\" license\n.TH A\\-B 1 \"\" \"x \"\"y\"\"\" m extra\n.SH NAME\na \\- b\n",
    ".TH A 1\n.TH B 2\n",
    "foo\n\nbar\n\n\n\nbaz\n",
    ".PP\n\nfoo\n.PP\n.PP\nx\n",
    ".PP\n.TS\na\n.TE\nb\n",
    "\\fBfoo\n\nbar\\fR baz\n",
    "\\fBa\\f(BIb\\fRc \\fIx\\f(BIy\\fPz\\fR\n",
    "\\fBa\nb\n.br\n\\fRc\n.ne 3\nd\n",
    "\\fBa\\fR\\fBb\\fR \\f(CWc-d \\-e \\&'f\\fR\\s-1g\\s0\n",
    "\\fR.foo\n\\&.bar\n\\fB.baz\n\\fR \n",
    "a\\uup\\d b\\ddown\\u c\\u\\ud\n",
    "a \\\" comment\nb\n.\\\" own\nc\n\\\" bare\nd\n",
    "a\\c\nb\\\nc \\\n.d\n",
    "a\\c\n\nb\n",
    "a \\",
    "a \\\n",
    "a \\f(C\n\\[em\n\\h'1\n\\fB\\*[\n",
    ".B a \"b  c\" \"d\"\"e\"\n.BR \"a b\" , c\"d \"\"\n.B \\fIx\\fP y \\\" c\n.B x\\c\n.I y\n.BR a b\\c\nc\n",
    ".B\nnext \"line\"  x\n.SM\n.B z\n.B\n",
    ".OP \\-f file\n.MR ls 1 ,\n.OP\n",
    ".SY ls\n.OP \\-a\n.I x\n.YS\n.SY\n.YS\n",
    "see\n.UR http://a/b\\-c\nthe\n.B link\n.UE ).\nand\n.MT a@b\n.ME\n.UR x\nunclosed\n\nnext\n.UE\n",
    ".URL http://a text \"\"\n.URL u \"a b\" ,\\c\nx\n.URL u\n.UR u extra text\nmore\n.UE \\c\nz\n",
    ".TP 4\n.B \\-a\nbody\n\nmore\n.IP\nstill\n.nf\ncode\n.fi\nafter\n.TP\n.UR u\nx\n.UE\ny\n.PP\nout\n",
    ".TP\na\n.TQ\nb\nc\n.TQ\nd\ne\n.TQ 3\nf\n",
    ".TP\nfoo\\c\nbar\nbody\n.TP\nfoo\\c\n\nbody\n.TP\n.\\\" c\nx\ny\n",
    ".IP foo 4\na\n.IP \\fR\nb\n.IP \"\" 4\nc\n.IP \"a \"\"b\"\"\" \\\" c\nd\n",
    ".IP \\(bu 2\na\n.IP *\nb\n.IP 1.\nc\n.IP 2.\nd\n.IP 4.\ne\n.IP (1)\nf\n.TP\ng\nh\n.PP\n.IP *\ni\n.PP\n.IP *\nj\n",
    ".RS\na\n.RS 4\nb\n.TP\nc\nd\n.RE\ne\n.RE\nf\n.RE\n.RS\n.RS\n.RE 1\ng\n.RS 2 x\nh\n.SH X\n",
    ".nf\n\na\n\n  \n\\fBb\n\\fRc\\c\nd\n.ne 3\n\ne\n.PP\n.B x\n.br\nf\n\n.fi\ng\n",
    ".nf\na\\c\n.ne\n\nb\n.UR u\nx\n\ny\n.UE\n.SH H\n",
    ".EX\na\n.fi\n.EE x\nb\n.EE\n",
    "a\n.sp 2\nb\n.sp\n\\l'\\n(.lu'\nc\n\\l'\\n(.lu'\n",
    ".de XX\n.B \\\\$1\n..\n.ig ZZ\n..\n.ZZ\ntext\n.if n \\{\\\n.B x\n.\\}\n.el y\n.TS\nl l.\na\tb\n.TE\n.de Y\n",
    "a\n.EQ\nx\n.EN\nb\n'br\nc\n'\\\" t\n",
    "'\\\" t\n.\\\"x\n.\\\"  y\n.foo \"a b\"\n..\n",
    ".ft B\na\n.ft\nb\n.ft I\n.PP\nc\n.ft Q\n",
    "\\(em\\[e aa]\\[u0041_0301]\\[nope]\\N'65'\\C'co'\\*(Tm\\*R\\*[x]\\o'ab'\\z\\q\\~\\ \\0\\|\\:\n",
    ".PP junk \\\" c\nx\n.TP 4 junk\ny\nz\n.RS 4 5\n.RE 1 2\n.br x\n.IP a 1 2\n",
    "a\r\nb \\\r\nc\r\n.nf\r\nd\r\n.fi\r\n",
    ".ig\nfoo\n. .\nbar\n.de X Y\n..\n'Y\n.\tY\nz\n",
    "a\\h'\\w'foo'u'bar\\Z'\\fBfoo\\fR'\\o'o\\(aa'\n.IP \"\\h'\\w'xx'u'tag\"\n\\*[x\\*[y]]\n",
    ".B\n.SM what\nnext\n.SM\n.B\n.I what\n.B\n.BR a b\\c\nc\n",
    ".B\n.br\nx\n.I\n\ny\n.B\n.ne 2\nz\n.B\n.ft I\nw\nv\n",
    ".B\n.nf\nx\ny\n.fi\n.B\n.RS\nz\nw\n",
    ".B\n.PP\nx\n.B\n.I\n.B\n.SM\n.TP\ny\n.B\n.EX\nz\n.EE\n",
    ".SH\n\n\nHead\nbody\n.TP\n\ntag\nbody\n.TP\n.nf\ntag\nbody\n.fi\n",
    ".SH\n.nf\nhead\nbody\nmore\n.fi\n",
    ".TP\n\\fB\nbody\n.TP\n\\fR\n.nf\ncode\n.fi\n.TP\n\\fR\n.sp\nx\n.TP\n.RS\nx\n.RE\n",
    ".nf\na\n.IP foo 4\nbar\n.sp\nbaz\n.PP\n\\fBq\n.RS\nr\n.RE\n.SH X\ns\n",
    ".nf\n.PP\n.fi\nx\n.nf\n.fi\n.nf\n.\\\" c\n.PP\n.\\\" d\n.fi\n.nf",
    ".nf\n.SY x y z\nb\nc\n.YS\nd\n.fi\n",
    "\\fBa\n.EX\nb\n.PP\nc \\fId\n.EE\ne \\fPf\n.RS\ng\n.RE\nh\n.SM i\nj\n",
    "\\fIx\n.MR a\ny\n.MR a 1\nz\n.MR a 1 b c\n.OP a b c\n",
    "a\n'br\nb\n'sp 2\nc\n'nf\nd\n'fi\ne\n'PP\nf\n",
    "\\EfBb\\EfR \\E(em \\E\nx \\E\"y\n.B \\E x\n",
    "\\l'\\n[.l]u'\n\\[a -] \\[a .] \\[radicalex]\n",
];

#[test]
fn emitted_source_parses_to_the_same_tree() {
    for &sample in SAMPLES {
        let doc = parse(sample).0.strip_spans();
        let source = String::from_utf8(emit(&doc)).unwrap();
        let again = parse(&source).0.strip_spans();
        assert_eq!(doc, again, "{sample:?} emitted as {source:?}");
    }
}

/// What `man` prints, for tests that compare with what groff 1.24.2 does.
fn printed(input: &str) -> String {
    let mut out = String::new();
    for event in man_events(input) {
        match event {
            ManEvent::Text(s) | ManEvent::Code(s) | ManEvent::Escape { text: s, .. } => {
                out.push_str(&s);
            }
            ManEvent::StartBold => out.push('<'),
            ManEvent::EndBold => out.push('>'),
            ManEvent::StartItalic => out.push('/'),
            ManEvent::EndItalic => out.push('\\'),
            ManEvent::SoftBreak => out.push(' '),
            ManEvent::LineBreak
            | ManEvent::EndParagraph
            | ManEvent::EndCodeBlock
            | ManEvent::EndExampleBlock => out.push('\n'),
            ManEvent::EndHeading => out.push('#'),
            ManEvent::EndDefinitionTerm => out.push(':'),
            _ => {}
        }
    }
    out.trim_end().to_string()
}

#[test]
fn what_is_printed_matches_groff() {
    for (input, expected) in [
        (".ig\nfoo\n. .\nbar\n", "bar"),
        (".ig\nfoo\n..  x\nbar\n", "bar"),
        (".ig\nfoo\n'.\nbar\n", ""),
        (".ig XX\nfoo\n..\n. XX yy\nbar\n", "bar"),
        ("a\\h'\\w'foo'u'bar\n", "abar"),
        ("a\\Z'\\fBfoo\\fR'b\n", "afoob"),
        ("a\\o'oa'b\n", "aoab"),
        ("a\\o'o\\(aa'b\n", "ao\u{b4}b"),
        ("\\EfBbold\\EfR\n", "<bold>"),
        ("a \\E\nb\n", "a  b"),
        ("\\[a -] \\[a .]\n", "a\u{304} a\u{307}"),
        (".B\n.SM what\nnext\n", "<what> next"),
        (".SM\n.B what\nnext\n", "<what> next"),
        (".B\n.I what\nnext\n", "/what\\ next"),
        (".B\n\nnext\nx\n", "<next> x"),
        (".B\n.ne 2\nnext\nx\n", "<next> x"),
        (".B\n.PP\nnext\nx\n", "next x"),
        (".I\n.nf\nnext\nx\n", "/next\\ x"),
        (".B\n.RS\nnext\nx\n", "<next> x"),
        (".SH\n\nHead\nbody\n", "Head#body"),
        (".SH\nfoo\\c\nbar\n", "foo#bar"),
        (".SH\n.nf\nfoo\nbaz\n", "foo#baz"),
        (".TP\n\ntag\nbody\n", "tag:body"),
        (".TP\nfoo\\c\nbar\nbaz\n", "foobar:baz"),
        (".TP\nfoo\\c\n\nbar\n", "foo:bar"),
        (".TP\n\\fB\nfoo\n", ":foo"),
        (".TP\n.nf\nfoo\nbaz\n.fi\n", "foo:baz"),
        (".nf\na\n.IP foo 4\nbar\n.fi\nq\n", "a\nfoo:bar\nq"),
        ("a\n'br\nb\n'sp 2\nc\n'PP\nd\n", "a b c\nd"),
        ("\\fBone\n.RS\ntwo\n.RE\nthree\n", "<one>\n<two>\n<three>"),
        ("\\fBa\n.EX\nb\n.EE\nc\n", "<a>\nb\n<c>"),
        (".B x\n\\fPz\n", "<x> <z>"),
        (".IB x y\n\\fPz\n", "/x\\<y> <z>"),
        (".BR x y\n\\fPz\n", "<x>y z"),
        ("\\fBx\n.SM a\ny\n", "<x> <a> y"),
        ("\\fIx\n.MR a\nz\n", "/x\\ /a\\ /z\\"),
        ("\\fIx\n.MR a 1 b\nz\n", "/x\\ /a\\1b z"),
        (".SY x y z\nb\n.YS\n", "<x><y> b"),
    ] {
        assert_eq!(printed(input), expected, "{input:?}");
    }
}

#[test]
fn nested_escapes_have_a_bounded_cost() {
    for unit in ["\\h'", "\\[", "\\*[\\w'", "\\Z\"\\o'", "\\Z'a\\Z\"b"] {
        let doc = parse(&unit.repeat(20_000)).0.strip_spans();
        let source = String::from_utf8(emit(&doc)).unwrap();
        assert!(parse(&source).0.strip_spans() == doc, "{unit}");
    }
}

#[test]
fn a_font_macro_covers_the_line_it_applies_to() {
    let doc = parse("a\n.B\n.SM x\n").0;
    let Block::Paragraph { inlines, .. } = &doc.blocks[0] else {
        panic!("{doc:?}");
    };
    let Inline::Macro { args, span, .. } = &inlines[2] else {
        panic!("{inlines:?}");
    };
    assert_eq!(*span, Span::new(2, 10));
    assert!(matches!(&args[0][..], [Inline::Macro { span, .. }] if *span == Span::new(5, 10)));
}

/// About 5 MB when repeated as in the tests below.
const PAGE: &str = ".SH NAME\na \\fBb\\fR \\- c\n.TP\n.B x\ntext\n.nf\ncode\n.fi\n";
const PAGES: usize = 100_000;

#[test]
fn events_are_lazy() {
    let input = PAGE.repeat(PAGES);
    let first = test_alloc::peak(|| {
        assert_eq!(man_events(&input).nth(3), Some(ManEvent::EndHeading));
    });
    let all = test_alloc::peak(|| assert!(man_events(&input).count() > PAGES));
    assert!(first < 8 << 10, "{first} bytes for the first events");
    assert!(all < 8 << 10, "{all} bytes for all events");
}

#[test]
fn streaming_memory_does_not_grow() {
    let peak = test_alloc::peak(|| {
        let mut writer = Writer::new(std::io::sink());
        let mut parser = StreamingParser::new(|event: OwnedManEvent| writer.write_event(event));
        for _ in 0..PAGES {
            parser.feed(PAGE.as_bytes());
        }
        assert_eq!(parser.finish(), []);
    });
    assert!(peak < 32 << 10, "{peak} bytes");
}

#[test]
fn streaming_reports_diagnostics() {
    let mut parser = StreamingParser::new(|_| {});
    parser.feed(b".RE\n.ig\n");
    assert_eq!(parser.take_diagnostics().len(), 1);
    assert_eq!(parser.finish().len(), 1);
}

#[test]
fn truncated_samples_round_trip() {
    for sample in SAMPLES {
        for end in 0..sample.len() {
            let doc = parse(&sample[..end]).0.strip_spans();
            let source = String::from_utf8(emit(&doc)).unwrap();
            let again = parse(&source).0.strip_spans();
            assert_eq!(doc, again, "{:?} emitted as {source:?}", &sample[..end]);
        }
    }
}

#[test]
fn events_match_the_tree() {
    for sample in SAMPLES {
        let doc = parse(sample).0;
        let mut expected = Vec::new();
        walk(&doc, &mut |event| expected.push(event));
        assert_eq!(
            man_events(sample).collect::<Vec<_>>(),
            expected,
            "{sample:?}"
        );
    }
}

#[test]
fn text_borrows_from_the_input() {
    let events: Vec<_> = man_events("a \\fBb\\fR\n").collect();
    for event in &events {
        if let ManEvent::Text(text) = event {
            assert!(matches!(text, std::borrow::Cow::Borrowed(_)));
        }
    }
}

#[test]
fn title() {
    let doc = parse(".\\\" c\n.TH TEST 1 \"2024-01-01\" \"Version 1.0\" \"A \\(em B\"").0;
    assert_eq!(doc.title.as_deref(), Some("TEST"));
    assert_eq!(doc.section.as_deref(), Some("1"));
    assert_eq!(doc.date.as_deref(), Some("2024-01-01"));
    assert_eq!(doc.source.as_deref(), Some("Version 1.0"));
    assert_eq!(doc.manual.as_deref(), Some("A \u{2014} B"));
    assert_eq!(doc.header_index, 1);
}

#[test]
fn text_without_a_title_stays_that_way() {
    assert_eq!(emit(&parse("foo\n").0), b"foo\n");
}

#[test]
fn font_macros_continue_the_paragraph() {
    let macro_line = Inline::Macro {
        name: InlineMacro::B,
        args: vec![vec![bold("b c")]],
        span: Span::NONE,
    };
    assert_eq!(
        blocks("a\n.B b c\nd\n"),
        [implicit(vec![
            text("a"),
            soft(),
            macro_line,
            soft(),
            text("d")
        ])]
    );
}

#[test]
fn spans_cover_the_source() {
    let input = ".PP\na \\fBb\\fR c\n.TP\nx\ny\n.SH Z\n";
    let doc = parse(input).0;
    let source = |span: Span| &input[span.start..span.end];
    let Block::Paragraph { inlines, span, .. } = &doc.blocks[0] else {
        panic!("{doc:?}");
    };
    assert_eq!(source(*span), ".PP\na \\fBb\\fR c");
    let Inline::Bold(_, span) = &inlines[1] else {
        panic!("{inlines:?}");
    };
    assert_eq!(source(*span), "\\fBb\\fR");
    let Block::DefinitionList { items, span } = &doc.blocks[1] else {
        panic!("{doc:?}");
    };
    assert_eq!(source(*span), ".TP\nx\ny");
    assert_eq!(source(items[0].terms[0].span), ".TP\nx");
}

#[test]
fn latin1_spans_refer_to_the_input() {
    let input = b"\xe9 \\fBb\\fR\n";
    let doc = parse_bytes(input).0;
    let Block::Paragraph { inlines, .. } = &doc.blocks[0] else {
        panic!("{doc:?}");
    };
    assert_eq!(
        inlines[..],
        [
            Inline::Text("\u{e9} ".to_string(), Span::new(0, 2)),
            Inline::Bold(
                vec![Inline::Text("b".to_string(), Span::new(5, 6))],
                Span::new(2, 9)
            )
        ]
    );
}

#[test]
fn deep_insets_do_not_nest_without_limit() {
    let input = ".RS\n".repeat(100_000) + "x\n" + &".RE\n".repeat(100_000);
    let doc = parse(&input).0.strip_spans();
    let source = String::from_utf8(emit(&doc)).unwrap();
    assert_eq!(parse(&source).0.strip_spans(), doc);
}
