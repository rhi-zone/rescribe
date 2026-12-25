//! Translation between the Haddock AST and rescribe's `Document`.
//!
//! Haddock constructs use standard node kinds, so that other formats' writers
//! keep their text. What those kinds can't express is in `haddock:` properties:
//!
//! - `haddock:marker` on list items: the marker as written.
//! - `haddock:colon` on definition terms: false if there is no `:`.
//! - `haddock:block` on code blocks: `fenced` or `inline` for `@`, `doctest`
//!   (with `haddock:expression` and `haddock:result`), or `property`.
//! - `haddock:markup` on code and images: their content, if it has markup.
//! - `haddock:quotes` and `haddock:namespace` on code: an identifier.
//! - `haddock:module` on code or a span: a link to a module.
//! - `haddock:anchor` on a span: its `id` is written as an anchor.
//! - `haddock:syntax` on links and images: `auto`, `angle` or `markdown`.
//!
//! `@since` is a `property` node with the key `since`.

mod read {
    use crate::{
        Block, Diagnostic, ImageSyntax, Inline, LinkSyntax, ListItem, ListMarker, Severity, Span,
        TableRow, build_inlines, collect_inline_text,
    };
    use rescribe_core::{
        ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions,
        Severity as Fidelity, Span as NodeSpan, WarningKind,
    };
    use rescribe_std::{node, prop};

    /// Parse Haddock markup.
    pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
        parse_with_options(input, &ParseOptions::default())
    }

    /// Parse Haddock markup with custom options.
    pub fn parse_with_options(
        input: &str,
        _options: &ParseOptions,
    ) -> Result<ConversionResult<Document>, ParseError> {
        let (doc, diagnostics) = crate::parse::parse_split_lines(input);
        let root = Node::new(node::DOCUMENT).children(blocks(&doc.blocks));
        let warnings = diagnostics.into_iter().map(warning).collect();
        Ok(ConversionResult::with_warnings(
            Document::new().with_content(root),
            warnings,
        ))
    }

    fn warning(diagnostic: Diagnostic) -> FidelityWarning {
        let severity = match diagnostic.severity {
            Severity::Info => Fidelity::Info,
            Severity::Warning => Fidelity::Minor,
            Severity::Error => Fidelity::Major,
        };
        let kind = WarningKind::Simplified(diagnostic.code.to_string());
        FidelityWarning::new(severity, kind, diagnostic.message).at(node_span(diagnostic.span))
    }

    fn node_span(span: Span) -> NodeSpan {
        NodeSpan {
            start: span.start,
            end: span.end,
        }
    }

    fn at(kind: &str, span: Span) -> Node {
        Node::new(kind).span(node_span(span))
    }

    fn blocks(blocks: &[Block]) -> Vec<Node> {
        blocks.iter().map(block).collect()
    }

    fn block(block: &Block) -> Node {
        let span = block.span();
        match block {
            Block::Heading { level, inlines, .. } => at(node::HEADING, span)
                .prop(prop::LEVEL, i64::from(*level))
                .children(convert(inlines)),
            Block::Paragraph { inlines, .. } => {
                at(node::PARAGRAPH, span).children(convert(inlines))
            }
            Block::CodeBlock { content, .. } => {
                at(node::CODE_BLOCK, span).prop(prop::CONTENT, content.clone())
            }
            Block::AtCodeBlock {
                inlines, fenced, ..
            } => code(at(node::CODE_BLOCK, span), inlines)
                .prop("haddock:block", if *fenced { "fenced" } else { "inline" }),
            Block::UnorderedList { items, .. } => at(node::LIST, span)
                .prop(prop::ORDERED, false)
                .children(items.iter().map(list_item)),
            Block::OrderedList { items, .. } => {
                let list = at(node::LIST, span).prop(prop::ORDERED, true);
                let first = items.first().and_then(|item| match &item.marker {
                    ListMarker::Paren(n) | ListMarker::Dot(n) => n.parse::<i64>().ok(),
                    _ => None,
                });
                match first {
                    Some(start) if start != 1 => list.prop(prop::START, start),
                    _ => list,
                }
                .children(items.iter().map(list_item))
            }
            Block::DefinitionList { items, .. } => {
                let mut list = at(node::DEFINITION_LIST, span);
                for item in items {
                    let mut term =
                        at(node::DEFINITION_TERM, item.term_span).children(convert(&item.term));
                    if !item.colon {
                        term = term.prop("haddock:colon", false);
                    }
                    let mut description =
                        Node::new(node::DEFINITION_DESC).children(blocks(&item.blocks));
                    if let Some(first) = item.blocks.first() {
                        let span = Span::new(first.span().start, item.span.end);
                        description = description.span(node_span(span));
                    }
                    list = list.child(term).child(description);
                }
                list
            }
            Block::DocTest {
                expression, result, ..
            } => {
                let mut content = format!(">>> {expression}");
                let mut node = at(node::CODE_BLOCK, span)
                    .prop("haddock:block", "doctest")
                    .prop("haddock:expression", expression.clone());
                if let Some(result) = result {
                    content = format!("{content}\n{result}");
                    node = node.prop("haddock:result", result.clone());
                }
                node.prop(prop::CONTENT, content)
            }
            Block::Property { content, .. } => at(node::CODE_BLOCK, span)
                .prop("haddock:block", "property")
                .prop(prop::LANGUAGE, "haskell")
                .prop(prop::CONTENT, content.clone()),
            Block::Since { version, .. } => at("property", span)
                .prop("key", "since")
                .child(Node::new(node::TEXT).prop(prop::CONTENT, version.clone())),
            Block::Table { header, body, .. } => {
                let mut table = at(node::TABLE, span);
                if !header.is_empty() {
                    let head = Node::new(node::TABLE_HEAD);
                    table = table.child(head.children(rows(header, node::TABLE_HEADER)));
                }
                table.child(Node::new(node::TABLE_BODY).children(rows(body, node::TABLE_CELL)))
            }
        }
    }

    fn list_item(item: &ListItem) -> Node {
        let marker = match &item.marker {
            ListMarker::Asterisk => "*".to_string(),
            ListMarker::Dash => "-".to_string(),
            ListMarker::Paren(number) => format!("({number})"),
            ListMarker::Dot(number) => format!("{number}."),
        };
        at(node::LIST_ITEM, item.span)
            .prop("haddock:marker", marker)
            .children(blocks(&item.blocks))
    }

    fn rows(rows: &[TableRow], kind: &str) -> Vec<Node> {
        let cells = |row: &TableRow| {
            let cells = row.cells.iter().map(|cell| {
                let mut node = at(kind, cell.span).children(convert(&cell.inlines));
                for (key, span) in [(prop::COLSPAN, cell.colspan), (prop::ROWSPAN, cell.rowspan)] {
                    if span > 1 {
                        node = node.prop(key, span as i64);
                    }
                }
                node
            });
            cells.collect::<Vec<_>>()
        };
        rows.iter()
            .map(|row| at(node::TABLE_ROW, row.span).children(cells(row)))
            .collect()
    }

    fn convert(inlines: &[Inline]) -> Vec<Node> {
        let mut out = Vec::new();
        for item in inlines {
            if let Inline::Text(text, span) = item {
                for (i, line) in text.split('\n').enumerate() {
                    if i > 0 {
                        out.push(at(node::SOFT_BREAK, *span));
                    }
                    if !line.is_empty() {
                        out.push(at(node::TEXT, *span).prop(prop::CONTENT, line));
                    }
                }
            } else {
                out.push(inline(item));
            }
        }
        out
    }

    fn inline(inline: &Inline) -> Node {
        let span = inline.span();
        match inline {
            Inline::Text(text, _) => at(node::TEXT, span).prop(prop::CONTENT, text.clone()),
            Inline::Code(children, _) => code(at(node::CODE, span), children),
            Inline::Strong(children, _) => at(node::STRONG, span).children(convert(children)),
            Inline::Emphasis(children, _) => at(node::EMPHASIS, span).children(convert(children)),
            Inline::Identifier {
                namespace,
                open,
                name,
                close,
                ..
            } => {
                let node = at(node::CODE, span)
                    .prop(prop::CONTENT, name.clone())
                    .prop("haddock:quotes", format!("{open}{close}"));
                match namespace {
                    Some(namespace) => node.prop("haddock:namespace", namespace.to_string()),
                    None => node,
                }
            }
            Inline::ModuleLink { module, label, .. } => match label {
                Some(label) => at(node::SPAN, span).children(convert(label)),
                None => at(node::CODE, span).prop(prop::CONTENT, module.clone()),
            }
            .prop("haddock:module", module.clone()),
            Inline::Link {
                url, label, syntax, ..
            } => {
                let (syntax, unlabeled) = match syntax {
                    LinkSyntax::Auto => ("auto", label.is_empty()),
                    LinkSyntax::Angle => ("angle", label.is_empty()),
                    LinkSyntax::Markdown => ("markdown", false),
                };
                let link = at(node::LINK, span)
                    .prop(prop::URL, url.clone())
                    .prop("haddock:syntax", syntax);
                if unlabeled {
                    link.child(at(node::TEXT, span).prop(prop::CONTENT, url.clone()))
                } else {
                    link.children(convert(label))
                }
            }
            Inline::Image {
                url, alt, syntax, ..
            } => {
                let mut image = at(node::IMAGE, span).prop(prop::URL, url.clone()).prop(
                    "haddock:syntax",
                    match syntax {
                        ImageSyntax::Angle => "angle",
                        ImageSyntax::Markdown => "markdown",
                    },
                );
                if !alt.is_empty() {
                    image = image.prop(prop::ALT, collect_inline_text(alt));
                }
                markup(image, alt)
            }
            Inline::Anchor(name, _) => at(node::SPAN, span)
                .prop(prop::ID, name.clone())
                .prop("haddock:anchor", true),
            Inline::MathInline(tex, _) => at("math_inline", span).prop("math:source", tex.clone()),
            Inline::MathDisplay(tex, _) => {
                at("math_display", span).prop("math:source", tex.clone())
            }
        }
    }

    fn code(node: Node, inlines: &[Inline]) -> Node {
        markup(
            node.prop(prop::CONTENT, collect_inline_text(inlines)),
            inlines,
        )
    }

    /// Keep markup that a node with only text content can't hold.
    fn markup(node: Node, inlines: &[Inline]) -> Node {
        if inlines.iter().all(|i| matches!(i, Inline::Text(..))) {
            node
        } else {
            node.prop("haddock:markup", build_inlines(inlines))
        }
    }
}

mod write {
    use crate::{
        Block, DefinitionItem, HaddockDoc, ImageSyntax, Inline, LinkSyntax, ListItem, ListMarker,
        Span, TableCell, TableRow, parse_inlines,
    };
    use rescribe_core::{
        ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, Severity,
        WarningKind,
    };
    use rescribe_std::{node, prop};

    const NONE: Span = Span::NONE;

    /// Emit a document as Haddock markup.
    pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        emit_with_options(doc, &EmitOptions::default())
    }

    /// Emit a document as Haddock markup with custom options.
    pub fn emit_with_options(
        doc: &Document,
        _options: &EmitOptions,
    ) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        let mut cx = Converter::default();
        cx.check_document(doc);
        let blocks = cx.blocks(&doc.content.children);
        let (output, losses) = crate::emit::build_with_losses(&HaddockDoc { blocks, span: NONE });
        cx.warnings.extend(losses.into_iter().map(|loss| {
            let kind = WarningKind::Simplified("haddock".to_string());
            FidelityWarning::new(Severity::Minor, kind, loss)
        }));
        Ok(ConversionResult::with_warnings(
            output.into_bytes(),
            cx.warnings,
        ))
    }

    /// Whether the property is translated for this kind of node.
    fn is_known(node: &Node, key: &str) -> bool {
        match node.kind.as_str() {
            node::HEADING => matches!(key, prop::LEVEL | prop::ID),
            node::PARAGRAPH | node::SPAN => key == prop::ID,
            node::LIST => {
                key == prop::ORDERED
                    || (key == prop::START && node.props.get_bool(prop::ORDERED) == Some(true))
            }
            node::CODE_BLOCK => {
                key == prop::CONTENT
                    // `prop>` implies it.
                    || (key == prop::LANGUAGE
                        && node.props.get_str("haddock:block") == Some("property")
                        && node.props.get_str(key) == Some("haskell"))
            }
            node::LINK => key == prop::URL,
            node::IMAGE => matches!(key, prop::URL | prop::ALT),
            node::TABLE_CELL | node::TABLE_HEADER => {
                matches!(key, prop::COLSPAN | prop::ROWSPAN)
            }
            node::RAW_BLOCK | node::RAW_INLINE => matches!(key, prop::CONTENT | prop::FORMAT),
            "math_inline" | "math_display" => key == "math:source",
            "property" => key == "key",
            // Kept as text by the fallback for unknown kinds too.
            _ => key == prop::CONTENT,
        }
    }

    /// The `id` of a node that has no other way to express it, as an anchor.
    fn anchor(node: &Node) -> Option<Inline> {
        let id = node.props.get_str(prop::ID)?;
        (!id.is_empty()).then(|| Inline::Anchor(id.to_string(), NONE))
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
                | "math_display"
        )
    }

    fn string(node: &Node, key: &str) -> String {
        node.props.get_str(key).unwrap_or_default().to_string()
    }

    fn text(s: impl Into<String>) -> Vec<Inline> {
        let s = s.into();
        if s.is_empty() {
            Vec::new()
        } else {
            vec![Inline::Text(s, NONE)]
        }
    }

    /// Append, merging adjacent texts: they are escaped as a unit.
    fn append(out: &mut Vec<Inline>, inlines: impl IntoIterator<Item = Inline>) {
        for inline in inlines {
            match (out.last_mut(), inline) {
                (Some(Inline::Text(last, _)), Inline::Text(text, _)) => last.push_str(&text),
                (_, inline) => out.push(inline),
            }
        }
    }

    /// Content of a code or image node, with its markup if that was kept.
    fn content(node: &Node, key: &str) -> Vec<Inline> {
        match node.props.get_str("haddock:markup") {
            Some(markup) => parse_inlines(markup),
            None => text(string(node, key)),
        }
    }

    #[derive(Default)]
    struct Converter {
        warnings: Vec<FidelityWarning>,
    }

    impl Converter {
        fn unsupported(&mut self, node: &Node, message: &str) {
            let kind = node.kind.as_str();
            self.warnings.push(FidelityWarning::new(
                Severity::Major,
                WarningKind::UnsupportedNode(kind.to_string()),
                format!("{kind}: {message}"),
            ));
        }

        fn check_document(&mut self, doc: &Document) {
            self.check_props(&doc.content);
            let mut metadata: Vec<&String> = doc.metadata.iter().map(|(key, _)| key).collect();
            metadata.sort();
            for key in metadata {
                self.warnings.push(FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::UnsupportedProperty(key.clone()),
                    format!("Haddock has no document metadata: {key} is lost"),
                ));
            }
            for id in doc.resources.keys() {
                self.warnings.push(FidelityWarning::new(
                    Severity::Major,
                    WarningKind::ResourceFailed(id.clone()),
                    "Haddock can't embed resources",
                ));
            }
        }

        fn check_props(&mut self, node: &Node) {
            let mut lost: Vec<&String> = node
                .props
                .iter()
                .map(|(key, _)| key)
                .filter(|key| !key.starts_with("haddock:") && !is_known(node, key))
                .collect();
            lost.sort();
            for key in lost {
                self.warnings.push(FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::UnsupportedProperty(key.clone()),
                    format!("property {key} of {} is lost", node.kind.as_str()),
                ));
            }
        }

        fn blocks(&mut self, nodes: &[Node]) -> Vec<Block> {
            let mut out = Vec::new();
            for run in nodes.chunk_by(|a, b| is_inline(a) && is_inline(b)) {
                if is_inline(&run[0]) {
                    let inlines = self.inlines(run, false);
                    out.push(Block::Paragraph {
                        inlines,
                        span: NONE,
                    });
                } else {
                    self.block(&run[0], &mut out);
                }
            }
            out
        }

        fn block(&mut self, node: &Node, out: &mut Vec<Block>) {
            self.check_props(node);
            let span = NONE;
            let block = match node.kind.as_str() {
                node::HEADING => {
                    let level = node.props.get_int(prop::LEVEL).unwrap_or(1);
                    if !(1..=6).contains(&level) {
                        self.unsupported(node, "only levels 1 to 6 exist");
                    }
                    Block::Heading {
                        level: level.clamp(1, 6) as u8,
                        inlines: self.anchored(node, true),
                        span,
                    }
                }
                node::PARAGRAPH => Block::Paragraph {
                    inlines: self.anchored(node, false),
                    span,
                },
                node::CODE_BLOCK => match node.props.get_str("haddock:block") {
                    Some(style @ ("fenced" | "inline")) => Block::AtCodeBlock {
                        inlines: content(node, prop::CONTENT),
                        fenced: style == "fenced",
                        span,
                    },
                    Some("doctest") => Block::DocTest {
                        expression: string(node, "haddock:expression"),
                        result: node.props.get_str("haddock:result").map(str::to_string),
                        span,
                    },
                    Some("property") => Block::Property {
                        content: string(node, prop::CONTENT),
                        span,
                    },
                    _ => Block::CodeBlock {
                        content: string(node, prop::CONTENT),
                        span,
                    },
                },
                node::LIST => self.list(node),
                node::DEFINITION_LIST => self.definitions(node, out),
                node::TABLE => self.table(node, out),
                "property" if node.props.get_str("key") == Some("since") => Block::Since {
                    version: crate::collect_inline_text(&self.inlines(&node.children, true)),
                    span,
                },
                node::RAW_BLOCK if node.props.get_str(prop::FORMAT) == Some("haddock") => {
                    out.extend(crate::parse(&string(node, prop::CONTENT)).0.blocks);
                    return;
                }
                node::RAW_BLOCK => {
                    self.unsupported(node, "kept as a code block");
                    Block::CodeBlock {
                        content: string(node, prop::CONTENT),
                        span,
                    }
                }
                kind => {
                    if kind != node::DOCUMENT {
                        self.unsupported(node, "only its content is kept");
                    }
                    if let Some(content) = node.props.get_str(prop::CONTENT) {
                        out.push(Block::Paragraph {
                            inlines: text(content),
                            span,
                        });
                    }
                    out.extend(self.blocks(&node.children));
                    return;
                }
            };
            out.push(block);
        }

        fn list(&mut self, node: &Node) -> Block {
            let ordered = node.props.get_bool(prop::ORDERED).unwrap_or(false);
            let start = node.props.get_int(prop::START).unwrap_or(1).max(0);
            let items = node.children.iter().zip(start..).map(|(item, number)| {
                self.check_props(item);
                let blocks = if item.kind.as_str() == node::LIST_ITEM {
                    self.blocks(&item.children)
                } else {
                    self.blocks(std::slice::from_ref(item))
                };
                ListItem {
                    marker: marker(item, ordered, number),
                    blocks,
                    span: NONE,
                }
            });
            let items = items.collect();
            if ordered {
                Block::OrderedList { items, span: NONE }
            } else {
                Block::UnorderedList { items, span: NONE }
            }
        }

        fn definitions(&mut self, node: &Node, out: &mut Vec<Block>) -> Block {
            let mut items: Vec<DefinitionItem> = Vec::new();
            for child in &node.children {
                self.check_props(child);
                if child.kind.as_str() == node::DEFINITION_TERM {
                    items.push(DefinitionItem {
                        term_span: NONE,
                        term: self.inlines(&child.children, true),
                        colon: child.props.get_bool("haddock:colon").unwrap_or(true),
                        blocks: Vec::new(),
                        span: NONE,
                    });
                    continue;
                }
                let blocks = if child.kind.as_str() == node::DEFINITION_DESC {
                    self.blocks(&child.children)
                } else {
                    self.blocks(std::slice::from_ref(child))
                };
                match items.last_mut() {
                    Some(item) => item.blocks.extend(blocks),
                    None => out.extend(blocks),
                }
            }
            Block::DefinitionList { items, span: NONE }
        }

        fn table(&mut self, node: &Node, out: &mut Vec<Block>) -> Block {
            let mut header = Vec::new();
            let mut body = Vec::new();
            for child in &node.children {
                if child.kind.as_str() != node::TABLE_ROW {
                    self.check_props(child);
                }
                match child.kind.as_str() {
                    node::TABLE_HEAD => {
                        header.extend(child.children.iter().map(|row| self.row(row)));
                    }
                    node::TABLE_ROW => {
                        let is_header = body.is_empty()
                            && !child.children.is_empty()
                            && child
                                .children
                                .iter()
                                .all(|cell| cell.kind.as_str() == node::TABLE_HEADER);
                        let row = self.row(child);
                        if is_header { &mut header } else { &mut body }.push(row);
                    }
                    node::TABLE_BODY | node::TABLE_FOOT => {
                        body.extend(child.children.iter().map(|row| self.row(row)));
                    }
                    _ => {
                        self.unsupported(child, "moved before the table");
                        out.extend(self.blocks(&child.children));
                    }
                }
            }
            Block::Table {
                header,
                body,
                span: NONE,
            }
        }

        fn row(&mut self, row: &Node) -> TableRow {
            self.check_props(row);
            let cells = row.children.iter().map(|cell| {
                self.check_props(cell);
                let span = |key| {
                    let span = cell.props.get_int(key).unwrap_or(1);
                    usize::try_from(span).unwrap_or(1).max(1)
                };
                let mut inlines = Vec::new();
                self.cell(&cell.children, &mut inlines);
                TableCell {
                    inlines,
                    colspan: span(prop::COLSPAN),
                    rowspan: span(prop::ROWSPAN),
                    span: NONE,
                }
            });
            TableRow {
                cells: cells.collect(),
                span: NONE,
            }
        }

        /// Cells hold only inline markup; blocks become lines.
        fn cell(&mut self, nodes: &[Node], out: &mut Vec<Inline>) {
            for run in nodes.chunk_by(|a, b| is_inline(a) && is_inline(b)) {
                if !out.is_empty() {
                    append(out, text("\n"));
                }
                if is_inline(&run[0]) {
                    let inlines = self.inlines(run, false);
                    append(out, inlines);
                    continue;
                }
                let block = &run[0];
                self.check_props(block);
                if block.kind.as_str() != node::PARAGRAPH {
                    self.unsupported(block, "only its text is kept in a table cell");
                }
                if let Some(content) = block.props.get_str(prop::CONTENT) {
                    append(out, text(content));
                }
                let mut inner =
                    Vec::from_iter(anchor(block).filter(|_| {
                        matches!(block.kind.as_str(), node::PARAGRAPH | node::HEADING)
                    }));
                self.cell(&block.children, &mut inner);
                append(out, inner);
            }
        }

        /// The children, after the `id` as an anchor.
        fn anchored(&mut self, node: &Node, single_line: bool) -> Vec<Inline> {
            let mut out = Vec::from_iter(anchor(node));
            append(&mut out, self.inlines(&node.children, single_line));
            out
        }

        /// Within `single_line` markup, soft breaks become spaces.
        fn inlines(&mut self, nodes: &[Node], single_line: bool) -> Vec<Inline> {
            let mut out = Vec::new();
            for node in nodes {
                let inlines = self.inline(node, single_line);
                append(&mut out, inlines);
            }
            out
        }

        fn inline(&mut self, node: &Node, single_line: bool) -> Vec<Inline> {
            self.check_props(node);
            let empty = node.children.is_empty();
            if empty && matches!(node.kind.as_str(), node::STRONG | node::EMPHASIS) {
                self.unsupported(node, "it can't be empty and is left out");
                return Vec::new();
            }
            let span = NONE;
            let line_break = if single_line { " " } else { "\n" };
            vec![match node.kind.as_str() {
                node::TEXT => return text(string(node, prop::CONTENT)),
                node::SOFT_BREAK => return text(line_break),
                node::LINE_BREAK => {
                    self.unsupported(node, "written as a soft break");
                    return text(line_break);
                }
                node::STRONG => Inline::Strong(self.inlines(&node.children, true), span),
                node::EMPHASIS => Inline::Emphasis(self.inlines(&node.children, true), span),
                node::CODE => {
                    if let Some(module) = node.props.get_str("haddock:module") {
                        Inline::ModuleLink {
                            module: module.to_string(),
                            label: None,
                            span,
                        }
                    } else if let Some(quotes) = node.props.get_str("haddock:quotes") {
                        let namespace = node.props.get_str("haddock:namespace");
                        Inline::Identifier {
                            namespace: namespace.and_then(|s| s.chars().next()),
                            open: quotes.chars().next().unwrap_or('\''),
                            name: string(node, prop::CONTENT),
                            close: quotes.chars().next_back().unwrap_or('\''),
                            span,
                        }
                    } else {
                        Inline::Code(content(node, prop::CONTENT), span)
                    }
                }
                node::LINK => {
                    let url = string(node, prop::URL);
                    let mut label = self.inlines(&node.children, single_line);
                    let unlabeled = matches!(&label[..], [Inline::Text(t, _)] if *t == url);
                    let syntax = match node.props.get_str("haddock:syntax") {
                        Some("auto") if unlabeled => LinkSyntax::Auto,
                        Some("angle") => LinkSyntax::Angle,
                        Some("markdown") => LinkSyntax::Markdown,
                        _ if unlabeled || label.is_empty() => LinkSyntax::Angle,
                        _ => LinkSyntax::Markdown,
                    };
                    if unlabeled && syntax != LinkSyntax::Markdown {
                        label.clear();
                    }
                    Inline::Link {
                        url,
                        label,
                        syntax,
                        span,
                    }
                }
                node::IMAGE => {
                    let alt = content(node, prop::ALT);
                    let syntax = match node.props.get_str("haddock:syntax") {
                        Some("markdown") => ImageSyntax::Markdown,
                        None if !alt.is_empty() => ImageSyntax::Markdown,
                        _ => ImageSyntax::Angle,
                    };
                    Inline::Image {
                        url: string(node, prop::URL),
                        alt,
                        syntax,
                        span,
                    }
                }
                "math_inline" => Inline::MathInline(string(node, "math:source"), span),
                "math_display" => Inline::MathDisplay(string(node, "math:source"), span),
                node::SPAN if node.props.contains("haddock:module") => Inline::ModuleLink {
                    module: string(node, "haddock:module"),
                    label: Some(self.inlines(&node.children, single_line)),
                    span,
                },
                node::SPAN if node.props.contains("haddock:anchor") => {
                    Inline::Anchor(string(node, prop::ID), span)
                }
                node::RAW_INLINE if node.props.get_str(prop::FORMAT) == Some("haddock") => {
                    return parse_inlines(&string(node, prop::CONTENT));
                }
                _ => {
                    let mut out = Vec::new();
                    match anchor(node) {
                        Some(anchor) if node.kind.as_str() == node::SPAN => out.push(anchor),
                        _ => self.unsupported(node, "only its content is kept"),
                    }
                    append(&mut out, text(string(node, prop::CONTENT)));
                    append(&mut out, self.inlines(&node.children, single_line));
                    return out;
                }
            }]
        }
    }

    /// The marker as it was, if it suits the list, or else a default one.
    fn marker(item: &Node, ordered: bool, number: i64) -> ListMarker {
        let marker = item.props.get_str("haddock:marker").unwrap_or_default();
        let is_number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if !ordered {
            return match marker {
                "-" => ListMarker::Dash,
                _ => ListMarker::Asterisk,
            };
        }
        if let Some(digits) = marker.strip_suffix('.').filter(|s| is_number(s)) {
            return ListMarker::Dot(digits.to_string());
        }
        let digits = marker
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .filter(|s| is_number(s));
        ListMarker::Paren(digits.map_or_else(|| number.to_string(), str::to_string))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use rescribe_std::builder::*;

        fn emit_str(doc: &Document) -> String {
            String::from_utf8(emit(doc).unwrap().value).unwrap()
        }

        #[test]
        fn emits_standard_nodes() {
            let doc = doc(|d| {
                d.heading(2, |h| h.text("Title"))
                    .para(|p| p.strong(|s| s.text("b")).text(" ").em(|e| e.text("i")))
                    .para(|p| p.link("https://example.com", |l| l.text("click")))
                    .bullet_list(|l| l.item(|i| i.text("one")).item(|i| i.text("two")))
                    .ordered_list(|l| l.item(|i| i.text("1st")).item(|i| i.text("2nd")))
                    .code_block("print hi")
            });
            assert_eq!(
                emit_str(&doc),
                "== Title\n\n__b__ /i/\n\n[click](https://example.com)\n\n* one\n* two\n\n\
                 (1) 1st\n(2) 2nd\n\n> print hi\n"
            );
        }

        #[test]
        fn unsupported_nodes_keep_their_text_and_warn() {
            let quote = Node::new(node::BLOCKQUOTE).children([
                Node::new(node::PARAGRAPH).child(Node::new(node::TEXT).prop(prop::CONTENT, "a")),
                Node::new(node::PARAGRAPH).child(Node::new(node::TEXT).prop(prop::CONTENT, "b")),
            ]);
            let doc = Document::new().with_content(Node::new(node::DOCUMENT).child(quote));
            assert_eq!(emit_str(&doc), "a\n\nb\n");
            assert!(emit(&doc).unwrap().has_warnings());
        }

        #[test]
        fn translation_keeps_everything() {
            let input = "= A /b/\n\n- x\n\n    3. y\n\n[t] d\n\n@\na __b__\n@\n\n>>> e\nr\n\nprop> p\n\n\
                         @since 1.2\n\nv'f' \"M\" [l](\"N\") #a# <u l> <<i t>> ![/x/](y) \\(m\\)\n";
            let doc = super::super::parse(input).unwrap().value;
            assert_eq!(
                crate::parse(&emit_str(&doc)).0.strip_spans(),
                crate::parse(input).0.strip_spans()
            );
        }

        fn warnings(doc: &Document) -> Vec<WarningKind> {
            let warnings = emit(doc).unwrap().warnings;
            warnings.into_iter().map(|w| w.kind).collect()
        }

        fn document(blocks: impl IntoIterator<Item = Node>) -> Document {
            Document::new().with_content(Node::new(node::DOCUMENT).children(blocks))
        }

        fn paragraph(child: Node) -> Node {
            Node::new(node::PARAGRAPH).child(child)
        }

        fn string_node(kind: &str, key: &str, value: &str) -> Node {
            Node::new(kind).prop(key, value)
        }

        #[test]
        fn losses_are_reported() {
            let item = Node::new(node::LIST_ITEM).child(paragraph(string_node(
                node::TEXT,
                prop::CONTENT,
                "a",
            )));
            let list = Node::new(node::LIST).prop(prop::ORDERED, false).child(item);
            let math = string_node("math_inline", "math:source", "a/b");
            for blocks in [
                vec![paragraph(string_node(node::CODE, prop::CONTENT, "x"))],
                vec![list.clone(), list.clone()],
                vec![paragraph(Node::new(node::EMPHASIS).child(math))],
                vec![paragraph(Node::new(node::STRONG)).child(string_node(
                    node::TEXT,
                    prop::CONTENT,
                    "a",
                ))],
                vec![list.clone().prop(prop::TIGHT, true)],
                vec![list.clone().prop(prop::START, 3)],
                vec![Node::new(node::TABLE).child(
                    Node::new(node::TABLE_BODY).prop("html:class", "x").child(
                        Node::new(node::TABLE_ROW).child(
                            Node::new(node::TABLE_CELL).child(string_node(
                                node::TEXT,
                                prop::CONTENT,
                                "a",
                            )),
                        ),
                    ),
                )],
            ] {
                let doc = document(blocks);
                assert_eq!(warnings(&doc).len(), 1, "{}", emit_str(&doc));
            }
            assert_eq!(warnings(&document([list])).len(), 0);
        }

        #[test]
        fn metadata_and_resources_are_reported() {
            let mut doc = document([]);
            doc.metadata.set("title", "T");
            let id = doc.embed(rescribe_core::Resource::png(Vec::new()));
            assert!(matches!(
                &warnings(&doc)[..],
                [WarningKind::UnsupportedProperty(key), WarningKind::ResourceFailed(lost)]
                    if key == "title" && *lost == id
            ));
        }

        #[test]
        fn ids_become_anchors() {
            let heading = Node::new(node::HEADING)
                .prop(prop::LEVEL, 1)
                .child(string_node(node::TEXT, prop::CONTENT, "T"));
            let doc = document([heading.clone().prop(prop::ID, "here")]);
            assert_eq!(emit_str(&doc), "= #here#T\n");
            assert!(warnings(&doc).is_empty());
            let doc = document([heading.prop(prop::ID, "not here")]);
            assert_eq!(emit_str(&doc), "= T\n");
            assert_eq!(warnings(&doc).len(), 1);
        }

        #[test]
        fn spans_cover_their_construct() {
            let input = "* one\n  two\n\n[t]: d\n";
            let doc = super::super::parse(input).unwrap().value;
            let source = |path: &[usize]| {
                let node = path.iter().fold(&doc.content, |n, &i| &n.children[i]);
                let span = node.span.unwrap();
                &input[span.start..span.end]
            };
            assert_eq!(source(&[0, 0, 0, 0]), "one");
            assert_eq!(source(&[0, 0, 0, 1]), "\n");
            assert_eq!(source(&[0, 0, 0, 2]), "  two");
            assert_eq!(source(&[1, 0]), "[t]:");
            assert_eq!(source(&[1, 1]), "d");
        }
    }
}

pub use read::{parse, parse_with_options};
pub use write::{emit, emit_with_options};
