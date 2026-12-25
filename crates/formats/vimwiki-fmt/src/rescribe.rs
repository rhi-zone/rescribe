//! AST<->`rescribe::Document` translation for VimWiki.
//!
//! What the IR has no concept for travels in `vimwiki:` properties, or as verbatim source in raw
//! nodes of format `vimwiki`; `emit` reads both back.

/// Kinds and property of the math nodes, as defined by `rescribe-math`.
const MATH_INLINE: &str = "math_inline";
const MATH_DISPLAY: &str = "math_display";
const MATH_SOURCE: &str = "math:source";

const FORMAT: &str = "vimwiki";
/// On a styled node: name of the HTML tag it was written with. On a line break: the whole tag.
const HTML: &str = "vimwiki:html";

mod read {
    use super::{FORMAT, HTML, MATH_DISPLAY, MATH_INLINE, MATH_SOURCE};
    use crate::ast::html_tag;
    use crate::block::MAX_NESTING;
    use crate::*;
    use rescribe_core::{
        ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, Properties,
        Severity as Fidelity, Span as IrSpan, WarningKind,
    };
    use rescribe_format_api::Parse as _;
    use rescribe_std::{node, prop};

    /// Parse VimWiki markup.
    pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
        parse_with_options(input, &ParseOptions::default())
    }

    /// Parse VimWiki markup with custom options.
    pub fn parse_with_options(
        input: &str,
        _options: &ParseOptions,
    ) -> Result<ConversionResult<Document>, ParseError> {
        let (doc, diagnostics) = VimwikiDoc::parse(input.as_bytes());
        let warnings: Vec<FidelityWarning> = diagnostics
            .into_iter()
            .map(|d| {
                let span = ir_span(d.span);
                let kind = WarningKind::Simplified(d.code.to_string());
                FidelityWarning::new(Fidelity::Minor, kind, d.message).at(span)
            })
            .collect();
        let mut t = Translator::default();
        let mut children = Vec::new();
        let mut last_leading = None;
        let mut leading = true;
        for block in &doc.blocks {
            leading &= matches!(block, Block::Placeholder { .. });
            if leading
                && let Block::Placeholder { kind, value, .. } = block
                && last_leading < Some(*kind as usize)
            {
                // Where and in the order `emit` writes them, so metadata alone says it all.
                last_leading = Some(*kind as usize);
                t.metadata(*kind, value.as_deref());
            } else {
                leading = false;
                children.push(t.block(block, None));
            }
        }
        let document = Document::new()
            .with_content(Node::new(node::DOCUMENT).children(children))
            .with_metadata(t.metadata);
        Ok(ConversionResult::with_warnings(document, warnings))
    }

    fn ir_span(span: Span) -> IrSpan {
        IrSpan {
            start: span.start,
            end: span.end,
        }
    }

    fn node_at(kind: &str, span: Span) -> Node {
        Node::new(kind).span(ir_span(span))
    }

    fn text_node(text: &str, span: Span) -> Node {
        node_at(node::TEXT, span).prop(prop::CONTENT, text)
    }

    /// A node holding the VimWiki source of `block`.
    fn verbatim(kind: &str, block: &Block, span: Span) -> Node {
        node_at(kind, span)
            .prop(prop::FORMAT, FORMAT)
            .prop(prop::CONTENT, emit::source(block))
    }

    fn center(n: Node, centered: bool) -> Node {
        if centered {
            n.prop(prop::STYLE_ALIGN, "center")
        } else {
            n
        }
    }

    fn align_name(align: ColumnAlign) -> &'static str {
        match align {
            ColumnAlign::Default => "default",
            ColumnAlign::Left => "left",
            ColumnAlign::Center => "center",
            ColumnAlign::Right => "right",
        }
    }

    /// Kind of the node that a pair of HTML tags stands for.
    fn styled_kind(tag: &str) -> Option<&'static str> {
        Some(match tag.to_ascii_lowercase().as_str() {
            "b" | "strong" => node::STRONG,
            "i" | "em" => node::EMPHASIS,
            "s" => node::STRIKEOUT,
            "u" => node::UNDERLINE,
            "sub" => node::SUBSCRIPT,
            "sup" => node::SUPERSCRIPT,
            _ => return None,
        })
    }

    #[derive(Default)]
    struct Translator {
        metadata: Properties,
    }

    impl Translator {
        /// The first placeholder of a kind sets the document's metadata.
        fn metadata(&mut self, kind: PlaceholderKind, value: Option<&str>) {
            let key = match kind {
                PlaceholderKind::Title => prop::TITLE,
                PlaceholderKind::Date => prop::DATE,
                PlaceholderKind::Template => "vimwiki:template",
                PlaceholderKind::NoHtml => "vimwiki:nohtml",
            };
            if self.metadata.contains(key) {
                return;
            }
            if kind == PlaceholderKind::NoHtml {
                self.metadata.set(key, true);
            } else {
                self.metadata.set(key, value.unwrap_or_default());
            }
        }

        fn comment(&self, node_kind: &str, style: CommentStyle, text: &str, span: Span) -> Node {
            let block = Block::Comment {
                style,
                text: text.to_string(),
                span,
            };
            verbatim(node_kind, &block, span)
        }

        fn placeholder(
            &mut self,
            node_kind: &str,
            kind: PlaceholderKind,
            value: &Option<String>,
            span: Span,
        ) -> Node {
            self.metadata(kind, value.as_deref());
            let block = Block::Placeholder {
                kind,
                value: value.clone(),
                span,
            };
            verbatim(node_kind, &block, span)
        }

        fn blocks(&mut self, blocks: &[Block], item_column: Option<usize>) -> Vec<Node> {
            blocks.iter().map(|b| self.block(b, item_column)).collect()
        }

        /// `item_column` is the marker column of the enclosing list item.
        fn block(&mut self, block: &Block, item_column: Option<usize>) -> Node {
            match block {
                Block::Paragraph { inlines, span } => {
                    node_at(node::PARAGRAPH, *span).children(self.inlines(inlines))
                }
                Block::Heading {
                    level,
                    centered,
                    inlines,
                    span,
                } => {
                    let n = node_at(node::HEADING, *span)
                        .prop(prop::LEVEL, *level as i64)
                        .children(self.inlines(inlines));
                    center(n, *centered)
                }
                Block::CodeBlock {
                    attributes,
                    content,
                    span,
                } => {
                    let n = lines_node(node::CODE_BLOCK, prop::CONTENT, content, *span);
                    match (block.language(), attributes) {
                        (Some(language), _) => n.prop(prop::LANGUAGE, language),
                        (None, Some(attributes)) => n.prop("vimwiki:attributes", &**attributes),
                        (None, None) => n,
                    }
                }
                Block::MathBlock {
                    environment,
                    content,
                    span,
                } => {
                    let n = lines_node(MATH_DISPLAY, MATH_SOURCE, content, *span);
                    match environment {
                        Some(environment) => n.prop("vimwiki:environment", &**environment),
                        None => n,
                    }
                }
                Block::Blockquote {
                    style,
                    blocks,
                    span,
                } => {
                    let n = node_at(node::BLOCKQUOTE, *span).children(self.blocks(blocks, None));
                    match style {
                        QuoteStyle::Arrow => n,
                        QuoteStyle::Indented => n.prop("vimwiki:quote-style", "indented"),
                    }
                }
                Block::List {
                    ordered,
                    indent,
                    items,
                    span,
                } => {
                    let mut n = node_at(node::LIST, *span).prop(prop::ORDERED, *ordered);
                    if *indent != item_column.map_or(0, |c| c + 2) {
                        n = n.prop("vimwiki:indent", *indent as i64);
                    }
                    let first = items.first().map_or("", |i| i.marker.as_str());
                    if let Ok(start) = first.trim_end_matches(['.', ')']).parse::<i64>()
                        && start != 1
                    {
                        n = n.prop(prop::START, start);
                    }
                    let mut children = Vec::with_capacity(items.len());
                    for (i, item) in items.iter().enumerate() {
                        children.push(self.item(item, *ordered, i + 1, *indent));
                    }
                    n.children(children)
                }
                Block::Table {
                    centered,
                    rows,
                    span,
                } => center(self.table(rows, *span), *centered),
                Block::HorizontalRule { span } => node_at(node::HORIZONTAL_RULE, *span),
                Block::DefinitionList { items, span } => {
                    let mut children = Vec::new();
                    for item in items {
                        if !item.term.is_empty() {
                            children.push(
                                Node::new(node::DEFINITION_TERM).children(self.inlines(&item.term)),
                            );
                        }
                        for definition in &item.definitions {
                            let content = Node::new(node::PARAGRAPH)
                                .children(self.inlines(&definition.inlines));
                            let mut n =
                                node_at(node::DEFINITION_DESC, definition.span).child(content);
                            if !definition.on_term_line {
                                n = n.prop("vimwiki:own-line", true);
                            }
                            children.push(n);
                        }
                    }
                    node_at(node::DEFINITION_LIST, *span).children(children)
                }
                Block::PlainHtml { html, span } => node_at(node::RAW_BLOCK, *span)
                    .prop(prop::FORMAT, "html")
                    .prop(prop::CONTENT, &**html),
                Block::Comment { style, text, span } => {
                    self.comment(node::RAW_BLOCK, *style, text, *span)
                }
                Block::Placeholder { kind, value, span } => {
                    self.placeholder(node::RAW_BLOCK, *kind, value, *span)
                }
            }
        }

        fn item(&mut self, item: &ListItem, ordered: bool, number: usize, column: usize) -> Node {
            let mut n = node_at(node::LIST_ITEM, item.span)
                .children(self.blocks(&item.blocks, Some(column)));
            let default = if ordered {
                item.marker == format!("{number}.")
            } else {
                item.marker == "*"
            };
            if !default {
                n = n.prop("vimwiki:marker", &*item.marker);
            }
            if let Some(checked) = item.checked() {
                n = n.prop(prop::CHECKED, checked);
            }
            match item.checkbox {
                Some(c) if !matches!(c, ' ' | 'X') => n.prop("vimwiki:checkbox", c.to_string()),
                _ => n,
            }
        }

        fn table(&mut self, rows: &[TableRow], span: Span) -> Node {
            let columns = table::columns(rows);
            let last_separator = rows
                .iter()
                .rposition(|row| matches!(row, TableRow::Separator { .. }));
            let is_cells = |r: usize| matches!(rows.get(r), None | Some(TableRow::Cells { .. }));
            // Where `emit` puts the last separator: below the header cells, or first without any.
            let implied = |r: usize| {
                Some(r) == last_separator && (r == 0 || is_cells(r - 1) && is_cells(r + 1))
            };
            let mut children = Vec::new();
            for (r, (row, resolved)) in rows.iter().zip(table::grid(rows)).enumerate() {
                match row {
                    TableRow::Cells { span, .. } => {
                        let Some(resolved) = resolved else { continue };
                        let mut cells = Vec::with_capacity(resolved.cells.len());
                        for cell in &resolved.cells {
                            cells.push(self.cell(cell, resolved.header));
                        }
                        children.push(node_at(node::TABLE_ROW, *span).children(cells));
                    }
                    TableRow::Separator { .. } if implied(r) => {}
                    TableRow::Separator { span, .. } => {
                        let block = Block::Table {
                            centered: false,
                            rows: vec![row.clone()],
                            span: *span,
                        };
                        children.push(verbatim(node::RAW_BLOCK, &block, *span));
                    }
                    TableRow::Comment { style, text, span } => {
                        children.push(self.comment(node::RAW_BLOCK, *style, text, *span));
                    }
                    TableRow::Placeholder { kind, value, span } => {
                        children.push(self.placeholder(node::RAW_BLOCK, *kind, value, *span));
                    }
                }
            }
            let table = node_at(node::TABLE, span).children(children);
            if last_separator.is_none() {
                return table;
            }
            // Cells carry their column's alignment, but a covered cell has no node to carry it.
            let names: Vec<&str> = columns.iter().map(|c| align_name(*c)).collect();
            table.prop("vimwiki:columns", names.join(" "))
        }

        fn cell(&mut self, cell: &table::GridCell<'_>, header: bool) -> Node {
            let kind = if header {
                node::TABLE_HEADER
            } else {
                node::TABLE_CELL
            };
            let mut children = Vec::new();
            if let Some(marker) = cell.literal {
                children.push(text_node(marker, cell.cell.span));
            }
            children.extend(self.inlines(&cell.cell.inlines));
            let mut n = node_at(kind, cell.cell.span).children(children);
            if cell.colspan > 1 {
                n = n.prop(prop::COLSPAN, cell.colspan as i64);
            }
            if cell.rowspan > 1 {
                n = n.prop(prop::ROWSPAN, cell.rowspan as i64);
            }
            match cell.align {
                ColumnAlign::Default => n,
                align => n.prop(prop::STYLE_ALIGN, align_name(align)),
            }
        }

        /// Pairs of HTML tags that stand for a style become a node; the others stay raw.
        fn inlines(&mut self, inlines: &[Inline]) -> Vec<Node> {
            let mut out: Vec<Node> = Vec::with_capacity(inlines.len());
            // Position in `out` and name of each opening tag that may still be paired.
            let mut open: Vec<(usize, &str, Span)> = Vec::new();
            for inline in inlines {
                if let Inline::Html(source, span) = inline
                    && let Some((name, closing)) = html_tag(source)
                    && let Some(kind) = styled_kind(name)
                {
                    if !closing {
                        if open.len() < MAX_NESTING {
                            open.push((out.len(), name, *span));
                        }
                    } else if let Some(opener) = open.iter().rposition(|(_, n, _)| *n == name) {
                        let (at, _, start) = open[opener];
                        open.truncate(opener);
                        let children = out.split_off(at + 1);
                        out[at] = node_at(kind, Span::new(start.start, span.end))
                            .prop(HTML, name)
                            .children(children);
                        continue;
                    }
                }
                let n = self.inline(inline);
                out.push(n);
            }
            out
        }

        fn styled(&mut self, kind: &str, children: &[Inline], span: Span) -> Node {
            node_at(kind, span).children(self.inlines(children))
        }

        fn inline(&mut self, inline: &Inline) -> Node {
            match inline {
                Inline::Text(text, span) => text_node(text, *span),
                Inline::SoftBreak(span) => node_at(node::SOFT_BREAK, *span),
                Inline::Bold(c, span) => self.styled(node::STRONG, c, *span),
                Inline::Italic(c, span) => self.styled(node::EMPHASIS, c, *span),
                Inline::Strikethrough(c, span) => self.styled(node::STRIKEOUT, c, *span),
                Inline::Superscript(c, span) => self.styled(node::SUPERSCRIPT, c, *span),
                Inline::Subscript(c, span) => self.styled(node::SUBSCRIPT, c, *span),
                Inline::Code(code, delimiter, span) => {
                    let n = node_at(node::CODE, *span).prop(prop::CONTENT, &**code);
                    match delimiter {
                        CodeDelimiter::Backtick => n,
                        CodeDelimiter::Braces => n.prop("vimwiki:code-delimiter", "braces"),
                    }
                }
                Inline::Math(math, span) => node_at(MATH_INLINE, *span).prop(MATH_SOURCE, &**math),
                Inline::Link {
                    url,
                    description,
                    span,
                } => {
                    let n = node_at(node::LINK, *span).prop(prop::URL, &**url);
                    match description {
                        Some(description) => n.children(self.inlines(description)),
                        None => n
                            .prop("vimwiki:link-style", "plain")
                            .child(text_node(url, *span)),
                    }
                }
                Inline::Url(url, span) => node_at(node::LINK, *span)
                    .prop(prop::URL, &**url)
                    .prop("vimwiki:link-style", "raw")
                    .child(text_node(url, *span)),
                Inline::Image {
                    url,
                    alt,
                    style,
                    span,
                } => {
                    let mut n = node_at(node::IMAGE, *span).prop(prop::URL, &**url);
                    if let Some(alt) = alt {
                        n = n.prop(prop::ALT, &**alt);
                    }
                    if let Some(style) = style {
                        n = n.prop("vimwiki:style", &**style);
                    }
                    n
                }
                Inline::Tags(tags, span) => {
                    let mut children = Vec::new();
                    for tag in tags {
                        if !children.is_empty() {
                            children.push(text_node(" ", *span));
                        }
                        children.push(
                            node_at(node::SPAN, *span)
                                .prop(prop::CLASSES, "tag")
                                .child(text_node(tag, *span)),
                        );
                    }
                    node_at(node::SPAN, *span)
                        .prop("vimwiki:tags", tags.join(":"))
                        .children(children)
                }
                Inline::Html(tag, span) => match tag.to_ascii_lowercase().as_str() {
                    "<br>" | "<br/>" | "<br />" => {
                        let n = node_at(node::LINE_BREAK, *span);
                        if tag == "<br>" {
                            n
                        } else {
                            n.prop(HTML, &**tag)
                        }
                    }
                    _ => node_at(node::RAW_INLINE, *span)
                        .prop(prop::FORMAT, "html")
                        .prop(prop::CONTENT, &**tag),
                },
                Inline::Keyword(word, span) => node_at(node::SPAN, *span)
                    .prop(prop::CLASSES, "todo")
                    .prop("vimwiki:keyword", true)
                    .child(text_node(word, *span)),
                Inline::Comment { style, text, span } => {
                    self.comment(node::RAW_INLINE, *style, text, *span)
                }
                Inline::Placeholder { kind, value, span } => {
                    self.placeholder(node::RAW_INLINE, *kind, value, *span)
                }
            }
        }
    }

    /// A code or math block.
    fn lines_node(kind: &str, key: &str, content: &str, span: Span) -> Node {
        let n = node_at(kind, span).prop(key, content.strip_suffix('\n').unwrap_or(content));
        // Readers disagree on whether the content ends with a line terminator, so a final blank
        // line is recorded explicitly.
        if content == "\n" || content.ends_with("\n\n") {
            n.prop("vimwiki:blank-line", true)
        } else {
            n
        }
    }
}

mod write {
    use super::{FORMAT, HTML, MATH_DISPLAY, MATH_INLINE, MATH_SOURCE};
    use crate::*;
    use rescribe_core::{
        ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node,
        Severity as Fidelity, WarningKind,
    };
    use rescribe_format_api::Emit as _;
    use rescribe_std::{node, prop};

    const SPAN: Span = Span::NONE;

    /// Emit a document as VimWiki markup.
    pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        emit_with_options(doc, &EmitOptions::default())
    }

    /// Emit a document as VimWiki markup with custom options.
    pub fn emit_with_options(
        doc: &Document,
        _options: &EmitOptions,
    ) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        let mut t = Translator::default();
        let mut content = Vec::new();
        t.blocks(&doc.content.children, Place::Top, &mut content);
        let mut blocks = t.metadata(doc);
        blocks.append(&mut content);
        for id in doc.resources.keys() {
            t.warnings.push(FidelityWarning::new(
                Fidelity::Major,
                WarningKind::ResourceFailed(id.clone()),
                "vimwiki cannot embed resources",
            ));
        }

        let wiki = VimwikiDoc { blocks, span: SPAN };
        let output = wiki.emit();
        for i in emit::misread_blocks(&wiki, &String::from_utf8_lossy(&output)) {
            let source = emit::source(&wiki.blocks[i]);
            let excerpt: String = source.chars().take(60).collect();
            t.warnings.push(FidelityWarning::new(
                Fidelity::Major,
                WarningKind::Simplified("vimwiki:ambiguous".to_string()),
                format!("vimwiki has no escapes, and this reads back differently: {excerpt}"),
            ));
        }
        Ok(ConversionResult::with_warnings(output, t.warnings))
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Place {
        Top,
        Quote,
        Item { column: usize },
    }

    #[derive(Default)]
    struct Translator {
        warnings: Vec<FidelityWarning>,
        /// Placeholders that stand in the content rather than only in the metadata.
        placed: Vec<(PlaceholderKind, String)>,
    }

    fn string(node: &Node, key: &str) -> String {
        node.props.get_str(key).unwrap_or_default().to_string()
    }

    fn is_inline(node: &Node) -> bool {
        matches!(
            node.kind.as_str(),
            node::TEXT
                | node::STRONG
                | node::EMPHASIS
                | node::STRIKEOUT
                | node::UNDERLINE
                | node::SUPERSCRIPT
                | node::SUBSCRIPT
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
                | MATH_INLINE
        )
    }

    fn align(name: Option<&str>) -> ColumnAlign {
        match name {
            Some("left") => ColumnAlign::Left,
            Some("center") => ColumnAlign::Center,
            Some("right") => ColumnAlign::Right,
            _ => ColumnAlign::Default,
        }
    }

    /// Lines of a code or math block.
    fn lines(node: &Node, key: &str) -> String {
        let mut content = string(node, key);
        if !content.is_empty() && !content.ends_with('\n') {
            content.push('\n');
        }
        if node.props.get_bool("vimwiki:blank-line") == Some(true) {
            content.push('\n');
        }
        content
    }

    /// Text of a node and everything in it.
    fn text_of(node: &Node, out: &mut String) {
        for key in [prop::CONTENT, MATH_SOURCE] {
            if let Some(text) = node.props.get_str(key) {
                out.push_str(text);
            }
        }
        for child in &node.children {
            if !is_inline(child) && !out.is_empty() {
                out.push(' ');
            }
            text_of(child, out);
        }
    }

    fn html(tag: &str) -> Inline {
        Inline::Html(tag.to_string(), SPAN)
    }

    impl Translator {
        fn unsupported(&mut self, node: &Node, message: &str) {
            let kind = WarningKind::UnsupportedNode(node.kind.to_string());
            let message = format!("{}: {message}", node.kind);
            self.warnings
                .push(FidelityWarning::new(Fidelity::Major, kind, message));
        }

        fn lost(&mut self, property: &str, message: &str) {
            let kind = WarningKind::UnsupportedProperty(property.to_string());
            self.warnings
                .push(FidelityWarning::new(Fidelity::Minor, kind, message));
        }

        /// Warn when `node` has a property that vimwiki cannot express.
        fn check_props(&mut self, node: &Node, keys: &[&str]) {
            for key in keys {
                if node.props.contains(key) {
                    let message = format!("vimwiki has no {key} for a {}", node.kind);
                    self.lost(key, &message);
                }
            }
        }

        /// Placeholders for the metadata that the content does not already set.
        fn metadata(&mut self, doc: &Document) -> Vec<Block> {
            let mut blocks = Vec::new();
            let mut others: Vec<&String> = Vec::new();
            for (key, _) in doc.metadata.iter() {
                match key.as_str() {
                    prop::TITLE | prop::DATE if doc.metadata.get_str(key).is_some() => {}
                    "vimwiki:template" | "vimwiki:nohtml" => {}
                    _ => others.push(key),
                }
            }
            others.sort();
            for key in others {
                self.lost(key, &format!("vimwiki has no placeholder for {key}"));
            }
            for (key, kind) in [
                (prop::TITLE, PlaceholderKind::Title),
                (prop::DATE, PlaceholderKind::Date),
                ("vimwiki:template", PlaceholderKind::Template),
                ("vimwiki:nohtml", PlaceholderKind::NoHtml),
            ] {
                let value = match doc.metadata.get_str(key) {
                    Some(value) => value.replace('\n', " ").trim().to_string(),
                    None if doc.metadata.get_bool(key) == Some(true) => String::new(),
                    None => continue,
                };
                if self.placed.contains(&(kind, value.clone())) {
                    continue;
                }
                blocks.push(Block::Placeholder {
                    kind,
                    value: (!value.is_empty()).then_some(value),
                    span: SPAN,
                });
            }
            blocks
        }

        /// Blocks of a raw node that holds VimWiki source.
        fn raw(&mut self, node: &Node) -> Option<Vec<Block>> {
            if node.props.get_str(prop::FORMAT) != Some(FORMAT) {
                return None;
            }
            let (doc, _) = parse::parse(&string(node, prop::CONTENT));
            let blocks = doc.strip_spans().blocks;
            for block in &blocks {
                if let Block::Placeholder { kind, value, .. } = block {
                    self.placed.push((*kind, value.clone().unwrap_or_default()));
                }
            }
            Some(blocks)
        }

        fn raw_inlines(&mut self, node: &Node, out: &mut Vec<Inline>) {
            let content = string(node, prop::CONTENT);
            if let Some(blocks) = self.raw(node) {
                for block in blocks {
                    match block {
                        Block::Comment { style, text, .. } => out.push(Inline::Comment {
                            style,
                            text,
                            span: SPAN,
                        }),
                        Block::Placeholder { kind, value, .. } => out.push(Inline::Placeholder {
                            kind,
                            value,
                            span: SPAN,
                        }),
                        Block::Paragraph { inlines, .. } => out.extend(inlines),
                        _ => {
                            self.unsupported(node, "a raw block among inlines became text");
                            out.push(Inline::Text(content.clone(), SPAN));
                        }
                    }
                }
                return;
            }
            if node.props.get_str(prop::FORMAT) == Some("html")
                && let (doc, _) = parse::parse(&content)
                && let [Block::Paragraph { inlines, .. }] = &doc.strip_spans().blocks[..]
                && inlines.iter().all(|i| matches!(i, Inline::Html(..)))
            {
                out.extend_from_slice(inlines);
                return;
            }
            self.unsupported(node, "raw content was written as code");
            out.push(Inline::Code(content, CodeDelimiter::Backtick, SPAN));
        }

        fn blocks(&mut self, nodes: &[Node], place: Place, out: &mut Vec<Block>) {
            let mut rest = nodes;
            while let Some(first) = rest.first() {
                let run = rest.iter().take_while(|n| is_inline(n)).count();
                if run > 0 {
                    out.push(Block::Paragraph {
                        inlines: self.inlines(&rest[..run]),
                        span: SPAN,
                    });
                    rest = &rest[run..];
                } else {
                    self.block(first, place, out);
                    rest = &rest[1..];
                }
            }
        }

        fn block(&mut self, node: &Node, place: Place, out: &mut Vec<Block>) {
            let kind = node.kind.as_str();
            if kind == node::RAW_BLOCK
                && let Some(blocks) = self.raw(node)
            {
                out.extend(blocks);
                return;
            }
            let representable = match place {
                Place::Top => true,
                Place::Quote => matches!(kind, node::PARAGRAPH | node::BLOCKQUOTE),
                Place::Item { .. } => !matches!(
                    kind,
                    node::HEADING
                        | node::BLOCKQUOTE
                        | node::HORIZONTAL_RULE
                        | node::DEFINITION_LIST
                ),
            };
            if !representable {
                self.unsupported(
                    node,
                    "vimwiki cannot nest this block here; it reads as text",
                );
            }
            let centered = node.props.get_str(prop::STYLE_ALIGN) == Some("center");
            let block = match kind {
                node::PARAGRAPH => {
                    self.check_props(node, &[prop::STYLE_ALIGN]);
                    Block::Paragraph {
                        inlines: self.inlines(&node.children),
                        span: SPAN,
                    }
                }
                node::HEADING => {
                    let level = node.props.get_int(prop::LEVEL).unwrap_or(1);
                    if !(1..=6).contains(&level) {
                        self.lost(prop::LEVEL, "vimwiki has heading levels 1 to 6");
                    }
                    if !centered {
                        self.check_props(node, &[prop::STYLE_ALIGN]);
                    }
                    Block::Heading {
                        level: level.clamp(1, 6) as usize,
                        centered,
                        inlines: self.flat(&node.children),
                        span: SPAN,
                    }
                }
                node::CODE_BLOCK => Block::CodeBlock {
                    attributes: node
                        .props
                        .get_str("vimwiki:attributes")
                        .or(node.props.get_str(prop::LANGUAGE))
                        .filter(|a| !a.is_empty())
                        .map(str::to_string),
                    content: lines(node, prop::CONTENT),
                    span: SPAN,
                },
                MATH_DISPLAY => Block::MathBlock {
                    environment: node
                        .props
                        .get_str("vimwiki:environment")
                        .map(str::to_string),
                    content: lines(node, MATH_SOURCE),
                    span: SPAN,
                },
                node::BLOCKQUOTE => {
                    let indented = node.props.get_str("vimwiki:quote-style") == Some("indented");
                    let mut blocks = Vec::new();
                    self.blocks(&node.children, Place::Quote, &mut blocks);
                    Block::Blockquote {
                        style: if indented {
                            QuoteStyle::Indented
                        } else {
                            QuoteStyle::Arrow
                        },
                        blocks,
                        span: SPAN,
                    }
                }
                node::LIST => self.list(node, place),
                node::TABLE => {
                    for caption in &node.children {
                        if caption.kind.as_str() == node::CAPTION {
                            self.unsupported(caption, "written as a paragraph above the table");
                            out.push(Block::Paragraph {
                                inlines: self.flat(&caption.children),
                                span: SPAN,
                            });
                        }
                    }
                    Block::Table {
                        centered,
                        rows: self.table_rows(node),
                        span: SPAN,
                    }
                }
                node::HORIZONTAL_RULE => Block::HorizontalRule { span: SPAN },
                node::DEFINITION_LIST => self.definition_list(node),
                node::RAW_BLOCK => {
                    let content = string(node, prop::CONTENT);
                    if node.props.get_str(prop::FORMAT) == Some("html") {
                        out.extend(content.split('\n').map(|html| Block::PlainHtml {
                            html: if html.is_empty() || html.starts_with(' ') {
                                html.to_string()
                            } else {
                                format!(" {html}")
                            },
                            span: SPAN,
                        }));
                        return;
                    }
                    self.unsupported(node, "raw content was written as a code block");
                    Block::CodeBlock {
                        attributes: None,
                        content: lines(node, prop::CONTENT),
                        span: SPAN,
                    }
                }
                _ => {
                    if !matches!(kind, node::DIV | node::DOCUMENT) {
                        self.unsupported(node, "only its content was kept");
                    }
                    if let Some(content) = node.props.get_str(prop::CONTENT) {
                        out.push(Block::Paragraph {
                            inlines: vec![Inline::Text(content.to_string(), SPAN)],
                            span: SPAN,
                        });
                    }
                    self.blocks(&node.children, place, out);
                    return;
                }
            };
            out.push(block);
        }

        fn list(&mut self, node: &Node, place: Place) -> Block {
            let ordered = node.props.get_bool(prop::ORDERED).unwrap_or(false);
            let start = node.props.get_int(prop::START).unwrap_or(1);
            let indent = match (node.props.get_int("vimwiki:indent"), place) {
                (Some(indent), _) => indent.max(0) as usize,
                (None, Place::Item { column }) => column + 2,
                (None, _) => 0,
            };
            let mut items = Vec::new();
            for (i, item) in node.children.iter().enumerate() {
                let marker = match item.props.get_str("vimwiki:marker") {
                    Some(marker) => marker.to_string(),
                    None if ordered => format!("{}.", start.saturating_add(i as i64).max(0)),
                    None => "*".to_string(),
                };
                let checkbox = match item.props.get_str("vimwiki:checkbox") {
                    Some(symbol) => symbol.chars().next(),
                    None => item
                        .props
                        .get_bool(prop::CHECKED)
                        .map(|checked| if checked { 'X' } else { ' ' }),
                };
                let mut blocks = Vec::new();
                let place = Place::Item { column: indent };
                self.blocks(&item.children, place, &mut blocks);
                items.push(ListItem {
                    marker,
                    checkbox,
                    blocks,
                    span: SPAN,
                });
            }
            Block::List {
                ordered,
                indent,
                items,
                span: SPAN,
            }
        }

        /// Inlines for a construct that vimwiki limits to one line.
        fn flat(&mut self, nodes: &[Node]) -> Vec<Inline> {
            let mut out: Vec<Inline> = Vec::new();
            for (i, node) in nodes.iter().enumerate() {
                if is_inline(node) {
                    self.inline(node, &mut out);
                    continue;
                }
                if node.kind.as_str() == node::RAW_BLOCK
                    && node.props.get_str(prop::FORMAT) == Some(FORMAT)
                {
                    self.raw_inlines(node, &mut out);
                    continue;
                }
                if i > 0 {
                    out.push(Inline::Text(" ".to_string(), SPAN));
                }
                if node.kind.as_str() == node::PARAGRAPH {
                    if i > 0 {
                        self.unsupported(node, "joined with what precedes it on one line");
                    }
                    out.extend(self.inlines(&node.children));
                } else {
                    self.unsupported(node, "a nested block was written as plain text");
                    let mut text = String::new();
                    text_of(node, &mut text);
                    out.push(Inline::Text(text.replace('\n', " "), SPAN));
                }
            }
            emit::settle_delimiters(out)
        }

        fn definition_list(&mut self, node: &Node) -> Block {
            let mut items: Vec<DefinitionItem> = Vec::new();
            for child in &node.children {
                let inlines = self.flat(&child.children);
                let is_term = child.kind.as_str() == node::DEFINITION_TERM;
                if is_term || items.is_empty() {
                    items.push(DefinitionItem {
                        term: Vec::new(),
                        definitions: Vec::new(),
                        span: SPAN,
                    });
                }
                let Some(item) = items.last_mut() else {
                    continue;
                };
                if is_term {
                    item.term = inlines;
                } else {
                    let own_line = child.props.get_bool("vimwiki:own-line") == Some(true);
                    item.definitions.push(Definition {
                        on_term_line: !own_line && item.definitions.is_empty(),
                        inlines,
                        span: SPAN,
                    });
                }
            }
            Block::DefinitionList { items, span: SPAN }
        }

        fn table_rows(&mut self, table: &Node) -> Vec<TableRow> {
            let is_header = |cell: &Node| cell.kind.as_str() == node::TABLE_HEADER;
            let mut source: Vec<(&Node, bool)> = Vec::new();
            for child in &table.children {
                match child.kind.as_str() {
                    node::CAPTION => {}
                    node::TABLE_HEAD => source.extend(child.children.iter().map(|r| (r, true))),
                    node::TABLE_BODY => source.extend(child.children.iter().map(|r| (r, false))),
                    node::TABLE_FOOT => {
                        self.unsupported(child, "written as ordinary rows");
                        source.extend(child.children.iter().map(|r| (r, false)));
                    }
                    _ => {
                        let header =
                            !child.children.is_empty() && child.children.iter().all(is_header);
                        source.push((child, header));
                    }
                }
            }

            let named_columns: Option<Vec<ColumnAlign>> = table
                .props
                .get_str("vimwiki:columns")
                .map(|names| names.split(' ').map(|name| align(Some(name))).collect());
            let mut rows = Vec::new();
            // Rows still to be covered by a cell above, per column.
            let mut covered: Vec<i64> = Vec::new();
            // Alignment of each column by its first cell, and whether another cell differs.
            let mut columns: Vec<ColumnAlign> = Vec::new();
            let mut uneven = false;
            // Header rows were written and their separator was not.
            let mut below_header = false;
            let mut in_body = false;
            let mut has_separator = false;
            let separator = |columns: &[ColumnAlign]| TableRow::Separator {
                columns: named_columns.clone().unwrap_or_else(|| columns.to_vec()),
                span: SPAN,
            };
            for (node, header) in source {
                if node.kind.as_str() == node::RAW_BLOCK
                    && let Some(blocks) = self.raw(node)
                {
                    for block in blocks {
                        match block {
                            Block::Comment { style, text, .. } => {
                                rows.push(TableRow::Comment {
                                    style,
                                    text,
                                    span: SPAN,
                                });
                            }
                            Block::Placeholder { kind, value, .. } => {
                                rows.push(TableRow::Placeholder {
                                    kind,
                                    value,
                                    span: SPAN,
                                });
                            }
                            Block::Table { rows: raw, .. } => {
                                has_separator = true;
                                below_header = false;
                                rows.extend(raw);
                            }
                            _ => self.unsupported(node, "a table holds only rows"),
                        }
                    }
                    continue;
                }
                if header && in_body {
                    self.unsupported(node, "a header row below the first rows became ordinary");
                } else if !header && node.children.iter().any(is_header) {
                    self.unsupported(node, "row headings became ordinary cells");
                }
                let header = header && !in_body;
                if !header && !in_body {
                    in_body = true;
                    if std::mem::take(&mut below_header) {
                        has_separator = true;
                        rows.push(separator(&columns));
                    }
                }
                let (cells, aligns) = self.table_cells(node, &mut covered);
                for (c, align) in aligns.into_iter().enumerate() {
                    match columns.get(c) {
                        None => {
                            columns.resize(c, ColumnAlign::Default);
                            columns.push(align.unwrap_or(ColumnAlign::Default));
                        }
                        Some(first) => uneven |= align.is_some_and(|a| a != *first),
                    }
                }
                below_header |= header;
                rows.push(TableRow::Cells { cells, span: SPAN });
            }
            if below_header {
                rows.push(separator(&columns));
            } else if !has_separator
                && (named_columns.is_some() || columns.iter().any(|c| *c != ColumnAlign::Default))
            {
                rows.insert(0, separator(&columns));
            }
            if uneven {
                self.lost(prop::STYLE_ALIGN, "vimwiki aligns whole columns, not cells");
            }
            rows
        }

        /// Cells of a row, and the alignment of each unless another cell covers it.
        fn table_cells(
            &mut self,
            row: &Node,
            covered: &mut Vec<i64>,
        ) -> (Vec<TableCell>, Vec<Option<ColumnAlign>>) {
            let marker = |kind| TableCell {
                kind,
                inlines: Vec::new(),
                span: SPAN,
            };
            let mut cells = Vec::new();
            let mut aligns = Vec::new();
            let skip_covered =
                |cells: &mut Vec<TableCell>, aligns: &mut Vec<_>, covered: &mut Vec<i64>| {
                    while let Some(left) = covered.get_mut(cells.len())
                        && *left > 0
                    {
                        *left -= 1;
                        cells.push(marker(CellKind::SpanUp));
                        aligns.push(None);
                    }
                };
            let whole = [row];
            let nodes: Vec<&Node> = if row.kind.as_str() == node::TABLE_ROW {
                row.children.iter().collect()
            } else {
                self.unsupported(row, "written as a table row of one cell");
                whole.to_vec()
            };
            for cell in nodes {
                skip_covered(&mut cells, &mut aligns, covered);
                // Bounded because every spanned cell is written out.
                let span_of = |key| cell.props.get_int(key).unwrap_or(1).clamp(1, 1000);
                let (colspan, rowspan) = (span_of(prop::COLSPAN), span_of(prop::ROWSPAN));
                let inlines = self.flat(&cell.children);
                let kind = match &inlines[..] {
                    [Inline::Text(t, _), ..] if t == ">" => CellKind::SpanLeft,
                    [Inline::Text(t, _), ..] if t == "\\/" => CellKind::SpanUp,
                    _ => CellKind::Normal,
                };
                for i in 0..colspan {
                    if covered.len() <= cells.len() {
                        covered.resize(cells.len() + 1, 0);
                    }
                    covered[cells.len()] = rowspan - 1;
                    cells.push(marker(if i == 0 { kind } else { CellKind::SpanLeft }));
                    let align = align(cell.props.get_str(prop::STYLE_ALIGN));
                    aligns.push((i == 0).then_some(align));
                }
                let first = cells.len() - colspan as usize;
                let marked = usize::from(kind != CellKind::Normal);
                cells[first].inlines = inlines.into_iter().skip(marked).collect();
            }
            skip_covered(&mut cells, &mut aligns, covered);
            (cells, aligns)
        }

        fn inlines(&mut self, nodes: &[Node]) -> Vec<Inline> {
            let mut out = Vec::new();
            for node in nodes {
                self.inline(node, &mut out);
            }
            emit::settle_delimiters(out)
        }

        /// A styled node with a vimwiki delimiter, unless it came from HTML tags.
        fn styled(
            &mut self,
            node: &Node,
            style: fn(Vec<Inline>, Span) -> Inline,
            out: &mut Vec<Inline>,
        ) {
            let children = self.inlines(&node.children);
            match node.props.get_str(HTML) {
                Some(tag) => self.tagged(tag, children, out),
                None => out.push(style(children, SPAN)),
            }
        }

        fn tagged(&self, tag: &str, children: Vec<Inline>, out: &mut Vec<Inline>) {
            out.push(html(&format!("<{tag}>")));
            out.extend(children);
            out.push(html(&format!("</{tag}>")));
        }

        fn inline(&mut self, node: &Node, out: &mut Vec<Inline>) {
            match node.kind.as_str() {
                node::TEXT => {
                    let text = string(node, prop::CONTENT);
                    if !text.is_empty() {
                        out.push(Inline::Text(text, SPAN));
                    }
                }
                node::STRONG => self.styled(node, Inline::Bold, out),
                node::EMPHASIS => self.styled(node, Inline::Italic, out),
                node::STRIKEOUT => self.styled(node, Inline::Strikethrough, out),
                node::SUPERSCRIPT => self.styled(node, Inline::Superscript, out),
                node::SUBSCRIPT => self.styled(node, Inline::Subscript, out),
                node::UNDERLINE => {
                    let children = self.inlines(&node.children);
                    let tag = node.props.get_str(HTML).unwrap_or("u");
                    self.tagged(tag, children, out);
                }
                node::CODE => {
                    let braces = node.props.get_str("vimwiki:code-delimiter") == Some("braces");
                    let delimiter = if braces {
                        CodeDelimiter::Braces
                    } else {
                        CodeDelimiter::Backtick
                    };
                    out.push(Inline::Code(string(node, prop::CONTENT), delimiter, SPAN));
                }
                MATH_INLINE => out.push(Inline::Math(string(node, MATH_SOURCE), SPAN)),
                node::LINK => {
                    self.check_props(node, &[prop::TITLE]);
                    let url = string(node, prop::URL);
                    out.push(match node.props.get_str("vimwiki:link-style") {
                        Some("raw") => Inline::Url(url, SPAN),
                        Some("plain") => Inline::Link {
                            url,
                            description: None,
                            span: SPAN,
                        },
                        _ => Inline::Link {
                            url,
                            description: (!node.children.is_empty())
                                .then(|| self.inlines(&node.children)),
                            span: SPAN,
                        },
                    });
                }
                node::IMAGE => {
                    self.check_props(node, &[prop::TITLE]);
                    out.push(Inline::Image {
                        url: string(node, prop::URL),
                        alt: node.props.get_str(prop::ALT).map(str::to_string),
                        style: node.props.get_str("vimwiki:style").map(str::to_string),
                        span: SPAN,
                    });
                }
                node::SOFT_BREAK => out.push(Inline::SoftBreak(SPAN)),
                node::LINE_BREAK => out.push(html(node.props.get_str(HTML).unwrap_or("<br>"))),
                node::RAW_INLINE => self.raw_inlines(node, out),
                node::PARAGRAPH => out.extend(self.inlines(&node.children)),
                node::SPAN if node.props.contains("vimwiki:keyword") => {
                    let mut word = String::new();
                    text_of(node, &mut word);
                    out.push(Inline::Keyword(word, SPAN));
                }
                node::SPAN if node.props.contains("vimwiki:tags") => {
                    let tags = string(node, "vimwiki:tags");
                    let tags = tags.split(':').map(str::to_string).collect();
                    out.push(Inline::Tags(tags, SPAN));
                }
                kind => {
                    if kind != node::SPAN || !node.props.is_empty() {
                        self.unsupported(node, "only its content was kept");
                    }
                    if let Some(content) = node.props.get_str(prop::CONTENT) {
                        out.push(Inline::Text(content.to_string(), SPAN));
                    }
                    out.extend(self.inlines(&node.children));
                }
            }
        }
    }
}

pub use read::{parse, parse_with_options};
pub use write::{emit, emit_with_options};

#[cfg(test)]
mod tests {
    use rescribe_core::{Document, Node};
    use rescribe_std::builder::doc;
    use rescribe_std::{node, prop};

    /// Emitted source, and whether there were warnings.
    fn emit(blocks: Vec<Node>) -> (String, bool) {
        let doc = Document::new().with_content(Node::new(node::DOCUMENT).children(blocks));
        let result = super::emit(&doc).unwrap();
        (
            String::from_utf8(result.value).unwrap(),
            !result.warnings.is_empty(),
        )
    }

    fn text(s: &str) -> Node {
        Node::new(node::TEXT).prop(prop::CONTENT, s)
    }

    fn with(kind: &str, child: Node) -> Node {
        Node::new(kind).child(child)
    }

    fn para(s: &str) -> Node {
        with(node::PARAGRAPH, text(s))
    }

    fn row(cells: &[(&str, &str)]) -> Node {
        Node::new(node::TABLE_ROW).children(cells.iter().map(|(kind, s)| with(kind, text(s))))
    }

    #[test]
    fn document_round_trip_reproduces_the_source() {
        for source in [
            "%title My books\n\n= T =\n\na *b* [[u]] [[u|d]] https://x.org :a:b:\n%% c\n{{i||s}} $m$\n",
            " = C =\n\n- [o] a\n    a) b\n- [X] c\n\n3. x\n4. y\n",
            "| a | > |\n|:--|---|\n| b | c |\n| \\/ | d |\n%% note\n|  | e |\n",
            "{{{class=\"x y\"\n\n}}}\n\n{{{py\na\n\n}}}\n\n{{$%align%\nx\n}}$\n",
            "{{$\nx\n\n}}$\n",
            "%date 2020\n\n%title T\n\ntext\n%title U\nmore\n",
            "a <br> b<br /><u>c</u> d<sub>e</sub> <kbd>f</kbd> TODO\n",
            "|:--|---|\n| a | b |\n",
            "| a |\n|---|\n%% c\n| b |\n",
            "a %%+ b\nc +%%\nd %%+ e +%% f\n",
            "T:: a\n:: b\nU::\n:: c\n\n> q\n>\n> r\n\n    s\n",
        ] {
            let parsed = super::parse(source).unwrap();
            assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
            let emitted = super::emit(&parsed.value).unwrap();
            assert!(emitted.warnings.is_empty(), "{:?}", emitted.warnings);
            assert_eq!(String::from_utf8(emitted.value).unwrap(), source);
        }
    }

    #[test]
    fn builder_document() {
        let doc = doc(|d| {
            d.heading(2, |h| h.text("Title"))
                .para(|p| {
                    p.strong(|s| s.text("b"))
                        .text(" ")
                        .link("P", |l| l.text("x"))
                })
                .ordered_list(|l| l.item(|i| i.text("one")).item(|i| i.text("two")))
                .code_block("print hi")
        });
        assert_eq!(
            String::from_utf8(super::emit(&doc).unwrap().value).unwrap(),
            "== Title ==\n\n*b* [[P|x]]\n\n1. one\n2. two\n\n{{{\nprint hi\n}}}\n"
        );
    }
    #[test]
    fn unflanked_styles_become_tags() {
        let word = Node::new(node::PARAGRAPH).children(vec![
            text("foo"),
            with(node::STRONG, text("bar")),
            text("baz"),
        ]);
        assert_eq!(emit(vec![word]), ("foo<b>bar</b>baz\n".to_string(), false));
        let parsed = super::parse("foo<b>bar</b>baz").unwrap().value;
        let paragraph = &parsed.content.children[0];
        assert_eq!(paragraph.children[1].kind.as_str(), node::STRONG);
        assert_eq!(paragraph.children.len(), 3);
    }

    #[test]
    fn what_reads_back_differently_is_reported() {
        let list = || {
            let item = with(node::LIST_ITEM, para("x"));
            with(node::LIST, item).prop(prop::ORDERED, false)
        };
        let code = |s: &str| Node::new(node::CODE_BLOCK).prop(prop::CONTENT, s);
        let link = |url: &str| {
            let link = with(node::LINK, text("x")).prop(prop::URL, url);
            with(node::PARAGRAPH, link)
        };
        for blocks in [
            vec![para("*x*")],
            vec![para("1. x")],
            vec![para("= x =")],
            vec![list(), list()],
            vec![code("a\n}}}\nb")],
            vec![link("a|b")],
            vec![link("a]b")],
        ] {
            let (source, warned) = emit(blocks);
            assert!(warned, "{source:?}");
        }
        for blocks in [vec![para("x")], vec![list()], vec![link("a")]] {
            let (source, warned) = emit(blocks);
            assert!(!warned, "{source:?}");
        }
    }

    #[test]
    fn code_with_a_bar_stays_in_its_cell() {
        let code = Node::new(node::CODE).prop(prop::CONTENT, "a|b");
        let row = with(node::TABLE_ROW, with(node::TABLE_CELL, code));
        assert_eq!(
            emit(vec![with(node::TABLE, row)]),
            ("| {{{a|b}}} |\n".to_string(), false)
        );
    }

    #[test]
    fn table_caption_is_kept() {
        let table = Node::new(node::TABLE).children(vec![
            with(node::CAPTION, text("Ages")),
            row(&[(node::TABLE_CELL, "Ann"), (node::TABLE_CELL, "30")]),
        ]);
        assert_eq!(
            emit(vec![table]),
            ("Ages\n\n| Ann | 30 |\n".to_string(), true)
        );
    }

    #[test]
    fn row_headings_do_not_make_a_header() {
        let table = Node::new(node::TABLE).children(vec![
            row(&[(node::TABLE_HEADER, "Name"), (node::TABLE_CELL, "Ann")]),
            row(&[(node::TABLE_HEADER, "Age"), (node::TABLE_CELL, "30")]),
        ]);
        assert_eq!(
            emit(vec![table]),
            ("| Name | Ann |\n| Age | 30 |\n".to_string(), true)
        );
    }

    #[test]
    fn nested_block_in_a_cell_becomes_its_text() {
        let code = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, "x\ny");
        let row = with(node::TABLE_ROW, with(node::TABLE_CELL, code));
        assert_eq!(
            emit(vec![with(node::TABLE, row)]),
            ("| x y |\n".to_string(), true)
        );
    }

    #[test]
    fn metadata_without_a_placeholder_is_reported() {
        let mut doc = Document::new();
        doc.metadata.set("author", "A");
        assert_eq!(super::emit(&doc).unwrap().warnings.len(), 1);
    }
}
