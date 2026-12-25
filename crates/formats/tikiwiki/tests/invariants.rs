//! Properties that hold for any input, checked on samples that cover every
//! construct and the ways they go wrong.

use tikiwiki::{
    Emit, Event, OwnedEvent, Parse, StreamingParser, TikiwikiDoc, Writer, tikiwiki_events,
};

const SAMPLES: &[&str] = &[
    "",
    "\n \n",
    "one\ntwo  \n  three\r\nfour",
    "! a\n!!+ b\n!!!-#) c\n!!!!!!! d",
    "-=Title=-\n...page...\n----\n--- rest",
    "__b__ ''i'' ===u=== --s-- ::c:: ^box^ -+code+- ~~red,blue:color~~",
    "__a ''b__ c'' -- d -- e--f -->x",
    "__a\nb__ ^c\nd^ ~~red:e\nf~~",
    "{SUP()}a\nb{SUP}{SUB()}c{SUB} {SUP(x=1)}d{SUP}",
    "* a\n** b\n**# c\n## d\n+ e\n* f\n\n*** g\n# h",
    "*+ a\n+ --b--\n++ c\n*****\n******************",
    ";a:b\n;c\n;[http://x|y]:~np~:~/np~\n;d://e\n;~np~a:b\nc~/np~:d",
    "||a|b\nc||",
    "||a|b||c||\n||d||\n||e|f\n||g||",
    "||a|b\n\nc",
    "||a||b\n\nc",
    "|| | ||\n||||\n|||a||",
    "||[u|l]|((p|q))|~np~|\n|~/np~||",
    "{CODE(colors=\"php\")}\n a\n\n{CODE}rest",
    "{CODE()}\nunclosed",
    "{QUOTE(replyto=\"me\")}\na\n{DIV(class=\"x\")}\n* b\n{DIV}\n{QUOTE}\nc",
    "{DIV()}a {QUOTE()}b{DIV} c{QUOTE}",
    "{DIV()}\n;a{DIV}:b",
    "~pp~a\n__b__~/pp~ c ~pre~d~/pre~ ~tc~e~/tc~~hc~f~/hc~",
    "~np~a~/np~ b ~np~__c__",
    "~95~~hs~~169~&amp;&#65;&x; ~126~np~a~/np~ ~~95~x",
    "[http://a] [b|c|d] [e] [[f] [[[g] [h|] [i",
    "((a)) ((b|c)) ((d|#e|f)) (g(h)) ((i (j(k)) (l(m",
    "{img src=\"a.png\" alt=\"b\" width=\"3\"} {img bad} {toc maxdepth=2} {TOC(a=\"}\") /}",
    "{FOOTNOTE()}a {b} __c__{FOOTNOTE} {X()}unclosed",
    "a%%%b %%%% \"quoted\" {braces} | pipes || é\u{a0}\u{2014}",
    "{FADE()}a {FADE()}b{FADE} c{FADE} {SUP()}d{SUP()}e{SUP}f{SUP}",
    "{A()}~np~{A}~/np~ x{A} {A()}{B()}{A}{B}{A}",
    "{CODE(colors=\"php\"\n caption=\"x\")}\n__init__\n{CODE}\n{img src=\"a.png\"\n width=\"3\"}",
    "a\n{DIV(class=\"x\"\nid=\"y\")}b{DIV}\n{DIV(\n* c} {CODE(\nd})",
    "{CODE()}\n{CODE()}a{CODE}\n{CODE}\n{CODE()}~np~{CODE}~/np~{CODE}",
    "{QUOTE()}\n{DIV()}\na\n{QUOTE}\nb",
    "{DIV()}a {X()} b{DIV} c\n\n{DIV()}d{DIV}",
    "-={X()}a=-\n;b{Y()}:c\n-=~np~d=-\n{X}~/np~e=-",
    "text ||a|b\n\nc|d|| more ||e|| ||f",
    "||a\\|b|c\\\\|d|[e\\|f]\\||| g||\n\\||h||",
    "* a ||b||\n! c ||d||\n* e",
    "* a\n\n* b\n\n** c\n\n+ d\n\n# e\n\n~np~~/np~\n\n# f\n\n+g",
    "a-+b+-c -+d+- {MONO()}e{MONO}f{MONO()}__g__{MONO} __-+h+-__",
    "|| -+a+-|-+b+-|{MONO()}c{MONO}||",
    "~~red:a ~~blue:b~~ c~~ ~~red:d~~ e: f ~~green:g~~ h: ~~",
    "~~red:a ~~blue:b~~ c&#58;d ::e:: ~~x",
    "{img(src=\"a.png\")} {A_B()}x{A_B} {1} {2x} {toc(a)}",
    "[a|b~93~] [a|b~124~] [a|[[b~93~] [a|~np~]~/np~c] ((a|b~41~))",
    "a\\ ||b\\ | c|| -+x~124~~124~y+-",
];

fn sources() -> Vec<String> {
    let mut sources: Vec<String> = SAMPLES.iter().map(|s| s.to_string()).collect();
    sources.push(SAMPLES.join("\n\n"));
    // Escaping has to cope with every pair of markup characters.
    let special = "_'=-:^~{}[]()%&|!*#;+/ .\\";
    for a in special.chars() {
        for b in special.chars() {
            sources.push(format!("{a}{b}{a}x{b}{a}"));
            sources.push(format!("||{a}{b}|x{a}||\n* {b}{a}{b}\n;{a}x:{b}{a}"));
        }
    }
    sources
}

fn stream(input: &[u8], chunk: usize) -> Vec<OwnedEvent> {
    let mut events = Vec::new();
    let mut parser = StreamingParser::new(|e| events.push(e));
    for chunk in input.chunks(chunk) {
        parser.feed(chunk);
    }
    parser.finish();
    events
}

#[test]
fn emitted_markup_reads_back_the_same() {
    for source in sources() {
        let doc = tikiwiki::parse(&source).0.strip_spans();
        let emitted = String::from_utf8(doc.emit()).unwrap();
        let again = tikiwiki::parse(&emitted).0.strip_spans();
        assert_eq!(again, doc, "source {source:?}, emitted {emitted:?}");
    }
}

#[test]
fn readers_and_writers_agree() {
    for source in sources() {
        let events: Vec<_> = tikiwiki_events(&source).map(|e| e.into_owned()).collect();
        for chunk in [1, 3, 64] {
            assert_eq!(stream(source.as_bytes(), chunk), events, "{source:?}");
        }
        let mut writer = Writer::new(Vec::new());
        for event in events {
            writer.write_event(event);
        }
        let emitted = tikiwiki::parse(&source).0.emit();
        assert_eq!(writer.finish(), emitted, "{source:?}");
    }
}

#[test]
fn spans_are_ranges_of_the_input() {
    for source in sources() {
        let mut doc = tikiwiki::parse(&source).0;
        if source.is_empty() {
            continue;
        }
        doc.map_spans(&mut |s| {
            assert!(s.start < s.end, "{s:?} in {source:?}");
            assert!(source.get(s.start..s.end).is_some(), "{s:?} in {source:?}");
            s
        });
    }
}

#[test]
fn invalid_utf8() {
    let input = b"a\xff\xe2\x82 __b__\xe2";
    let (doc, diagnostics) = TikiwikiDoc::parse(input);
    assert_eq!(doc.span.end, input.len());
    assert_eq!(diagnostics[0].code, "tikiwiki::invalid-utf8");
    let lossy = String::from_utf8_lossy(input);
    let events: Vec<_> = tikiwiki_events(&lossy).map(|e| e.into_owned()).collect();
    assert_eq!(stream(input, 1), events);
}

#[test]
fn hostile_input_is_not_slow() {
    for unit in [
        "[",
        "((",
        "(a(",
        "__",
        "''__",
        "~~",
        "~~a:",
        "~np~",
        "{",
        "{A(",
        "{SUP()}",
        "{X()}",
        "{QUOTE()}",
        "{DIV()}{DIV} ",
        "||",
        "||a",
        "||a\n",
        "|",
        "* a\n** b\n",
        ";a",
        "-+",
        "--a",
        "^",
        "%%%",
        "&",
        "\"{A(\"",
        "\n",
        "[a|",
        "((a|",
        "{A(\n",
        "{a \n",
        "{DIV(\n",
        "{DIV(\n}",
        ";{X(\n",
        ";a{X()}:b\n",
        "-={X()}=-\n",
        "-=~np~=-\n{A()}\n",
        "{DIV()}||{DIV}",
        "{DIV()}\n||{X(\"\n{DIV}",
        "||{X(",
        "||a||b",
        "||a\n\n",
        "~~a:b",
        "~~a:b~~",
        "{MONO()}",
        "{MONO()}a{MONO}",
        "~np~a\n\n~pp~b\n\n",
        "\\||",
    ] {
        let source = unit.repeat(100_000 / unit.len());
        let (doc, _) = tikiwiki::parse(&source);
        doc.emit();
    }
}

#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    for (open, close) in [
        ("{SUP()}", "{SUP}"),
        ("{MONO()}", "{MONO}"),
        ("{DIV()}", "{DIV}"),
        ("{X()}", "{X}"),
        ("~~a:", "~~"),
    ] {
        let source = format!("{}x{}", open.repeat(10_000), close.repeat(10_000));
        let doc = tikiwiki::parse(&source).0.strip_spans();
        assert_eq!(TikiwikiDoc::parse(&doc.emit()).0.strip_spans(), doc);
    }
}

fn plugins(source: &str) -> Vec<(String, Option<String>)> {
    tikiwiki_events(source)
        .filter_map(|event| match event {
            Event::Plugin { name, body, .. } => {
                Some((name.into_owned(), body.map(|b| b.into_owned())))
            }
            _ => None,
        })
        .collect()
}

fn plugin(name: &str, body: &str) -> (String, Option<String>) {
    (name.to_string(), Some(body.to_string()))
}

#[test]
fn a_plugin_ends_at_the_matching_closer() {
    let source = "{FADE()}a {FADE()}b{FADE} c{FADE} d";
    assert_eq!(plugins(source), [plugin("FADE", "a {FADE()}b{FADE} c")]);
    // Hidden by ~np~.
    let source = "{FADE()}~np~{FADE}~/np~ x{FADE}";
    assert_eq!(plugins(source), [plugin("FADE", "~np~{FADE}~/np~ x")]);
    // B is never closed, so A can't be; what follows B can.
    let source = "{A()}{B()}{C()}x{C}{A}";
    assert_eq!(plugins(source), [plugin("C", "x")]);
}

#[test]
fn any_number_of_openers_can_be_unclosed() {
    let mut source: String = ('A'..='Z').map(|c| format!("{{{c}()}} ")).collect();
    source.push_str("~np~__x__~/np~ {FADE(label=\"y\")}b{FADE}");
    let (_, diagnostics) = tikiwiki::parse(&source);
    assert_eq!(diagnostics.len(), 26);
    assert!(
        diagnostics
            .iter()
            .all(|d| d.code == "tikiwiki::missing-closer")
    );
    assert_eq!(plugins(&source), [plugin("FADE", "b")]);
    let nowiki = Event::Nowiki("__x__".into());
    assert!(tikiwiki_events(&source).any(|e| e == nowiki));
}

#[test]
fn list_after_list_stays_a_list_of_its_own() {
    let list = |text: &str, ordered| {
        vec![
            OwnedEvent::StartList { ordered },
            OwnedEvent::StartListItem {
                implicit: false,
                fold: None,
            },
            OwnedEvent::Text(text.to_string().into()),
            OwnedEvent::EndListItem,
            OwnedEvent::EndList,
        ]
    };
    let paragraph = vec![
        OwnedEvent::StartParagraph,
        OwnedEvent::Text("+c".into()),
        OwnedEvent::EndParagraph,
    ];
    let events = [
        list("a", false),
        list("b", false),
        list("c", true),
        paragraph,
    ]
    .concat();
    let mut writer = Writer::new(Vec::new());
    for event in events.clone() {
        writer.write_event(event);
    }
    let markup = String::from_utf8(writer.finish()).unwrap();
    let read: Vec<_> = tikiwiki_events(&markup).collect();
    assert_eq!(read, events, "{markup:?}");
}

#[test]
fn containers_are_delivered_before_they_are_closed() {
    let mut events = Vec::new();
    let mut parser = StreamingParser::new(|e| events.push(e));
    parser.feed(b"{DIV()}\na\n\nb");
    drop(parser);
    assert!(events.contains(&OwnedEvent::EndParagraph), "{events:?}");
}
