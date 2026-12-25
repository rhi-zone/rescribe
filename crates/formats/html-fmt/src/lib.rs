//! HTML5 parser, AST, and emitter.
//!
//! Tokenizing and tree construction follow the WHATWG HTML standard and are
//! done by html5ever; the tree, events, source ranges and output are this
//! crate's. The input is taken as UTF-8. A document is always completed as
//! the standard says, so a fragment such as `<p>x</p>` gets `html`, `head`
//! and `body` elements around it.
//!
//! # API layers
//!
//! `HtmlDoc` implements the five shared `rescribe-format-api` traits:
//!
//! ```
//! use html_fmt::{BatchParser, Emit, Events, HtmlDoc, Parse, StreamingWrite};
//!
//! let input = b"<p>Hello</p>";
//! let (doc, _diagnostics) = HtmlDoc::parse(input);
//!
//! // The same tree from chunks
//! let mut p = BatchParser::new();
//! p.feed(b"<p>Hel");
//! p.feed(b"lo</p>");
//! assert_eq!(p.finish().0, doc);
//!
//! // Without a tree: events in, bytes out
//! let mut w = HtmlDoc::writer(Vec::new());
//! for event in HtmlDoc::events(input) {
//!     w.write_event(event);
//! }
//! assert_eq!(w.finish(), doc.emit());
//! ```
//!
//! `parse()`, `events()` and `StreamingParser` run the same incremental
//! parser, which reports to a tree or to an event consumer directly. See
//! [`events`] for the event model and memory use, [`writer`] for what the
//! streaming writer holds back.
//!
//! # Diagnostics
//!
//! The standard's error recovery ignores some input, such as a `<td>` outside
//! a table or a tag that the input ends in. Diagnostics with the code
//! `html::dropped` report each start tag, attribute, doctype, text and NUL
//! character that is missing from the tree for that reason. A body that a
//! `<frameset>` replaces is reported as a whole. All other diagnostics have
//! the code `html::parse-error`.
//!
//! # Limitations
//!
//! - html5ever 0.36 drops most tags inside `<select>`, which the present
//!   standard allows. They are reported as dropped.
//! - An end tag such as `</span>` within HTML inside SVG or MathML can close
//!   an element outside of it, where the standard ignores the tag.
//! - Encodings other than UTF-8 are not detected.
//! - Serialized HTML does not always parse to the same tree; the standard
//!   itself notes this. Error recovery can build trees that no markup
//!   produces directly, such as a link inside a link.
pub mod ast;
pub mod batch;
pub mod emit;
pub mod events;
mod ids;
mod markup;
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
mod sink;
mod source;
mod tree;
pub mod writer;

// ── Public re-exports ─────────────────────────────────────────────────────────

pub use ast::{Diagnostic, HtmlDoc, Node, Severity, Span, is_void_element};
pub use batch::{BatchParser, Handler, StreamingParser};
pub use emit::{EmitOptions, emit_fragment, emit_fragment_with_options, emit_with_options};
pub use events::{Event, EventIter, NodeId, OwnedEvent, collect_doc, events_from_doc};
pub use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};
pub use writer::Writer;

// ── Trait implementations ───────────────────────────────────────────────────

impl Parse for HtmlDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

impl Emit for HtmlDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

impl Events for HtmlDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::new(input)
    }
}

impl StreamingParse for HtmlDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

impl StreamingWrite for HtmlDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}

#[cfg(test)]
mod smoke {
    use super::*;

    #[test]
    fn smoke_parse_document() {
        let input = b"<!DOCTYPE html><html><head></head><body><p>Hello</p></body></html>";
        let (doc, diags) = HtmlDoc::parse(input);
        assert!(diags.is_empty(), "diagnostics: {diags:?}");
        assert_eq!(doc.nodes.len(), 2);
    }

    #[test]
    fn smoke_parse_fragment() {
        let input = b"<p>Hello <em>world</em></p>";
        let (doc, _) = HtmlDoc::parse(input);
        // html5ever wraps in html/head/body
        assert!(!doc.nodes.is_empty());
    }

    #[test]
    fn smoke_roundtrip() {
        let input = b"<!DOCTYPE html><html><head></head><body><p>Hello</p></body></html>";
        let (doc1, _) = HtmlDoc::parse(input);
        let emitted = doc1.emit();
        let (doc2, _) = HtmlDoc::parse(&emitted);
        assert_eq!(doc1.strip_spans(), doc2.strip_spans(), "roundtrip mismatch");
    }

    #[test]
    fn smoke_events() {
        let input = b"<p>Hello</p>";
        let evts: Vec<_> = HtmlDoc::events(input).collect();
        assert!(!evts.is_empty());
        // Should contain StartElement for p
        assert!(
            evts.iter()
                .any(|e| matches!(e, Event::StartElement { tag, .. } if tag == "p"))
        );
    }

    #[test]
    fn smoke_batch_parser() {
        let mut p = BatchParser::new();
        p.feed(b"<h1>Hello</h1>");
        p.feed(b"<p>World</p>");
        let (doc, _) = p.finish();
        assert!(!doc.nodes.is_empty());
    }

    #[test]
    fn smoke_streaming_parser() {
        let mut evts = Vec::new();
        let mut p = StreamingParser::new(|ev| evts.push(ev));
        p.feed(b"<h1>Hello</h1>");
        p.feed(b"<p>World</p>");
        p.finish();
        assert!(
            evts.iter()
                .any(|e| matches!(e, Event::StartElement { tag, .. } if tag == "h1"))
        );
        assert!(
            evts.iter()
                .any(|e| matches!(e, Event::StartElement { tag, .. } if tag == "p"))
        );
    }

    #[test]
    fn smoke_writer() {
        use std::borrow::Cow;

        let mut w = Writer::new(Vec::<u8>::new());
        w.write_event(Event::StartElement {
            node: NodeId(1),
            parent: NodeId::DOCUMENT,
            before_sibling: None,
            tag: Cow::Borrowed("p"),
            attrs: vec![],
            self_closing: false,
            span: Span::NONE,
        });
        w.write_event(Event::Text {
            node: NodeId(2),
            parent: NodeId(1),
            before_sibling: None,
            content: Cow::Borrowed("Hello"),
            span: Span::NONE,
        });
        w.write_event(Event::EndElement {
            node: NodeId(1),
            tag: Cow::Borrowed("p"),
            span: Span::NONE,
        });
        let bytes = w.finish();
        assert_eq!(String::from_utf8(bytes).unwrap(), "<p>Hello</p>");
    }

    #[test]
    fn smoke_event_roundtrip() {
        let input = b"<!DOCTYPE html><html><head></head><body><p>Hello</p></body></html>";
        let (doc1, _) = HtmlDoc::parse(input);
        let evts = events::events_from_doc(&doc1);
        let doc2 = events::collect_doc(evts);
        assert_eq!(
            doc1.strip_spans(),
            doc2.strip_spans(),
            "event roundtrip mismatch"
        );
    }

    #[test]
    fn smoke_events_incremental_matches_parse() {
        let input = b"<!DOCTYPE html><html><head></head><body><p>Hello</p></body></html>";
        let (doc1, _) = HtmlDoc::parse(input);
        let evts: Vec<_> = HtmlDoc::events(input).collect();
        let doc2 = events::collect_doc(evts);
        assert_eq!(
            doc1.strip_spans(),
            doc2.strip_spans(),
            "incremental events() did not reconstruct the same tree as parse()"
        );
    }

    /// Misplaced table content is reported at its final place, before the
    /// table, without a correction.
    #[test]
    fn foster_parenting_incremental_matches_parse_no_corrections() {
        let input = b"<table><div>foo</div></table>";
        let (doc1, _) = HtmlDoc::parse(input);
        let evts: Vec<_> = HtmlDoc::events(input).collect();
        assert!(
            !evts.iter().any(|e| matches!(
                e,
                Event::NodeReparented { .. }
                    | Event::ChildrenReparented { .. }
                    | Event::NodeDetached { .. }
            )),
            "foster parenting should be absorbed by first-attach positioning, not a \
             correction event: {evts:#?}"
        );
        let doc2 = events::collect_doc(evts);
        assert_eq!(
            doc1.strip_spans(),
            doc2.strip_spans(),
            "foster-parented tree mismatch between parse() and incremental events()"
        );
    }

    /// Only a "special" element such as `<div>` between the formatting
    /// element and its misnested end tag makes the parser move nodes.
    #[test]
    fn adoption_agency_fires_correction_events_and_matches_parse() {
        let input = b"<b>1<div>2</b>3</div>";
        let (doc1, _) = HtmlDoc::parse(input);
        let evts: Vec<_> = HtmlDoc::events(input).collect();
        assert!(
            evts.iter().any(|e| matches!(e, Event::NodeDetached { .. })),
            "expected a NodeDetached correction event: {evts:#?}"
        );
        assert!(
            evts.iter()
                .any(|e| matches!(e, Event::NodeReparented { .. })),
            "expected a NodeReparented correction event: {evts:#?}"
        );
        assert!(
            evts.iter()
                .any(|e| matches!(e, Event::ChildrenReparented { .. })),
            "expected a ChildrenReparented correction event: {evts:#?}"
        );
        let doc2 = events::collect_doc(evts);
        assert_eq!(
            doc1.strip_spans(),
            doc2.strip_spans(),
            "adoption-agency tree mismatch between parse() and incremental events()"
        );
    }

    /// Inputs that reach the ways an element can leave the stack of open
    /// elements, or that have constructs with syntax of their own.
    const TRICKY: &[&str] = &[
        "<table><div>foo</div></table>",
        "<table><b>x<tr><td>y</table>z",
        "<table>a<tr>b<td>c</td>d</tr></table>",
        "<table><form><tr><td><input></table>x",
        "<form><table><td></form>x</table>y",
        "<p>1<b>2<i>3</b>4</i>5</p>",
        "<b>1<div>2</b>3</div>",
        "<b><i><u><s><p>x</b>y</p>z",
        "<b><div><i><p>x</b>y",
        "<a href=a>a<table><a href=b>b</table>x",
        "<p><b><b><b><b>x</p>y",
        "<template><tr><td>x</template><p>y",
        "<head></head> <title>t</title><p>x",
        "<p>x</p><body class=a><html lang=en>y",
        "<div class=a><frameset><frame></frameset>",
        "</body><!--c--> x </html> <!--d-->",
        "<script>a && b < c</script><style>p > q {}</style>",
        "<pre>\n\nx</pre><textarea>\n\ny</textarea>",
        "<svg viewbox=x><title><b>t</b></title><a xlink:href=u /><![CDATA[a<b]]></svg>",
        "<noscript><p>x</p></noscript>",
        "a&amp;b&lt;c&notit;d&#13;e&unknown;f&",
        "\u{feff}<p>a\r\nb\rc\0d</p>",
        "<ul><li>a<li>b</ul><dl><dt>a<dd>b</dl>",
        "<select><option>a<option>b</select>",
        "<p title='a\"b'>x</p><!-- a -- b --></>y",
        "<plaintext></p>x",
        "<math><annotation-xml encoding=text/html><p>x<br><pre>\n\ny</pre></annotation-xml></math>z",
        "<p>x<math><annotation-xml encoding=a><p>y",
        "<ul><li><svg><foreignObject><li>a</ul>",
    ];

    #[test]
    fn html_inside_foreign_elements() {
        for html in [
            "<p>x<math><annotation-xml encoding=\"text/html\"><p>y</p></annotation-xml></math>z</p>",
            "<math><annotation-xml encoding=\"application/XHTML+xml\"><style>a > b</style></annotation-xml></math>",
            "<ul><li><math><annotation-xml encoding=\"text/html\"><ul><li>a</li><li>b</li></ul></annotation-xml></math></li></ul>",
            "<ul><li><svg><foreignObject><li>a</li></foreignObject></svg></li></ul>",
            "<p>x<svg><foreignObject><div><p>y</p></div></foreignObject></svg></p>",
        ] {
            assert_eq!(body_of(&format!("<!DOCTYPE html>{html}")), html);
        }
        assert_eq!(
            body_of(
                "<!DOCTYPE html><math><annotation-xml encoding=\"x\"><p>y</p></annotation-xml></math>"
            ),
            "<math><annotation-xml encoding=\"x\"></annotation-xml></math><p>y</p>"
        );
    }

    #[test]
    fn dropped_input_is_reported() {
        let dropped = |input: &str| {
            let mut from_parse = HtmlDoc::parse(input.as_bytes()).1;
            let mut from_events = Vec::new();
            HtmlDoc::events(input.as_bytes())
                .on_diagnostic(|d| from_events.push(d))
                .for_each(drop);
            assert_eq!(from_parse, from_events, "{input}");
            let streamed = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let sink = streamed.clone();
            let mut parser =
                StreamingParser::new(drop).on_diagnostic(move |d| sink.borrow_mut().push(d));
            parser.feed(input.as_bytes());
            parser.finish();
            assert_eq!(from_parse, streamed.take(), "{input}");
            from_parse.retain(|d| d.code == "html::dropped");
            from_parse
                .iter()
                .map(|d| input[d.span.start..d.span.end].to_owned())
                .collect::<Vec<_>>()
        };
        for (input, expected) in [
            ("<frameset>lost text<frame></frameset>", &["lost text"][..]),
            ("<div><tr><td>x</td></tr></div>", &["<tr>", "<td>"]),
            ("<select><div>a</div></select>", &["<div>"]),
            ("<form a=1>x<form b=2>", &["<form b=2>"]),
            ("<p>x<!DOCTYPE html>", &["<!DOCTYPE html>"]),
            ("<body a=1>x<body a=2 b=3>", &["<body a=2 b=3>"]),
            ("<frameset></frameset>lost", &["lost"]),
            (
                "<p>keep</p><a href=\"u>the rest</a><p>gone</p>",
                &["<a href=\"u>the rest</a><p>gone</p>"],
            ),
            ("<p>x</p", &["</p"]),
            ("<p>a</p x=1>b", &["</p x=1>"]),
            ("<p>a\0b", &["\0"]),
            ("<table>a\0b<tr>", &["\0"]),
            (
                "<div id=a><title>T</title><!--c--><svg></svg><frameset></frameset>",
                &["<div id=a><title>T</title><!--c--><svg></svg>"],
            ),
            ("<body a=1> <frameset></frameset>", &["<frameset>"]),
            ("<p></p><frameset></frameset>", &["<p></p>"]),
            ("<html> <frameset></frameset>", &[]),
            ("<p>x<", &[]),
            ("<p>x&am", &[]),
            ("<p>x\r", &[]),
            ("<svg>a\0<![CDATA[x", &[]),
            ("<textarea>x</texta", &[]),
            ("<!--a", &[]),
            // Nothing is missing from these trees.
            ("<html> <head> <body> <p>a</p> </body> </html> ", &[]),
            ("<table> a <tr> <td> b </table> c", &[]),
            ("<p>1<b>2<i>3</b>4</i>5</p></div>", &[]),
            ("<image src=a><svg><a/></svg><body><body b=1>", &[]),
        ] {
            assert_eq!(dropped(input), expected, "{input}");
        }
        assert_eq!(dropped("<p a=1 a=2>x").len(), 1);
    }

    fn check_nesting(events: &[Event<'_>], input: &str) {
        let mut open = std::collections::HashSet::new();
        for event in events {
            match event {
                Event::StartElement {
                    node,
                    parent,
                    self_closing,
                    ..
                } => {
                    assert!(
                        *parent == NodeId::DOCUMENT || open.contains(parent),
                        "{node:?} put into an ended element: {input}"
                    );
                    if !self_closing {
                        open.insert(*node);
                    }
                }
                Event::Text { parent, .. } => {
                    assert!(open.contains(parent), "text in an ended element: {input}");
                }
                Event::EndElement { node, .. } => {
                    assert!(open.remove(node), "{node:?} ended twice: {input}");
                }
                _ => {}
            }
        }
        assert!(open.is_empty(), "never ended: {open:?} in {input}");
    }

    #[test]
    fn readers_agree() {
        for input in TRICKY {
            let bytes = input.as_bytes();
            let (doc, _) = HtmlDoc::parse(bytes);
            let events: Vec<_> = HtmlDoc::events(bytes).collect();
            if !input.contains("</b>") {
                check_nesting(&events, input);
            }
            assert_eq!(collect_doc(events), doc, "events: {input}");
            let mut streamed = Vec::new();
            let mut parser = StreamingParser::new(|e: OwnedEvent| streamed.push(e));
            for byte in bytes {
                parser.feed(&[*byte]);
            }
            parser.finish();
            assert_eq!(collect_doc(streamed), doc, "bytewise: {input}");
        }
    }

    #[test]
    fn writer_matches_emit() {
        for input in TRICKY {
            if input.contains("<body") {
                continue;
            }
            let mut w = Writer::new(Vec::new());
            for event in HtmlDoc::events(input.as_bytes()) {
                w.write_event(event);
            }
            let written = String::from_utf8(w.finish()).unwrap();
            let emitted = String::from_utf8(HtmlDoc::parse(input.as_bytes()).0.emit()).unwrap();
            assert_eq!(written, emitted, "{input}");
        }
    }

    #[test]
    fn late_body_attributes_survive_the_writer() {
        for input in [
            "<p>x</p>y<body class=a>z",
            "<p>x<body class=a><body id=c>y",
            "<table><tr><td>x<body class=a><html lang=en><body id=c><html dir=ltr>y",
            "x<body class=a><table>y</table>z",
            "<p>x<html lang=en><plaintext>y",
            "<html><html lang=en><head><html dir=ltr></head><html id=a><p>x",
            "<b>x<div>y<body class=a>z</b>w",
            "<svg><foreignObject><p>x<body class=a>y</svg>z",
        ] {
            let mut w = Writer::new(Vec::new());
            for event in HtmlDoc::events(input.as_bytes()) {
                w.write_event(event);
            }
            let (written, _) = HtmlDoc::parse(&w.finish());
            let (doc, _) = HtmlDoc::parse(input.as_bytes());
            assert_eq!(written.strip_spans(), doc.strip_spans(), "{input}");
        }
    }

    /// Builds trees that HTML can express: `parse(emit(tree))` gives such a
    /// tree back. `fuzz/fuzz_targets/html_roundtrip.rs` has the same rules.
    struct TreeMaker(u64);

    impl TreeMaker {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 32) as usize % n
        }

        fn string(&mut self, parts: &[&str]) -> String {
            let count = 1 + self.below(4);
            (0..count).map(|_| parts[self.below(parts.len())]).collect()
        }

        fn text(&mut self) -> Node {
            let parts = [
                "a", " ", "\n", "\r", "<b>", "&amp;", "&", "é", "\"", "</p>", "]]>", "<!--",
            ];
            text_node(self.string(&parts))
        }

        /// Text where neither tags nor references are recognized.
        fn raw_text(&mut self) -> Node {
            text_node(self.string(&["a", " ", "\n", "&lt;", "&", ">", "\""]))
        }

        fn comment(&mut self) -> Node {
            Node::Comment {
                content: self.string(&["a", " ", "\n", "&amp;", "<p>", "- ", "!"]),
                span: Span::NONE,
            }
        }

        fn element(&mut self, tag: &str, children: Vec<Node>) -> Node {
            let mut attrs = Vec::new();
            for name in ["id", "class", "data-x"] {
                if self.below(6) == 0 {
                    let value = self.string(&["a", " ", "\n", "\r", "\"", "'", "&lt;", "<", ">"]);
                    attrs.push((name.to_string(), value));
                }
            }
            Node::Element {
                tag: tag.to_string(),
                attrs,
                children,
                self_closing: is_void_element(tag),
                span: Span::NONE,
            }
        }

        fn inlines(&mut self, depth: usize, in_link: bool) -> Vec<Node> {
            let mut nodes = Vec::new();
            for _ in 0..self.below(4) {
                let after_text = matches!(nodes.last(), Some(Node::Text { .. }));
                let node = match self.below(if depth == 0 { 4 } else { 8 }) {
                    0 | 1 if after_text => continue,
                    0 | 1 => self.text(),
                    2 => self.comment(),
                    3 => {
                        let tag = ["br", "img", "wbr", "input"][self.below(4)];
                        self.element(tag, vec![])
                    }
                    4 if !in_link => {
                        let children = self.inlines(depth - 1, true);
                        self.element("a", children)
                    }
                    5 => {
                        let leaf = vec![self.text()];
                        let leaf = vec![self.element("mi", leaf)];
                        self.element("math", leaf)
                    }
                    6 => {
                        let leaf = vec![self.text()];
                        let leaf = vec![self.element("g", leaf)];
                        self.element("svg", leaf)
                    }
                    _ => {
                        let tags = ["b", "i", "code", "span", "sub", "q", "bdo", "ins"];
                        let tag = tags[self.below(tags.len())];
                        let children = self.inlines(depth - 1, in_link);
                        self.element(tag, children)
                    }
                };
                nodes.push(node);
            }
            nodes
        }

        fn blocks(&mut self, depth: usize) -> Vec<Node> {
            let mut nodes = Vec::new();
            for _ in 0..self.below(4) {
                let node = match self.below(if depth == 0 { 4 } else { 8 }) {
                    0 => {
                        let tag = ["p", "h1", "h2", "pre"][self.below(4)];
                        let children = self.inlines(2, false);
                        self.element(tag, children)
                    }
                    1 => self.comment(),
                    2 => {
                        let text = vec![self.text()];
                        self.element("textarea", text)
                    }
                    3 => {
                        let tag = ["script", "style", "iframe"][self.below(3)];
                        let text = vec![self.raw_text()];
                        self.element(tag, text)
                    }
                    4 => self.items("ul", &["li"], depth - 1),
                    5 => self.items("dl", &["dt", "dd"], depth - 1),
                    6 => {
                        let row = self.items("tr", &["td", "th"], depth - 1);
                        let body = self.element("tbody", vec![row]);
                        self.element("table", vec![body])
                    }
                    _ => {
                        let tags = ["div", "section", "blockquote", "template", "details"];
                        let tag = tags[self.below(tags.len())];
                        let children = self.flow(depth - 1);
                        self.element(tag, children)
                    }
                };
                nodes.push(node);
            }
            nodes
        }

        fn flow(&mut self, depth: usize) -> Vec<Node> {
            if self.below(2) == 0 {
                self.inlines(2, false)
            } else {
                self.blocks(depth)
            }
        }

        fn items(&mut self, tag: &str, items: &[&str], depth: usize) -> Node {
            let children = (0..1 + self.below(3))
                .map(|_| {
                    let children = self.flow(depth);
                    let item = items[self.below(items.len())];
                    self.element(item, children)
                })
                .collect();
            self.element(tag, children)
        }

        fn document(&mut self) -> HtmlDoc {
            let title = vec![self.text()];
            let title = vec![self.element("title", title)];
            let head = self.element("head", title);
            let content = self.flow(3);
            let body = self.element("body", content);
            let html = self.element("html", vec![head, body]);
            let doctype = Node::Doctype {
                name: "html".into(),
                public_id: ["", "a'b"][self.below(2)].into(),
                system_id: ["", "c\"d"][self.below(2)].into(),
                span: Span::NONE,
            };
            HtmlDoc {
                nodes: vec![doctype, self.comment(), html],
            }
        }
    }

    fn text_node(content: String) -> Node {
        Node::Text {
            content,
            span: Span::NONE,
        }
    }

    #[test]
    fn trees_survive_emit_and_parse() {
        let mut make = TreeMaker(0x9e37_79b9_7f4a_7c15);
        for _ in 0..3000 {
            let doc = make.document();
            let emitted = doc.emit();
            let (parsed, diagnostics) = HtmlDoc::parse(&emitted);
            let source = String::from_utf8_lossy(&emitted);
            assert_eq!(parsed.strip_spans(), doc, "{source}");
            assert!(
                diagnostics.iter().all(|d| d.code != "html::dropped"),
                "{diagnostics:?} in {source}"
            );
            let mut writer = Writer::new(Vec::new());
            for event in events_from_doc(&doc) {
                writer.write_event(event);
            }
            assert_eq!(String::from_utf8_lossy(&writer.finish()), source);
        }
    }

    fn find<'a>(nodes: &'a [Node], tag: &str) -> Option<&'a Node> {
        nodes.iter().find_map(|n| {
            if n.tag() == Some(tag) {
                Some(n)
            } else {
                find(n.children()?, tag)
            }
        })
    }

    #[test]
    fn spans_cover_the_source() {
        let source = |input: &str, tag: &str| {
            let (doc, _) = HtmlDoc::parse(input.as_bytes());
            let Some(Node::Element { span, .. }) = find(&doc.nodes, tag) else {
                panic!("no <{tag}> in {input}");
            };
            input[span.start..span.end].to_owned()
        };
        assert_eq!(source("a<p>x<br>y</p>z", "p"), "<p>x<br>y</p>");
        assert_eq!(source("a<p>x<br>y</p>z", "br"), "<br>");
        assert_eq!(source("<ul><li>a<li>b</ul>", "li"), "<li>a");
        assert_eq!(source("<ul><li>a<li>b</ul>c", "ul"), "<ul><li>a<li>b</ul>");
        assert_eq!(source("&amp;<i>\r\nx</i>\r\n", "i"), "<i>\r\nx</i>");
        assert_eq!(source("\u{feff}é<i>x</i>", "i"), "<i>x</i>");
        assert_eq!(source("<svg><![CDATA[x]]><a/></svg>", "a"), "<a/>");
        assert_eq!(source("<table>x<tr><td>y</table>", "tr"), "<tr><td>y");
    }

    /// The content of the body after a round trip through the parser.
    fn body_of(input: &str) -> String {
        let (doc, _) = HtmlDoc::parse(input.as_bytes());
        let body = find(&doc.nodes, "body").and_then(|b| b.children());
        String::from_utf8(emit_fragment(body.unwrap_or_default())).unwrap()
    }

    #[test]
    fn implied_ends_of_paragraphs_and_items() {
        for (input, expected) in [
            ("<p>a<div>b</div>c", "<p>a</p><div>b</div>c"),
            (
                "<div><div><p>a<span>b<div>c",
                "<div><div><p>a<span>b</span></p><div>c</div></div></div>",
            ),
            (
                "<p>a<button><div>b",
                "<p>a<button><div>b</div></button></p>",
            ),
            (
                "<ul><li>a<ul><li>b<li>c</ul><li>d</ul>",
                "<ul><li>a<ul><li>b</li><li>c</li></ul></li><li>d</li></ul>",
            ),
            (
                "<dl><dt>a<div><span>b<dd>c</dl>",
                "<dl><dt>a<div><span>b</span></div></dt><dd>c</dd></dl>",
            ),
            (
                "<div><li>a<form><div>b</form><li>c",
                "<div><li>a<form><div>b</div></form></li><li>c</li></div>",
            ),
            (
                "<p>a<table><div>b<div>c</table>",
                "<p>a</p><div>b<div>c</div></div><table></table>",
            ),
        ] {
            let input = format!("<!DOCTYPE html>{input}");
            assert_eq!(body_of(&input), expected, "{input}");
        }
    }

    /// Far too slow to finish if the time per tag grows with the depth.
    #[test]
    fn deep_blocks() {
        for unit in ["<div>", "<ul>", "<ul><li>", "<blockquote>", "<dl><dd>"] {
            let input = unit.repeat(50_000);
            let (doc, _) = HtmlDoc::parse(input.as_bytes());
            let starts = HtmlDoc::events(input.as_bytes())
                .filter(|e| matches!(e, Event::StartElement { .. }))
                .count();
            assert_eq!(starts, 3 + 50_000 * unit.matches('<').count());
            assert_eq!(doc.emit().len(), {
                let ends = input.len() + 50_000 * unit.matches('<').count();
                input.len() + ends + 39
            });
        }
    }

    #[test]
    fn deep_nesting() {
        let input = "<span>".repeat(100_000);
        let (doc, _) = HtmlDoc::parse(input.as_bytes());
        assert_eq!(doc.strip_spans(), doc.clone().strip_spans());
        assert_eq!(
            doc.emit().len(),
            input.len() + "</span>".len() * 100_000 + 39
        );
        drop(HtmlDoc::events(input.as_bytes()).nth(1000));
    }

    #[test]
    fn smoke_escape() {
        let input = b"<p>&amp; &lt; &gt;</p>";
        let (doc, _) = HtmlDoc::parse(input);
        let emitted = doc.emit();
        let html = String::from_utf8(emitted).unwrap();
        // The text should contain & < > and be re-escaped in output
        assert!(html.contains("&amp;"));
        assert!(html.contains("&lt;"));
        assert!(html.contains("&gt;"));
    }

    #[test]
    fn smoke_void_elements() {
        let input = b"<p>Hello<br>World</p>";
        let (doc, _) = HtmlDoc::parse(input);
        let emitted = doc.emit();
        let html = String::from_utf8(emitted).unwrap();
        // <br> should not have a closing tag
        assert!(html.contains("<br>"));
        assert!(!html.contains("</br>"));
    }

    #[test]
    fn smoke_attributes() {
        let input = b"<a href=\"https://example.com\" class=\"link\">click</a>";
        let (doc, _) = HtmlDoc::parse(input);
        let emitted = doc.emit();
        let html = String::from_utf8(emitted).unwrap();
        assert!(html.contains("href=\"https://example.com\""));
        assert!(html.contains("class=\"link\""));
    }
}
