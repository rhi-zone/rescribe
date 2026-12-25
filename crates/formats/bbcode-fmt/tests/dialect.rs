//! The dialect described in the crate docs, and the properties every input
//! must have.

use bbcode_fmt::{Block, Event, Inline, Quotes, Tag, Value, Writer, emit, events, parse};

/// The document as canonical BBCode.
fn normalized(input: &str) -> String {
    emit(&parse(input).0)
}

fn codes(input: &str) -> Vec<&'static str> {
    parse(input).1.into_iter().map(|d| d.code).collect()
}

/// The inlines of the only block, which is a paragraph.
fn inlines(input: &str) -> Vec<Inline> {
    match parse(input).0.strip_spans().blocks.as_mut_slice() {
        [Block::Paragraph { inlines, .. }] => std::mem::take(inlines),
        blocks => panic!("{input:?}: {blocks:?}"),
    }
}

#[test]
fn canonical_input_is_reproduced() {
    for input in [
        "a [b]b [b]c[/b] d[/b]\ne\n\nf\n\n",
        "[quote=John Smith post_id=1 time=2]\na\n\nb\n[/quote]\n\n",
        "[quote=Bob;123]\na\n[quote=\"a]b\"]\nb\n[/quote]\nc\n[/quote]\n\n",
        "[list=a]\n[*]a\n[list]\n[*]b\n[/list]\n[*][code=rust]\nfn x() {}\n[/code]\n[/list]\n\n",
        "[table=\"width: 5\" x]\n[tr][th]a[/th][td=width: 1]b\n\nc[/td][/tr]\n[/table]\n\n",
        "[h2]a [i]b[/i][/h2]\n\n[hr]\n\n[center]\n[pre]\n  x\n\n y\n[/pre]\n[/center]\n\n",
        "[img=1x2]u[/img][img alt=x]u[/img][url=\"http://x/[1]\"]x[/url][icode][b][/icode]\n\n",
        "[noparse][b]x[/b][/noparse] [/b] [foo=1]x[/foo] [b\n\n",
        // The names and forms that mean the same as others.
        "[strike]a[/strike][inlinecode]b[/inlinecode][nobbc]c[/nobbc][plain]d[/plain]\n\n",
        "[php]\na\n[/php]\n\n[html]\na\n[/html]\n\n[h=2 a=b]a[/h]\n\n[hr][/hr]\n\n",
        "[url]x[/url][url=x]x[/url][url url=x]x[/url][email]x[/email][email=x]x[/email]\n\n",
        "[img width=1 height=2]u[/img][img src=u][/img]\n\n",
        "[h1]a [code=x][b][/code][/h1]\n\n",
        // Quotes that aren't needed.
        "[quote=\"Bob\" a='b']\na\n[/quote]\n\n[url=\"x\"]a[/url][color='red']b[/color]\n\n",
        // Whitespace.
        "  a\n   \n\tb\n\n\n\nc\n\n[quote]\n\n\n d \n[/quote]\n\n\n",
        "[list]\n[*]a\n\n\n[*] b\n[/list]\n\n",
        "[h1]a\n\n\nb[/h1]\n\n",
    ] {
        assert_eq!(normalized(input), input);
    }
}

#[test]
fn all_line_ends_are_equal() {
    for eol in ["\n", "\r\n", "\r"] {
        let input = ["[quote]", "a", "b", "", "c", "", "", "d[/quote]"].join(eol);
        assert_eq!(
            normalized(&input),
            "[quote]\na\nb\n\nc\n\n\nd\n[/quote]\n\n"
        );
    }
}

#[test]
fn blocks_on_one_line_keep_their_text() {
    assert_eq!(
        normalized("a[quote]b[/quote]c[center]d[/center][list][*]e[*]f[/list]"),
        "a\n\n[quote]\nb\n[/quote]\n\nc\n\n[center]\nd\n[/center]\n\n[list]\n[*]e\n[*]f\n[/list]\n\n"
    );
}

#[test]
fn tag_names_ignore_case() {
    assert_eq!(normalized("[CODE]\nİ[/Code]"), "[code]\nİ\n[/code]\n\n");
    assert_eq!(normalized("[B]İ[/b]"), "[b]İ[/b]\n\n");
}

// ── Arguments ─────────────────────────────────────────────────────────────────

/// The grammar of s9e's `parseAttributes`.
#[test]
fn every_tag_takes_a_value_and_attributes() {
    let quoted = |text: &str, quotes| Value {
        text: text.to_owned(),
        quotes,
    };
    for (arguments, expected) in [
        ("", Tag::default()),
        (" ", Tag::default()),
        ("=x", Tag::with_value("x")),
        ("=x ", Tag::with_value("x")),
        ("=x y", Tag::with_value("x y")),
        ("=\"x\" ", Tag::with_value(quoted("x", Quotes::Double))),
        (
            "='a \\' \\\\ \"]'",
            Tag::with_value(quoted("a ' \\ \"]", Quotes::Single)),
        ),
        ("=\"a\nb\"", Tag::with_value("a\nb")),
        ("=x y  z=1", Tag::with_value("x y").with_attribute("z", "1")),
        ("=x\nz=1\n", Tag::with_value("x").with_attribute("z", "1")),
        (
            "=\"x\"z=1 A-b_c='2'",
            Tag::with_value(quoted("x", Quotes::Double))
                .with_attribute("z", "1")
                .with_attribute("a-b_c", quoted("2", Quotes::Single)),
        ),
        ("= z=1", Tag::with_value("").with_attribute("z", "1")),
        (" z=1", Tag::default().with_attribute("z", "1")),
    ] {
        let input = format!("[b{arguments}]a[/b]");
        let bold = Inline::Bold {
            tag: expected.clone(),
            children: vec![Inline::Text("a".to_owned(), Default::default())],
            span: Default::default(),
        };
        assert_eq!(inlines(&input), [bold], "{input}");
        assert_eq!(codes(&input), [""; 0], "{input}");
        assert_eq!(parse(&normalized(&input)).0.strip_spans(), {
            parse(&input).0.strip_spans()
        });
        for name in ["quote", "code", "center", "table"] {
            let input = format!("[{name}{arguments}]a[/{name}]");
            let (doc, _) = parse(&input);
            let (Block::Blockquote { tag, .. }
            | Block::CodeBlock { tag, .. }
            | Block::Alignment { tag, .. }
            | Block::Table { tag, .. }) = &doc.blocks[0]
            else {
                panic!("{input}: {doc:?}");
            };
            assert_eq!(*tag, expected, "{input}");
        }
    }
    let bare = "[b=\"x\" y z=1]a[/b]\n\n";
    assert_eq!(normalized(bare), bare);
}

#[test]
fn malformed_arguments_make_a_tag_text() {
    for tag in [
        "[b =x]",
        "[b x.y]",
        "[b=\"x]",
        "[b=\"x\"=y]",
        "[b/ ]",
        "[b=[i",
        "[b /x]",
    ] {
        assert_eq!(normalized(tag), format!("{tag}\n\n"));
        assert_eq!(codes(tag)[0], "bbcode::malformed-tag", "{tag}");
    }
    // The next tag is markup all the same.
    assert_eq!(normalized("[b=[i]a[/i]"), "[b=[i]a[/i]\n\n");
    assert!(matches!(
        inlines("[b=[i]a[/i]").as_slice(),
        [Inline::Text(..), Inline::Italic { .. }]
    ));
}

#[test]
fn values_can_be_given_by_name() {
    let block = |input: &str| parse(input).0.blocks.remove(0);
    for input in [
        "[code=php]a[/code]",
        "[code lang=php]a[/code]",
        "[php]a[/php]",
    ] {
        let Block::CodeBlock { tag, content, .. } = block(input) else {
            panic!("{input}");
        };
        assert_eq!((tag.language(), content.as_str()), (Some("php"), "a"));
    }
    for (input, ordered) in [
        ("[list type=a][*]x[/list]", true),
        ("[list=1 start=3][*]x[/list]", true),
        ("[list=1 ][*]x[/list]", true),
        ("[list=disc][*]x[/list]", false),
        ("[list][*]x[/list]", false),
    ] {
        let Block::List { tag, .. } = block(input) else {
            panic!("{input}");
        };
        assert_eq!(tag.is_ordered_list(), ordered, "{input}");
    }
    for (input, author) in [
        ("[quote=\"Bob\" time=1]x[/quote]", "Bob"),
        ("[quote author=Bob]x[/quote]", "Bob"),
        ("[quote=Bob;n12]x[/quote]", "Bob"),
        ("[quote=a;b]x[/quote]", "a;b"),
    ] {
        let Block::Blockquote { tag, .. } = block(input) else {
            panic!("{input}");
        };
        assert_eq!(tag.quote_author(), Some(author), "{input}");
    }
    for (input, size) in [
        ("[img=10x20]u[/img]", (Some(10), Some(20))),
        ("[img width=10 height=\"20\"]u[/img]", (Some(10), Some(20))),
        ("[img=right]u[/img]", (None, None)),
    ] {
        let [Inline::Image { tag, url, .. }] = &inlines(input)[..] else {
            panic!("{input}");
        };
        assert_eq!((tag.image_size(), url.as_deref()), (size, Some("u")));
    }
    for input in [
        "[url=http://x title=\"t\"]a[/url]",
        "[url=\"http://x\" title=t ]a[/url]",
        "[url title=t url=http://x]a[/url]",
    ] {
        let [Inline::Link { tag, .. }] = &inlines(input)[..] else {
            panic!("{input}");
        };
        assert_eq!(tag.argument("url"), Some("http://x"), "{input}");
        assert_eq!(tag.attribute("title"), Some("t"), "{input}");
    }
    let email = &inlines("[email=a@b subject=c]d[/email]")[0];
    assert!(matches!(email, Inline::Email { tag, .. } if tag.argument("email") == Some("a@b")));
}

#[test]
fn self_closing_tags() {
    assert_eq!(
        normalized("a[b/][quote=x /][hr /][code/][img src=u /]"),
        "a[b][/b]\n\n[quote=x]\n[/quote]\n\n[hr]\n\n[code]\n\n[/code]\n\n[img src=u][/img]\n\n"
    );
}

// ── Content that isn't parsed ─────────────────────────────────────────────────

#[test]
fn targets_run_to_the_end_tag() {
    for (input, target) in [
        ("[url]http://x/?f[b]=1[/url]", "http://x/?f[b]=1"),
        ("[url]\n http://x/ \n[/url]", "http://x/"),
        ("[url]a [url=x]b[/url]", "a [url=x]b"),
        ("[url][/url]", ""),
    ] {
        let [Inline::BareLink { url, .. }] = &inlines(input)[..] else {
            panic!("{input}");
        };
        assert_eq!(url, target);
        assert_eq!(codes(input), [""; 0]);
    }
    let input = "[img]\nhttp://x/a.png\r\n[/IMG]";
    assert_eq!(normalized(input), "[img]http://x/a.png[/img]\n\n");
    assert_eq!(codes("[img]a\nb[/img]")[0], "bbcode::invalid-content");
    // An unclosed one doesn't take the next one with it.
    assert_eq!(
        normalized("[img]a\n[img]b[/img]"),
        "[img]a\n[img]b[/img]\n\n"
    );
    assert_eq!(inlines("[img]a\n[img]b[/img]").len(), 3);
}

/// As in s9e's `BBCodesTest`.
#[test]
fn links_do_not_nest() {
    let input = "x [url=a][url=b]text[/url][/url] y";
    let expected = [
        Inline::Text("x ".to_owned(), Default::default()),
        Inline::Link {
            tag: Tag::with_value("a"),
            children: vec![Inline::Text("[url=b]text".to_owned(), Default::default())],
            span: Default::default(),
        },
        Inline::Text("[/url] y".to_owned(), Default::default()),
    ];
    assert_eq!(inlines(input), expected);
    assert_eq!(normalized(input), format!("{input}\n\n"));
    let input = "[url=a][email]b@c[/email][/url]";
    assert_eq!(normalized(input), format!("{input}\n\n"));
    assert!(matches!(&inlines(input)[..], [Inline::Link { children, .. }] if children.len() == 1));
}

// ── Formatting across blocks ──────────────────────────────────────────────────

#[test]
fn formatting_continues_across_blocks() {
    for (input, expected) in [
        (
            "[b]a\n\n[quote]b[/quote]c[/b]d",
            "[b]a[/b]\n\n[quote]\n[b]b[/b]\n[/quote]\n\n[b]c[/b]d\n\n",
        ),
        (
            "[list][*][b]a[*]b[/b][/list]",
            "[list]\n[*][b]a[/b]\n[*][b]b[/b]\n[/list]\n\n",
        ),
        (
            "[quote][b]a[/quote]c[/b]",
            "[quote]\n[b]a[/b]\n[/quote]\n\n[b]c[/b]\n\n",
        ),
        (
            "[b][quote]a[/quote][/b]b",
            "[quote]\n[b]a[/b]\n[/quote]\n\nb\n\n",
        ),
        ("[h1][b]a[/h1]b[/b]", "[h1][b]a[/b][/h1]\n\n[b]b[/b]\n\n"),
        // The innermost value counts in every paragraph.
        (
            "[color=red]a[color=blue]b[color=red]c\n\nd[/color]e[/color]f[/color]",
            "[color=red]a[color=blue]b[color=red]c[/color][/color][/color]\n\n\
             [color=red][color=blue][color=red]d[/color]e[/color]f[/color]\n\n",
        ),
    ] {
        assert_eq!(normalized(input), expected);
        assert_eq!(codes(input), [""; 0], "{input}");
    }
}

#[test]
fn malformed_markup() {
    for (input, expected, expected_codes) in [
        (
            "[b]1[i]2[/b]3[/i]",
            "[b]1[i]2[/i][/b][i]3[/i]\n\n",
            &["bbcode::misnested"][..],
        ),
        ("[b]a", "[b]a[/b]\n\n", &["bbcode::unclosed-tag"]),
        ("a[/b]", "a[/b]\n\n", &["bbcode::stray-end-tag"]),
        ("[size]a", "[size]a\n\n", &["bbcode::malformed-tag"]),
        ("[h=7]a", "[h=7]a\n\n", &["bbcode::malformed-tag"]),
        ("[*]a", "[*]a\n\n", &["bbcode::misplaced-tag"]),
        (
            "[list]a[/list]",
            "[list]\n[*]a\n[/list]\n\n",
            &["bbcode::implied-tag"],
        ),
        (
            "[h1]a\n\nb",
            "[h1]a\n\nb[/h1]\n\n",
            &["bbcode::unclosed-tag"],
        ),
        (
            "[url]a[b]b[/b]",
            "[url]a[b]b[/b]\n\n",
            &["bbcode::invalid-content"],
        ),
        (
            "[code]a[/b]",
            "[code]\na[/b]\n[/code]\n\n",
            &["bbcode::unclosed-tag"],
        ),
        ("[b][/b]", "[b][/b]\n\n", &[]),
        ("[b][hr][/b]", "[hr]\n\n", &["bbcode::format-without-text"]),
        (
            "[url=x][url]a[/url]",
            "[url=x][url]a[/url]\n\n",
            &["bbcode::misplaced-tag"],
        ),
        (
            "[list]\n  [*]a\n[/list]",
            "[list]\n[*]a\n[/list]\n\n",
            &["bbcode::space-dropped"],
        ),
        (
            "[list]\n\n\n[*]a\n[/list]",
            "[list]\n[*]a\n[/list]\n\n",
            &["bbcode::blank-lines-dropped"],
        ),
    ] {
        assert_eq!(normalized(input), expected, "{input}");
        assert_eq!(codes(input), expected_codes, "{input}");
    }
}

#[test]
fn verbatim_content_with_its_own_end_tag_gets_an_alias() {
    let doc = |inline| bbcode_fmt::BbcodeDoc {
        blocks: vec![Block::Paragraph {
            inlines: vec![inline],
            span: Default::default(),
        }],
        span: Default::default(),
    };
    let code = Inline::Code {
        tag: Tag::default(),
        content: "[/icode]".to_owned(),
        span: Default::default(),
    };
    assert_eq!(emit(&doc(code)), "[inlinecode][/icode][/inlinecode]\n\n");
    let image = Inline::Image {
        tag: Tag::default(),
        url: Some("a[/img]b".to_owned()),
        span: Default::default(),
    };
    assert_eq!(emit(&doc(image)), "[img src=\"a[/img]b\"][/img]\n\n");
}

#[test]
fn spans_cover_the_whole_construct() {
    let input = "x [b]é[/b]\n\n[list][*]y[/list]";
    let (doc, _) = parse(input);
    let Block::Paragraph { inlines, span } = &doc.blocks[0] else {
        panic!("{doc:?}");
    };
    assert_eq!(&input[span.start..span.end], "x [b]é[/b]");
    let Inline::Bold { span, .. } = &inlines[1] else {
        panic!("{inlines:?}");
    };
    assert_eq!(&input[span.start..span.end], "[b]é[/b]");
    let Block::List { items, span, .. } = &doc.blocks[1] else {
        panic!("{doc:?}");
    };
    assert_eq!(&input[span.start..span.end], "[list][*]y[/list]");
    assert_eq!(&input[items[0].span.start..items[0].span.end], "[*]y");
}

#[test]
fn diagnostics_of_unclosed_tags_point_at_the_start_tag() {
    let input = "a [quote=x]b [i]c";
    let spans: Vec<_> = parse(input).1.into_iter().map(|d| d.span).collect();
    let texts: Vec<_> = spans.iter().map(|s| &input[s.start..s.end]).collect();
    assert_eq!(texts, ["[quote=x]", "[i]"]);
}

#[test]
fn formatting_carried_into_paragraphs_is_limited() {
    let tags: String = (0..25).map(|n| format!("[color=c{n}]a")).collect();
    let input = format!("{tags}\n\nb");
    let output = normalized(&input);
    let (_, second) = output.trim_end().split_once("\n\n").unwrap();
    assert_eq!(second.matches("[color=").count(), 20);
    assert!(codes(&input).contains(&"bbcode::format-ended"));
}

/// The end tag that `emit` adds must not complete the unfinished tag.
#[test]
fn unfinished_tags_stay_text() {
    for tag in [
        "[color=red",
        "[color=\"red",
        "[quote a",
        "[quote=\"a\" b",
        "[img width=1",
        "[/i",
        "[img]a",
        "[youtube]a",
    ] {
        for (start, end) in [
            ("[b]", "[/b]"),
            ("[url=x]", "[/url]"),
            ("[email=x]", "[/email]"),
            ("[h1]", "[/h1]"),
        ] {
            let input = format!("{start}{tag}");
            assert_eq!(normalized(&input), format!("{input}{end}\n\n"));
            assert_eq!(normalized(&normalized(&input)), normalized(&input));
        }
    }
}

/// Every sequence of up to four of these fragments.
#[test]
fn round_trip_and_writer_agree_on_short_inputs() {
    const FRAGMENTS: [&str; 26] = [
        "a", "\n", " ", "[b]", "[/b]", "[i]", "[/i]", "[quote]", "[/quote]", "[list]", "[*]",
        "[/list]", "[table]", "[td]", "[/td]", "[h1]", "[/h1]", "[hr]", "[url]", "[/url]",
        "[code]", "[url=x]", "[b=\"", "\" ]", "\n\n\n", "[img",
    ];
    for n in 0..FRAGMENTS.len().pow(4) {
        let mut input = String::new();
        let mut rest = n;
        for _ in 0..4 {
            input.push_str(FRAGMENTS[rest % FRAGMENTS.len()]);
            rest /= FRAGMENTS.len();
        }
        let (doc, _) = parse(&input);
        let output = emit(&doc);
        assert_eq!(
            parse(&output).0.strip_spans(),
            doc.strip_spans(),
            "{input:?} -> {output:?}"
        );
        let mut writer = Writer::new(Vec::new());
        events(&input).for_each(|event| writer.write_event(event));
        assert_eq!(writer.finish(), output.as_bytes(), "{input:?}");
    }
}

#[test]
fn deep_and_repeated_input() {
    for tag in [
        "[b]",
        "[b=x]",
        "[quote]",
        "[list]",
        "[*]",
        "[table]",
        "[td]",
        "[/s]",
        "[table][/td]",
        "[img]",
        "[b=",
        "[b x=",
        "[quote=\"",
        "[quote=\"'",
        "[url]",
        "[url][img]",
        "[b]\n\n",
        "[quote][b]a[/quote]",
        "[color=red]a[color=blue]b\n\n",
        "\n",
        " \n",
    ] {
        let input = tag.repeat(20_000);
        let (doc, _) = parse(&input);
        let output = emit(&doc);
        assert_eq!(emit(&parse(&output).0), output, "{tag}");
    }
}

#[test]
fn events_are_produced_lazily() {
    let input = "[quote]a\n".repeat(3);
    let mut events = events(&input);
    assert!(matches!(events.next(), Some(Event::StartBlockquote { .. })));
    assert_eq!(events.next(), Some(Event::StartParagraph));
}
