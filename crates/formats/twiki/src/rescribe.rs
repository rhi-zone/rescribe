//! Translation between the TWiki AST and rescribe's `Document`.
//!
//! What TWiki can express and the document model has no node for is kept in `twiki:` and
//! `html:` properties, from which `emit` restores it.

#[cfg(feature = "reader-ast")]
mod read {
    use crate::{
        Block, CellAlign, CodeTag, Inline, ListItem, ListStyle, TableRow, TwikiDoc,
        decode_entities, encode_code, encode_entities, parse_attributes, pre_text, wiki_word_label,
    };
    use rescribe_core::{
        ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, Severity,
        WarningKind,
    };
    use rescribe_std::{node, prop};

    /// Parse TWiki markup into a document.
    pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
        parse_with_options(input, &ParseOptions::default())
    }

    /// Parse TWiki markup with options.
    pub fn parse_with_options(
        input: &str,
        _options: &ParseOptions,
    ) -> Result<ConversionResult<Document>, ParseError> {
        let (TwikiDoc { blocks, .. }, diagnostics) = crate::parse::parse(input);
        let document =
            Document::new().with_content(Node::new(node::DOCUMENT).children(block_nodes(&blocks)));
        let warnings = diagnostics
            .into_iter()
            .map(|d| {
                FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::Simplified(d.code.to_string()),
                    d.message,
                )
            })
            .collect();
        Ok(ConversionResult::with_warnings(document, warnings))
    }

    fn block_nodes(blocks: &[Block]) -> Vec<Node> {
        blocks
            .iter()
            .flat_map(|block| match block {
                Block::Paragraph { inlines, .. } => text_blocks(inlines),
                block => vec![block_node(block)],
            })
            .collect()
    }

    fn with_flag(node: Node, name: &str, value: bool) -> Node {
        if value { node.prop(name, true) } else { node }
    }

    /// A paragraph of `inlines`. `<verbatim>` or `<pre>` with several lines is a code block
    /// although TWiki lets it start within text, so it splits the paragraph.
    fn text_blocks(inlines: &[Inline]) -> Vec<Node> {
        let mut out = Vec::new();
        let mut rest = inlines;
        while let Some(i) = rest
            .iter()
            .position(|n| matches!(n, Inline::Verbatim { content, .. } if content.contains('\n')))
        {
            if i > 0 || out.is_empty() {
                out.push(paragraph(&rest[..i]));
            }
            if let Inline::Verbatim {
                content,
                tag,
                attrs,
                ..
            } = &rest[i]
            {
                out.push(code_block(content, *tag, attrs));
            }
            rest = &rest[i + 1..];
            if let [Inline::SoftBreak { .. }, after @ ..] = rest {
                rest = after;
            }
        }
        if !rest.is_empty() || out.is_empty() {
            out.push(paragraph(rest));
        }
        out
    }

    fn code_block(content: &str, tag: CodeTag, attrs: &str) -> Node {
        let node = Node::new(node::CODE_BLOCK);
        let node = match tag {
            CodeTag::Verbatim => node.prop(prop::CONTENT, content),
            CodeTag::Pre => {
                let text = pre_text(content);
                let same = encode_entities(&text) == content;
                let node = node.prop(prop::CONTENT, text).prop("html:tag", "pre");
                if same {
                    node
                } else {
                    node.prop("twiki:source", content)
                }
            }
        };
        with_attrs(node, attrs)
    }

    fn table_rows(rows: &[TableRow]) -> Vec<Node> {
        let mut out: Vec<Vec<Node>> = Vec::new();
        // For each column, the cell last seen there: its row, index, first column and width.
        let mut above: Vec<Option<(usize, usize, usize, usize)>> = Vec::new();
        for (row_index, row) in rows.iter().enumerate() {
            let mut nodes: Vec<Node> = Vec::new();
            let mut column = 0;
            for cell in &row.cells {
                let width = cell.colspan.max(1) as usize;
                let first = column;
                column += width;
                if cell.continues_above
                    && let Some(&Some((r, i, c, w))) = above.get(first)
                    && (c, w) == (first, width)
                {
                    let origin = &mut out[r][i];
                    let rows = origin.props.get_int(prop::ROWSPAN).unwrap_or(1);
                    origin.props.set(prop::ROWSPAN, rows + 1);
                    continue;
                }
                let kind = if cell.is_header {
                    node::TABLE_HEADER
                } else {
                    node::TABLE_CELL
                };
                let mut node = Node::new(kind);
                node = if cell.children.is_empty() {
                    node.children(inline_nodes(&cell.inlines))
                } else {
                    node.children(block_nodes(&cell.children))
                };
                match cell.align {
                    CellAlign::Default => {}
                    CellAlign::Center => node = node.prop(prop::ALIGN, "center"),
                    CellAlign::Right => node = node.prop(prop::ALIGN, "right"),
                }
                if width > 1 {
                    node = node.prop(prop::COLSPAN, width as i64);
                }
                node = with_flag(node, "twiki:continues-above", cell.continues_above);
                if above.len() < column {
                    above.resize(column, None);
                }
                for slot in above.iter_mut().take(column).skip(first) {
                    *slot = Some((row_index, nodes.len(), first, width));
                }
                nodes.push(node);
            }
            for slot in above.iter_mut().skip(column) {
                *slot = None;
            }
            out.push(nodes);
        }
        out.into_iter()
            .map(|cells| Node::new(node::TABLE_ROW).children(cells))
            .collect()
    }

    fn with_attrs(node: Node, attrs: &str) -> Node {
        if attrs.is_empty() {
            node
        } else {
            node.prop("html:attrs", attrs)
        }
    }

    fn raw(kind: &str, format: &str, content: impl Into<String>) -> Node {
        Node::new(kind)
            .prop(prop::FORMAT, format)
            .prop(prop::CONTENT, content.into())
    }

    fn paragraph(inlines: &[Inline]) -> Node {
        Node::new(node::PARAGRAPH).children(inline_nodes(inlines))
    }

    fn block_node(block: &Block) -> Node {
        match block {
            Block::Paragraph { inlines, .. } => paragraph(inlines),
            Block::Heading {
                level,
                no_toc,
                html,
                inlines,
                ..
            } => {
                let node = Node::new(node::HEADING)
                    .prop(prop::LEVEL, i64::from(*level))
                    .children(inline_nodes(inlines));
                let node = with_flag(node, "twiki:no-toc", *no_toc);
                with_flag(node, "twiki:html", *html)
            }
            Block::CodeBlock {
                content,
                tag,
                attrs,
                ..
            } => code_block(content, *tag, attrs),
            Block::Literal { content, attrs, .. } => {
                with_attrs(raw(node::RAW_BLOCK, "html", content.clone()), attrs)
            }
            Block::Comment { content, .. } => {
                raw(node::RAW_BLOCK, "html", format!("<!--{content}-->"))
                    .prop("twiki:comment", content.clone())
            }
            Block::RawBlock { content, .. } => raw(node::RAW_BLOCK, "twiki", content.clone()),
            Block::HorizontalRule { html, .. } => {
                with_flag(Node::new(node::HORIZONTAL_RULE), "twiki:html", *html)
            }
            Block::List { style, items, .. } => {
                let mut list = Node::new(node::LIST).prop(prop::ORDERED, style.is_ordered());
                let name = match style {
                    ListStyle::Bullet | ListStyle::Decimal => None,
                    ListStyle::UpperAlpha => Some("upper-alpha"),
                    ListStyle::LowerAlpha => Some("lower-alpha"),
                    ListStyle::UpperRoman => Some("upper-roman"),
                    ListStyle::LowerRoman => Some("lower-roman"),
                };
                if let Some(name) = name {
                    list = list.prop(prop::LIST_STYLE, name);
                }
                list.children(items.iter().map(list_item))
            }
            Block::DefinitionList { items, .. } => {
                let mut children = Vec::new();
                for item in items {
                    let term = Node::new(node::DEFINITION_TERM).children(inline_nodes(&item.term));
                    children.push(if item.legacy {
                        term.prop("twiki:legacy", true)
                    } else {
                        term
                    });
                    children.push(
                        Node::new(node::DEFINITION_DESC)
                            .children(text_blocks(&item.desc))
                            .children(block_nodes(&item.children)),
                    );
                }
                Node::new(node::DEFINITION_LIST).children(children)
            }
            Block::Table { rows, .. } => Node::new(node::TABLE).children(table_rows(rows)),
            Block::Blockquote {
                attrs, children, ..
            } => with_attrs(
                Node::new(node::BLOCKQUOTE).children(block_nodes(children)),
                attrs,
            ),
        }
    }

    fn list_item(item: &ListItem) -> Node {
        let mut node = Node::new(node::LIST_ITEM)
            .children(text_blocks(&item.inlines))
            .children(block_nodes(&item.children));
        if let Some(number) = item.number {
            node = node.prop("twiki:number", i64::from(number));
        }
        if let Some(icon) = &item.icon {
            node = node.prop("twiki:icon", icon.clone());
        }
        node
    }

    fn inline_nodes(inlines: &[Inline]) -> Vec<Node> {
        inlines.iter().map(inline_node).collect()
    }

    fn text(content: impl Into<String>) -> Node {
        Node::new(node::TEXT).prop(prop::CONTENT, content.into())
    }

    fn code(source: &str) -> Node {
        let content = decode_entities(source);
        let same = encode_code(&content) == source;
        let node = Node::new(node::CODE).prop(prop::CONTENT, content);
        if same {
            node
        } else {
            node.prop("twiki:source", source)
        }
    }

    fn inline_node(inline: &Inline) -> Node {
        let span =
            |kind: &str, children: &[Inline]| Node::new(kind).children(inline_nodes(children));
        match inline {
            Inline::Text(s, _) => text(s.clone()),
            Inline::Escape {
                source, text: t, ..
            } => text(t.clone()).prop("twiki:source", source.clone()),
            Inline::SoftBreak { .. } => Node::new(node::SOFT_BREAK),
            Inline::LineBreak { html, .. } => {
                let node = Node::new(node::LINE_BREAK);
                if *html {
                    node.prop("html:tag", "br")
                } else {
                    node
                }
            }
            Inline::Bold(children, _) => span(node::STRONG, children),
            Inline::Italic(children, _) => span(node::EMPHASIS, children),
            Inline::BoldItalic(children, _) => {
                Node::new(node::STRONG).child(span(node::EMPHASIS, children))
            }
            Inline::Strikethrough(children, _) => span(node::STRIKEOUT, children),
            Inline::Superscript(children, _) => span(node::SUPERSCRIPT, children),
            Inline::Subscript(children, _) => span(node::SUBSCRIPT, children),
            Inline::Underline(children, _) => span(node::UNDERLINE, children),
            Inline::Code(source, _) => code(source),
            Inline::BoldCode(source, _) => Node::new(node::STRONG).child(code(source)),
            Inline::Verbatim {
                content,
                tag,
                attrs,
                ..
            } => {
                let mut node = code_block(content, *tag, attrs);
                node.kind = node::CODE.into();
                node.prop("twiki:verbatim", true)
            }
            Inline::Element {
                tag,
                attrs,
                children,
                ..
            } => element(tag, attrs, children),
            Inline::Link { url, label, .. } => {
                let link = Node::new(node::LINK).prop(prop::URL, url.clone());
                if label.is_empty() {
                    link.child(text(url.clone())).prop("twiki:unlabeled", true)
                } else {
                    link.children(inline_nodes(label))
                }
            }
            Inline::Autolink { url, email, .. } => {
                let target = if *email {
                    format!("mailto:{url}")
                } else {
                    url.clone()
                };
                Node::new(node::LINK)
                    .prop(prop::URL, target)
                    .prop("twiki:autolink", true)
                    .child(text(url.clone()))
            }
            Inline::WikiWord { word, .. } => Node::new(node::LINK)
                .prop(prop::URL, word.clone())
                .prop("twiki:wikiword", true)
                .child(text(wiki_word_label(word))),
            Inline::Image {
                url, alt, attrs, ..
            } => {
                let mut image = Node::new(node::IMAGE).prop(prop::URL, decode_entities(url));
                if !alt.is_empty() {
                    image = image.prop(prop::ALT, decode_entities(alt));
                }
                for (name, value) in attrs {
                    if name.eq_ignore_ascii_case("title") {
                        image = image.prop(prop::TITLE, decode_entities(value));
                        continue;
                    }
                    image = image.prop(format!("html:{name}"), value.clone());
                }
                image
            }
            Inline::RawInline { content, .. } => raw(node::RAW_INLINE, "twiki", content.clone()),
            Inline::Html { content, .. } => raw(node::RAW_INLINE, "html", content.clone()),
            Inline::Anchor { name, .. } => Node::new(node::SPAN)
                .prop(prop::ID, name.clone())
                .prop("twiki:anchor", true),
        }
    }

    fn element(tag: &str, attrs: &str, children: &[Inline]) -> Node {
        let nodes = inline_nodes(children);
        let node = match tag.to_ascii_lowercase().as_str() {
            "b" | "strong" => Node::new(node::STRONG).children(nodes),
            "i" | "em" => Node::new(node::EMPHASIS).children(nodes),
            "u" | "ins" => Node::new(node::UNDERLINE).children(nodes),
            "del" | "s" | "strike" => Node::new(node::STRIKEOUT).children(nodes),
            "sup" => Node::new(node::SUPERSCRIPT).children(nodes),
            "sub" => Node::new(node::SUBSCRIPT).children(nodes),
            "code" | "tt" | "kbd" | "samp"
                if nodes.iter().all(|n| n.kind.as_str() == node::TEXT) =>
            {
                let content: String = nodes
                    .iter()
                    .filter_map(|n| n.props.get_str(prop::CONTENT))
                    .collect();
                Node::new(node::CODE).prop(prop::CONTENT, content)
            }
            "a" => {
                let attributes = parse_attributes(attrs);
                let get = |name: &str| {
                    let (_, value) = attributes
                        .iter()
                        .find(|(n, _)| n.eq_ignore_ascii_case(name))?;
                    Some(decode_entities(value))
                };
                match get("href") {
                    Some(url) => {
                        let link = Node::new(node::LINK).prop(prop::URL, url).children(nodes);
                        match get("title") {
                            Some(title) => link.prop(prop::TITLE, title),
                            None => link,
                        }
                    }
                    None => Node::new(node::SPAN).children(nodes),
                }
            }
            _ => Node::new(node::SPAN).children(nodes),
        };
        with_attrs(node.prop("html:tag", tag), attrs)
    }
}

#[cfg(feature = "writer-builder")]
mod write {
    use crate::{
        Block, CellAlign, CodeTag, DefinitionItem, Inline, ListItem, ListStyle, Span, TableCell,
        TableRow, TwikiDoc, decode_entities, encode_code, encode_entities, pre_text,
        tag_attributes,
    };
    use rescribe_core::{
        ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue,
        Severity, WarningKind,
    };
    use rescribe_format_api::Emit as _;
    use rescribe_std::{node, prop};

    const NONE: Span = Span::NONE;

    /// Emit a document to TWiki markup.
    pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        emit_with_options(doc, &EmitOptions::default())
    }

    /// Emit a document to TWiki markup with options.
    pub fn emit_with_options(
        doc: &Document,
        _options: &EmitOptions,
    ) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        let mut translator = Translator::default();
        translator.document(doc);
        let blocks = translator.blocks(&doc.content.children);
        let output = TwikiDoc { blocks, span: NONE }.emit();
        Ok(ConversionResult::with_warnings(output, translator.warnings))
    }

    #[derive(Default)]
    struct Translator {
        warnings: Vec<FidelityWarning>,
    }

    fn string(node: &Node, key: &str) -> String {
        node.props.get_str(key).unwrap_or_default().to_string()
    }

    fn flag(node: &Node, key: &str) -> bool {
        node.props.get_bool(key).unwrap_or(false)
    }

    /// Content and tag for `<verbatim>` or `<pre>`.
    fn raw_code(node: &Node) -> (String, CodeTag) {
        let content = string(node, prop::CONTENT);
        if node.props.get_str("html:tag") != Some("pre") {
            return (content, CodeTag::Verbatim);
        }
        let source = match node.props.get_str("twiki:source") {
            Some(source) if pre_text(source) == content => source.to_string(),
            _ => encode_entities(&content),
        };
        (source, CodeTag::Pre)
    }

    fn code_source(node: &Node) -> String {
        let content = string(node, prop::CONTENT);
        match node.props.get_str("twiki:source") {
            Some(source) if decode_entities(source) == content => source.to_string(),
            _ => encode_code(&content),
        }
    }

    fn classes(node: &Node) -> Option<String> {
        match node.props.get(prop::CLASSES)? {
            PropValue::String(classes) => Some(classes.clone()),
            PropValue::List(classes) => {
                let classes: Vec<&str> = classes
                    .iter()
                    .filter_map(|c| match c {
                        PropValue::String(c) => Some(c.as_str()),
                        _ => None,
                    })
                    .collect();
                Some(classes.join(" "))
            }
            _ => None,
        }
    }

    /// Whether writing `node` takes its property `key` into account.
    fn is_used(node: &Node, key: &str) -> bool {
        if matches!(key, "html:tag" | "html:attrs") {
            return true;
        }
        match node.kind.as_str() {
            node::TEXT => matches!(key, prop::CONTENT | "twiki:source"),
            node::CODE | node::CODE_BLOCK => {
                matches!(key, prop::CONTENT | "twiki:source" | "twiki:verbatim")
            }
            node::RAW_INLINE | node::RAW_BLOCK => {
                matches!(key, prop::CONTENT | prop::FORMAT | "twiki:comment")
            }
            node::LINK => matches!(
                key,
                prop::URL | prop::TITLE | "twiki:autolink" | "twiki:wikiword" | "twiki:unlabeled"
            ),
            node::IMAGE => {
                matches!(key, prop::URL | prop::ALT | prop::TITLE)
                    || (key.starts_with("html:") && node.props.get_str(key).is_some())
            }
            node::SPAN => matches!(key, prop::ID | prop::CLASSES | "twiki:anchor"),
            node::HEADING => matches!(key, prop::LEVEL | "twiki:no-toc" | "twiki:html"),
            node::HORIZONTAL_RULE => key == "twiki:html",
            node::LIST => match key {
                prop::ORDERED => true,
                // TWiki numbers lists from one and sets no space between items.
                prop::START => node.props.get_int(key) == Some(1),
                prop::TIGHT => flag(node, key),
                prop::LIST_STYLE => matches!(
                    node.props.get_str(key),
                    Some("decimal" | "upper-alpha" | "lower-alpha" | "upper-roman" | "lower-roman")
                ),
                _ => false,
            },
            node::LIST_ITEM => matches!(key, "twiki:number" | "twiki:icon"),
            node::DEFINITION_TERM => key == "twiki:legacy",
            node::TABLE_CELL | node::TABLE_HEADER => match key {
                prop::ALIGN => matches!(
                    node.props.get_str(key),
                    Some("left" | "center" | "right" | "default")
                ),
                prop::COLSPAN | prop::ROWSPAN | "twiki:continues-above" => true,
                _ => false,
            },
            // The content of a node of unknown kind is written.
            _ => key == prop::CONTENT,
        }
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
                | node::CODE
                | node::LINK
                | node::IMAGE
                | node::LINE_BREAK
                | node::SOFT_BREAK
                | node::SPAN
                | node::RAW_INLINE
                | node::FOOTNOTE_REF
                | node::SMALL_CAPS
                | node::ALL_CAPS
                | node::HIDDEN
                | node::QUOTED
                | node::CITE
                | "math_inline"
        )
    }

    impl Translator {
        fn lost(&mut self, node: &Node, message: &str) {
            let kind = node.kind.as_str();
            self.warnings.push(FidelityWarning::new(
                Severity::Major,
                WarningKind::UnsupportedNode(kind.to_string()),
                format!("{kind}: {message}"),
            ));
        }

        fn document(&mut self, doc: &Document) {
            self.check_props(&doc.content);
            for (key, _) in doc.metadata.iter() {
                self.warnings.push(FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::UnsupportedProperty(key.clone()),
                    format!("metadata `{key}` dropped: TWiki markup has no document metadata"),
                ));
            }
            for id in doc.resources.keys() {
                self.warnings.push(FidelityWarning::new(
                    Severity::Major,
                    WarningKind::ResourceFailed(id.clone()),
                    "TWiki markup can't embed resources",
                ));
            }
        }

        /// Warn about each property that writing `node` ignores.
        fn check_props(&mut self, node: &Node) {
            for (key, _) in node.props.iter().filter(|(key, _)| !is_used(node, key)) {
                self.warnings.push(FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::UnsupportedProperty(key.clone()),
                    format!("`{key}` of {} dropped", node.kind.as_str()),
                ));
            }
        }

        /// Translate block content. Runs of bare inline nodes become paragraphs.
        fn blocks(&mut self, nodes: &[Node]) -> Vec<Block> {
            let mut out = Vec::new();
            for group in nodes.chunk_by(|a, b| is_inline(a) && is_inline(b)) {
                if is_inline(&group[0]) {
                    let inlines = self.inlines(group);
                    out.push(Block::Paragraph {
                        inlines,
                        span: NONE,
                    });
                } else {
                    self.block(&group[0], &mut out);
                }
            }
            out
        }

        fn block(&mut self, node: &Node, out: &mut Vec<Block>) {
            self.check_props(node);
            let block = match node.kind.as_str() {
                node::PARAGRAPH => Block::Paragraph {
                    inlines: self.inlines(&node.children),
                    span: NONE,
                },
                node::HEADING => Block::Heading {
                    level: node.props.get_int(prop::LEVEL).unwrap_or(1).clamp(1, 6) as u8,
                    no_toc: flag(node, "twiki:no-toc"),
                    html: flag(node, "twiki:html"),
                    inlines: self.inlines(&node.children),
                    span: NONE,
                },
                node::CODE_BLOCK => {
                    let (content, tag) = raw_code(node);
                    Block::CodeBlock {
                        content,
                        tag,
                        attrs: string(node, "html:attrs"),
                        span: NONE,
                    }
                }
                node::RAW_BLOCK => {
                    let content = string(node, prop::CONTENT);
                    match node.props.get_str(prop::FORMAT) {
                        Some("twiki") => Block::RawBlock {
                            content,
                            span: NONE,
                        },
                        Some("html") => match node.props.get_str("twiki:comment") {
                            Some(comment) => Block::Comment {
                                content: comment.to_string(),
                                span: NONE,
                            },
                            None => Block::Literal {
                                content,
                                attrs: string(node, "html:attrs"),
                                span: NONE,
                            },
                        },
                        _ => {
                            self.lost(node, "raw content of another format written as code");
                            Block::CodeBlock {
                                content,
                                tag: CodeTag::Verbatim,
                                attrs: String::new(),
                                span: NONE,
                            }
                        }
                    }
                }
                node::HORIZONTAL_RULE => Block::HorizontalRule {
                    html: flag(node, "twiki:html"),
                    span: NONE,
                },
                node::BLOCKQUOTE => Block::Blockquote {
                    attrs: string(node, "html:attrs"),
                    children: self.blocks(&node.children),
                    span: NONE,
                },
                node::LIST => self.list(node),
                node::DEFINITION_LIST => self.definition_list(node),
                node::TABLE => self.table(node, out),
                node::DOCUMENT | node::DIV | node::FIGURE | node::CAPTION => {
                    out.extend(self.blocks(&node.children));
                    return;
                }
                _ => {
                    self.lost(node, "no TWiki equivalent; only its content was written");
                    if let Some(content) = node.props.get_str(prop::CONTENT) {
                        out.push(Block::Paragraph {
                            inlines: vec![Inline::Text(content.to_string(), NONE)],
                            span: NONE,
                        });
                    }
                    out.extend(self.blocks(&node.children));
                    return;
                }
            };
            out.push(block);
        }

        /// Split an item's content into its text and nested blocks. TWiki has no paragraph
        /// break in an item, so further paragraphs are set off with `<p />`.
        fn item_content(&mut self, nodes: &[Node]) -> (Vec<Inline>, Vec<Block>) {
            let mut text = Vec::new();
            let mut children: Vec<Block> = Vec::new();
            for (i, block) in self.blocks(nodes).into_iter().enumerate() {
                let Block::Paragraph { inlines, span } = block else {
                    children.push(block);
                    continue;
                };
                let target = match children.last_mut() {
                    None if i == 0 => {
                        text = inlines;
                        continue;
                    }
                    None => &mut text,
                    Some(Block::Paragraph { inlines, .. }) => inlines,
                    Some(_) => {
                        children.push(Block::Paragraph { inlines, span });
                        continue;
                    }
                };
                target.push(Inline::SoftBreak { span: NONE });
                target.push(Inline::Html {
                    content: "<p />".to_string(),
                    span: NONE,
                });
                target.push(Inline::SoftBreak { span: NONE });
                target.extend(inlines);
            }
            (text, children)
        }

        fn list(&mut self, node: &Node) -> Block {
            let ordered = flag(node, prop::ORDERED);
            let style = match node.props.get_str(prop::LIST_STYLE) {
                _ if !ordered => ListStyle::Bullet,
                Some("upper-alpha") => ListStyle::UpperAlpha,
                Some("lower-alpha") => ListStyle::LowerAlpha,
                Some("upper-roman") => ListStyle::UpperRoman,
                Some("lower-roman") => ListStyle::LowerRoman,
                _ => ListStyle::Decimal,
            };
            let items = node
                .children
                .iter()
                .map(|item| {
                    self.check_props(item);
                    let content = if item.kind.as_str() == node::LIST_ITEM {
                        &item.children[..]
                    } else {
                        std::slice::from_ref(item)
                    };
                    let (inlines, children) = self.item_content(content);
                    ListItem {
                        number: item
                            .props
                            .get_int("twiki:number")
                            .and_then(|n| u32::try_from(n).ok()),
                        icon: item.props.get_str("twiki:icon").map(str::to_string),
                        inlines,
                        children,
                        span: NONE,
                    }
                })
                .collect();
            Block::List {
                style,
                items,
                span: NONE,
            }
        }

        fn definition_list(&mut self, node: &Node) -> Block {
            let mut items: Vec<DefinitionItem> = Vec::new();
            // Whether the last item still lacks its description.
            let mut pending = false;
            for child in &node.children {
                if matches!(
                    child.kind.as_str(),
                    node::DEFINITION_TERM | node::DEFINITION_DESC
                ) {
                    self.check_props(child);
                }
                if child.kind.as_str() == node::DEFINITION_TERM {
                    items.push(DefinitionItem {
                        legacy: flag(child, "twiki:legacy"),
                        term: self.flatten(&child.children),
                        ..DefinitionItem::default()
                    });
                    pending = true;
                    continue;
                }
                let content = if child.kind.as_str() == node::DEFINITION_DESC {
                    &child.children[..]
                } else {
                    std::slice::from_ref(child)
                };
                let (desc, children) = self.item_content(content);
                match items.last_mut() {
                    Some(item) if pending => {
                        item.desc = desc;
                        item.children = children;
                    }
                    last => {
                        // Another description of the same term.
                        let term = last.map(|item| item.term.clone()).unwrap_or_default();
                        items.push(DefinitionItem {
                            term,
                            desc,
                            children,
                            ..DefinitionItem::default()
                        });
                    }
                }
                pending = false;
            }
            Block::DefinitionList { items, span: NONE }
        }

        /// A caption has no place in a TWiki table and is written as a paragraph before it.
        fn table(&mut self, node: &Node, out: &mut Vec<Block>) -> Block {
            let mut rows = Vec::new();
            // Cells reaching into the next row, by column: first column, width, rows left.
            let mut spans: Vec<(usize, u32, i64)> = Vec::new();
            for child in &node.children {
                match child.kind.as_str() {
                    node::TABLE_ROW => rows.push(self.row(child, false, &mut spans)),
                    node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT => {
                        self.check_props(child);
                        let head = child.kind.as_str() == node::TABLE_HEAD;
                        for row in &child.children {
                            rows.push(self.row(row, head, &mut spans));
                        }
                    }
                    _ => self.block(child, out),
                }
            }
            if spans.iter().any(|&(.., left)| left > 0) {
                self.lost(node, "a cell spans more rows than there are; shortened");
            }
            Block::Table { rows, span: NONE }
        }

        fn row(&mut self, row: &Node, head: bool, spans: &mut Vec<(usize, u32, i64)>) -> TableRow {
            self.check_props(row);
            let mut cells = Vec::new();
            let mut column = 0;
            let mut above = std::mem::take(spans).into_iter().peekable();
            let mut continue_above = |column: &mut usize, cells: &mut Vec<TableCell>, end: bool| {
                let mut below = Vec::new();
                while let Some((first, width, left)) =
                    above.next_if(|&(first, ..)| end || first <= *column)
                {
                    cells.push(TableCell {
                        colspan: width,
                        continues_above: true,
                        ..TableCell::default()
                    });
                    *column = first.max(*column) + width as usize;
                    if left > 1 {
                        below.push((first, width, left - 1));
                    }
                }
                below
            };
            for node in &row.children {
                spans.extend(continue_above(&mut column, &mut cells, false));
                let cell = self.cell(node, head);
                let rows = node.props.get_int(prop::ROWSPAN).unwrap_or(1);
                if rows > 1 {
                    spans.push((column, cell.colspan, rows - 1));
                }
                column += cell.colspan as usize;
                cells.push(cell);
            }
            spans.extend(continue_above(&mut column, &mut cells, true));
            TableRow { cells, span: NONE }
        }

        fn cell(&mut self, node: &Node, head: bool) -> TableCell {
            self.check_props(node);
            let is_header = head || node.kind.as_str() == node::TABLE_HEADER;
            let align = match node.props.get_str(prop::ALIGN) {
                Some("center") => CellAlign::Center,
                Some("right") => CellAlign::Right,
                _ => CellAlign::Default,
            };
            let is_text = node.children.iter().all(is_inline)
                || matches!(&node.children[..], [p] if p.kind.as_str() == node::PARAGRAPH);
            let mut cell = TableCell {
                is_header,
                align,
                colspan: node
                    .props
                    .get_int(prop::COLSPAN)
                    .and_then(|n| u32::try_from(n).ok())
                    .unwrap_or(1)
                    .max(1),
                continues_above: flag(node, "twiki:continues-above"),
                ..TableCell::default()
            };
            if is_text {
                cell.inlines = self.flatten(&node.children);
            } else if is_header || align != CellAlign::Default {
                self.lost(node, "blocks in a header or aligned cell flattened to text");
                cell.inlines = self.flatten(&node.children);
            } else {
                cell.children = self.blocks(&node.children);
            }
            cell
        }

        /// Translate content for a place that only takes text: blocks are separated by line
        /// breaks and lose their structure.
        fn flatten(&mut self, nodes: &[Node]) -> Vec<Inline> {
            let mut out = Vec::new();
            for group in nodes.chunk_by(|a, b| is_inline(a) && is_inline(b)) {
                if !out.is_empty() {
                    out.push(Inline::LineBreak {
                        html: false,
                        span: NONE,
                    });
                }
                let first = &group[0];
                if is_inline(first) {
                    out.extend(self.inlines(group));
                } else if first.kind.as_str() == node::PARAGRAPH {
                    self.check_props(first);
                    out.extend(self.inlines(&first.children));
                } else {
                    self.lost(first, "block structure flattened to text");
                    match first.props.get_str(prop::CONTENT) {
                        Some(content) => {
                            out.push(Inline::Code(encode_code(content), NONE));
                        }
                        None => out.extend(self.flatten(&first.children)),
                    }
                }
            }
            out
        }

        fn inlines(&mut self, nodes: &[Node]) -> Vec<Inline> {
            let mut out = Vec::new();
            for node in nodes {
                self.inline(node, &mut out);
            }
            out
        }

        fn inline(&mut self, node: &Node, out: &mut Vec<Inline>) {
            let kind = node.kind.as_str();
            self.check_props(node);
            if flag(node, "twiki:verbatim") {
                let (content, tag) = raw_code(node);
                out.push(Inline::Verbatim {
                    content,
                    tag,
                    attrs: string(node, "html:attrs"),
                    span: NONE,
                });
                return;
            }
            if let Some(tag) = node.props.get_str("html:tag")
                && kind != node::LINE_BREAK
                // The target of a link written as an element is in its attributes.
                && (kind != node::LINK || node.props.contains("html:attrs"))
            {
                let children = if kind == node::CODE {
                    vec![Inline::Text(string(node, prop::CONTENT), NONE)]
                } else {
                    self.inlines(&node.children)
                };
                out.push(Inline::Element {
                    tag: tag.to_string(),
                    attrs: string(node, "html:attrs"),
                    children,
                    span: NONE,
                });
                return;
            }
            let inline = match kind {
                node::TEXT => {
                    let text = string(node, prop::CONTENT);
                    match node.props.get_str("twiki:source") {
                        Some(source) if crate::escape_text(source).as_deref() == Some(&text) => {
                            Inline::Escape {
                                source: source.to_string(),
                                text,
                                span: NONE,
                            }
                        }
                        _ => Inline::Text(text, NONE),
                    }
                }
                node::STRONG => match &node.children[..] {
                    [only]
                        if only.kind.as_str() == node::EMPHASIS
                            && !only.props.contains("html:tag") =>
                    {
                        Inline::BoldItalic(self.inlines(&only.children), NONE)
                    }
                    [only]
                        if only.kind.as_str() == node::CODE && !only.props.contains("html:tag") =>
                    {
                        Inline::BoldCode(code_source(only), NONE)
                    }
                    children => Inline::Bold(self.inlines(children), NONE),
                },
                node::EMPHASIS => Inline::Italic(self.inlines(&node.children), NONE),
                node::STRIKEOUT => Inline::Strikethrough(self.inlines(&node.children), NONE),
                node::UNDERLINE => Inline::Underline(self.inlines(&node.children), NONE),
                node::SUPERSCRIPT => Inline::Superscript(self.inlines(&node.children), NONE),
                node::SUBSCRIPT => Inline::Subscript(self.inlines(&node.children), NONE),
                node::CODE => Inline::Code(code_source(node), NONE),
                node::LINK => self.link(node),
                node::IMAGE => Inline::Image {
                    url: encode_entities(&string(node, prop::URL)),
                    alt: encode_entities(&string(node, prop::ALT)),
                    attrs: html_attributes(node),
                    span: NONE,
                },
                node::LINE_BREAK => Inline::LineBreak {
                    html: node.props.contains("html:tag"),
                    span: NONE,
                },
                node::SOFT_BREAK => Inline::SoftBreak { span: NONE },
                node::RAW_INLINE => {
                    let content = string(node, prop::CONTENT);
                    match node.props.get_str(prop::FORMAT) {
                        Some("twiki") => Inline::RawInline {
                            content,
                            span: NONE,
                        },
                        Some("html") => Inline::Html {
                            content,
                            span: NONE,
                        },
                        _ => {
                            self.lost(node, "raw content of another format written as code");
                            Inline::Code(encode_code(&content), NONE)
                        }
                    }
                }
                node::SPAN if flag(node, "twiki:anchor") => Inline::Anchor {
                    name: string(node, prop::ID),
                    span: NONE,
                },
                node::SPAN
                    if node.props.contains(prop::ID) || node.props.contains(prop::CLASSES) =>
                {
                    let mut attrs = Vec::new();
                    if let Some(id) = node.props.get_str(prop::ID) {
                        attrs.push(("id", id.to_string()));
                    }
                    if let Some(classes) = classes(node) {
                        attrs.push(("class", classes));
                    }
                    Inline::Element {
                        tag: "span".to_string(),
                        attrs: tag_attributes(&attrs),
                        children: self.inlines(&node.children),
                        span: NONE,
                    }
                }
                node::SPAN => {
                    out.extend(self.inlines(&node.children));
                    return;
                }
                _ => {
                    self.lost(node, "no TWiki equivalent; only its content was written");
                    if let Some(content) = node.props.get_str(prop::CONTENT) {
                        out.push(Inline::Text(content.to_string(), NONE));
                    }
                    out.extend(self.flatten(&node.children));
                    return;
                }
            };
            out.push(inline);
        }

        fn link(&mut self, node: &Node) -> Inline {
            let url = string(node, prop::URL);
            let shown = match &node.children[..] {
                [only] if only.kind.as_str() == node::TEXT => only.props.get_str(prop::CONTENT),
                _ => None,
            };
            if flag(node, "twiki:wikiword") && shown == Some(crate::wiki_word_label(&url)) {
                return Inline::WikiWord {
                    word: url,
                    span: NONE,
                };
            }
            if flag(node, "twiki:autolink")
                && let Some(shown) = shown
            {
                let email = shown != url;
                if !email || url.strip_prefix("mailto:") == Some(shown) {
                    return Inline::Autolink {
                        url: shown.to_string(),
                        email,
                        span: NONE,
                    };
                }
            }
            if let Some(title) = node.props.get_str(prop::TITLE) {
                return Inline::Element {
                    tag: "a".to_string(),
                    attrs: tag_attributes(&[("href", url), ("title", title.to_string())]),
                    children: self.inlines(&node.children),
                    span: NONE,
                };
            }
            let label = if flag(node, "twiki:unlabeled") && shown == Some(&url) {
                Vec::new()
            } else {
                self.inlines(&node.children)
            };
            Inline::Link {
                url,
                label,
                span: NONE,
            }
        }
    }

    /// The `html:` properties of an image, in a stable order.
    fn html_attributes(node: &Node) -> Vec<(String, String)> {
        let mut attrs: Vec<(String, String)> = node
            .props
            .iter()
            .filter_map(|(key, value)| match (key.strip_prefix("html:"), value) {
                (Some(name), PropValue::String(value)) => Some((name.to_string(), value.clone())),
                _ => None,
            })
            .collect();
        if let Some(title) = node.props.get_str(prop::TITLE) {
            attrs.push(("title".to_string(), encode_entities(title)));
        }
        attrs.sort();
        attrs
    }
}

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};

#[cfg(all(test, feature = "reader-ast", feature = "writer-builder"))]
mod tests {
    use super::*;
    use rescribe_core::{Document, Node};
    use rescribe_std::{node, prop};

    fn node_kinds(input: &str) -> Vec<String> {
        let document = parse(input).unwrap().value;
        let kinds = document.content.children.iter();
        kinds.map(|n| n.kind.as_str().to_string()).collect()
    }

    fn emit_nodes(nodes: Vec<Node>) -> (String, usize) {
        let document = Document::new().with_content(Node::new(node::DOCUMENT).children(nodes));
        let result = emit(&document).unwrap();
        (
            String::from_utf8(result.value).unwrap(),
            result.warnings.len(),
        )
    }

    fn text(s: &str) -> Node {
        Node::new(node::TEXT).prop(prop::CONTENT, s)
    }

    #[test]
    fn verbatim_within_text_is_a_code_block() {
        assert_eq!(
            node_kinds("See <verbatim>\na\n\n| b |\n</verbatim>\nend\n"),
            [node::PARAGRAPH, node::CODE_BLOCK, node::PARAGRAPH]
        );
    }

    #[test]
    fn pre_shows_its_text() {
        let document = parse("<pre>a &lt; <b>b</b></pre>").unwrap().value;
        let code = &document.content.children[0];
        assert_eq!(code.props.get_str(prop::CONTENT), Some("a < b"));
        let emitted = String::from_utf8(emit(&document).unwrap().value).unwrap();
        assert!(emitted.contains("a &lt; <b>b</b>"), "{emitted}");
    }

    #[test]
    fn row_spans_go_both_ways() {
        let input = "| a | b || c |\n|^|^|| d |\n| e | f || g |\n\n";
        let document = parse(input).unwrap().value;
        let rows = &document.content.children[0].children;
        assert_eq!(rows[1].children.len(), 1);
        assert_eq!(rows[0].children[1].props.get_int(prop::ROWSPAN), Some(2));
        let emitted = String::from_utf8(emit(&document).unwrap().value).unwrap();
        assert_eq!(emitted, input);
    }

    #[test]
    fn ignored_properties_are_reported() {
        let colored = Node::new(node::SPAN)
            .prop(prop::STYLE_COLOR, "red")
            .prop(prop::ID, "i")
            .child(text("x"));
        let paragraph = Node::new(node::PARAGRAPH)
            .prop(prop::STYLE_ALIGN, "center")
            .child(colored);
        let (output, warnings) = emit_nodes(vec![paragraph]);
        assert_eq!(output, "<span id=\"i\">x</span>\n\n");
        assert_eq!(warnings, 2);

        let mut document = Document::new();
        document.metadata.set("title", "T");
        assert_eq!(emit(&document).unwrap().warnings.len(), 1);
    }

    #[test]
    fn titles_are_kept() {
        let link = Node::new(node::LINK)
            .prop(prop::URL, "u")
            .prop(prop::TITLE, "a \"b\"")
            .child(text("x"));
        let (output, warnings) = emit_nodes(vec![Node::new(node::PARAGRAPH).child(link)]);
        assert_eq!(warnings, 0);
        let document = parse(&output).unwrap().value;
        let link = &document.content.children[0].children[0];
        assert_eq!(link.props.get_str(prop::TITLE), Some("a \"b\""));
    }

    #[test]
    fn cells_keep_their_blocks() {
        let paragraph = |s| Node::new(node::PARAGRAPH).child(text(s));
        let cell = Node::new(node::TABLE_CELL).children(vec![paragraph("a"), paragraph("b")]);
        let table = Node::new(node::TABLE).child(Node::new(node::TABLE_ROW).child(cell));
        let (output, warnings) = emit_nodes(vec![table]);
        assert_eq!(output, "|>>\na\n\nb\n\n<<|\n\n");
        assert_eq!(warnings, 0);
        let document = parse(&output).unwrap().value;
        let cell = &document.content.children[0].children[0].children[0];
        assert_eq!(cell.children.len(), 2);
    }

    #[test]
    fn round_trips_through_the_document() {
        let input = "---+!! Title\n\
            See MyPage, [[http://x.org][*x*]] and !NoLink &amp; =a&lt;b= <span class=\"c\">s</span>\n\n   \
            * a\n      A. b\n   * icon:tip c\n\n\
            | *H* |  c  |\n| w ||\n\n\
            <!-- note -->\n\n<verbatim>\ncode\n</verbatim>\n\n   $ t: d\n\n";
        let document = parse(input).unwrap().value;
        let emitted = String::from_utf8(emit(&document).unwrap().value).unwrap();
        assert_eq!(parse(&emitted).unwrap().value.content, document.content);
    }
}
