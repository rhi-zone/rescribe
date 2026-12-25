//! AST to `Document`.

use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, Severity,
    WarningKind,
};
use rescribe_std::{node, prop};

use super::{RAW_FORMAT, key};
use crate::ast::*;
use crate::syntax::format_params;

/// Deepest nesting of footnotes that are taken apart; others are kept raw.
const MAX_FOOTNOTE_DEPTH: usize = 10;

/// Parse TikiWiki markup into a document.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse TikiWiki markup with options.
pub fn parse_with_options(
    input: &str,
    _options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    let (doc, diagnostics) = crate::parse(input);
    let mut reader = Reader {
        input,
        footnotes: Vec::new(),
        footnote_count: 0,
        footnote_depth: 0,
        diagnostics,
    };
    let mut content = reader.blocks(&doc.blocks);
    content.append(&mut reader.footnotes);
    let document = Document {
        content: Node::new(node::DOCUMENT)
            .children(content)
            .span(span(doc.span)),
        resources: Default::default(),
        metadata: Default::default(),
        source: None,
    };
    let warnings = reader
        .diagnostics
        .into_iter()
        .map(|d| {
            let kind = WarningKind::Simplified(d.code.to_string());
            FidelityWarning::new(Severity::Minor, kind, d.message).at(span(d.span))
        })
        .collect();
    Ok(ConversionResult::with_warnings(document, warnings))
}

fn span(s: Span) -> rescribe_core::Span {
    rescribe_core::Span {
        start: s.start,
        end: s.end,
    }
}

fn text(content: &str) -> Node {
    Node::new(node::TEXT).prop(prop::CONTENT, content)
}

fn with(node: Node, key: &str, value: Option<&str>) -> Node {
    match value {
        Some(value) => node.prop(key, value),
        None => node,
    }
}

fn with_params(node: Node, params: &Params) -> Node {
    let params = (!params.is_empty()).then(|| format_params(params));
    with(node, key::PARAMS, params.as_deref())
}

fn with_fold(node: Node, fold: Option<Fold>) -> Node {
    let fold = fold.map(|f| match f {
        Fold::Open => "open",
        Fold::Closed => "closed",
    });
    with(node, key::FOLD, fold)
}

fn preformatted(kind: &str, wiki: bool, content: &str) -> Node {
    Node::new(kind)
        .prop(prop::CONTENT, content)
        .prop(key::PREFORMATTED, if wiki { "pre" } else { "pp" })
}

struct Reader<'a> {
    input: &'a str,
    /// Definitions of the `{FOOTNOTE()}`s seen, for the end of the document.
    footnotes: Vec<Node>,
    footnote_count: usize,
    /// How many footnotes are around the current position.
    footnote_depth: usize,
    diagnostics: Vec<Diagnostic>,
}

impl Reader<'_> {
    fn blocks(&mut self, blocks: &[Block]) -> Vec<Node> {
        blocks.iter().map(|b| self.block(b)).collect()
    }

    fn block(&mut self, block: &Block) -> Node {
        match block {
            Block::Paragraph { inlines, span: s } => self.paragraph(inlines).span(span(*s)),
            Block::Heading {
                level,
                fold,
                numbering,
                inlines,
                span: s,
            } => {
                let numbering = match numbering {
                    HeadingNumbering::None => None,
                    HeadingNumbering::Numbered => Some("numbered"),
                    HeadingNumbering::Restart => Some("restart"),
                };
                let n = Node::new(node::HEADING)
                    .prop(prop::LEVEL, *level as i64)
                    .children(self.inlines(inlines))
                    .span(span(*s));
                with(with_fold(n, *fold), key::NUMBERING, numbering)
            }
            Block::TitleBar { inlines, span: s } => Node::new(node::DIV)
                .prop(key::TITLE_BAR, true)
                .child(self.paragraph(inlines).span(span(*s)))
                .span(span(*s)),
            Block::CodeBlock {
                params,
                content,
                span: s,
            } => {
                let n = Node::new(node::CODE_BLOCK)
                    .prop(prop::CONTENT, content.as_str())
                    .span(span(*s));
                with_params(with(n, prop::LANGUAGE, code_language(params)), params)
            }
            Block::Preformatted {
                wiki,
                content,
                span: s,
            } => preformatted(node::CODE_BLOCK, *wiki, content).span(span(*s)),
            Block::Blockquote {
                params,
                blocks,
                span: s,
            } => {
                let n = Node::new(node::BLOCKQUOTE).children(self.blocks(blocks));
                with_params(n, params).span(span(*s))
            }
            Block::Container {
                kind,
                params,
                blocks,
                span: s,
            } => {
                let mut n = Node::new(node::DIV)
                    .prop(key::CONTAINER, kind.plugin_name())
                    .children(self.blocks(blocks));
                if *kind == ContainerKind::Center {
                    n = n.prop(prop::STYLE_ALIGN, "center");
                }
                with_params(n, params).span(span(*s))
            }
            Block::List {
                ordered,
                items,
                span: s,
            } => Node::new(node::LIST)
                .prop(prop::ORDERED, *ordered)
                .children(items.iter().map(|item| self.item(item)))
                .span(span(*s)),
            Block::DefinitionList { items, span: s } => {
                let mut children = Vec::with_capacity(2 * items.len());
                for item in items {
                    let s = span(item.span);
                    let term = Node::new(node::DEFINITION_TERM).children(self.inlines(&item.term));
                    children.push(term.span(s));
                    let desc = self.paragraph(&item.desc).span(s);
                    children.push(Node::new(node::DEFINITION_DESC).child(desc).span(s));
                }
                Node::new(node::DEFINITION_LIST)
                    .children(children)
                    .span(span(*s))
            }
            Block::Table { rows, span: s } => self.table(rows).span(span(*s)),
            Block::HorizontalRule { width, span: s } => {
                let n = Node::new(node::HORIZONTAL_RULE).span(span(*s));
                if *width == 3 {
                    n
                } else {
                    n.prop(key::WIDTH, *width as i64)
                }
            }
            Block::PageBreak { span: s } => Node::new(node::DIV)
                .prop(prop::LAYOUT_PAGE_BREAK, true)
                .span(span(*s)),
        }
    }

    fn paragraph(&mut self, inlines: &[Inline]) -> Node {
        Node::new(node::PARAGRAPH).children(self.inlines(inlines))
    }

    fn item(&mut self, item: &ListItem) -> Node {
        let mut n = Node::new(node::LIST_ITEM).span(span(item.span));
        if item.implicit {
            n = n.prop(key::IMPLICIT, true);
        }
        if let (Some(first), Some(last)) = (item.inlines.first(), item.inlines.last()) {
            let s = Span::new(first.span().start, last.span().end);
            n = n.child(self.paragraph(&item.inlines).span(span(s)));
        }
        with_fold(n.children(self.blocks(&item.children)), item.fold)
    }

    fn table(&mut self, rows: &[TableRow]) -> Node {
        let columns = rows.iter().map(|r| r.cells.len()).max().unwrap_or(0);
        let mut table = Vec::with_capacity(rows.len());
        for (i, row) in rows.iter().enumerate() {
            let mut cells: Vec<Node> = Vec::with_capacity(row.cells.len());
            for cell in &row.cells {
                let n = Node::new(node::TABLE_CELL).children(self.inlines(&cell.inlines));
                cells.push(n.span(span(cell.span)));
            }
            let missing = columns - row.cells.len();
            if missing > 0
                && let Some(last) = cells.last_mut()
            {
                last.props.set(prop::COLSPAN, missing as i64 + 1);
            }
            let mut n = Node::new(node::TABLE_ROW)
                .children(cells)
                .span(span(row.span));
            if i > 0 && row.delimiter == RowDelimiter::Pipes {
                n = n.prop(key::ROW_DELIMITER, "||");
            }
            table.push(n);
        }
        Node::new(node::TABLE).children(table)
    }

    fn inlines(&mut self, inlines: &[Inline]) -> Vec<Node> {
        inlines.iter().map(|i| self.inline(i)).collect()
    }

    /// The label of a link, or its target if it has none.
    fn label(&mut self, n: Node, children: &[Inline], target: &str, s: Span) -> Node {
        if children.is_empty() {
            n.prop(key::UNLABELED, true)
                .child(text(target).span(span(s)))
        } else {
            n.children(self.inlines(children))
        }
    }

    fn inline(&mut self, inline: &Inline) -> Node {
        let mut wrap = |kind: &str, c: &[Inline]| Node::new(kind).children(self.inlines(c));
        let n = match inline {
            Inline::Text(s, _) => text(s),
            Inline::SoftBreak { .. } => Node::new(node::SOFT_BREAK),
            Inline::LineBreak { .. } => Node::new(node::LINE_BREAK),
            Inline::Bold(c, _) => wrap(node::STRONG, c),
            Inline::Italic(c, _) => wrap(node::EMPHASIS, c),
            Inline::Underline(c, _) => wrap(node::UNDERLINE, c),
            Inline::Strikethrough(c, _) => wrap(node::STRIKEOUT, c),
            Inline::Superscript(c, _) => wrap(node::SUPERSCRIPT, c),
            Inline::Subscript(c, _) => wrap(node::SUBSCRIPT, c),
            Inline::Box(c, _) => wrap(node::SPAN, c).prop(key::BOX, true),
            Inline::Center(c, _) => wrap(node::SPAN, c).prop(prop::STYLE_ALIGN, "center"),
            Inline::Color {
                foreground,
                background,
                children,
                ..
            } => {
                let foreground = Some(foreground.as_str()).filter(|f| !f.is_empty());
                let n = with(wrap(node::SPAN, children), prop::STYLE_COLOR, foreground);
                with(n, prop::STYLE_BG_COLOR, background.as_deref())
            }
            Inline::Code(s, _) => Node::new(node::CODE).prop(prop::CONTENT, s.as_str()),
            Inline::Link {
                url,
                children,
                relation,
                span: s,
            } => {
                let n = Node::new(node::LINK).prop(prop::URL, url.as_str());
                let n = with(n, key::RELATION, relation.as_deref());
                self.label(n, children, url, *s)
            }
            Inline::WikiLink {
                page,
                anchor,
                relation,
                children,
                span: s,
            } => {
                let url = match anchor {
                    Some(anchor) => format!("{page}#{anchor}"),
                    None => page.clone(),
                };
                let n = Node::new(node::LINK)
                    .prop(prop::URL, url)
                    .prop(key::WIKILINK, page.as_str());
                let n = with(n, key::ANCHOR, anchor.as_deref());
                let n = with(n, key::RELATION, relation.as_deref());
                self.label(n, children, page, *s)
            }
            Inline::Image {
                url, alt, params, ..
            } => {
                let n = Node::new(node::IMAGE).prop(prop::URL, url.as_str());
                let alt = Some(alt.as_str()).filter(|a| !a.is_empty());
                with_params(with(n, prop::ALT, alt), params)
            }
            Inline::Nowiki(s, _) => text(s).prop(key::NOWIKI, true),
            Inline::Preformatted { wiki, content, .. } => preformatted(node::CODE, *wiki, content),
            Inline::CharRef { source, ch, .. } => {
                text(ch.encode_utf8(&mut [0; 4])).prop(key::CHAR_REF, source.as_str())
            }
            Inline::Plugin {
                name,
                args,
                body: Some(body),
                span: s,
                ..
            } if name == "FOOTNOTE"
                && args.is_empty()
                && self.footnote_depth < MAX_FOOTNOTE_DEPTH =>
            {
                self.footnote(body, s.end - "{FOOTNOTE}".len() - body.len())
            }
            Inline::Comment { span: s, .. } | Inline::Plugin { span: s, .. } => {
                Node::new(node::RAW_INLINE)
                    .prop(prop::FORMAT, RAW_FORMAT)
                    .prop(prop::CONTENT, &self.input[s.start..s.end])
            }
        };
        n.span(span(inline.span()))
    }

    /// `body` starts at `start` in the input.
    fn footnote(&mut self, body: &str, start: usize) -> Node {
        self.footnote_count += 1;
        let label = self.footnote_count.to_string();
        let (mut doc, diagnostics) = crate::parse(body);
        let shift = |s: Span| Span::new(start + s.start, start + s.end);
        doc.map_spans(&mut |s| shift(s));
        self.diagnostics
            .extend(diagnostics.into_iter().map(|mut d| {
                d.span = shift(d.span);
                d
            }));
        let index = self.footnotes.len();
        self.footnote_depth += 1;
        let definition = Node::new(node::FOOTNOTE_DEF)
            .prop(prop::LABEL, label.as_str())
            .children(self.blocks(&doc.blocks));
        self.footnote_depth -= 1;
        // Before the footnotes in it, which come after it by number.
        self.footnotes.insert(index, definition);
        Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn children(input: &str) -> Vec<Node> {
        parse(input).unwrap().value.content.children
    }

    #[test]
    fn list_items_hold_paragraphs() {
        let list = &children("* a\n** b")[0];
        let item = &list.children[0];
        assert_eq!(item.children[0].kind.as_str(), node::PARAGRAPH);
        assert_eq!(item.children[1].kind.as_str(), node::LIST);
    }

    #[test]
    fn short_rows_have_a_colspan() {
        let table = &children("||a|b\nc||")[0];
        let cell = &table.children[1].children[0];
        assert_eq!(cell.props.get_int(prop::COLSPAN), Some(2));
    }

    #[test]
    fn footnotes() {
        let content = children("x{FOOTNOTE()}a __b__{FOOTNOTE}");
        assert_eq!(content[0].children[1].kind.as_str(), node::FOOTNOTE_REF);
        assert_eq!(content[1].kind.as_str(), node::FOOTNOTE_DEF);
    }

    #[test]
    fn problems_in_footnotes_are_reported_where_they_are() {
        let input = "x{FOOTNOTE()}a || b{FOOTNOTE()}c || d{FOOTNOTE}{FOOTNOTE}";
        let result = parse(input).unwrap();
        let starts: Vec<_> = result
            .warnings
            .iter()
            .filter_map(|w| w.span.as_ref().map(|s| s.start))
            .collect();
        let pipes: Vec<_> = input.match_indices("||").map(|(i, _)| i).collect();
        assert_eq!(starts, pipes);
    }
}
