#![no_main]

use arbitrary::{Result, Unstructured};
use html_fmt::{Emit, HtmlDoc, Node, Parse, Span};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(doc) = TreeMaker(Unstructured::new(data)).document() {
        let emitted = doc.emit();
        let (parsed, _) = HtmlDoc::parse(&emitted);
        let source = String::from_utf8_lossy(&emitted);
        assert_eq!(
            parsed.strip_spans(),
            doc,
            "emit() and parse() differ: {source}"
        );
    }

    if let Ok(s) = std::str::from_utf8(data) {
        // Parse the input
        if let Ok(result1) = html_fmt::rescribe::parse(s) {
            let doc1 = result1.value;

            // Emit back to HTML
            if let Ok(emitted) = html_fmt::rescribe::emit(&doc1) {
                let html = String::from_utf8_lossy(&emitted.value);

                // Parse again - should succeed if emit succeeded
                if let Ok(result2) = html_fmt::rescribe::parse(&html) {
                    let doc2 = result2.value;

                    // Text content should be preserved
                    let text1 = extract_text(&doc1.content);
                    let text2 = extract_text(&doc2.content);

                    // Normalize whitespace for comparison
                    let norm1: String = text1.split_whitespace().collect::<Vec<_>>().join(" ");
                    let norm2: String = text2.split_whitespace().collect::<Vec<_>>().join(" ");

                    assert_eq!(norm1, norm2, "Text content changed through roundtrip");
                }
            }
        }
    }
});

/// Builds trees that HTML can express: `parse(emit(tree))` gives such a tree
/// back. The test `trees_survive_emit_and_parse` in html-fmt has the same
/// rules.
struct TreeMaker<'a>(Unstructured<'a>);

impl TreeMaker<'_> {
    fn below(&mut self, n: usize) -> Result<usize> {
        self.0.int_in_range(0..=n - 1)
    }

    /// Any characters but NUL, which HTML cannot express.
    fn string(&mut self) -> Result<String> {
        let mut text = String::new();
        for _ in 0..=self.below(8)? {
            match self.0.arbitrary::<char>()? {
                '\0' => text.push('&'),
                c => text.push(c),
            }
        }
        Ok(text)
    }

    fn text(&mut self) -> Result<Node> {
        Ok(text_node(self.string()?))
    }

    /// For elements in which neither tags nor references are recognized, so
    /// that there is no way to write `<` or CR safely.
    fn raw_text(&mut self) -> Result<Node> {
        Ok(text_node(self.string()?.replace(['<', '\r'], "&lt;")))
    }

    /// Comments have no escapes for `--` or CR.
    fn comment(&mut self) -> Result<Node> {
        let content = self.string()?.replace(['-', '>', '\r'], "&");
        Ok(Node::Comment {
            content,
            span: Span::NONE,
        })
    }

    fn element(&mut self, tag: &str, children: Vec<Node>) -> Result<Node> {
        let mut attrs = Vec::new();
        for name in ["id", "class", "data-x"] {
            if self.0.ratio(1, 6)? {
                attrs.push((name.to_string(), self.string()?));
            }
        }
        Ok(Node::Element {
            tag: tag.to_string(),
            attrs,
            children,
            self_closing: html_fmt::is_void_element(tag),
            span: Span::NONE,
        })
    }

    fn inlines(&mut self, depth: usize, in_link: bool) -> Result<Vec<Node>> {
        let mut nodes = Vec::new();
        for _ in 0..self.below(4)? {
            let after_text = matches!(nodes.last(), Some(Node::Text { .. }));
            let node = match self.below(if depth == 0 { 4 } else { 8 })? {
                0 | 1 if after_text => continue,
                0 | 1 => self.text()?,
                2 => self.comment()?,
                3 => {
                    let tag = self.0.choose(&["br", "img", "wbr", "input"])?;
                    self.element(tag, vec![])?
                }
                4 if !in_link => {
                    let children = self.inlines(depth - 1, true)?;
                    self.element("a", children)?
                }
                5 => {
                    let leaf = vec![self.text()?];
                    let leaf = vec![self.element("mi", leaf)?];
                    self.element("math", leaf)?
                }
                6 => {
                    let leaf = vec![self.text()?];
                    let leaf = vec![self.element("g", leaf)?];
                    self.element("svg", leaf)?
                }
                _ => {
                    let tags = ["b", "i", "code", "span", "sub", "q", "bdo", "ins"];
                    let tag = self.0.choose(&tags)?;
                    let children = self.inlines(depth - 1, in_link)?;
                    self.element(tag, children)?
                }
            };
            nodes.push(node);
        }
        Ok(nodes)
    }

    fn blocks(&mut self, depth: usize) -> Result<Vec<Node>> {
        let mut nodes = Vec::new();
        for _ in 0..self.below(4)? {
            let node = match self.below(if depth == 0 { 4 } else { 8 })? {
                0 => {
                    let tag = self.0.choose(&["p", "h1", "h2", "pre"])?;
                    let children = self.inlines(2, false)?;
                    self.element(tag, children)?
                }
                1 => self.comment()?,
                2 => {
                    let text = vec![self.text()?];
                    self.element("textarea", text)?
                }
                3 => {
                    let tag = self.0.choose(&["script", "style", "iframe"])?;
                    let text = vec![self.raw_text()?];
                    self.element(tag, text)?
                }
                4 => self.items("ul", &["li"], depth - 1)?,
                5 => self.items("dl", &["dt", "dd"], depth - 1)?,
                6 => {
                    let row = self.items("tr", &["td", "th"], depth - 1)?;
                    let body = self.element("tbody", vec![row])?;
                    self.element("table", vec![body])?
                }
                _ => {
                    let tags = ["div", "section", "blockquote", "template", "details"];
                    let tag = self.0.choose(&tags)?;
                    let children = self.flow(depth - 1)?;
                    self.element(tag, children)?
                }
            };
            nodes.push(node);
        }
        Ok(nodes)
    }

    fn flow(&mut self, depth: usize) -> Result<Vec<Node>> {
        if self.0.arbitrary()? {
            self.inlines(2, false)
        } else {
            self.blocks(depth)
        }
    }

    fn items(&mut self, tag: &str, items: &[&str], depth: usize) -> Result<Node> {
        let mut children = Vec::new();
        for _ in 0..=self.below(3)? {
            let content = self.flow(depth)?;
            let item = self.0.choose(items)?;
            children.push(self.element(item, content)?);
        }
        self.element(tag, children)
    }

    fn document(mut self) -> Result<HtmlDoc> {
        let title = vec![self.text()?];
        let title = vec![self.element("title", title)?];
        let head = self.element("head", title)?;
        let content = self.flow(3)?;
        let body = self.element("body", content)?;
        let html = self.element("html", vec![head, body])?;
        let doctype = Node::Doctype {
            name: "html".into(),
            public_id: self.0.choose(&["", "a'b"])?.to_string(),
            system_id: self.0.choose(&["", "c\"d"])?.to_string(),
            span: Span::NONE,
        };
        Ok(HtmlDoc {
            nodes: vec![doctype, self.comment()?, html],
        })
    }
}

fn text_node(content: String) -> Node {
    Node::Text {
        content,
        span: Span::NONE,
    }
}

fn extract_text(node: &rescribe_std::Node) -> String {
    use rescribe_std::{node, prop};

    let mut text = String::new();

    if node.kind.as_str() == node::TEXT {
        if let Some(content) = node.props.get_str(prop::CONTENT) {
            text.push_str(content);
        }
    }

    for child in &node.children {
        text.push_str(&extract_text(child));
    }

    text
}
