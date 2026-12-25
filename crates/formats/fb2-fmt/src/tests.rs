use crate::*;

const HEAD: &str = r#"<?xml version="1.0" encoding="UTF-8"?><FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0" xmlns:l="http://www.w3.org/1999/xlink">"#;

/// Check that the readers and writers agree on `input`, and return its tree.
fn read(input: &[u8]) -> FictionBook {
    let (mut book, _) = FictionBook::parse(input);
    let events: Vec<Event> = FictionBook::events(input).collect();
    assert_eq!(book.to_events().collect::<Vec<_>>(), events);

    for size in [1, 2, 3, 7, input.len().max(1)] {
        let mut streamed = Vec::new();
        let mut parser = StreamingParser::new(|event: OwnedEvent| streamed.push(event));
        for chunk in input.chunks(size) {
            parser.feed(chunk);
        }
        parser.finish();
        assert_eq!(streamed, events, "chunks of {size}");
    }

    let emitted = book.emit();
    let mut writer = Writer::new(Vec::new());
    for event in events {
        writer.write_event(event).unwrap();
    }
    assert_eq!(writer.finish().unwrap(), emitted);

    let (mut again, _) = FictionBook::parse(&emitted);
    again.strip_spans();
    book.strip_spans();
    assert_eq!(again, book);
    book
}

fn section(content: &str) -> (Element, String) {
    let input = format!("{HEAD}<body><section>{content}</section></body></FictionBook>");
    let book = read(input.as_bytes());
    let section = book.bodies().next().unwrap().child(&Tag::Section).unwrap();
    (section.clone(), fragment_to_xml(&section.children))
}

#[test]
fn well_formed_content_is_unchanged() {
    for xml in [
        "<title><p>One</p><empty-line/><p>Two</p></title><p>x</p>",
        r#"<annotation id="a"><p>Summary</p></annotation><p id="p" style="s">x</p>"#,
        r##"<p>a <style name="n">b</style> <a l:href="#n" type="note">1</a> <code> c </code></p>"##,
        "<poem><title><p>T</p></title><stanza><v>a</v></stanza><date value=\"1999-01-01\">1999</date></poem>",
        "<p>a &amp; b &lt;<!-- c --><?pi d?></p>",
        "<cite><cite><p>nested</p></cite></cite>",
        "<p>outer <p>inner</p> outer</p>",
    ] {
        assert_eq!(section(xml).1, xml);
    }
}

#[test]
fn text_runs_are_joined() {
    let (section, _) = section("<p>a&#65;<![CDATA[<b>]]>&nbsp; &amp; 1 < 2\r\n</b></p>");
    assert_eq!(section.children[0].as_element().unwrap().children.len(), 1);
    assert_eq!(section.text(), "aA<b>&nbsp; & 1 < 2\n");
}

#[test]
fn malformed_input_keeps_its_text() {
    for (input, text) in [
        ("", ""),
        ("plain", ""),
        ("<p>no root", "no root"),
        ("<FictionBook <body><section><p>x</section></body>", "x"),
        ("<FictionBook><body>a<p b=\"c>d</p>", "a<p b=\"c>d"),
        ("<FictionBook><p><strong>a</p>b</strong>", "ab"),
        ("<FictionBook><p>a <!-- b", "a <!-- b"),
        ("<FictionBook><p>if a <b and c</p>", "if a <b and c"),
        ("<FictionBook/>after", ""),
    ] {
        assert_eq!(read(input.as_bytes()).root.text(), text, "{input}");
    }
}

#[test]
fn spans_cover_whole_constructs() {
    let input = "<FictionBook><body><section><p>a &amp; <strong>b</strong></p></section></body></FictionBook>";
    let (book, diagnostics) = FictionBook::parse(input.as_bytes());
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let section = book.bodies().next().unwrap().child(&Tag::Section).unwrap();
    let p = section.child(&Tag::P).unwrap();
    let at = |span: Span| &input[span.start..span.end];
    assert_eq!(at(p.span), "<p>a &amp; <strong>b</strong></p>");
    assert_eq!(
        at(p.child(&Tag::Strong).unwrap().span),
        "<strong>b</strong>"
    );
    let Node::Text { span, .. } = &p.children[0] else {
        panic!("expected text");
    };
    assert_eq!(at(*span), "a &amp; ");
}

#[test]
fn declared_encoding_is_decoded() {
    let mut input =
        br#"<?xml version="1.0" encoding="windows-1251"?><FictionBook><body><section><p>"#.to_vec();
    input.extend([0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2]);
    input.extend(b"</p></section></body></FictionBook>");
    assert_eq!(
        read(&input).root.text(),
        "\u{41f}\u{440}\u{438}\u{432}\u{435}\u{442}"
    );
}

#[test]
fn prefixed_elements_are_recognized() {
    let book = read(
        br#"<f:FictionBook xmlns:f="http://www.gribuser.ru/xml/fictionbook/2.0"><f:body><f:section/></f:body></f:FictionBook>"#,
    );
    assert_eq!(book.bodies().count(), 1);
}

#[test]
fn deep_nesting_does_not_recurse() {
    let depth = 200_000;
    let input = format!("<FictionBook>{}x", "<section>".repeat(depth));
    let (book, _) = FictionBook::parse(input.as_bytes());
    assert_eq!(book.root.text(), "x");
    assert!(book.emit().len() > input.len());
    assert_eq!(FictionBook::events(input.as_bytes()).count(), 2 * depth + 3);
}

#[test]
fn metadata_views() {
    let input = format!(
        "{HEAD}<description><title-info><author><first-name>A</first-name><last-name>B</last-name></author>\
         <book-title> T </book-title></title-info></description><binary id=\"i\" content-type=\"image/png\">aGk=\n</binary></FictionBook>"
    );
    let book = read(input.as_bytes());
    assert_eq!(book.book_title().as_deref(), Some("T"));
    assert_eq!(book.authors()[0].display_name(), "A B");
    assert_eq!(book.binaries().next().unwrap().data().unwrap(), b"hi");
}

fn codes(diagnostics: &[Diagnostic]) -> Vec<&str> {
    diagnostics.iter().map(|d| d.code).collect()
}

/// Every reader reports what it had to repair.
#[test]
fn readers_agree_on_diagnostics() {
    let input = b"<FictionBook><p>\xFF</p></q></FictionBook>";
    let expected = FictionBook::parse(input).1;
    for code in [
        "fb2::invalid-encoding",
        "fb2::misplaced-element",
        "fb2::stray-end-tag",
    ] {
        assert!(codes(&expected).contains(&code), "{code}: {expected:?}");
    }

    let mut events = FictionBook::events(input);
    while events.next().is_some() {}
    assert_eq!(codes(events.diagnostics()), codes(&expected));

    let mut parser = StreamingParser::new(|_: OwnedEvent| {});
    for byte in input {
        parser.feed(&[*byte]);
    }
    assert_eq!(codes(&parser.finish()), codes(&expected));
}

#[test]
fn utf16_and_legacy_encodings_are_decoded() {
    let text = "\u{17e}\u{44f}\u{1F600}";
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?><FictionBook><p>{text}</p></FictionBook>"
    );
    let units: Vec<u16> = xml.encode_utf16().collect();
    let little: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    let big: Vec<u8> = units.iter().flat_map(|u| u.to_be_bytes()).collect();
    for input in [
        [b"\xFF\xFE", &little[..]].concat(),
        [b"\xFE\xFF", &big[..]].concat(),
        little,
        big,
    ] {
        assert_eq!(read(&input).root.text(), text);
        assert!(!codes(&FictionBook::parse(&input).1).contains(&"fb2::unsupported-encoding"));
    }

    for (encoding, byte, c) in [
        ("windows-1250", 0x9E, "\u{17e}"),
        ("koi8-u", 0xA4, "\u{454}"),
        ("ISO-8859-5", 0xEF, "\u{44f}"),
    ] {
        let mut input =
            format!("<?xml version='1.0' encoding='{encoding}'?><FictionBook><p>").into_bytes();
        input.push(byte);
        input.extend(b"</p></FictionBook>");
        assert_eq!(read(&input).root.text(), c, "{encoding}");
    }
}

#[test]
fn declared_entities_are_expanded() {
    for (declarations, content, text) in [
        ("<!ENTITY nbsp \"&#160;\">", "a&nbsp;b", "a\u{a0}b"),
        ("<!ENTITY a \"x&b;\"><!ENTITY b \"y&amp;\">", "&a;", "xy&"),
        ("<!-- don't ]> --><!ENTITY a \"]>\">", "&a;", "]>"),
        // Not plain text, or without end.
        ("<!ENTITY a \"<p/>\">", "&a;", "&a;"),
        ("<!ENTITY a \"&b;\"><!ENTITY b \"&a;\">", "&a;", "&a;"),
        ("<!ENTITY % p \"\">%p;<!ENTITY a \"x\">", "&a;", "x"),
    ] {
        let input = format!(
            "<!DOCTYPE FictionBook [{declarations}]><FictionBook><p id=\"{content}\">{content}</p></FictionBook>"
        );
        let book = read(input.as_bytes());
        assert_eq!(book.root.text(), text, "{declarations}");
        assert_eq!(
            book.root.child(&Tag::P).unwrap().attr("id"),
            Some(text),
            "{declarations}"
        );
    }
}

#[test]
fn entity_expansion_is_bounded() {
    let mut declarations = "<!ENTITY e0 \"0123456789\">".to_string();
    for i in 1..30 {
        let reference = format!("&e{};", i - 1).repeat(10);
        declarations.push_str(&format!("<!ENTITY e{i} \"{reference}\">"));
    }
    let input = format!("<!DOCTYPE FictionBook [{declarations}]><FictionBook><p>&e29;</p>");
    assert_eq!(read(input.as_bytes()).root.text(), "&e29;");
}

/// What `emit` writes for malformed input is well-formed, and `read` checks that it is stable.
#[test]
fn malformed_input_is_written_well_formed() {
    for (input, output) in [
        ("<p>a\u{1}b&#1;</p>", "<p>a\u{fffd}b&amp;#1;</p>"),
        ("<p><!--a--b---></p>", "<p><!--a- -b- --></p>"),
        ("<p a=\"1\" a=\"2\"/>", "<p a=\"1\"/>"),
        ("<p a\"b=\"1\"/>", "<p a_b=\"1\"/>"),
        ("<p><a\"b>c</p>", "<p>&lt;a\"b&gt;c</p>"),
        ("<p>a<?xml version=\"1.0\"?>b</p>", "<p>ab</p>"),
        ("<p><? a?></p>", "<p>&lt;? a?&gt;</p>"),
        ("<p><!DOCTYPE a></p>", "<p>&lt;!DOCTYPE a&gt;</p>"),
    ] {
        let book = read(format!("<FictionBook>{input}</FictionBook>").as_bytes());
        assert_eq!(fragment_to_xml(&book.root.children), output, "{input}");
    }
}

#[test]
fn space_before_the_declaration_is_ignored() {
    let mut input = b"\n <?xml version='1.0' encoding='windows-1251'?><FictionBook><p>".to_vec();
    input.extend(b"\xE0</p></FictionBook>");
    let book = read(&input);
    assert!(book.prolog.is_empty());
    assert_eq!(book.root.text(), "\u{430}");
}

#[test]
fn writer_rejects_what_emit_repairs() {
    let start = |tag: Tag, attributes: &[&'static str]| Event::StartElement {
        tag,
        attributes: attributes.iter().map(|&a| Attribute::new(a, "")).collect(),
    };
    for event in [
        start(Tag::Other("a b".into()), &[]),
        start(Tag::P, &["a>"]),
        start(Tag::P, &["a", "a"]),
        Event::Text("\u{1}".into()),
        Event::Comment("--><p>".into()),
        Event::ProcessingInstruction("a ?><p>".into()),
        Event::ProcessingInstruction("xml version='1.0'".into()),
        Event::Doctype(" a><p>".into()),
        Event::Doctype("".into()),
    ] {
        let error = Writer::new(Vec::new())
            .write_event(event.clone())
            .expect_err(&format!("{event:?}"));
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    }

    let text = |text: &str| Node::Comment {
        text: text.to_string(),
        span: Span::NONE,
    };
    let mut book = FictionBook::default();
    book.root.children = vec![
        text("--><p>"),
        Element::new(Tag::Other("a b".into()))
            .with_attribute("c", "1")
            .with_attribute("c", "2")
            .with_attribute("d>", "1")
            .with_attribute("d<", "2")
            .with_text("\u{1}")
            .into(),
    ];
    let (again, _) = FictionBook::parse(&book.emit());
    assert_eq!(
        fragment_to_xml(&again.root.children),
        "<!--- -><p>--><a_b c=\"1\" d_=\"1\">\u{fffd}</a_b>"
    );
}

#[test]
fn metadata_can_be_built_and_read_back() {
    let author = Author {
        first_name: Some("A".into()),
        last_name: Some("B".into()),
        email: vec!["a@example.org".into()],
        ..Author::default()
    };
    let series = Series {
        name: "S".into(),
        number: Some("3".into()),
        depth: 0,
    };
    let inner = Series {
        name: "T".into(),
        depth: 1,
        ..Series::default()
    };
    let series = vec![series, inner];
    let date = Date {
        text: "May 1999".into(),
        value: Some("1999-05-01".into()),
    };
    let publish_info = PublishInfo {
        publisher: Some("P".into()),
        isbn: Some("1".into()),
        series: series.clone(),
        ..PublishInfo::default()
    };

    // Inserted out of order.
    let mut info = Element::new(Tag::TitleInfo);
    for e in [
        Series::to_elements(&series).remove(0),
        Element::new(Tag::Lang).with_text("en"),
        Element::new(Tag::Coverpage).with_child(Element::image("cover")),
        date.to_element(),
        author.to_element(Tag::Translator),
        author.to_element(Tag::Author),
        Element::new(Tag::Genre).with_text("prose"),
        Element::new(Tag::SrcLang).with_text("fr"),
    ] {
        info.insert(e);
    }
    let mut book = FictionBook::default();
    book.root.insert(Element::new(Tag::Body));
    book.root.insert(
        Element::new(Tag::Description)
            .with_child(info)
            .with_child(publish_info.to_element()),
    );

    let book = read(&book.emit());
    let order: Vec<&str> = book
        .title_info()
        .unwrap()
        .elements()
        .map(|e| e.tag.name())
        .collect();
    assert_eq!(
        order,
        [
            "genre",
            "author",
            "date",
            "coverpage",
            "lang",
            "src-lang",
            "translator",
            "sequence"
        ]
    );
    assert_eq!(book.root.elements().next().unwrap().tag, Tag::Description);
    assert_eq!(book.authors(), std::slice::from_ref(&author));
    assert_eq!(book.translators(), [author]);
    assert_eq!(book.series(), series);
    assert_eq!(book.date(), Some(date));
    assert_eq!(book.genres(), ["prose"]);
    assert_eq!(book.lang().as_deref(), Some("en"));
    assert_eq!(book.src_lang().as_deref(), Some("fr"));
    assert_eq!(book.cover_images(), ["cover"]);
    assert_eq!(book.publish_info(), Some(publish_info));
}

#[test]
fn doctypes_are_written_only_before_the_root() {
    let doctype = |text: &str| Node::Doctype {
        text: text.to_string(),
        span: Span::NONE,
    };
    let mut book = FictionBook {
        prolog: vec![doctype(" FictionBook"), doctype(" again")],
        ..Default::default()
    };
    book.root.children.push(doctype(" inside"));
    book.epilog.push(doctype(" after"));
    let xml = String::from_utf8(book.emit()).unwrap();
    assert_eq!(xml.matches("<!DOCTYPE").count(), 1, "{xml}");

    book.prolog = vec![doctype("")];
    let xml = String::from_utf8(book.emit()).unwrap();
    assert!(xml.contains("<!DOCTYPE FictionBook>"), "{xml}");

    let mut writer = Writer::new(Vec::new());
    writer
        .write_event(Event::StartElement {
            tag: Tag::FictionBook,
            attributes: Vec::new(),
        })
        .unwrap();
    assert!(writer.write_event(Event::Doctype(" a".into())).is_err());
}

#[test]
fn an_instruction_in_a_doctype_may_have_an_apostrophe() {
    let input = "<!DOCTYPE FictionBook [<?x don't ]>?><!ENTITY a \"b\">]><FictionBook><p>&a;</p></FictionBook>";
    assert_eq!(read(input.as_bytes()).root.text(), "b");
}

fn deep_series(depth: usize) -> Vec<Series> {
    (0..depth)
        .map(|depth| Series {
            depth,
            ..Series::default()
        })
        .collect()
}

#[test]
fn deep_series_do_not_recurse() {
    let depth = 200_000;
    let info = PublishInfo {
        series: deep_series(depth),
        ..PublishInfo::default()
    };
    let mut book = FictionBook::default();
    let mut title_info = Element::new(Tag::TitleInfo);
    title_info.insert(Series::to_elements(&info.series).remove(0));
    book.root.insert(
        Element::new(Tag::Description)
            .with_child(title_info)
            .with_child(info.to_element()),
    );
    let (book, _) = FictionBook::parse(&book.emit());
    assert!(book.series() == info.series);
    assert!(book.publish_info() == Some(info));
}

/// Expansion that comes to nothing uses up the limit too, so the entity after it stays unexpanded.
#[test]
fn failed_entity_expansion_counts() {
    let mut declarations = format!("<!ENTITY b \"{}\">", "x".repeat(500_000));
    for i in 0..10 {
        declarations.push_str(&format!("<!ENTITY a{i} \"&b;&missing;\">"));
    }
    declarations.push_str("<!ENTITY z \"z\">");
    let input = format!("<!DOCTYPE FictionBook [{declarations}]><FictionBook><p>&z;</p>");
    let (book, _) = FictionBook::parse(input.as_bytes());
    assert_eq!(book.root.text(), "&z;");
}

/// The source of each span, through every reader for the diagnostics.
fn spanned(input: &[u8]) -> (FictionBook, Vec<Diagnostic>) {
    let (book, diagnostics) = FictionBook::parse(input);
    let mut events = FictionBook::events(input);
    while events.next().is_some() {}
    assert_eq!(events.diagnostics(), diagnostics);
    for size in [1, 2, 3, 7, 100, input.len()] {
        let mut parser = StreamingParser::new(|_: OwnedEvent| {});
        let mut streamed = Vec::new();
        for chunk in input.chunks(size) {
            parser.feed(chunk);
            streamed.extend(parser.take_diagnostics());
        }
        streamed.extend(parser.finish());
        assert_eq!(streamed, diagnostics, "chunks of {size}");
    }
    (book, diagnostics)
}

#[test]
fn spans_are_offsets_into_the_original_input() {
    // Long enough for the positions to span several blocks of the converter.
    let filler = "\u{44f}\u{20ac}\u{1F600}x".repeat(100);
    let strong = "<strong>\u{1F600}\u{44f}</strong>";
    let q = "<q>\u{44f}</q>";
    let xml = format!(
        "<FictionBook><body><section><p>{filler}{strong}{q}</p></section></body></FictionBook>"
    );

    let encode = |text: &str, big: bool| -> Vec<u8> {
        text.encode_utf16()
            .flat_map(|u| {
                if big {
                    u.to_be_bytes()
                } else {
                    u.to_le_bytes()
                }
            })
            .collect()
    };
    for (big, mark) in [
        (false, &b"\xFF\xFE"[..]),
        (true, b"\xFE\xFF"),
        (false, b""),
        (true, b""),
    ] {
        let input = [mark, &encode(&xml, big)].concat();
        let (book, diagnostics) = spanned(&input);
        assert_eq!(book.root.span, Span::new(mark.len(), input.len()));
        let p = book.bodies().next().unwrap().elements().next().unwrap();
        let p = p.child(&Tag::P).unwrap();
        let at = |span: Span| input[span.start..span.end].to_vec();
        assert_eq!(at(p.child(&Tag::Strong).unwrap().span), encode(strong, big));
        let Node::Text { span, .. } = &p.children[0] else {
            panic!("expected text");
        };
        assert_eq!(at(*span), encode(&filler, big));
        assert_eq!(codes(&diagnostics), ["fb2::misplaced-element"]);
        assert_eq!(at(diagnostics[0].span), encode("<q>", big));
    }

    let input =
        b"<?xml version='1.0' encoding='windows-1251'?><FictionBook><p>\xE0<!--\xE0--\xE0--><q>";
    let (_, diagnostics) = spanned(input);
    let comment = diagnostics
        .iter()
        .find(|d| d.code == "fb2::malformed-comment")
        .unwrap();
    assert_eq!(
        &input[comment.span.start..comment.span.end],
        b"<!--\xE0--\xE0-->"
    );
}

#[test]
fn invalid_utf16_is_located() {
    let units =
        |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let before = units("<FictionBook><p>");
    // Each half of a surrogate pair alone, and then one byte too many.
    let input = [
        &before[..],
        b"\x00\xD8a\x00\x00\xDC",
        &units("</p></FictionBook>"),
        b"\x00",
    ]
    .concat();
    let (book, diagnostics) = spanned(&input);
    assert_eq!(book.root.text(), "\u{FFFD}a\u{FFFD}");
    let invalid: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|d| d.code == "fb2::invalid-encoding")
        .collect();
    assert_eq!(invalid.len(), 1, "{diagnostics:?}");
    assert_eq!(invalid[0].span, Span::new(before.len(), before.len() + 2));
    let Some(Node::Text { span, .. }) = book.epilog.first() else {
        panic!("expected text after the root");
    };
    assert_eq!(*span, Span::new(input.len() - 1, input.len()));
}

/// In this encoding `[` and `]` can be the second byte of a character.
#[test]
fn ascii_second_bytes_are_not_markup() {
    let mut input = b"<?xml version='1.0' encoding='Shift_JIS'?><!DOCTYPE \x83[>".to_vec();
    input.extend(b"<FictionBook><p><![CDATA[\x83]]>\x83]]]>&amp;&\x83]</p></FictionBook>");
    let book = read(&input);
    assert_eq!(book.root.text(), "\u{30be}]>\u{30be}&&\u{30be}");
    assert!(
        matches!(&book.prolog[..], [Node::Doctype { text, .. }] if text == " \u{30bc}"),
        "{:?}",
        book.prolog
    );
}
