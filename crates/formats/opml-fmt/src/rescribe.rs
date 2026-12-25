//! Translation between [`OpmlDoc`](crate::OpmlDoc) and rescribe's `Document`.
//!
//! - `title` and `ownerName` in `<head>` become the `title` and `author`
//!   metadata; the other fields become `opml:` metadata.
//! - An `<outline>` becomes a `paragraph`, or if it has children a `list` whose
//!   item holds the paragraph and a nested `list`. The paragraph's text is
//!   `text`, inside a `link` if the outline points somewhere. The attributes are
//!   also kept as `opml:attr:` properties. When writing, the paragraph's content
//!   takes precedence over them where they disagree.
//! - Other markup inside `<body>` becomes a `raw_block`. Markup elsewhere, and
//!   anything about `<head>` that its metadata doesn't determine, is kept as
//!   XML in metadata.
//!
//! `text` can contain HTML markup, but nothing says whether it does. It is taken
//! for plain text, with a warning if it looks like HTML. Likewise, a `<` in text is
//! written as it is, and other programs may take it for markup.
//!
//! The XML declaration isn't carried over: output is always UTF-8.

const FORMAT: &str = "opml";
const SELF_CLOSING: &str = "opml:self_closing";
const ATTR: &str = "opml:attr:";
/// The attribute names in source order, as a property bag has no order.
const ATTR_ORDER: &str = "opml:attr-order";
/// The start tag as XML, if it refers to entities whose text isn't known.
const RAW_TAG: &str = "opml:tag";
const HEAD_EXTRA: &str = "opml:head_extra:";
const VERSION: &str = "opml:version";

// Metadata holding XML.
const RAW_PROLOG: &str = "opml:prolog";
const RAW_ROOT: &str = "opml:root";
const RAW_HEAD: &str = "opml:head";
const RAW_BEFORE_BODY: &str = "opml:before_body";
const RAW_BODY: &str = "opml:body";
const RAW_AFTER_BODY: &str = "opml:after_body";
const RAW_EPILOG: &str = "opml:epilog";

/// Metadata keys of the fields the specification defines, in its order.
const HEAD_FIELDS: [(&str, &str); 13] = [
    ("title", "title"),
    ("dateCreated", "opml:date_created"),
    ("dateModified", "opml:date_modified"),
    ("ownerName", "author"),
    ("ownerEmail", "opml:owner_email"),
    ("ownerId", "opml:owner_id"),
    ("docs", "opml:docs"),
    ("expansionState", "opml:expansion_state"),
    ("vertScrollState", "opml:vert_scroll_state"),
    ("windowTop", "opml:window_top"),
    ("windowLeft", "opml:window_left"),
    ("windowBottom", "opml:window_bottom"),
    ("windowRight", "opml:window_right"),
];

mod head {
    use super::{HEAD_EXTRA, HEAD_FIELDS};
    use crate::{Element, Head, XmlNode};
    use rescribe_core::Properties;

    pub(super) fn to_metadata(head: &Head, metadata: &mut Properties) {
        for field in head.children.iter().filter_map(XmlNode::as_element) {
            let known = HEAD_FIELDS.iter().find(|(name, _)| *name == field.name);
            let key = match known {
                Some((_, key)) => (*key).to_string(),
                None => format!("{HEAD_EXTRA}{}", field.name),
            };
            if !metadata.contains(&key) {
                metadata.set(key, field.text());
            }
        }
    }

    /// `None` if there are no fields.
    pub(super) fn from_metadata(metadata: &Properties) -> Option<Head> {
        let mut head = Head::default();
        for (name, key) in HEAD_FIELDS {
            if let Some(value) = metadata.get_str(key) {
                head = head.with_field(name, value);
            }
        }
        let mut extra: Vec<(&str, &str)> = metadata
            .iter()
            .filter_map(|(key, _)| Some((key.strip_prefix(HEAD_EXTRA)?, metadata.get_str(key)?)))
            .collect();
        extra.sort_unstable();
        for (name, value) in extra {
            head = head.with_field(name, value);
        }
        (!head.children.is_empty()).then_some(head)
    }

    pub(super) fn to_element(head: &Head) -> Element {
        let mut element = Element::new("head");
        element.attrs.clone_from(&head.attrs);
        element.children.clone_from(&head.children);
        element.self_closing = head.self_closing;
        element
    }
}

mod headline {
    use crate::Outline;
    use rescribe_core::Node;
    use rescribe_std::{node, prop};

    /// The attribute that says what the outline displays.
    pub(super) fn text_attr(outline: &Outline) -> &'static str {
        if outline.text().is_none() && outline.title().is_some() {
            "title"
        } else {
            "text"
        }
    }

    /// The attribute that says where the outline points, if it does.
    pub(super) fn target_attr(outline: &Outline) -> Option<&'static str> {
        if outline.xml_url().is_some() {
            Some("xmlUrl")
        } else if outline.html_url().is_some() {
            Some("htmlUrl")
        } else if outline.url().is_some() && is_link(outline) {
            Some("url")
        } else {
            None
        }
    }

    pub(super) fn is_link(outline: &Outline) -> bool {
        outline.is_type("link") || outline.is_type("include")
    }

    /// The content of the paragraph.
    pub(super) fn to_node(outline: &Outline) -> Node {
        let text = outline.attr(text_attr(outline)).unwrap_or_default();
        let text = Node::new(node::TEXT).prop(prop::CONTENT, text);
        match target_attr(outline).and_then(|name| outline.attr(name)) {
            Some(url) => Node::new(node::LINK).prop(prop::URL, url).child(text),
            None => text,
        }
    }
}

#[cfg(feature = "reader-ast")]
mod read {
    use super::*;
    use crate::emit::emit_fragment;
    use crate::parse::parse_str;
    use crate::{
        AttrValue, Body, Diagnostic, Element, Head, Opml, OpmlDoc, OpmlItem, Outline, OutlineItem,
        XmlNode,
    };
    use rescribe_core::{
        ConversionResult, Document, FidelityWarning, Node, ParseError, PropValue, Properties,
        Severity, WarningKind,
    };
    use rescribe_std::{node, prop};

    /// Parse OPML text into a document.
    pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
        Ok(convert(parse_str(input)))
    }

    /// Parse an OPML file, whose XML declaration can name an encoding other than
    /// UTF-8.
    pub fn parse_bytes(input: &[u8]) -> Result<ConversionResult<Document>, ParseError> {
        Ok(convert(crate::parse::parse(input)))
    }

    fn convert((doc, diagnostics): (OpmlDoc, Vec<Diagnostic>)) -> ConversionResult<Document> {
        let mut warnings: Vec<FidelityWarning> = diagnostics
            .into_iter()
            .map(|d| {
                let severity = match d.severity {
                    crate::Severity::Info => Severity::Minor,
                    _ => Severity::Major,
                };
                let message = format!("{} at bytes {}..{}", d.message, d.span.start, d.span.end);
                lost(severity, "opml-syntax", message)
            })
            .collect();
        if doc.xml_decl.is_some_and(|decl| decl.standalone.is_some()) {
            let message = "`standalone` in the XML declaration dropped";
            warnings.push(lost(Severity::Minor, "opml:standalone", message));
        }

        let mut metadata = Properties::new();
        set_raw(&mut metadata, RAW_PROLOG, &doc.prolog);
        set_raw(&mut metadata, RAW_EPILOG, &doc.epilog);
        let children = match &doc.opml {
            Some(opml) => convert_root(opml, &mut metadata, &mut warnings),
            None => Vec::new(),
        };
        let document = Document {
            content: Node::new(node::DOCUMENT).children(children),
            resources: Default::default(),
            metadata,
            source: None,
        };
        ConversionResult::with_warnings(document, warnings)
    }

    fn lost(severity: Severity, feature: &str, message: impl Into<String>) -> FidelityWarning {
        FidelityWarning::new(
            severity,
            WarningKind::FeatureLost(feature.to_string()),
            message,
        )
    }

    fn set_raw(metadata: &mut Properties, key: &str, nodes: &[XmlNode]) {
        if !nodes.is_empty() {
            metadata.set(key, emit_fragment(nodes));
        }
    }

    fn convert_root(
        opml: &Opml,
        metadata: &mut Properties,
        warnings: &mut Vec<FidelityWarning>,
    ) -> Vec<Node> {
        for (name, value) in &opml.attrs {
            if name == "version" && !metadata.contains(VERSION) {
                metadata.set(VERSION, value.as_str());
            }
        }
        let version = |(name, value): &(String, AttrValue)| {
            name == "version" && value.references().next().is_none()
        };
        if !opml.attrs.iter().all(version) {
            let mut root = Element::new("opml");
            root.attrs.clone_from(&opml.attrs);
            set_raw(metadata, RAW_ROOT, &[root.into()]);
        }
        let mut content = Vec::new();
        let mut nodes = Vec::new();
        let mut nodes_key = RAW_BEFORE_BODY;
        for item in &opml.children {
            match item {
                OpmlItem::Head(head) => {
                    if nodes_key == RAW_AFTER_BODY {
                        let message = "<head> moved before <body>";
                        warnings.push(lost(Severity::Minor, "opml:order", message));
                    }
                    convert_head(head, metadata);
                }
                OpmlItem::Body(body) => {
                    set_raw(metadata, nodes_key, &nodes);
                    nodes.clear();
                    nodes_key = RAW_AFTER_BODY;
                    content = convert_body(body, metadata);
                    if body.children.iter().any(has_html) {
                        let message = "HTML in outline text kept as plain text";
                        warnings.push(lost(Severity::Minor, "opml:html", message));
                    }
                }
                OpmlItem::Node(node) => nodes.push(node.clone()),
            }
        }
        set_raw(metadata, nodes_key, &nodes);
        content
    }

    fn convert_head(source: &Head, metadata: &mut Properties) {
        head::to_metadata(source, metadata);
        let raw = emit_fragment(&[head::to_element(source).into()]);
        let rebuilt =
            head::from_metadata(metadata).map(|h| emit_fragment(&[head::to_element(&h).into()]));
        if rebuilt.as_ref() != Some(&raw) {
            metadata.set(RAW_HEAD, raw);
        }
    }

    fn convert_body(body: &Body, metadata: &mut Properties) -> Vec<Node> {
        if !body.attrs.is_empty() || body.self_closing {
            let mut element = Element::new("body");
            element.attrs.clone_from(&body.attrs);
            element.self_closing = body.self_closing;
            set_raw(metadata, RAW_BODY, &[element.into()]);
        }
        body.children
            .iter()
            .map(|item| match item {
                OutlineItem::Outline(o) if o.children.is_empty() => convert_headline(o),
                OutlineItem::Outline(_) => list(std::slice::from_ref(item)),
                OutlineItem::Node(node) => raw_block(node),
            })
            .collect()
    }

    /// Whether the text of any outline seems to contain a tag.
    fn has_html(item: &OutlineItem) -> bool {
        let mut pending = vec![item];
        while let Some(item) = pending.pop() {
            let OutlineItem::Outline(outline) = item else {
                continue;
            };
            let text = outline
                .attr(headline::text_attr(outline))
                .unwrap_or_default();
            let tag = text.split('<').skip(1).any(|after| {
                let name = after.strip_prefix('/').unwrap_or(after);
                name.starts_with(|c: char| c.is_ascii_alphabetic()) && after.contains('>')
            });
            if tag {
                return true;
            }
            pending.extend(&outline.children);
        }
        false
    }

    fn list(items: &[OutlineItem]) -> Node {
        let items = items.iter().map(|item| {
            let mut content = Vec::new();
            match item {
                OutlineItem::Outline(outline) => {
                    content.push(convert_headline(outline));
                    if !outline.children.is_empty() {
                        content.push(list(&outline.children));
                    }
                }
                OutlineItem::Node(node) => content.push(raw_block(node)),
            }
            Node::new(node::LIST_ITEM).children(content)
        });
        Node::new(node::LIST)
            .prop(prop::ORDERED, false)
            .children(items.collect::<Vec<_>>())
    }

    fn raw_block(xml: &XmlNode) -> Node {
        Node::new(node::RAW_BLOCK)
            .prop(prop::FORMAT, FORMAT)
            .prop(prop::CONTENT, emit_fragment(std::slice::from_ref(xml)))
    }

    fn convert_headline(outline: &Outline) -> Node {
        let mut paragraph = Node::new(node::PARAGRAPH).prop(SELF_CLOSING, outline.self_closing);
        for (name, value) in &outline.attrs {
            paragraph = paragraph.prop(format!("{ATTR}{name}"), value.as_str());
        }
        if outline.attrs.len() > 1 {
            let names = outline.attrs.iter();
            let names = names.map(|(name, _)| PropValue::String(name.clone()));
            paragraph = paragraph.prop(ATTR_ORDER, PropValue::List(names.collect()));
        }
        if outline
            .attrs
            .iter()
            .any(|(_, value)| value.references().next().is_some())
        {
            let mut tag = Element::new("outline");
            tag.attrs.clone_from(&outline.attrs);
            paragraph = paragraph.prop(RAW_TAG, emit_fragment(&[tag.into()]));
        }
        paragraph.child(headline::to_node(outline))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn reads_files_that_are_not_utf8() {
            let opml = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><opml version=\"2.0\">\
                         <head/><body><outline text=\"\xE9\"/></body></opml>";
            let result = parse_bytes(opml).unwrap();
            assert!(result.warnings.is_empty(), "{:?}", result.warnings);
            let text = &result.value.content.children[0].children[0];
            assert_eq!(text.props.get_str(prop::CONTENT), Some("\u{E9}"));
        }

        #[test]
        fn warns_about_what_it_does_not_carry_over() {
            let warnings = |decl: &str, content: &str| {
                let opml = format!("{decl}<opml version=\"2.0\">{content}</opml>");
                parse(&opml).unwrap().warnings.len()
            };
            let body = "<head/><body><outline text=\"a &lt; b\"/></body>";
            assert_eq!(warnings("", body), 0);
            let standalone = "<?xml version=\"1.0\" standalone=\"yes\"?>";
            assert_eq!(warnings(standalone, body), 1);
            assert_eq!(warnings("", "<body/><head/>"), 1);
            let html = "<head/><body><outline text=\"&lt;b&gt;x&lt;/b&gt;\"/></body>";
            assert_eq!(warnings("", html), 1);
        }

        #[test]
        fn nesting_becomes_nested_lists() {
            let opml = "<opml version=\"2.0\"><head><title>T</title></head><body>\
                        <outline text=\"P\"><outline text=\"C\"/></outline>\
                        <outline text=\"S\"/></body></opml>";
            let result = parse(opml).unwrap();
            assert!(result.warnings.is_empty());
            let doc = result.value;
            assert_eq!(doc.metadata.get_str("title"), Some("T"));
            assert!(!doc.metadata.contains(RAW_HEAD));
            let [list, sibling] = doc.content.children.as_slice() else {
                panic!("{doc:?}");
            };
            assert_eq!(sibling.kind.as_str(), node::PARAGRAPH);
            let item = &list.children[0];
            assert_eq!(item.children[0].kind.as_str(), node::PARAGRAPH);
            assert_eq!(item.children[1].kind.as_str(), node::LIST);
        }
    }
}

#[cfg(feature = "writer-builder")]
mod write {
    use super::*;
    use crate::emit::{emit as emit_xml, emit_fragment};
    use crate::parse::parse_fragment;
    use crate::{
        Body, Element, Head, Opml, OpmlDoc, OpmlItem, Outline, OutlineItem, OwnedAttrs, XmlDecl,
        XmlNode,
    };
    use rescribe_core::{
        ConversionResult, Document, EmitError, FidelityWarning, Node, PropValue, Properties,
        Severity, WarningKind,
    };
    use rescribe_std::{node, prop};
    use std::collections::BTreeSet;

    /// Emit a document as OPML.
    pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        let mut writer = OutlineWriter::default();
        let metadata = &doc.metadata;

        let body = first_element(metadata, RAW_BODY).unwrap_or_default();
        let body = Body {
            attrs: body.attrs.clone(),
            children: writer.blocks(&doc.content.children),
            self_closing: body.self_closing,
            ..Body::default()
        };
        let mut children = Vec::new();
        children.extend(build_head(metadata).map(OpmlItem::Head));
        children.extend(
            raw(metadata, RAW_BEFORE_BODY)
                .into_iter()
                .map(OpmlItem::Node),
        );
        children.push(OpmlItem::Body(body));
        children.extend(
            raw(metadata, RAW_AFTER_BODY)
                .into_iter()
                .map(OpmlItem::Node),
        );

        let version = metadata.get_str(VERSION).unwrap_or("2.0").to_string();
        let mut attrs = first_element(metadata, RAW_ROOT).map_or(Vec::new(), |e| e.attrs.clone());
        match attrs.iter_mut().find(|(name, _)| name == "version") {
            Some((_, value)) if **value == version => {}
            Some((_, value)) => *value = version.into(),
            None => attrs.insert(0, ("version".to_string(), version.into())),
        }

        let bytes = emit_xml(&OpmlDoc {
            xml_decl: Some(XmlDecl {
                version: "1.0".to_string(),
                encoding: Some("UTF-8".to_string()),
                ..XmlDecl::default()
            }),
            prolog: raw(metadata, RAW_PROLOG),
            opml: Some(Opml {
                attrs,
                children,
                ..Opml::default()
            }),
            epilog: raw(metadata, RAW_EPILOG),
            ..OpmlDoc::default()
        });
        for (key, value) in metadata.iter() {
            let known =
                key.starts_with("opml:") || HEAD_FIELDS.iter().any(|(_, known)| known == key);
            if !known || !matches!(value, PropValue::String(_)) {
                let message = format!("metadata `{key}` dropped");
                writer.warnings.insert((key.clone(), message));
            }
        }
        let warnings = writer.warnings.into_iter().map(|(feature, message)| {
            FidelityWarning::new(Severity::Minor, WarningKind::Simplified(feature), message)
        });
        Ok(ConversionResult::with_warnings(bytes, warnings.collect()))
    }

    fn raw(metadata: &Properties, key: &str) -> Vec<XmlNode> {
        metadata.get_str(key).map_or(Vec::new(), parse_fragment)
    }

    fn first_element(metadata: &Properties, key: &str) -> Option<Element> {
        raw(metadata, key)
            .iter()
            .find_map(XmlNode::as_element)
            .cloned()
    }

    fn build_head(metadata: &Properties) -> Option<Head> {
        let built = head::from_metadata(metadata);
        let Some(element) = first_element(metadata, RAW_HEAD) else {
            return built;
        };
        let source = Head {
            attrs: element.attrs.clone(),
            children: element.children.clone(),
            self_closing: element.self_closing,
            ..Head::default()
        };
        // The original only applies as long as it says the same as the
        // metadata, which may have been changed since.
        let mut fields = Properties::new();
        head::to_metadata(&source, &mut fields);
        let xml = |head: Option<Head>| head.map(|h| emit_fragment(&h.children));
        if xml(head::from_metadata(&fields)) == xml(built.clone()) {
            Some(source)
        } else {
            built
        }
    }

    #[derive(Default)]
    struct OutlineWriter {
        /// What was lost, each with a message.
        warnings: BTreeSet<(String, String)>,
    }

    impl OutlineWriter {
        fn simplify(&mut self, node: &Node) {
            let kind = node.kind.as_str();
            self.warn(kind, format!("OPML has no `{kind}`; its text was kept"));
        }

        fn warn(&mut self, feature: &str, message: impl Into<String>) {
            self.warnings.insert((feature.to_string(), message.into()));
        }

        fn blocks(&mut self, nodes: &[Node]) -> Vec<OutlineItem> {
            let mut out = Vec::new();
            let mut rest = nodes;
            while let Some(first) = rest.first() {
                // Inline nodes that aren't in a block form one headline.
                let run = rest.iter().take_while(|n| is_inline(n)).count();
                if run > 0 {
                    out.push(self.headline(&rest[..run]).into_outline().into_item());
                } else {
                    self.block(first, &mut out);
                }
                rest = &rest[run.max(1)..];
            }
            out
        }

        fn block(&mut self, node: &Node, out: &mut Vec<OutlineItem>) {
            match node.kind.as_str() {
                node::PARAGRAPH => out.push(self.paragraph(node).into_item()),
                node::LIST => {
                    if node.props.get_bool(prop::ORDERED) == Some(true) {
                        self.warn("ordered list", "OPML has no ordered lists");
                    }
                    for item in &node.children {
                        self.list_item(item, out);
                    }
                }
                node::RAW_BLOCK if node.props.get_str(prop::FORMAT) == Some(FORMAT) => {
                    let xml = node.props.get_str(prop::CONTENT).unwrap_or_default();
                    out.extend(parse_fragment(xml).into_iter().map(OutlineItem::Node));
                }
                _ => {
                    self.simplify(node);
                    if node.children.is_empty() {
                        if let Some(text) = own_text(node) {
                            out.push(Outline::new(text).into_item());
                        }
                    } else {
                        out.extend(self.blocks(&node.children));
                    }
                }
            }
        }

        /// The first block of the item is the headline; what follows it goes
        /// below.
        fn list_item(&mut self, item: &Node, out: &mut Vec<OutlineItem>) {
            let mut items = self.blocks(&item.children).into_iter();
            // An item that starts with a list has no headline of its own.
            let starts_with_list = item
                .children
                .first()
                .is_some_and(|first| first.kind.as_str() == node::LIST);
            let headline = match items.next() {
                Some(OutlineItem::Outline(outline)) if !starts_with_list => Ok(outline),
                other => Err(other),
            };
            match headline {
                Ok(mut outline) => {
                    outline.children.extend(items);
                    out.push(outline.into_item());
                }
                // Markup between outlines was wrapped in an item by the reader.
                Err(Some(OutlineItem::Node(node))) if item.children.len() == 1 => {
                    out.push(OutlineItem::Node(node));
                    out.extend(items);
                }
                Err(first) => {
                    let mut outline = Outline::new("");
                    outline.children.extend(first.into_iter().chain(items));
                    out.push(outline.into_item());
                }
            }
        }

        fn paragraph(&mut self, node: &Node) -> Outline {
            let Some(mut outline) = source_outline(node) else {
                return self.headline(&node.children).into_outline();
            };
            let source = headline::to_node(&outline);
            if node.children == [source] {
                return outline;
            }
            // The content was changed since it was read.
            let headline = self.headline(&node.children);
            let name = headline::text_attr(&outline);
            if outline.attr(name) != Some(&headline.text) {
                set_attr(&mut outline, name, headline.text);
            }
            match (headline::target_attr(&outline), headline.url) {
                (Some(name), Some(url)) => {
                    if outline.attr(name) != Some(&url) {
                        set_attr(&mut outline, name, url);
                    }
                }
                (None, Some(url)) if outline.is_type("rss") || outline.is_type("atom") => {
                    set_attr(&mut outline, "xmlUrl", url);
                }
                (None, Some(url)) => {
                    if !headline::is_link(&outline) {
                        set_attr(&mut outline, "type", "link".to_string());
                    }
                    set_attr(&mut outline, "url", url);
                }
                (_, None) => {
                    while let Some(name) = headline::target_attr(&outline) {
                        outline.attrs.retain(|(key, _)| key != name);
                    }
                    if headline::is_link(&outline) {
                        outline.attrs.retain(|(key, _)| key != "type");
                    }
                }
            }
            outline
        }

        fn headline(&mut self, inlines: &[Node]) -> Headline {
            let mut headline = Headline::default();
            self.inline_text(inlines, &mut headline);
            if headline.url.is_some() && headline.linked != headline.text.trim() {
                let message = "an outline points somewhere as a whole, not in part of its text";
                self.warn(node::LINK, message);
            }
            headline
        }

        fn inline_text(&mut self, nodes: &[Node], headline: &mut Headline) {
            for node in nodes {
                let start = headline.text.len();
                let mut is_target = false;
                match node.kind.as_str() {
                    node::TEXT | node::SPAN => {}
                    node::SOFT_BREAK => headline.text.push(' '),
                    node::LINE_BREAK => headline.text.push('\n'),
                    node::LINK if headline.url.is_none() => {
                        headline.url = node.props.get_str(prop::URL).map(str::to_string);
                        is_target = headline.url.is_some();
                    }
                    node::LINK => self.warn(node::LINK, "an outline can have only one link"),
                    _ => self.simplify(node),
                }
                if node.kind.as_str() == node::LINK && node.props.contains(prop::TITLE) {
                    self.warn("link title", "OPML links have no title");
                }
                if let Some(own) = own_text(node) {
                    headline.text.push_str(own);
                }
                self.inline_text(&node.children, headline);
                if is_target {
                    headline.linked = headline.text[start..].trim().to_string();
                }
            }
        }
    }

    /// What a paragraph's inline content comes down to.
    #[derive(Default)]
    struct Headline {
        text: String,
        url: Option<String>,
        /// The part of the text inside the link.
        linked: String,
    }

    impl Headline {
        fn into_outline(self) -> Outline {
            let outline = Outline::new(self.text);
            match self.url {
                Some(url) => outline.with_attr("type", "link").with_attr("url", url),
                None => outline,
            }
        }
    }

    /// The outline a paragraph was read from.
    fn source_outline(node: &Node) -> Option<Outline> {
        let mut attrs: OwnedAttrs = node
            .props
            .iter()
            .filter_map(|(key, value)| match value {
                PropValue::String(s) => {
                    Some((key.strip_prefix(ATTR)?.to_string(), s.clone().into()))
                }
                _ => None,
            })
            .collect();
        if attrs.is_empty() && !node.props.contains(SELF_CLOSING) {
            return None;
        }
        let order: &[PropValue] = match node.props.get(ATTR_ORDER) {
            Some(PropValue::List(names)) => names,
            _ => &[],
        };
        attrs.sort_by_cached_key(|(name, _)| {
            let known = order
                .iter()
                .position(|n| matches!(n, PropValue::String(s) if s == name));
            (known.unwrap_or(usize::MAX), name.clone())
        });
        if let Some(tag) = first_element(&node.props, RAW_TAG) {
            for (name, value) in &mut attrs {
                let raw = tag.attrs.iter().find(|(raw_name, _)| raw_name == name);
                if let Some((_, raw)) = raw.filter(|(_, raw)| **raw == **value) {
                    value.clone_from(raw);
                }
            }
        }
        let mut outline = Outline::default();
        outline.attrs = attrs;
        outline.self_closing = node.props.get_bool(SELF_CLOSING).unwrap_or(true);
        Some(outline)
    }

    fn set_attr(outline: &mut Outline, name: &str, value: String) {
        match outline.attrs.iter_mut().find(|(key, _)| key == name) {
            Some((_, old)) => *old = value.into(),
            None => outline.attrs.push((name.to_string(), value.into())),
        }
    }

    impl Outline {
        fn into_item(self) -> OutlineItem {
            OutlineItem::Outline(self)
        }
    }

    fn own_text(node: &Node) -> Option<&str> {
        node.props
            .get_str(prop::CONTENT)
            .or(node.props.get_str(prop::ALT))
    }

    fn is_inline(node: &Node) -> bool {
        matches!(
            node.kind.as_str(),
            node::TEXT
                | node::EMPHASIS
                | node::STRONG
                | node::STRIKEOUT
                | node::UNDERLINE
                | node::SUBSCRIPT
                | node::SUPERSCRIPT
                | node::SMALL_CAPS
                | node::ALL_CAPS
                | node::HIDDEN
                | node::QUOTED
                | node::CITE
                | node::CODE
                | node::LINK
                | node::IMAGE
                | node::LINE_BREAK
                | node::SOFT_BREAK
                | node::SPAN
                | node::RAW_INLINE
                | node::FOOTNOTE_REF
                | "math_inline"
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use rescribe_std::builder::doc;

        fn emit_str(document: &Document) -> String {
            String::from_utf8(emit(document).unwrap().value).unwrap()
        }

        #[test]
        fn a_list_becomes_sibling_outlines() {
            let document =
                doc(|d| d.bullet_list(|l| l.item(|i| i.text("One")).item(|i| i.text("Two"))));
            let xml = emit_str(&document);
            assert!(xml.contains("<outline text=\"One\"/>"), "{xml}");
            assert!(xml.contains("<outline text=\"Two\"/>"), "{xml}");
        }

        #[test]
        fn opml_survives_the_round_trip() {
            let opml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!--p-->\n\
                <opml version=\"1.1\" xmlns:a=\"b\">\n  <head>\n    <ownerName>N</ownerName>\n    \
                <title>T</title>\n    <!--h-->\n  </head>\n  <body>\n    \
                <outline z=\"1\" text=\"P\" a=\"2\">\n      <!--c-->\n      \
                <outline text=\"C\"></outline>\n    </outline>\n    <a:b/>\n  </body>\n</opml>";
            let document = crate::rescribe::parse(opml).unwrap().value;
            assert_eq!(emit_str(&document), opml);
        }

        /// Read an outline, replace the content of its paragraph, and write it.
        fn edited(attrs: &str, content: Vec<Node>) -> (String, usize) {
            let opml =
                format!("<opml version=\"2.0\"><head/><body><outline {attrs}/></body></opml>");
            let mut document = crate::rescribe::parse(&opml).unwrap().value;
            document.content.children[0].children = content;
            let result = emit(&document).unwrap();
            let xml = String::from_utf8(result.value).unwrap();
            let start = xml.find("<outline ").unwrap() + "<outline ".len();
            let end = start + xml[start..].find("/>").unwrap();
            (xml[start..end].to_string(), result.warnings.len())
        }

        fn text(s: &str) -> Node {
            Node::new(node::TEXT).prop(prop::CONTENT, s)
        }

        fn link(url: &str, s: &str) -> Node {
            Node::new(node::LINK).prop(prop::URL, url).child(text(s))
        }

        #[test]
        fn changed_content_replaces_the_attributes_it_came_from() {
            for (attrs, content, expected) in [
                ("text=\"Old\" x=\"1\"", text("New"), "text=\"New\" x=\"1\""),
                ("title=\"Old\"", text("New"), "title=\"New\""),
                (
                    "type=\"rss\" text=\"T\" xmlUrl=\"old\" htmlUrl=\"h\"",
                    link("new", "T"),
                    "type=\"rss\" text=\"T\" xmlUrl=\"new\" htmlUrl=\"h\"",
                ),
                (
                    "text=\"T\"",
                    link("u", "T"),
                    "text=\"T\" type=\"link\" url=\"u\"",
                ),
                (
                    "text=\"T\" type=\"LINK\" url=\"u\"",
                    text("T"),
                    "text=\"T\"",
                ),
                ("text=\"&a; T\"", text("&a; T"), "text=\"&a; T\""),
                ("text=\"&a; T\"", text("&a; U"), "text=\"&amp;a; U\""),
            ] {
                assert_eq!(edited(attrs, vec![content]), (expected.to_string(), 0));
            }
        }

        #[test]
        fn warns_about_what_an_outline_cannot_have() {
            let titled = link("u", "T").prop(prop::TITLE, "t");
            for content in [
                vec![text("see "), link("u", "T")],
                vec![titled],
                vec![Node::new(node::STRONG).child(text("T"))],
            ] {
                assert_eq!(edited("text=\"\"", content).1, 1);
            }
            let mut document = Document::new();
            document.metadata.set("keywords", "a, b");
            assert_eq!(emit(&document).unwrap().warnings.len(), 1);
        }

        #[test]
        fn changed_metadata_replaces_the_original_head() {
            let opml = "<opml version=\"2.0\"><head><!--h--><title>Old</title></head></opml>";
            let mut document = crate::rescribe::parse(opml).unwrap().value;
            document.metadata.set("title", "New");
            let xml = emit_str(&document);
            assert!(xml.contains("<title>New</title>"), "{xml}");
            assert!(!xml.contains("Old"), "{xml}");
        }
    }
}

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_bytes};
#[cfg(feature = "writer-builder")]
pub use write::emit;
