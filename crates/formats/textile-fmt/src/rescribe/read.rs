use std::collections::HashMap;

use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, Severity,
    WarningKind,
};
use rescribe_std::{node, prop};

use super::{props, shown_url};
use crate::syntax;
use crate::{
    Block, BlockAttrs, DefinitionItem, DefinitionStyle, Diagnostic, Inline, ListItem, PhraseKind,
    RowGroupKind, Span, TableRow,
};

/// Parse Textile markup.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse Textile markup with custom options.
pub fn parse_with_options(
    input: &str,
    _options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    let (doc, diagnostics) = crate::parse::parse(input);
    let mut reader = Reader {
        aliases: HashMap::new(),
    };
    reader.collect_aliases(&doc.blocks);
    let root = Node::new(node::DOCUMENT).children(reader.blocks(&doc.blocks));
    Ok(ConversionResult::with_warnings(
        Document::new().with_content(root),
        diagnostics.into_iter().map(warning).collect(),
    ))
}

fn warning(diagnostic: Diagnostic) -> FidelityWarning {
    let severity = match diagnostic.severity {
        crate::Severity::Info => Severity::Info,
        _ => Severity::Minor,
    };
    FidelityWarning::new(
        severity,
        WarningKind::Simplified(diagnostic.code.to_string()),
        diagnostic.message,
    )
    .at(rescribe_core::Span {
        start: diagnostic.span.start,
        end: diagnostic.span.end,
    })
}

struct Reader<'a> {
    aliases: HashMap<&'a str, &'a str>,
}

fn optional(node: Node, key: &str, value: &Option<String>) -> Node {
    match value {
        Some(value) => node.prop(key, value.clone()),
        None => node,
    }
}

fn flag(node: Node, key: &str, set: bool) -> Node {
    if set { node.prop(key, true) } else { node }
}

fn with_attrs(node: Node, attrs: &BlockAttrs, align: &str) -> Node {
    let mut node = optional(node, prop::CLASSES, &attrs.class);
    node = optional(node, prop::ID, &attrs.id);
    node = optional(node, "style", &attrs.style);
    node = optional(node, "lang", &attrs.lang);
    if let Some(a) = attrs.align {
        node = node.prop(align, a.as_str());
    }
    if let Some(a) = attrs.valign {
        node = node.prop(props::VALIGN, a.as_str());
    }
    for (key, n) in [
        (props::INDENT_LEFT, attrs.indent_left),
        (props::INDENT_RIGHT, attrs.indent_right),
    ] {
        if n > 0 {
            node = node.prop(key, i64::from(n));
        }
    }
    node
}

fn spanned(node: Node, span: Span) -> Node {
    node.span(rescribe_core::Span {
        start: span.start,
        end: span.end,
    })
}

impl<'a> Reader<'a> {
    /// Aliases apply to the whole document, wherever they are defined; the last
    /// definition counts.
    fn collect_aliases(&mut self, blocks: &'a [Block]) {
        for block in blocks {
            match block {
                Block::LinkAlias { name, url, .. } => {
                    self.aliases.insert(name, url);
                }
                Block::Blockquote { blocks, .. } => self.collect_aliases(blocks),
                Block::List { items, .. } => {
                    for item in items {
                        self.collect_aliases(&item.blocks);
                    }
                }
                Block::DefinitionList { items, .. } => {
                    for item in items {
                        self.collect_aliases(&item.blocks);
                    }
                }
                _ => {}
            }
        }
    }

    fn blocks(&self, blocks: &[Block]) -> Vec<Node> {
        blocks
            .iter()
            .map(|b| spanned(self.block(b), b.span()))
            .collect()
    }

    fn block(&self, block: &Block) -> Node {
        let align = prop::STYLE_ALIGN;
        match block {
            Block::Paragraph {
                inlines,
                attrs,
                bare,
                ..
            } => {
                let kind = if *bare && has_block_tag(inlines) {
                    node::DIV
                } else {
                    node::PARAGRAPH
                };
                let node = Node::new(kind).children(self.inlines(inlines));
                with_attrs(flag(node, props::BARE, *bare), attrs, align)
            }
            Block::Heading {
                level,
                inlines,
                attrs,
                ..
            } => {
                let node = Node::new(node::HEADING)
                    .prop(prop::LEVEL, i64::from(*level))
                    .children(self.inlines(inlines));
                with_attrs(node, attrs, align)
            }
            Block::CodeBlock {
                content,
                preformatted,
                attrs,
                ..
            } => {
                let node = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content.clone());
                let mut attrs = attrs.clone();
                let language = if *preformatted {
                    None
                } else {
                    attrs.lang.take().or_else(|| attrs.class.take())
                };
                let node = optional(node, prop::LANGUAGE, &language);
                let node = flag(node, props::PREFORMATTED, *preformatted);
                with_attrs(node, &attrs, align)
            }
            Block::Blockquote {
                blocks,
                attrs,
                cite,
                extended,
                ..
            } => {
                let node = Node::new(node::BLOCKQUOTE).children(self.blocks(blocks));
                let node = optional(node, props::CITE_URL, cite);
                with_attrs(flag(node, props::EXTENDED, *extended), attrs, align)
            }
            Block::List { ordered, items, .. } => {
                let mut node = Node::new(node::LIST).prop(prop::ORDERED, *ordered);
                match items.first().and_then(|item| item.number.as_deref()) {
                    Some("_") => node = node.prop(props::CONTINUED, true),
                    Some(n) => match n.parse::<i64>() {
                        Ok(n) => node = node.prop(prop::START, n),
                        Err(_) => node = node.prop(props::NUMBER, n),
                    },
                    None => {}
                }
                // The first item's attributes are the list's.
                if let Some(first) = items.first() {
                    node = with_attrs(node, &first.attrs, align);
                }
                let items = items.iter().enumerate();
                node.children(items.map(|(i, item)| self.item(item, i == 0)))
            }
            Block::Table {
                attrs,
                summary,
                caption,
                columns,
                rows,
                ..
            } => {
                let mut children = Vec::new();
                if let Some(caption) = caption {
                    let node = Node::new(node::CAPTION).children(self.inlines(&caption.inlines));
                    children.push(spanned(
                        with_attrs(node, &caption.attrs, align),
                        caption.span,
                    ));
                }
                self.rows(rows, &mut children);
                let node = Node::new(node::TABLE).children(children);
                let node = optional(node, props::SUMMARY, summary);
                with_attrs(optional(node, props::COLUMNS, columns), attrs, align)
            }
            Block::HorizontalRule { .. } => Node::new(node::HORIZONTAL_RULE),
            Block::FootnoteDef {
                label,
                attrs,
                inlines,
                ..
            } => {
                let node = Node::new(node::FOOTNOTE_DEF)
                    .prop(prop::LABEL, label.clone())
                    .children(self.inlines(inlines));
                with_attrs(node, attrs, align)
            }
            Block::NoteDef {
                label,
                backlinks,
                attrs,
                inlines,
                ..
            } => {
                let node = Node::new(node::FOOTNOTE_DEF)
                    .prop(prop::LABEL, format!("#{label}"))
                    .children(self.inlines(inlines));
                let node = optional(node, props::BACKLINKS, &backlinks.map(String::from));
                with_attrs(node, attrs, align)
            }
            Block::NoteList {
                attrs,
                start,
                backlinks,
                unreferenced,
                ..
            } => {
                let node = Node::new(props::NOTE_LIST_NODE);
                let node = optional(node, prop::START, &start.map(String::from));
                let node = optional(node, props::BACKLINKS, &backlinks.map(String::from));
                with_attrs(flag(node, props::UNREFERENCED, *unreferenced), attrs, align)
            }
            Block::DefinitionList { style, items, .. } => {
                let redcloth = *style == DefinitionStyle::RedCloth;
                let node = flag(Node::new(node::DEFINITION_LIST), props::REDCLOTH, redcloth);
                let node = match items.first() {
                    Some(first) if !redcloth => with_attrs(node, &first.attrs, align),
                    _ => node,
                };
                let items = items.iter().enumerate();
                node.children(items.map(|(i, item)| self.definition(item, i == 0 && !redcloth)))
            }
            Block::LinkAlias { name, url, .. } => Node::new(props::LINK_ALIAS_NODE)
                .prop(prop::LABEL, name.clone())
                .prop(prop::URL, url.clone()),
            Block::Comment { content, .. } => {
                Node::new(props::COMMENT_NODE).prop(prop::CONTENT, content.clone())
            }
            Block::Raw { content, .. } => Node::new(node::RAW_BLOCK)
                .prop(prop::CONTENT, content.clone())
                .prop(prop::FORMAT, "textile"),
            Block::Html { content, .. } => Node::new(node::RAW_BLOCK)
                .prop(prop::CONTENT, content.clone())
                .prop(prop::FORMAT, "html"),
        }
    }

    fn item(&self, item: &ListItem, first: bool) -> Node {
        let mut node = Node::new(node::LIST_ITEM).children(self.blocks(&item.blocks));
        if !first {
            node = optional(node, props::NUMBER, &item.number);
            node = with_attrs(node, &item.attrs, prop::STYLE_ALIGN);
        }
        spanned(node, item.span)
    }

    fn definition(&self, item: &DefinitionItem, leads_list: bool) -> Node {
        let kind = if item.is_term {
            node::DEFINITION_TERM
        } else {
            node::DEFINITION_DESC
        };
        let mut node = Node::new(kind).children(self.unwrapped(&item.blocks));
        if !leads_list {
            node = with_attrs(node, &item.attrs, prop::STYLE_ALIGN);
        }
        spanned(node, item.span)
    }

    /// The content of a term, description or cell: inline nodes if a paragraph
    /// is all there is.
    fn unwrapped(&self, blocks: &[Block]) -> Vec<Node> {
        match blocks {
            [Block::Paragraph { inlines, .. }] => self.inlines(inlines),
            blocks => self.blocks(blocks),
        }
    }

    /// Rows go into the row group they follow, if any.
    fn rows(&self, rows: &[TableRow], out: &mut Vec<Node>) {
        let mut in_group = false;
        for row in rows {
            if let Some(group) = &row.group {
                let kind = match group.kind {
                    RowGroupKind::Head => node::TABLE_HEAD,
                    RowGroupKind::Body => node::TABLE_BODY,
                    RowGroupKind::Foot => node::TABLE_FOOT,
                };
                out.push(with_attrs(Node::new(kind), &group.attrs, prop::STYLE_ALIGN));
                in_group = true;
                if row.cells.is_empty() {
                    continue;
                }
            }
            let node = Node::new(node::TABLE_ROW).children(row.cells.iter().map(|cell| {
                let kind = if cell.is_header {
                    node::TABLE_HEADER
                } else {
                    node::TABLE_CELL
                };
                let mut node = Node::new(kind).children(self.unwrapped(&cell.blocks));
                for (key, n) in [(prop::COLSPAN, cell.colspan), (prop::ROWSPAN, cell.rowspan)] {
                    if let Some(n) = n {
                        node = node.prop(key, i64::from(n));
                    }
                }
                spanned(with_attrs(node, &cell.attrs, prop::ALIGN), cell.span)
            }));
            let node = spanned(with_attrs(node, &row.attrs, prop::STYLE_ALIGN), row.span);
            match out.last_mut() {
                Some(group) if in_group => group.children.push(node),
                _ => out.push(node),
            }
        }
    }

    fn inlines(&self, inlines: &[Inline]) -> Vec<Node> {
        inlines
            .iter()
            .map(|i| spanned(self.inline(i), i.span()))
            .collect()
    }

    fn with_url(&self, node: Node, url: &str) -> Node {
        match self.aliases.get(url) {
            Some(target) => node.prop(prop::URL, *target).prop(props::ALIAS, url),
            None => node.prop(prop::URL, url),
        }
    }

    fn inline(&self, inline: &Inline) -> Node {
        let align = prop::ALIGN;
        let content = |kind: &str, s: &str| Node::new(kind).prop(prop::CONTENT, s);
        match inline {
            Inline::Text(s, _) => content(node::TEXT, s),
            Inline::Phrase {
                kind,
                attrs,
                cite,
                bracketed,
                children,
                ..
            } => {
                let node = match kind {
                    PhraseKind::Strong => Node::new(node::STRONG),
                    PhraseKind::Bold => {
                        Node::new(node::STRONG).prop(props::DELIMITER, kind.delimiter())
                    }
                    PhraseKind::Emphasis => Node::new(node::EMPHASIS),
                    PhraseKind::Italic => {
                        Node::new(node::EMPHASIS).prop(props::DELIMITER, kind.delimiter())
                    }
                    PhraseKind::Deleted => Node::new(node::STRIKEOUT),
                    PhraseKind::Inserted => Node::new(node::UNDERLINE),
                    PhraseKind::Superscript => Node::new(node::SUPERSCRIPT),
                    PhraseKind::Subscript => Node::new(node::SUBSCRIPT),
                    PhraseKind::Citation => Node::new(node::SPAN).prop(props::CITE, true),
                    PhraseKind::Span => Node::new(node::SPAN),
                };
                let node = node.children(self.inlines(children));
                let node = optional(node, props::CITE_URL, cite);
                with_attrs(flag(node, props::BRACKETED, *bracketed), attrs, align)
            }
            Inline::Code(s, _) => content(node::CODE, s),
            Inline::Link {
                url,
                title,
                attrs,
                bracketed,
                children,
                ..
            } => {
                let node = self.with_url(Node::new(node::LINK), url);
                let node = optional(node, prop::TITLE, title);
                let node = if children.is_empty() {
                    let shown = match self.aliases.get(url.as_str()) {
                        Some(target) => shown_url(target, true),
                        None => shown_url(url, false),
                    };
                    node.prop(props::SELF_LINK, true)
                        .child(spanned(content(node::TEXT, shown), inline.span()))
                } else {
                    node.children(self.inlines(children))
                };
                with_attrs(flag(node, props::BRACKETED, *bracketed), attrs, align)
            }
            Inline::Image {
                url,
                alt,
                attrs,
                href,
                bracketed,
                ..
            } => {
                let image = Node::new(node::IMAGE).prop(prop::URL, url.clone());
                let image = with_attrs(optional(image, prop::ALT, alt), attrs, align);
                let node = match href {
                    Some(href) => self
                        .with_url(Node::new(node::LINK), href)
                        .prop(props::IMAGE_LINK, true)
                        .child(spanned(image, inline.span())),
                    None => image,
                };
                flag(node, props::BRACKETED, *bracketed)
            }
            Inline::FootnoteRef { label, linked, .. } => {
                let node = Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, label.clone());
                flag(node, props::UNLINKED, !linked)
            }
            Inline::NoteRef {
                label,
                attrs,
                linked,
                ..
            } => {
                let node = Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, format!("#{label}"));
                with_attrs(flag(node, props::UNLINKED, !linked), attrs, align)
            }
            Inline::LineBreak(_) => Node::new(node::LINE_BREAK),
            Inline::SoftBreak(_) => Node::new(node::SOFT_BREAK),
            Inline::Raw(s, _) => content(node::RAW_INLINE, s).prop(prop::FORMAT, "textile"),
            Inline::Html(s, _) => content(node::RAW_INLINE, s).prop(prop::FORMAT, "html"),
            Inline::Acronym { text, title, .. } => Node::new(node::SPAN)
                .prop(props::ABBR, true)
                .prop(prop::TITLE, title.clone())
                .child(content(node::TEXT, text)),
        }
    }
}

fn has_block_tag(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inline| match inline {
        Inline::Html(html, _) => syntax::is_block_tag(html),
        Inline::Phrase { children, .. } | Inline::Link { children, .. } => has_block_tag(children),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(input: &str) -> Node {
        parse(input).unwrap().value.content
    }

    #[test]
    fn aliases_are_resolved() {
        let root = root("\"a\":x \"$\":x\n\n[x]http://x.org/");
        let links = &root.children[0].children;
        for i in [0, 2] {
            assert_eq!(links[i].props.get_str(prop::URL), Some("http://x.org/"));
        }
        let text = &links[2].children[0];
        assert_eq!(text.props.get_str(prop::CONTENT), Some("http://x.org/"));
        let root = self::root("* \"a\":x\n[x]http://x.org/");
        let link = &root.children[0].children[0].children[0].children[0];
        assert_eq!(link.props.get_str(prop::URL), Some("http://x.org/"));
    }

    #[test]
    fn visible_text_is_in_text_nodes() {
        fn text(node: &Node) -> String {
            let own = node.props.get_str(prop::CONTENT).unwrap_or_default();
            own.to_string() + &node.children.iter().map(text).collect::<String>()
        }
        for (input, expected) in [
            ("HTML(Markup)", "HTML"),
            ("\"$\":http://x.org/a", "x.org/a"),
            ("\"$\":mailto:a@b.c", "a@b.c"),
            ("??:http://x.org/ T??", "T"),
        ] {
            assert_eq!(text(&root(input)), expected, "{input}");
        }
    }

    #[test]
    fn a_linked_image_is_in_a_link() {
        let link = &root("!a.png!:http://x.org/").children[0].children[0];
        assert_eq!(link.kind.as_str(), node::LINK);
        assert_eq!(link.children[0].kind.as_str(), node::IMAGE);
    }

    #[test]
    fn attributes_of_the_first_item_are_the_lists() {
        for input in ["*(x) a\n*(y) b", ";(x) a\n:(y) b"] {
            let list = &root(input).children[0];
            assert_eq!(list.props.get_str(prop::CLASSES), Some("x"));
            assert_eq!(list.children[0].props.get_str(prop::CLASSES), None);
            assert_eq!(list.children[1].props.get_str(prop::CLASSES), Some("y"));
        }
    }

    #[test]
    fn diagnostics_become_warnings() {
        assert_eq!(parse("*a").unwrap().warnings.len(), 1);
        assert_eq!(parse("bc[c++]. a").unwrap().warnings.len(), 1);
        assert_eq!(parse("*a*").unwrap().warnings.len(), 0);
    }

    #[test]
    fn row_groups_hold_their_rows() {
        let table = &root("|^.\n|_. a|\n|-.\n|b|\n|c|").children[0];
        let kinds: Vec<_> = table
            .children
            .iter()
            .map(|n| (n.kind.as_str(), n.children.len()))
            .collect();
        assert_eq!(kinds, [(node::TABLE_HEAD, 1), (node::TABLE_BODY, 2)]);
    }
}
