//! Properties that must hold for any input, checked on samples of each construct and of each
//! kind of damage.

use texinfo::{
    Block, Conditional, Event, Inline, NoteCommand, OwnedEvent, Span, StreamingParser, TexinfoDoc,
    Writer,
};

const SAMPLES: &[&str] = &[
    "",
    "\n\n",
    "Hello world",
    "Two\nlines\n\nand another paragraph.\n",
    "\\input texinfo @c -*-texinfo-*-\n@setfilename x.info\n@settitle The @code{x} Manual\n\n\
     @node Top\n@top The Top\n\n@bye\n\nLocal Variables:\nEnd:\n",
    "@chapter One\n@section Two @c why\n@unnumberedsubsec Three\n@appendixsection A\n\
     @majorheading M\n@part P\n",
    "@chapter Title@footnote{Long\nnote.\n\nSecond.} end\nBody.\n",
    // Comments and index entries inside text.
    "One @c comment\ntwo\n@cindex entry @code{e}, sub\nthree\n@comment\nfour\n",
    "@c alone\n@cindex alone\n@defindex au\n@auindex Knuth\nText.\n",
    "Merged\u{7f} rest is ignored\nwith the next line.\n",
    // Escapes, symbols, accents.
    "@@ @{ @} @atchar{} @dots{} @comma{} a@ b @* c @. @! @? @: @- @/ @& @TeX{}\n",
    "@'e @'{e} @\"@dotless{i} @,{c} @=o @v{s} @~n @tieaccent{oo} @'\n",
    "ends with space@ \nends with at@\nnext\n",
    "lone @",
    "@( @é\n",
    // Brace commands.
    "@emph{a @strong{b @code{c, d}} e} @w{x\ny}\n",
    "@uref{https://example.com/a@comma{}b, Text, with comma, more} @url{u}\n",
    "@xref{Node,, The Title, manual, Printed}. @ref{a}, @pxref{b, c} @image{f,,,Alt, .png}\n",
    "@email{user@@example.com, the\nauthor} @uref{\n  https://example.com}\n",
    "@verb{|@{}@|} @verb{.a..} @math{a^{b_{c}} @code{x}} @inlineraw{html, <b>{x}</b>}\n",
    "@value{VERSION} @U{00E9} @anchor{here}text @inlinefmtifelse{html, a, b@comma{} c}\n",
    "@mymacro{a, b} @mymacro {c} @other\n",
    // Blocks.
    "@quotation Note\nFirst.\n\nSecond.\n@quotation\nInner.\n@end quotation\n@end quotation\n",
    "@example C, x\nint main () @{ @}\n\n  @var{x} = 1; @c set\n@group\ny\n@end group\n@end example\n",
    "@example\n@exdent out\n\n\nline@*\n@end example\nafter\n",
    "@itemize @minus\nlead\n@item one\n@item\ntwo\n\nmore\n@itemize\n@item in\n@end itemize\n\
     tail\n@item @c c\n@item\n@end itemize\n",
    "@enumerate 3\n@item @example\ncode\n@end example\n@item last\n@end enumerate\n",
    "@table @code\n@c first\n@item a @var{b}\n@itemx c\nText.\n\nMore.\n@cindex i\n@itemx odd\n\
     @item empty\n@end table\n",
    "@ftable @asis\n@item f\nd\n@end ftable\n",
    "@multitable {col one} {two}\n@headitem A @tab B\n@item a @tab b\nmore\n@tab c\n@item\n\
     @tab x\n\ny\n@item p @c z\n@tab @itemize\n@item i\n@end itemize\n@end multitable\n",
    "@menu\nIntro comment\n\n* Foo::         About foo\n                 and more.\n\
     * Bar: (man)a.b.  Bar.\n* Baz::\n* x: y\n* not an entry\n\n@detailmenu\n* D:: d\n\
     @end detailmenu\n@end menu\n",
    "@float Figure,fig:1\n@image{x}\n@caption{One.\n\nTwo.}\n@end float\n",
    "@deffn {Interactive Command} go @var{n} &optional@\n  more\n@deffnx Command stop\nDoes.\n\
     @end deffn\n@defun f x@\n\n@end defun\n",
    "@ifnottex\n@node Top\n@top T\n@end ifnottex\n@ifset x\ny\n@end ifset\n",
    "@tex\n$$x$$\n@end tex\n@html\n\n<p>\n@end html\n@verbatim\n@end verbatims\n @x{\n\
     @end verbatim\n@verbatim\n@end verbatim\n@verbatim\n\n@end verbatim\n",
    "@macro foo{a, b}\n\\a\\ @macro x\n@end macro\n@end macro\n@ignore\nno\n@end ignore\n",
    "@noindent Text\n@noindent\nmore\n@sp 2\n@center Middle\n@page\n",
    "@titlepage\n@title T\n@author A @and{} B\n@page\n@vskip 0pt plus 1filll\n@insertcopying\n\
     @end titlepage\n@contents\n",
    "Dos line\r\nsecond\r\n\r\n@example\r\ncode\r\n@end example\r\n",
    // Blocks in notes.
    "A@footnote{Note:\n\n@example\ncode\n@end example\nend.} after.\n",
    "A@footnote{@example\nx\n@end example\n} y @footnote{} z@footnote{@noindent w}\n",
    "A@footnote{x\n@itemize @minus\n@item i\n@end itemize\n} b\n",
    "@example\nabc@footnote{one\ntwo} def\n@end example\n",
    "@emph{a@footnote{b @code{c}} d}@footnote{\n@c only\n}\n",
    "@deffn a b@footnote{x\n\ny} c@\n d\n@end deffn\n@cindex a@footnote{b\nc} d\n",
    "@table @asis\n@item a@footnote{b}\n@itemx c\nd\n@end table\n",
    "@float\n@caption{One\n@itemize @bullet\n@item a\n@end itemize\n}\n@shortcaption{z}\n\
     @end float\n",
    // Conditionals.
    "one\n@ifset A\ntwo\n@end ifset\nthree\n",
    "@table @asis\n@ifset A @c why\n@item a\ntext\n@end ifset\n@item b\nc\n@end table\n",
    "@multitable {a} {b}\n@ifset A\n@item a\n@tab b\n@end ifset\n@item c @tab d\n\
     @end multitable\n",
    "@ifset A\n@quotation\n@end ifset\nthree\n@end quotation\n",
    "@iftex\nA\n@end iftex\n@ifnottex\nB\n@end ifnottex\nC\n@ifhtml\n\n@example\nx\n\
     @end ifhtml\ny\n@end example\n",
    "@example\na\n@ifset A\n  b\n\n@end ifset\n@emph{c\n@ifclear B\nd\n@end ifclear\n}\n\
     @end example\n",
    "@menu\n* A:: a\n@ifset X\n* B:: b\n@end ifset\n@end menu\n",
    "@ifset A\n@ifclear B\n@end ifset\n@end ifclear\nx\n@end ifset\n@end ifset\n",
    // Comments after arguments, and what does not end the terms of a table.
    "@enumerate 3 @c start\n@item a\n@end enumerate\n@table @code @c x\n@item a\nb\n@end table\n",
    "@node A @c x\ntext\n@set X foo @c y\n@example @c z\nq\n@end example\n",
    "@defindex au @c x\n@auindex foo\n@cpindex bar\n@everyheadingmarks bottom\n",
    "@table @asis\n@item a\n@cindex i\n@c c\n@itemx b\nc\n@item d\n@cindex i\n@end table\n",
    "@ringaccent a @v c @dotless i @u  g @v @dotless{i} @' e @H\n@tieaccent oo\n",
    // `@end` that does not start its line.
    "@quotation\nin quote @end quotation\nafter\n",
    "@quotation Note @end quotation\n@quotation\n@heading x @end quotation\n",
    "@example\nin @end example\n@example\n@emph{in @end example\nafter\n",
    "@ifset A\nfoo @end ifset bar\n@itemize\n@item @end itemize\n",
    // `@end` that does not start its line, in blocks of raw content.
    "@html\n<b>x</b> @end html\nafter\n@tex\n@@end tex @end tex more\n@displaymath\n x@end displaymath\n",
    "@verbatim\nx @end verbatim\n@end verbatim\n@ignore\nx @end ignore\n@end ignore\n",
    "@html\nx @c @end html\n@end html\n@multitable {a}  \n@item x @tab y   \n@end multitable\n",
    // Damage.
    "A@footnote{x\n@example\ncode} b\n@end example\nc} d\n",
    "@itemize\n@item a@footnote{x\n@item b\n} c\n@end itemize\nend\n",
    "@itemize\n@item a@footnote{x\n@end itemize\n b} c\n",
    "@example\nabc@footnote{one\n@end example\nz\n",
    "@example\n@emph{abc@footnote{one\n@end example\nz\n",
    "A@footnote{x\n\n@section S\nfoo} b\n",
    "A@footnote{\n@center x} b\n",
    "A@footnote{x\n@cindex foo} b\n",
    "@multitable {a} {b}\n@item a@footnote{x @tab b\n} c\n@end multitable\n",
    "@emph{open",
    "@emph{open\n\n@code{also\n@section next @strong{x\ny\n",
    "@samp{a @c swallowed}\nb\n",
    "@chapter @emph{x @c y\nz\n",
    "@chapter @emph{x@\nz\n",
    "@uref{a, b",
    "@uref{a,\n\n",
    "@math{a^{b\n\nc",
    "@math{a@",
    "@verb{|abc\n\nd",
    "@verb{} @verb{",
    "@footnote{a\n\nb\n@sp 1\n",
    "} stray { braces } here\n",
    "@code!x @code y @dots @section inline @chapter {z}\n",
    "@item stray @tab x\n@tab y\n@end itemize\n@end\n@end nonsense\n",
    "@example\ncode\n@end itemize\n",
    "@example\n@emph{open\nstill\n",
    "@example\n@emph{x @c y\n@end example\nz\n",
    "@example\n@verb{|x\n@end example\nz\n",
    "@itemize\n@item a\n@quotation\nb\n@end itemize\nc\n",
    "@itemize\n@item a\n@chapter New\ntext\n",
    "@verbatim\nopen",
    "@itemize\n@item @item @end itemize\n@end itemize extra\n",
    "@multitable @columnfractions .5 .5\n@tab x\n@item @tab @tab @emph{a @tab b\n",
    "@menu\n* Foo:: @emph{open\n* Bar::",
];

fn roundtrip(input: &str) -> (TexinfoDoc, String) {
    let (doc, _) = texinfo::parse(input);
    let emitted = texinfo::emit(&doc);
    (doc, emitted)
}

#[test]
fn emitted_source_parses_to_the_same_tree() {
    for input in SAMPLES {
        let (doc, emitted) = roundtrip(input);
        let (again, _) = texinfo::parse(&emitted);
        assert_eq!(
            again.strip_spans(),
            doc.strip_spans(),
            "input {input:?}\nemitted {emitted:?}"
        );
    }
}

#[test]
fn streaming_parser_gives_the_same_events_for_any_chunks() {
    for input in SAMPLES {
        let expected: Vec<OwnedEvent> = texinfo::events(input).map(Event::into_owned).collect();
        for size in [1, 2, 7, 4096] {
            let mut events = Vec::new();
            let mut parser = StreamingParser::new(|event: OwnedEvent| events.push(event));
            for chunk in input.as_bytes().chunks(size) {
                parser.feed(chunk);
            }
            parser.finish();
            assert_eq!(events, expected, "input {input:?} in chunks of {size}");
        }
    }
}

#[test]
fn writer_and_emit_agree() {
    for input in SAMPLES {
        let mut writer = Writer::new(Vec::new());
        for event in texinfo::events(input) {
            writer.write_event(event);
        }
        let written = String::from_utf8(writer.finish()).unwrap();
        assert_eq!(written, roundtrip(input).1, "input {input:?}");
    }
}

#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    let n = 100_000;
    for input in [
        "@emph{".repeat(n),
        format!("{}x{}", "@emph{".repeat(n), "}".repeat(n)),
        "@quotation\n".repeat(n),
        "@itemize\n@item\n".repeat(n),
        format!("@item {}", "@tab ".repeat(n)),
        "@noindent ".repeat(n),
        "@footnote{".repeat(n),
        "@ifset A\n".repeat(n),
        format!("@multitable x\n@item {}", "@tab @code{x} ".repeat(n)),
    ] {
        let (doc, emitted) = roundtrip(&input);
        assert!(!emitted.is_empty());
        drop(doc.strip_spans());
        assert!(texinfo::events(&input).count() >= 2);
    }
}

#[test]
fn first_event_comes_from_the_first_line() {
    let mut parsed = 0;
    let mut parser = StreamingParser::new(|_: OwnedEvent| parsed += 1);
    parser.feed(b"@itemize\n@item one\n");
    drop(parser);
    assert!(parsed >= 4);
}

fn text(s: &str) -> Inline {
    Inline::Text(s.into(), Span::NONE)
}

fn paragraph(s: &str) -> Block {
    Block::Paragraph {
        inlines: vec![text(s)],
        span: Span::NONE,
    }
}

#[test]
fn spans_cover_the_whole_construct() {
    let input = "A @emph{b} c.\n\n@quotation\nx\n@end quotation\n";
    let (doc, _) = texinfo::parse(input);
    let [
        Block::Paragraph { inlines, span },
        Block::Environment { span: quote, .. },
    ] = doc.blocks.as_slice()
    else {
        panic!("{doc:?}");
    };
    assert_eq!(&input[span.start..span.end], "A @emph{b} c.");
    assert_eq!(
        &input[quote.start..quote.end],
        "@quotation\nx\n@end quotation"
    );
    let Inline::Styled { span, .. } = &inlines[1] else {
        panic!("{inlines:?}");
    };
    assert_eq!(&input[span.start..span.end], "@emph{b}");
}

#[test]
fn nested_list_belongs_to_its_item() {
    let (doc, diagnostics) =
        texinfo::parse("@itemize\n@item a\n@itemize\n@item b\n@end itemize\n@end itemize\n");
    assert_eq!(diagnostics, []);
    let doc = doc.strip_spans();
    let [Block::List { items, .. }] = doc.blocks.as_slice() else {
        panic!("{doc:?}");
    };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].children[0], paragraph("a"));
    assert!(matches!(
        &items[0].children[1],
        Block::List { items, .. } if items[0].children == [paragraph("b")]
    ));
}

#[test]
fn unclosed_brace_ends_with_the_paragraph() {
    let (doc, diagnostics) = texinfo::parse("@emph{a\n\nb\n");
    assert_eq!(diagnostics[0].code, "texinfo::unclosed-brace");
    let doc = doc.strip_spans();
    assert_eq!(doc.blocks.len(), 2);
    assert_eq!(doc.blocks[1], paragraph("b"));
}

#[test]
fn commas_in_text_do_not_split_arguments() {
    let doc = TexinfoDoc {
        blocks: vec![Block::Paragraph {
            inlines: vec![Inline::Command {
                command: texinfo::ArgCommand::Uref,
                args: vec![vec![text("u")], vec![text("a, b")]],
                span: Span::NONE,
            }],
            span: Span::NONE,
        }],
        span: Span::NONE,
    };
    assert_eq!(texinfo::emit(&doc), "@uref{u, a@comma{} b}\n");
}

#[test]
fn note_holds_blocks() {
    let input = "A@footnote{Note:\n\n@example\ncode\n@end example\nend.} after.\n";
    let (doc, diagnostics) = texinfo::parse(input);
    assert_eq!(diagnostics, []);
    let doc = doc.strip_spans();
    let [Block::Paragraph { inlines, .. }] = doc.blocks.as_slice() else {
        panic!("{doc:?}");
    };
    let [
        before,
        Inline::Note {
            command: NoteCommand::Footnote,
            children,
            ..
        },
        after,
    ] = inlines.as_slice()
    else {
        panic!("{inlines:?}");
    };
    assert_eq!((before, after), (&text("A"), &text(" after.")));
    assert_eq!(children.len(), 3);
    assert_eq!(children[0], paragraph("Note:"));
    assert!(matches!(children[1], Block::Environment { .. }));
    assert_eq!(children[2], paragraph("end."));
}

#[test]
fn conditional_does_not_interrupt_a_paragraph() {
    let (doc, diagnostics) = texinfo::parse("one\n@ifset A\ntwo\n@end ifset\nthree\n");
    assert_eq!(diagnostics, []);
    let doc = doc.strip_spans();
    let [Block::Paragraph { inlines, .. }] = doc.blocks.as_slice() else {
        panic!("{doc:?}");
    };
    let mark = |argument: Option<&str>| Inline::Conditional {
        command: Conditional::Set,
        argument: argument.map(str::to_string),
        span: Span::NONE,
    };
    let line_break = Inline::SoftBreak { span: Span::NONE };
    let expected = [
        text("one"),
        line_break.clone(),
        mark(Some("A")),
        text("two"),
        line_break,
        mark(None),
        text("three"),
    ];
    assert_eq!(inlines, &expected);
}

#[test]
fn items_under_a_conditional_are_items() {
    for (input, count) in [
        (
            "@table @asis\n@ifset A\n@item a\nx\n@end ifset\n@item b\ny\n@end table\n",
            2,
        ),
        (
            "@itemize\n@item a\n@ifset A\n@item b\n@end ifset\n@item c\n@end itemize\n",
            3,
        ),
        (
            "@multitable {a} {b}\n@ifset A\n@item a\n@tab b\n@end ifset\n@item c @tab d\n\
             @end multitable\n",
            2,
        ),
    ] {
        let (doc, diagnostics) = texinfo::parse(input);
        assert_eq!(diagnostics, [], "{input}");
        let found = match doc.blocks.as_slice() {
            [Block::DefinitionList { items, .. }] => items.len(),
            [Block::List { items, .. }] => items.len(),
            [Block::Table { rows, .. }] => {
                assert!(rows.iter().all(|row| row.cells.len() == 2));
                rows.len()
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(found, count, "{input}");
    }
}

#[test]
fn comment_is_not_part_of_an_argument() {
    let (doc, _) = texinfo::parse("@enumerate 3 @c start\n@item a\n@end enumerate\n");
    let [Block::List { marker, lead, .. }] = doc.blocks.as_slice() else {
        panic!("{doc:?}");
    };
    assert_eq!(marker.as_deref(), Some("3"));
    assert!(matches!(&lead[0], Block::Directive { name, .. } if name == "c"));

    let (doc, _) = texinfo::parse("@defindex au @c x\n@auindex Knuth\n");
    assert!(matches!(&doc.blocks[2], Block::TextLine { command, .. } if command == "auindex"));
}

#[test]
fn accents_need_no_braces() {
    let (doc, diagnostics) = texinfo::parse("@ringaccent a@v c @dotless i\n");
    assert_eq!(diagnostics, []);
    let [Block::Paragraph { inlines, .. }] = doc.blocks.as_slice() else {
        panic!("{doc:?}");
    };
    let accents = inlines
        .iter()
        .filter(|i| matches!(i, Inline::Accent { children, .. } if children.len() == 1));
    assert_eq!(accents.count(), 3);
}

#[test]
fn page_heading_and_index_commands_are_not_text() {
    let (doc, diagnostics) = texinfo::parse(
        "@everyheadingmarks bottom\n@oddfootingmarks top\n@cpindex a\n@fnindex a\n@vrindex a\n\
         @kyindex a\n@pgindex a\n@tpindex a\n",
    );
    assert_eq!(diagnostics, []);
    assert_eq!(doc.blocks.len(), 8);
}

#[test]
fn index_entry_does_not_end_the_terms() {
    let (doc, _) = texinfo::parse("@table @asis\n@item a\n@cindex i\n@itemx b\nc\n@end table\n");
    let [Block::DefinitionList { items, .. }] = doc.blocks.as_slice() else {
        panic!("{doc:?}");
    };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].terms.len(), 2);
    assert_eq!(items[0].terms[1].before.len(), 1);
}

#[test]
fn end_within_a_line_closes_its_block() {
    let (doc, diagnostics) = texinfo::parse("@quotation\nin quote @end quotation\nafter\n");
    assert_eq!(diagnostics.len(), 1);
    let doc = doc.strip_spans();
    let [Block::Environment { children, .. }, after] = doc.blocks.as_slice() else {
        panic!("{doc:?}");
    };
    assert_eq!(children.as_slice(), [paragraph("in quote")]);
    assert_eq!(after, &paragraph("after"));
}

#[test]
fn invalid_utf8_is_reported() {
    let (_, diagnostics) = texinfo::parse_bytes(b"ok\ncaf\xe9 noir\n");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].code, "texinfo::invalid-utf8");
    assert_eq!(diagnostics[0].span, Span::new(6, 7));
}

#[test]
fn raw_block_arrives_line_by_line() {
    let events: Vec<_> = texinfo::events("@html\na\n\nb\n@end html\n").collect();
    let lines = events.iter().filter(|e| matches!(e, Event::RawText(_)));
    assert_eq!(lines.count(), 3);
}

#[test]
fn raw_block_ends_within_a_line() {
    let (doc, diagnostics) = texinfo::parse("@html\n<b>x</b> @end html\n@chapter A\n");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].code, "texinfo::misplaced-command");
    assert_eq!(doc.blocks.len(), 2);
    assert!(
        matches!(&doc.blocks[0], Block::RawBlock { content, .. } if content == "<b>x</b>\n"),
        "{doc:?}"
    );

    // Not where the content is not read as Texinfo, nor in an escape or a comment.
    for input in [
        "@verbatim\nx @end verbatim\n@end verbatim\n",
        "@html\nx @@end html\n@end html\n",
        "@html\nx @c @end html\n@end html\n",
    ] {
        let (doc, diagnostics) = texinfo::parse(input);
        assert_eq!(diagnostics, [], "{input}");
        assert_eq!(doc.blocks.len(), 1, "{input}");
    }
}

/// The limit is far above what linear work takes, and far below what quadratic work would.
#[test]
fn work_is_linear_in_the_input() {
    let n = 200_000;
    for input in [
        "@defindex a\n".repeat(n),
        format!(
            "@multitable {{a}}\n@item {}{}\n",
            "x @tab ".repeat(n),
            " ".repeat(n)
        ),
    ] {
        let start = std::time::Instant::now();
        assert!(texinfo::events(&input).count() >= n);
        assert!(start.elapsed().as_secs() < 10, "{}", &input[..20]);
    }
}
