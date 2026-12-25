//! Translation between [`DokuwikiDoc`](crate::DokuwikiDoc) and rescribe's `Document`.
//!
//! What has no counterpart in `Document` is kept in `dokuwiki:` properties:
//!
//! - code block: `tag` (`file` or `indent`; absent for `<code>`), `filename`, `options`
//! - text: `nowiki` (`percent` or `tag`); `source`, the characters a typographic entity replaced;
//!   `smiley`
//! - link: `link` (`bare`, `email`, or `unlabeled`), `target`, the target as written
//! - image: `params`, `align` (from spaces inside the braces)
//! - table cell: `rowspan`, for a `:::` that extends no cell
//! - table row: `unclosed`; `end` (`header` or `data`), the last separator, if it isn't the one
//!   before the last cell
//! - line break: `newline`, for a line end in a quote, which DokuWiki shows as a line break

const TAG: &str = "dokuwiki:tag";
const FILENAME: &str = "dokuwiki:filename";
const OPTIONS: &str = "dokuwiki:options";
const NOWIKI: &str = "dokuwiki:nowiki";
const SOURCE: &str = "dokuwiki:source";
const SMILEY: &str = "dokuwiki:smiley";
const LINK_SYNTAX: &str = "dokuwiki:link";
const TARGET: &str = "dokuwiki:target";
const PARAMS: &str = "dokuwiki:params";
const ALIGN: &str = "dokuwiki:align";
const UNCLOSED: &str = "dokuwiki:unclosed";
const ROWSPAN: &str = "dokuwiki:rowspan";
const ROW_END: &str = "dokuwiki:end";
const NEWLINE: &str = "dokuwiki:newline";

#[cfg(feature = "reader-ast")]
mod read {
    use super::*;
    use crate::ast::{
        Align, Block, Image, Inline, LinkLabel, LinkSyntax, Separator, TableRow, entity_replacement,
    };
    use crate::emit::collect_inline_text;
    use rescribe_core::{
        ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, Severity,
        WarningKind,
    };
    use rescribe_std::{node, prop};

    /// Parse DokuWiki source into a document.
    pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
        parse_with_options(input, &ParseOptions::default())
    }

    /// Parse DokuWiki source with custom options.
    pub fn parse_with_options(
        input: &str,
        _options: &ParseOptions,
    ) -> Result<ConversionResult<Document>, ParseError> {
        let (doc, diagnostics) = crate::parse::parse(input);
        let warnings = diagnostics
            .into_iter()
            .filter(|d| d.severity != crate::Severity::Info)
            .map(|d| {
                FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::Simplified(d.code.to_string()),
                    d.message,
                )
            })
            .collect();
        let root = Node::new(node::DOCUMENT).children(blocks(&doc.blocks, false));
        Ok(ConversionResult::with_warnings(
            Document::new().with_content(root),
            warnings,
        ))
    }

    fn blocks(nodes: &[Block], quoted: bool) -> Vec<Node> {
        nodes.iter().map(|b| block(b, quoted)).collect()
    }

    fn with(node: Node, key: &str, value: &Option<String>) -> Node {
        match value {
            Some(value) => node.prop(key, value.clone()),
            None => node,
        }
    }

    fn text(content: impl Into<String>) -> Node {
        Node::new(node::TEXT).prop(prop::CONTENT, content.into())
    }

    fn raw(kind: &str, format: &str, content: impl Into<String>) -> Node {
        Node::new(kind)
            .prop(prop::FORMAT, format)
            .prop(prop::CONTENT, content.into())
    }

    fn block(block: &Block, quoted: bool) -> Node {
        match block {
            Block::Paragraph { inlines: nodes, .. } => match nodes.as_slice() {
                [Inline::Macro { name, .. }] => {
                    raw(node::RAW_BLOCK, "dokuwiki", format!("~~{name}~~"))
                }
                [Inline::Rss { source, .. }] => {
                    raw(node::RAW_BLOCK, "dokuwiki", format!("{{{{rss>{source}}}}}"))
                }
                _ => Node::new(node::PARAGRAPH).children(inlines(nodes, quoted)),
            },
            Block::Heading { level, text: s, .. } => {
                let heading = Node::new(node::HEADING).prop(prop::LEVEL, i64::from(*level));
                if s.is_empty() {
                    heading
                } else {
                    heading.child(text(s))
                }
            }
            Block::CodeBlock {
                language,
                filename,
                options,
                content,
                ..
            } => code_block(content, language, filename, options),
            Block::FileBlock {
                language,
                filename,
                options,
                content,
                ..
            } => code_block(content, language, filename, options).prop(TAG, "file"),
            Block::Preformatted { content, .. } => Node::new(node::CODE_BLOCK)
                .prop(prop::CONTENT, content.clone())
                .prop(TAG, "indent"),
            Block::Blockquote { children, .. } => {
                Node::new(node::BLOCKQUOTE).children(blocks(children, true))
            }
            Block::List { ordered, items, .. } => Node::new(node::LIST)
                .prop(prop::ORDERED, *ordered)
                .children(items.iter().map(|item| {
                    let mut children = split_blocks(&item.inlines, true);
                    children.extend(blocks(&item.children, false));
                    Node::new(node::LIST_ITEM).children(children)
                })),
            Block::Table { rows, .. } => Node::new(node::TABLE).children(table_rows(rows)),
            Block::HorizontalRule(_) => Node::new(node::HORIZONTAL_RULE),
            Block::RawBlock {
                format, content, ..
            } => raw(node::RAW_BLOCK, format, content.clone()),
        }
    }

    fn code_block(
        content: &str,
        language: &Option<String>,
        filename: &Option<String>,
        options: &Option<String>,
    ) -> Node {
        let code = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content);
        let code = with(code, prop::LANGUAGE, language);
        with(with(code, FILENAME, filename), OPTIONS, options)
    }

    /// Content that may have blocks between inlines. Without any, it becomes one paragraph,
    /// or bare inlines unless `wrap`.
    fn split_blocks(nodes: &[Inline], wrap: bool) -> Vec<Node> {
        if !wrap && !nodes.iter().any(|n| matches!(n, Inline::Embedded(_))) {
            return inlines(nodes, false);
        }
        let mut out = Vec::new();
        for run in nodes
            .chunk_by(|a, b| !matches!(a, Inline::Embedded(_)) && !matches!(b, Inline::Embedded(_)))
        {
            match run {
                [Inline::Embedded(embedded)] => out.push(block(embedded, false)),
                _ if run.iter().all(|n| match n {
                    Inline::Text(s, _) => s.trim().is_empty(),
                    Inline::SoftBreak(_) => true,
                    _ => false,
                }) => {}
                _ => out.push(Node::new(node::PARAGRAPH).children(inlines(run, false))),
            }
        }
        out
    }

    fn align_name(align: Align) -> &'static str {
        match align {
            Align::Left => "left",
            Align::Right => "right",
            Align::Center => "center",
        }
    }

    fn table_rows(rows: &[TableRow]) -> Vec<Node> {
        let head = match rows.iter().take_while(|row| row.is_header).count() {
            all if all == rows.len() => 0,
            some => some,
        };
        // The cell last seen in each column, as (row, index among the row's nodes).
        let mut above: Vec<Option<(usize, usize)>> = Vec::new();
        let mut out: Vec<Vec<(Node, i64)>> = Vec::new();
        for (row_index, row) in rows.iter().enumerate() {
            let mut cells: Vec<(Node, i64)> = Vec::new();
            let mut column = 0;
            for cell in &row.cells {
                let end = column + cell.colspan;
                if above.len() < end {
                    above.resize(end, None);
                }
                let below_head = head > 0 && row_index == head;
                if cell.continues_above
                    && !below_head
                    && let Some((r, c)) = above[column]
                    && let Some((_, rowspan)) = out.get_mut(r).and_then(|row| row.get_mut(c))
                {
                    *rowspan += 1;
                } else {
                    let mut node = Node::new(if cell.is_header {
                        node::TABLE_HEADER
                    } else {
                        node::TABLE_CELL
                    })
                    .children(split_blocks(&cell.inlines, false));
                    if cell.continues_above {
                        node = node.prop(ROWSPAN, true);
                    }
                    if cell.colspan > 1 {
                        node = node.prop(prop::COLSPAN, cell.colspan as i64);
                    }
                    if let Some(align) = cell.align {
                        node = node.prop(prop::STYLE_ALIGN, align_name(align));
                    }
                    above[column..end].fill(Some((row_index, cells.len())));
                    cells.push((node, 1));
                }
                column = end;
            }
            out.push(cells);
        }
        out.into_iter()
            .zip(rows)
            .map(|(cells, row)| {
                let node = Node::new(node::TABLE_ROW).children(cells.into_iter().map(
                    |(cell, rowspan)| {
                        if rowspan > 1 {
                            cell.prop(prop::ROWSPAN, rowspan)
                        } else {
                            cell
                        }
                    },
                ));
                let last = row.cells.last().is_some_and(|cell| cell.is_header);
                match row.closed_by {
                    None => node.prop(UNCLOSED, true),
                    Some(Separator::Header) if !last => node.prop(ROW_END, "header"),
                    Some(Separator::Data) if last => node.prop(ROW_END, "data"),
                    Some(_) => node,
                }
            })
            .collect()
    }

    fn inlines(nodes: &[Inline], quoted: bool) -> Vec<Node> {
        nodes.iter().map(|n| inline(n, quoted)).collect()
    }

    fn inline(inline: &Inline, quoted: bool) -> Node {
        let format =
            |kind: &str, children: &[Inline]| Node::new(kind).children(inlines(children, quoted));
        match inline {
            Inline::Text(s, _) => text(s),
            Inline::Bold(children, _) => format(node::STRONG, children),
            Inline::Italic(children, _) => format(node::EMPHASIS, children),
            Inline::Underline(children, _) => format(node::UNDERLINE, children),
            Inline::Strikethrough(children, _) => format(node::STRIKEOUT, children),
            Inline::Superscript(children, _) => format(node::SUPERSCRIPT, children),
            Inline::Subscript(children, _) => format(node::SUBSCRIPT, children),
            Inline::Code(children, _) => {
                // `code` is a leaf elsewhere, so its text goes in `content`; children are added
                // only if they say more than that.
                let code = Node::new(node::CODE).prop(prop::CONTENT, collect_inline_text(children));
                if children.iter().all(|c| matches!(c, Inline::Text(..))) {
                    code
                } else {
                    code.children(inlines(children, quoted))
                }
            }
            Inline::Nowiki { content, tag, .. } => {
                text(content).prop(NOWIKI, if *tag { "tag" } else { "percent" })
            }
            Inline::Link {
                url, label, syntax, ..
            } => link(url, label, *syntax),
            Inline::Image(node) => image(node),
            Inline::Footnote(children, _) => {
                Node::new(node::FOOTNOTE_DEF).children(split_blocks(children, true))
            }
            Inline::LineBreak(_) => Node::new(node::LINE_BREAK),
            Inline::SoftBreak(_) if quoted => Node::new(node::LINE_BREAK).prop(NEWLINE, true),
            Inline::SoftBreak(_) => Node::new(node::SOFT_BREAK),
            Inline::Entity(s, _) => {
                text(entity_replacement(s).unwrap_or_else(|| s.clone())).prop(SOURCE, s.clone())
            }
            Inline::Smiley(s, _) => text(s).prop(SMILEY, true),
            Inline::Macro { name, .. } => raw(node::RAW_INLINE, "dokuwiki", format!("~~{name}~~")),
            Inline::Rss { source, .. } => raw(
                node::RAW_INLINE,
                "dokuwiki",
                format!("{{{{rss>{source}}}}}"),
            ),
            Inline::Raw {
                format, content, ..
            } => raw(node::RAW_INLINE, format, content.clone()),
            Inline::Embedded(embedded) => block(embedded, quoted),
        }
    }

    fn link(target: &str, label: &Option<LinkLabel>, syntax: LinkSyntax) -> Node {
        let lower = target.to_ascii_lowercase();
        let url = match syntax {
            LinkSyntax::Email => format!("mailto:{target}"),
            LinkSyntax::Bare if lower.starts_with("ww") => format!("http://{target}"),
            LinkSyntax::Bare if lower.starts_with("ft") && !target.contains("://") => {
                format!("ftp://{target}")
            }
            _ => target.to_string(),
        };
        let mut link = Node::new(node::LINK);
        if url != target {
            link = link.prop(TARGET, target);
        }
        link = link.prop(prop::URL, url);
        match (label, syntax) {
            (Some(LinkLabel::Text(s, _)), _) if !s.is_empty() => link.child(text(s)),
            (Some(LinkLabel::Image(node)), _) => link.child(image(node)),
            (_, LinkSyntax::Bracket) => link
                .prop(LINK_SYNTAX, "unlabeled")
                .child(text(default_label(target))),
            (_, LinkSyntax::Bare) => link.prop(LINK_SYNTAX, "bare").child(text(target)),
            (_, LinkSyntax::Email) => link.prop(LINK_SYNTAX, "email").child(text(target)),
        }
    }

    /// What DokuWiki shows for a link without a label: the section, the page name without its
    /// namespace, the part after an interwiki prefix, or the URL.
    fn default_label(target: &str) -> &str {
        if target.contains("://") || target.starts_with('\\') || target.contains('@') {
            return target;
        }
        let page = target.split_once('>').map_or(target, |(_, page)| page);
        if page.len() < target.len() {
            return page;
        }
        match page.split_once('#') {
            Some((_, section)) if !section.is_empty() => section,
            _ => page
                .rsplit(':')
                .find(|name| !name.is_empty())
                .unwrap_or(page),
        }
    }

    fn image(image: &Image) -> Node {
        let mut node = Node::new(node::IMAGE).prop(prop::URL, image.url.clone());
        node = with(node, prop::ALT, &image.alt);
        node = with(node, PARAMS, &image.params);
        let (width, height) = image.size();
        for (key, size) in [("width", width), ("height", height)] {
            if let Some(size) = size {
                node = node.prop(key, size.to_string());
            }
        }
        if let Some(align) = image.align {
            node = node.prop(ALIGN, align_name(align));
        }
        if let Some(align) = image.effective_align() {
            node = node.prop(prop::STYLE_ALIGN, align_name(align));
        }
        node
    }
}

#[cfg(feature = "writer-builder")]
mod write {
    use super::*;
    use crate::ast::{
        Align, Block, DokuwikiDoc, Image, Inline, LinkLabel, LinkSyntax, ListItem, Separator, Span,
        TableCell, TableRow,
    };
    use crate::emit::collect_inline_text;
    use rescribe_core::{
        ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, Severity,
        WarningKind,
    };
    use rescribe_std::{node, prop};
    use std::collections::HashMap;

    const NONE: Span = Span::NONE;

    /// Emit a document as DokuWiki.
    pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        emit_with_options(doc, &EmitOptions::default())
    }

    /// Emit a document as DokuWiki with custom options.
    pub fn emit_with_options(
        doc: &Document,
        _options: &EmitOptions,
    ) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        let mut translator = Translator::default();
        for child in &doc.content.children {
            if child.kind.as_str() == node::FOOTNOTE_DEF
                && let Some(label) = child.props.get_str(prop::LABEL)
            {
                translator.footnotes.insert(label, &child.children);
            }
        }
        let blocks = translator.blocks(&doc.content.children);
        let output = crate::emit::build(&DokuwikiDoc { blocks });
        Ok(ConversionResult::with_warnings(output, translator.warnings))
    }

    #[derive(Default)]
    struct Translator<'d> {
        warnings: Vec<FidelityWarning>,
        /// Definitions at the top level, by label.
        footnotes: HashMap<&'d str, &'d Vec<Node>>,
        /// Kinds of the enclosing formats, which can't be nested in themselves.
        formats: Vec<&'d str>,
        /// How many of `formats` are around the footnote rather than in it.
        outer_formats: usize,
        in_footnote: bool,
        in_quote: bool,
        in_table: bool,
    }

    fn is_inline(kind: &str) -> bool {
        matches!(
            kind,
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
                | node::QUOTED
                | node::CITE
                | "math_inline"
        )
    }

    fn string(node: &Node, key: &str) -> Option<String> {
        node.props.get_str(key).map(str::to_string)
    }

    fn content(node: &Node) -> &str {
        node.props.get_str(prop::CONTENT).unwrap_or("")
    }

    fn parse_align(name: Option<&str>) -> Option<Align> {
        match name? {
            "left" => Some(Align::Left),
            "right" => Some(Align::Right),
            "center" => Some(Align::Center),
            _ => None,
        }
    }

    impl<'d> Translator<'d> {
        fn warn(&mut self, kind: WarningKind, message: impl Into<String>) {
            self.warnings
                .push(FidelityWarning::new(Severity::Minor, kind, message));
        }

        fn simplified(&mut self, node: &Node, message: &str) {
            self.warn(
                WarningKind::Simplified(node.kind.as_str().to_string()),
                message,
            );
        }

        /// Warns about properties DokuWiki has no syntax for.
        fn lost_props(&mut self, node: &Node, names: &[&str]) {
            for name in names.iter().filter(|name| node.props.contains(name)) {
                self.warn(
                    WarningKind::UnsupportedProperty(name.to_string()),
                    format!("DokuWiki has no `{name}` on {}", node.kind.as_str()),
                );
            }
        }

        /// Translates block nodes. Runs of inline nodes among them become paragraphs.
        fn blocks(&mut self, nodes: &'d [Node]) -> Vec<Block> {
            let mut out = Vec::new();
            for run in
                nodes.chunk_by(|a, b| is_inline(a.kind.as_str()) && is_inline(b.kind.as_str()))
            {
                if is_inline(run[0].kind.as_str()) {
                    let inlines = self.inlines(run);
                    self.push_paragraph(&mut out, inlines);
                } else {
                    self.block(&run[0], &mut out);
                }
            }
            out
        }

        fn push_paragraph(&mut self, out: &mut Vec<Block>, inlines: Vec<Inline>) {
            if !inlines.is_empty() {
                out.push(Block::Paragraph {
                    inlines,
                    span: NONE,
                });
            }
        }

        fn block(&mut self, node: &'d Node, out: &mut Vec<Block>) {
            match node.kind.as_str() {
                node::PARAGRAPH => {
                    let inlines = self.inlines(&node.children);
                    self.push_paragraph(out, inlines);
                }
                node::HEADING => {
                    let inlines = self.inlines(&node.children);
                    if inlines
                        .iter()
                        .any(|i| !matches!(i, Inline::Text(..) | Inline::Nowiki { .. }))
                    {
                        self.simplified(node, "DokuWiki headlines hold plain text only");
                    }
                    let level = node.props.get_int(prop::LEVEL).unwrap_or(1);
                    if level > 5 {
                        self.simplified(node, "DokuWiki has five headline levels");
                    }
                    out.push(Block::Heading {
                        level: level.clamp(1, 5) as u8,
                        text: collect_inline_text(&inlines).trim().to_string(),
                        span: NONE,
                    });
                }
                node::CODE_BLOCK => out.push(self.code_block(node)),
                node::BLOCKQUOTE => {
                    let was_in_quote = std::mem::replace(&mut self.in_quote, true);
                    let mut children = self.blocks(&node.children);
                    self.in_quote = was_in_quote;
                    for child in &mut children {
                        if let Block::CodeBlock { content, .. }
                        | Block::FileBlock { content, .. }
                        | Block::RawBlock { content, .. } = child
                            && content.split('\n').any(|line| line.starts_with('>'))
                        {
                            self.simplified(
                                node,
                                "code lines starting with `>` in a quote get a blank before them",
                            );
                        }
                        if let Block::Heading { text, .. } = child {
                            let text = std::mem::take(text);
                            *child = Block::Paragraph {
                                inlines: vec![Inline::Bold(Inline::literal(&text, false), NONE)],
                                span: NONE,
                            };
                            self.simplified(node, "DokuWiki has no headlines in quotes");
                        }
                    }
                    out.push(Block::Blockquote {
                        children,
                        span: NONE,
                    });
                }
                node::LIST => out.push(self.list(node)),
                node::TABLE => self.table(node, out),
                node::HORIZONTAL_RULE => out.push(Block::HorizontalRule(NONE)),
                node::RAW_BLOCK => {
                    let format = node.props.get_str(prop::FORMAT).unwrap_or("");
                    match format {
                        "dokuwiki" => out.push(Block::Paragraph {
                            inlines: vec![Inline::Text(content(node).to_string(), NONE)],
                            span: NONE,
                        }),
                        "html" | "php" => out.push(Block::RawBlock {
                            format: format.to_string(),
                            content: content(node).to_string(),
                            span: NONE,
                        }),
                        _ => {
                            self.simplified(node, "raw content of another format kept as code");
                            out.push(self.code_block(node));
                        }
                    }
                }
                node::FOOTNOTE_DEF if node.props.get_str(prop::LABEL).is_some() => {
                    // Emitted where it is referenced.
                }
                node::DEFINITION_TERM => {
                    self.simplified(node, "DokuWiki has no definition lists");
                    self.formats.push(node::STRONG);
                    let term = self.inlines(&node.children);
                    self.formats.pop();
                    self.push_paragraph(out, vec![Inline::Bold(term, NONE)]);
                }
                kind => {
                    if !matches!(kind, node::DOCUMENT | node::DEFINITION_DESC) {
                        self.warn(
                            WarningKind::UnsupportedNode(kind.to_string()),
                            format!("DokuWiki has no {kind}; only its content is kept"),
                        );
                    }
                    if !content(node).is_empty() {
                        let text = self.text(content(node));
                        self.push_paragraph(out, text);
                    }
                    let children = self.blocks(&node.children);
                    out.extend(children);
                }
            }
        }

        fn code_block(&mut self, node: &Node) -> Block {
            let content = content(node).to_string();
            let tag = node.props.get_str(TAG);
            let language = string(node, prop::LANGUAGE).filter(|language| {
                !language.is_empty() && !language.contains([' ', '\t', '\n', '>', '['])
            });
            if language.is_none() && node.props.contains(prop::LANGUAGE) {
                self.simplified(node, "code language can't be written in DokuWiki");
            }
            let closer = if tag == Some("file") {
                "</file>"
            } else {
                "</code>"
            };
            if tag != Some("indent") && content.contains(closer) {
                self.simplified(node, "code containing its closing tag uses another syntax");
            }
            if tag == Some("indent") {
                return Block::Preformatted {
                    content,
                    span: NONE,
                };
            }
            let filename = string(node, FILENAME);
            let options = string(node, OPTIONS);
            if tag == Some("file") {
                Block::FileBlock {
                    language,
                    filename,
                    options,
                    content,
                    span: NONE,
                }
            } else {
                Block::CodeBlock {
                    language,
                    filename,
                    options,
                    content,
                    span: NONE,
                }
            }
        }

        fn list(&mut self, node: &'d Node) -> Block {
            if node
                .props
                .get_int(prop::START)
                .is_some_and(|start| start != 1)
            {
                self.lost_props(node, &[prop::START]);
            }
            let items = node
                .children
                .iter()
                .map(|item| {
                    let (inlines, children) = self.item_content(&item.children);
                    ListItem {
                        inlines,
                        children,
                        span: NONE,
                    }
                })
                .collect();
            Block::List {
                ordered: node.props.get_bool(prop::ORDERED).unwrap_or(false),
                items,
                span: NONE,
            }
        }

        /// The content of a list item or table cell, and the lists in it. These hold
        /// one run of inlines and code blocks, so other blocks are joined by line breaks.
        fn item_content(&mut self, nodes: &'d [Node]) -> (Vec<Inline>, Vec<Block>) {
            let mut inlines: Vec<Inline> = Vec::new();
            let mut lists = Vec::new();
            for block in self.blocks(nodes) {
                if !lists.is_empty() && !matches!(block, Block::List { .. }) {
                    self.warn(
                        WarningKind::Simplified(node::LIST_ITEM.to_string()),
                        "content after a nested list is moved before it",
                    );
                }
                match block {
                    Block::List { .. } => lists.push(block),
                    Block::CodeBlock { .. } | Block::FileBlock { .. } | Block::RawBlock { .. } => {
                        inlines.push(Inline::Embedded(Box::new(block)));
                    }
                    other => {
                        if !inlines.is_empty() {
                            self.warn(
                                WarningKind::Simplified(node::PARAGRAPH.to_string()),
                                "blocks in one list item or cell joined by line breaks",
                            );
                            inlines.push(Inline::LineBreak(NONE));
                        }
                        self.flatten(other, &mut inlines);
                    }
                }
            }
            (inlines, lists)
        }

        fn flatten(&mut self, block: Block, out: &mut Vec<Inline>) {
            let nested = match block {
                Block::Paragraph { inlines, .. } => return out.extend(inlines),
                Block::Heading { text, .. } => {
                    out.push(Inline::Bold(Inline::literal(&text, self.in_table), NONE));
                    return;
                }
                Block::Preformatted { content, .. } => {
                    out.push(Inline::Embedded(Box::new(Block::CodeBlock {
                        language: None,
                        filename: None,
                        options: None,
                        content,
                        span: NONE,
                    })));
                    return;
                }
                Block::HorizontalRule(_) => Vec::new(),
                Block::Blockquote { children, .. } => children,
                Block::List { items, .. } => {
                    for item in items {
                        out.extend(item.inlines);
                        out.push(Inline::LineBreak(NONE));
                        for child in item.children {
                            self.flatten(child, out);
                        }
                    }
                    Vec::new()
                }
                Block::Table { rows, .. } => {
                    for cell in rows.into_iter().flat_map(|row| row.cells) {
                        out.extend(cell.inlines);
                        out.push(Inline::LineBreak(NONE));
                    }
                    Vec::new()
                }
                embedded => {
                    out.push(Inline::Embedded(Box::new(embedded)));
                    return;
                }
            };
            self.warn(
                WarningKind::Simplified("block".to_string()),
                "block reduced to its text, since DokuWiki doesn't allow it here",
            );
            for child in nested {
                self.flatten(child, out);
                out.push(Inline::LineBreak(NONE));
            }
        }

        fn table(&mut self, table: &'d Node, out: &mut Vec<Block>) {
            let mut row_nodes = Vec::new();
            for child in &table.children {
                match child.kind.as_str() {
                    node::TABLE_ROW => row_nodes.push(child),
                    node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT => {
                        row_nodes.extend(&child.children);
                    }
                    _ => {
                        self.simplified(child, "table caption moved before the table");
                        out.extend(self.blocks(&child.children));
                    }
                }
            }
            // For each column, the rows still covered by a cell above and that cell's width.
            let mut covered: Vec<(i64, usize)> = Vec::new();
            let mut rows = Vec::new();
            let was_in_table = std::mem::replace(&mut self.in_table, true);
            for row in row_nodes {
                let mut cells: Vec<TableCell> = Vec::new();
                let mut column = 0;
                for node in &row.children {
                    push_covered(&mut covered, &mut column, &mut cells);
                    let span_of = |key| node.props.get_int(key).unwrap_or(1).clamp(1, 1000);
                    let colspan = span_of(prop::COLSPAN) as usize;
                    let (inlines, lists) = self.item_content(&node.children);
                    let mut inlines = inlines;
                    for list in lists {
                        inlines.push(Inline::LineBreak(NONE));
                        self.flatten(list, &mut inlines);
                    }
                    cells.push(TableCell {
                        inlines,
                        is_header: node.kind.as_str() == node::TABLE_HEADER,
                        align: parse_align(node.props.get_str(prop::STYLE_ALIGN)),
                        colspan,
                        continues_above: node.props.contains(ROWSPAN),
                        span: NONE,
                    });
                    covered.resize(covered.len().max(column + colspan), (0, 1));
                    covered[column] = (span_of(prop::ROWSPAN) - 1, colspan);
                    column += colspan;
                }
                push_covered(&mut covered, &mut column, &mut cells);
                let closed_by = match row.props.get_str(ROW_END) {
                    _ if row.props.get_bool(UNCLOSED).unwrap_or(false) => None,
                    Some("header") => Some(Separator::Header),
                    Some(_) => Some(Separator::Data),
                    None if cells.last().is_some_and(|cell| cell.is_header) => {
                        Some(Separator::Header)
                    }
                    None => Some(Separator::Data),
                };
                rows.push(TableRow {
                    cells,
                    is_header: false,
                    closed_by,
                    span: NONE,
                });
            }
            self.in_table = was_in_table;
            if !rows.is_empty() {
                out.push(Block::Table { rows, span: NONE });
            }
        }

        fn inlines(&mut self, nodes: &'d [Node]) -> Vec<Inline> {
            let mut out = Vec::new();
            for node in nodes {
                self.inline(node, &mut out);
            }
            out
        }

        fn text(&self, content: &str) -> Vec<Inline> {
            let mut out = Vec::new();
            for (i, line) in content.split('\n').enumerate() {
                if i > 0 {
                    out.push(Inline::SoftBreak(NONE));
                }
                out.extend(Inline::literal(line, self.in_table));
            }
            out
        }

        fn inline(&mut self, node: &'d Node, out: &mut Vec<Inline>) {
            match node.kind.as_str() {
                node::TEXT => {
                    if let Some(source) = string(node, SOURCE) {
                        out.push(Inline::Entity(source, NONE));
                    } else if node.props.contains(SMILEY) {
                        out.push(Inline::Smiley(content(node).to_string(), NONE));
                    } else if let Some(form) = node.props.get_str(NOWIKI) {
                        out.push(Inline::Nowiki {
                            content: content(node).to_string(),
                            tag: form == "tag",
                            span: NONE,
                        });
                    } else {
                        out.extend(self.text(content(node)));
                    }
                }
                node::STRONG => self.format(node, Inline::Bold, out),
                node::EMPHASIS => self.format(node, Inline::Italic, out),
                node::UNDERLINE => self.format(node, Inline::Underline, out),
                node::STRIKEOUT => self.format(node, Inline::Strikethrough, out),
                node::SUPERSCRIPT => self.format(node, Inline::Superscript, out),
                node::SUBSCRIPT => self.format(node, Inline::Subscript, out),
                node::CODE if !node.children.is_empty() => self.format(node, Inline::Code, out),
                node::CODE => {
                    let code = content(node);
                    if code.is_empty() {
                        return;
                    }
                    let children = if code.trim() != code || code.contains('\'') {
                        vec![Inline::Nowiki {
                            content: code.to_string(),
                            tag: code.contains('%'),
                            span: NONE,
                        }]
                    } else {
                        self.text(code)
                    };
                    out.push(Inline::Code(children, NONE));
                }
                node::LINK => self.link(node, out),
                node::IMAGE => {
                    self.lost_props(node, &[prop::TITLE]);
                    out.push(Inline::Image(image(node)));
                }
                node::LINE_BREAK if node.props.contains(NEWLINE) => {
                    out.push(Inline::SoftBreak(NONE));
                }
                node::LINE_BREAK => out.push(Inline::LineBreak(NONE)),
                node::SOFT_BREAK => out.push(Inline::SoftBreak(NONE)),
                node::RAW_INLINE => match node.props.get_str(prop::FORMAT) {
                    Some("dokuwiki") => {
                        out.push(Inline::Text(content(node).to_string(), NONE));
                    }
                    Some(format @ ("html" | "php")) => out.push(Inline::Raw {
                        format: format.to_string(),
                        content: content(node).to_string(),
                        span: NONE,
                    }),
                    _ => {
                        self.simplified(node, "raw content of another format kept as text");
                        out.extend(self.text(content(node)));
                    }
                },
                node::QUOTED => {
                    let single = node.props.get_str(prop::QUOTE_TYPE) == Some("single");
                    let mark = if single { "'" } else { "\"" };
                    out.push(Inline::Text(mark.to_string(), NONE));
                    out.extend(self.inlines(&node.children));
                    out.push(Inline::Text(mark.to_string(), NONE));
                }
                node::FOOTNOTE_DEF => self.footnote(&node.children, out),
                node::FOOTNOTE_REF => {
                    let label = node.props.get_str(prop::LABEL).unwrap_or("");
                    if let Some(&note) = self.footnotes.get(label)
                        && !self.in_footnote
                    {
                        self.footnote(note, out);
                    } else {
                        self.simplified(node, "footnote reference kept as text");
                        out.extend(self.text(&format!("[{label}]")));
                    }
                }
                kind => {
                    self.warn(
                        WarningKind::UnsupportedNode(kind.to_string()),
                        format!("DokuWiki has no {kind}; only its content is kept"),
                    );
                    let source = node.props.get_str("math:source").unwrap_or(content(node));
                    out.extend(self.text(source));
                    out.extend(self.inlines(&node.children));
                }
            }
        }

        fn footnote(&mut self, nodes: &'d [Node], out: &mut Vec<Inline>) {
            if self.in_footnote {
                self.warn(
                    WarningKind::Simplified(node::FOOTNOTE_DEF.to_string()),
                    "footnote in a footnote kept as text",
                );
            }
            let was_in_footnote = std::mem::replace(&mut self.in_footnote, true);
            let outer_formats = std::mem::replace(&mut self.outer_formats, self.formats.len());
            let blocks = self.blocks(nodes);
            let mut inlines = Vec::new();
            for block in blocks {
                match block {
                    Block::Paragraph {
                        inlines: paragraph, ..
                    } => {
                        if !matches!(inlines.last(), None | Some(Inline::Embedded(_))) {
                            self.warn(
                                WarningKind::Simplified(node::PARAGRAPH.to_string()),
                                "paragraphs in a footnote joined by line breaks",
                            );
                            inlines.push(Inline::LineBreak(NONE));
                        }
                        inlines.extend(paragraph);
                    }
                    Block::Heading { .. } => self.flatten(block, &mut inlines),
                    Block::Blockquote { .. } if self.in_quote || was_in_footnote => {
                        self.flatten(block, &mut inlines);
                    }
                    Block::List { .. } | Block::Table { .. } if was_in_footnote => {
                        self.flatten(block, &mut inlines);
                    }
                    block => inlines.push(Inline::Embedded(Box::new(block))),
                }
            }
            self.outer_formats = outer_formats;
            self.in_footnote = was_in_footnote;
            if was_in_footnote {
                out.push(Inline::Text(" (".to_string(), NONE));
                out.extend(inlines);
                out.push(Inline::Text(")".to_string(), NONE));
            } else {
                out.push(Inline::Footnote(inlines, NONE));
            }
        }

        /// DokuWiki's delimiters must touch the text they enclose, so blanks and breaks at the
        /// edges move outside.
        fn format(
            &mut self,
            node: &'d Node,
            wrap: fn(Vec<Inline>, Span) -> Inline,
            out: &mut Vec<Inline>,
        ) {
            let kind = node.kind.as_str();
            if let Some(at) = self.formats.iter().position(|open| *open == kind) {
                if at < self.outer_formats {
                    self.simplified(
                        node,
                        "a format around a footnote can't be used again in the footnote",
                    );
                }
                out.extend(self.inlines(&node.children));
                return;
            }
            self.formats.push(kind);
            let mut children = self.inlines(&node.children);
            self.formats.pop();
            while let Some(first) = children.first_mut() {
                match first {
                    Inline::Text(s, _) if s.trim_start().len() < s.len() => {
                        let rest = s.trim_start().to_string();
                        let blanks = s[..s.len() - rest.len()].to_string();
                        out.push(Inline::Text(blanks, NONE));
                        *s = rest;
                    }
                    Inline::Text(s, _) if s.is_empty() => {
                        children.remove(0);
                    }
                    Inline::SoftBreak(_) | Inline::LineBreak(_) => out.push(children.remove(0)),
                    _ => break,
                }
            }
            let mut after = Vec::new();
            while let Some(last) = children.last_mut() {
                match last {
                    Inline::Text(s, _) if s.trim_end().len() < s.len() => {
                        let blanks = s.split_off(s.trim_end().len());
                        after.push(Inline::Text(blanks, NONE));
                    }
                    Inline::Text(s, _) if s.is_empty() => {
                        children.pop();
                    }
                    Inline::SoftBreak(_) | Inline::LineBreak(_) => after.extend(children.pop()),
                    _ => break,
                }
            }
            if !children.is_empty() {
                out.push(wrap(children, NONE));
            }
            out.extend(after.into_iter().rev());
        }

        fn link(&mut self, node: &'d Node, out: &mut Vec<Inline>) {
            self.lost_props(node, &[prop::TITLE]);
            let url = node.props.get_str(prop::URL).unwrap_or("");
            let target = node.props.get_str(TARGET).unwrap_or(url);
            let syntax = match node.props.get_str(LINK_SYNTAX) {
                Some("bare") => LinkSyntax::Bare,
                Some("email") => LinkSyntax::Email,
                _ => LinkSyntax::Bracket,
            };
            let label = if node.props.contains(LINK_SYNTAX) {
                None
            } else if let [only] = node.children.as_slice()
                && only.kind.as_str() == node::IMAGE
            {
                self.lost_props(only, &[prop::TITLE]);
                Some(LinkLabel::Image(image(only)))
            } else {
                let inlines = self.inlines(&node.children);
                if inlines.iter().any(|i| {
                    !matches!(
                        i,
                        Inline::Text(..) | Inline::Nowiki { .. } | Inline::SoftBreak(_)
                    )
                }) {
                    self.simplified(node, "DokuWiki link labels hold plain text or one image");
                }
                Some(LinkLabel::Text(collect_inline_text(&inlines), NONE))
            };
            out.push(Inline::Link {
                url: target.to_string(),
                label,
                syntax,
                span: NONE,
            });
        }
    }

    /// Adds `:::` cells for the columns from `column` on that a cell above extends into.
    fn push_covered(covered: &mut [(i64, usize)], column: &mut usize, cells: &mut Vec<TableCell>) {
        while let Some((rows, colspan)) = covered.get_mut(*column)
            && *rows > 0
        {
            *rows -= 1;
            cells.push(TableCell {
                inlines: Vec::new(),
                is_header: false,
                align: None,
                colspan: *colspan,
                continues_above: true,
                span: NONE,
            });
            *column += *colspan;
        }
    }

    fn image(node: &Node) -> Image {
        let url = string(node, prop::URL).unwrap_or_default();
        let params = string(node, PARAMS).or_else(|| {
            let size = match (node.props.get_str("width"), node.props.get_str("height")) {
                (Some(width), Some(height)) => Some(format!("{width}x{height}")),
                (width, _) => width.map(str::to_string),
            };
            size.filter(|size| size.bytes().all(|c| c.is_ascii_digit() || c == b'x'))
        });
        Image {
            url,
            params,
            alt: string(node, prop::ALT),
            align: parse_align(node.props.get_str(ALIGN)),
            span: NONE,
        }
    }
}

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};
