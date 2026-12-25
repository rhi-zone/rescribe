use crate::ast::{Block, DefinitionKind, HtmlTag, Inline, LinkKind, Span, TableCaption, TableCell};
use crate::emit::{block_markup, inline_markup};
use crate::lex::attribute;
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, Properties, Severity,
    WarningKind,
};
use rescribe_std::{node, prop};

/// Parse MediaWiki markup into a document.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    let (ast, diagnostics) = crate::parse_str(input);
    let mut reader = Reader::default();
    for d in diagnostics {
        let kind = WarningKind::Simplified(d.code.to_string());
        let warning = FidelityWarning::new(Severity::Minor, kind, d.message);
        reader.warnings.push(warning.at(ir_span(d.span)));
    }
    let children = reader.blocks(&ast.blocks);
    let document = Document {
        content: Node::new(node::DOCUMENT).children(children),
        resources: Default::default(),
        metadata: Properties::new(),
        source: None,
    };
    Ok(ConversionResult::with_warnings(document, reader.warnings))
}

#[derive(Default)]
struct Reader {
    warnings: Vec<FidelityWarning>,
}

fn at(node: Node, span: Span) -> Node {
    node.span(ir_span(span))
}

fn ir_span(span: Span) -> rescribe_core::Span {
    rescribe_core::Span {
        start: span.start,
        end: span.end,
    }
}

fn text(content: &str) -> Node {
    Node::new(node::TEXT).prop(prop::CONTENT, content)
}

fn raw(kind: &str, content: String) -> Node {
    Node::new(kind)
        .prop(prop::FORMAT, "mediawiki")
        .prop(prop::CONTENT, content)
}

fn with_attrs(node: Node, key: &str, attrs: &str) -> Node {
    if attrs.is_empty() {
        node
    } else {
        node.prop(key, attrs)
    }
}

/// Attributes with a meaning in the IR, plus the raw text of them all.
fn html_attrs(mut node: Node, attrs: &str) -> Node {
    if let Some(id) = attribute(attrs, "id") {
        node = node.prop(prop::ID, id);
    }
    if let Some(classes) = attribute(attrs, "class") {
        node = node.prop(prop::CLASSES, classes);
    }
    with_attrs(node, "html:attrs", attrs)
}

fn html(node: Node, tag: &HtmlTag<'_>) -> Node {
    html_attrs(node.prop("html:tag", tag.name.as_ref()), &tag.attrs)
}

/// Page titles are written with spaces and addressed with underscores.
fn page_url(target: &str) -> String {
    target
        .strip_prefix(':')
        .unwrap_or(target)
        .trim()
        .replace(' ', "_")
}

/// The text of `inlines`, or `None` if they hold more than text.
fn plain(inlines: &[Inline]) -> Option<String> {
    let mut out = String::new();
    for i in inlines {
        match i {
            Inline::Text { text, .. } => out.push_str(text),
            Inline::Nowiki { content, .. } => out.push_str(content),
            Inline::SoftBreak { .. } => out.push('\n'),
            _ => return None,
        }
    }
    Some(out)
}

fn flat_text(nodes: &[Node], out: &mut String) {
    for n in nodes {
        match n.kind.as_str() {
            node::SOFT_BREAK | node::LINE_BREAK => out.push('\n'),
            _ => out.push_str(n.props.get_str(prop::CONTENT).unwrap_or("")),
        }
        flat_text(&n.children, out);
    }
}

impl Reader {
    fn simplified(&mut self, what: &str, message: &str, span: Span) {
        let kind = WarningKind::Simplified(what.to_string());
        self.warnings
            .push(FidelityWarning::new(Severity::Minor, kind, message).at(ir_span(span)));
    }

    fn blocks(&mut self, blocks: &[Block]) -> Vec<Node> {
        blocks.iter().map(|b| self.block(b)).collect()
    }

    fn block(&mut self, block: &Block) -> Node {
        let n = match block {
            Block::Paragraph { inlines, .. } => {
                Node::new(node::PARAGRAPH).children(self.inlines(inlines))
            }
            Block::Heading { level, inlines, .. } => Node::new(node::HEADING)
                .prop(prop::LEVEL, i64::from(*level))
                .children(self.inlines(inlines)),
            Block::Preformatted { inlines, span } => {
                let n = Node::new(node::CODE_BLOCK).prop("mediawiki:preformatted", true);
                if let Some(content) = plain(inlines) {
                    n.prop(prop::CONTENT, content)
                } else {
                    self.simplified(
                        "preformatted",
                        "markup inside preformatted text is kept only as mediawiki:raw",
                        *span,
                    );
                    let mut content = String::new();
                    flat_text(&self.inlines(inlines), &mut content);
                    n.prop(prop::CONTENT, content)
                        .prop("mediawiki:raw", block_markup(block))
                }
            }
            Block::CodeBlock {
                tag,
                language,
                attrs,
                content,
                ..
            } => {
                let mut n = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content.as_str());
                if let Some(language) = language {
                    n = n.prop(prop::LANGUAGE, language.as_str());
                }
                if tag != "syntaxhighlight" {
                    n = n.prop("mediawiki:tag", tag.as_str());
                }
                with_attrs(n, "mediawiki:attrs", attrs)
            }
            Block::PreBlock { attrs, content, .. } => {
                let n = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content.as_str());
                html_attrs(n.prop("html:tag", "pre"), attrs)
            }
            Block::List { ordered, items, .. } => {
                let items = items.iter().map(|item| {
                    at(
                        Node::new(node::LIST_ITEM).children(self.blocks(&item.blocks)),
                        item.span,
                    )
                });
                Node::new(node::LIST)
                    .prop(prop::ORDERED, *ordered)
                    .children(items)
            }
            Block::DefinitionList { items, .. } => {
                let mut children = Vec::new();
                for item in items {
                    let n = match item.kind {
                        DefinitionKind::Term => {
                            Node::new(node::DEFINITION_TERM).children(self.flow(&item.blocks))
                        }
                        DefinitionKind::Description { same_line } => {
                            // Consumers pair descriptions with a term, and an
                            // indented paragraph has none.
                            if children.is_empty() {
                                children.push(
                                    Node::new(node::DEFINITION_TERM)
                                        .prop("mediawiki:implicit", true),
                                );
                            }
                            let n = Node::new(node::DEFINITION_DESC)
                                .children(self.blocks(&item.blocks));
                            if same_line {
                                n.prop("mediawiki:same-line", true)
                            } else {
                                n
                            }
                        }
                    };
                    children.push(at(n, item.span));
                }
                Node::new(node::DEFINITION_LIST).children(children)
            }
            Block::HorizontalRule { tag, .. } => {
                let n = Node::new(node::HORIZONTAL_RULE);
                match tag {
                    Some(tag) => html(n, tag),
                    None => n,
                }
            }
            Block::Table {
                attrs,
                captions,
                rows,
                ..
            } => {
                let mut children = Vec::new();
                let mut captions = captions.iter().peekable();
                for (i, row) in rows.iter().enumerate() {
                    while let Some(c) = captions.next_if(|c| c.row <= i) {
                        children.push(self.caption(c));
                    }
                    let cells: Vec<Node> = row.cells.iter().map(|c| self.cell(c)).collect();
                    let mut n = Node::new(node::TABLE_ROW).children(cells);
                    if row.marker != (i > 0) {
                        n = n.prop("mediawiki:row-marker", row.marker);
                    }
                    children.push(at(with_attrs(n, "mediawiki:attrs", &row.attrs), row.span));
                }
                for c in captions {
                    children.push(self.caption(c));
                }
                html_attrs(Node::new(node::TABLE), attrs).children(children)
            }
            Block::Blockquote {
                attrs, children, ..
            } => html_attrs(Node::new(node::BLOCKQUOTE), attrs).children(self.blocks(children)),
            Block::HtmlBlock { tag, children, .. } => self.html_block(tag, children),
            Block::Comment { .. } | Block::Redirect { .. } => {
                raw(node::RAW_BLOCK, block_markup(block))
            }
            Block::RawBlock { content, .. } => raw(node::RAW_BLOCK, content.clone()),
        };
        at(n, block.span())
    }

    fn html_block(&mut self, tag: &HtmlTag<'_>, children: &[Block]) -> Node {
        let level = tag
            .name
            .strip_prefix('h')
            .and_then(|n| n.parse::<i64>().ok());
        let kind = match tag.name.as_ref() {
            "ul" | "ol" => node::LIST,
            "li" => node::LIST_ITEM,
            "dl" => node::DEFINITION_LIST,
            "dt" => node::DEFINITION_TERM,
            "dd" => node::DEFINITION_DESC,
            "table" => node::TABLE,
            "caption" => node::CAPTION,
            "tr" => node::TABLE_ROW,
            "td" => node::TABLE_CELL,
            "th" => node::TABLE_HEADER,
            _ if level.is_some() => node::HEADING,
            _ => node::DIV,
        };
        let mut n = html(Node::new(kind), tag);
        if let Some(level) = level {
            n = n.prop(prop::LEVEL, level);
        }
        if kind == node::LIST {
            n = n.prop(prop::ORDERED, tag.name == "ol");
        }
        let children = match kind {
            node::HEADING | node::DEFINITION_TERM | node::CAPTION => self.flow(children),
            node::TABLE_CELL | node::TABLE_HEADER => self.flow_if_single(children),
            _ => self.blocks(children),
        };
        n.children(children)
    }

    /// Blocks where the IR wants inlines: paragraphs dissolve.
    fn flow(&mut self, blocks: &[Block]) -> Vec<Node> {
        let mut out = Vec::new();
        for b in blocks {
            match b {
                Block::Paragraph { inlines, .. } => {
                    if !out.is_empty() {
                        out.push(Node::new(node::SOFT_BREAK));
                    }
                    out.extend(self.inlines(inlines));
                }
                b => out.push(self.block(b)),
            }
        }
        out
    }

    fn flow_if_single(&mut self, blocks: &[Block]) -> Vec<Node> {
        match blocks {
            [Block::Paragraph { inlines, .. }] => self.inlines(inlines),
            blocks => self.blocks(blocks),
        }
    }

    fn caption(&mut self, caption: &TableCaption) -> Node {
        let n = Node::new(node::CAPTION).children(self.inlines(&caption.inlines));
        let n = with_attrs(n, "mediawiki:attrs", &caption.attrs);
        at(n, caption.span)
    }

    fn cell(&mut self, cell: &TableCell) -> Node {
        let kind = if cell.is_header {
            node::TABLE_HEADER
        } else {
            node::TABLE_CELL
        };
        let mut n = Node::new(kind).children(self.flow_if_single(&cell.blocks));
        for key in [prop::COLSPAN, prop::ROWSPAN] {
            if let Some(v) = attribute(&cell.attrs, key).and_then(|v| v.trim().parse::<i64>().ok())
            {
                n = n.prop(key, v);
            }
        }
        if cell.same_line {
            n = n.prop("mediawiki:same-line", true);
        }
        at(with_attrs(n, "mediawiki:attrs", &cell.attrs), cell.span)
    }

    fn inlines(&mut self, inlines: &[Inline]) -> Vec<Node> {
        let mut out = Vec::new();
        for i in inlines {
            self.inline(i, &mut out);
        }
        out
    }

    fn inline(&mut self, inline: &Inline, out: &mut Vec<Node>) {
        let styled = |n: Node, tag: &Option<HtmlTag<'_>>| match tag {
            Some(tag) => html(n, tag),
            None => n,
        };
        let n = match inline {
            Inline::Text { text: t, .. } => text(t),
            Inline::Bold { tag, children, .. } => {
                styled(Node::new(node::STRONG), tag).children(self.inlines(children))
            }
            Inline::Italic { tag, children, .. } => {
                styled(Node::new(node::EMPHASIS), tag).children(self.inlines(children))
            }
            Inline::Strikeout { tag, children, .. } => {
                html(Node::new(node::STRIKEOUT), tag).children(self.inlines(children))
            }
            Inline::Underline {
                attrs, children, ..
            } => html_attrs(Node::new(node::UNDERLINE), attrs).children(self.inlines(children)),
            Inline::Subscript {
                attrs, children, ..
            } => html_attrs(Node::new(node::SUBSCRIPT), attrs).children(self.inlines(children)),
            Inline::Superscript {
                attrs, children, ..
            } => html_attrs(Node::new(node::SUPERSCRIPT), attrs).children(self.inlines(children)),
            Inline::Code {
                tag,
                children,
                span,
            } => {
                if let Some(content) = plain(children) {
                    html(Node::new(node::CODE), tag).prop(prop::CONTENT, content)
                } else {
                    self.simplified(
                        "code",
                        "code containing markup is split at the markup",
                        *span,
                    );
                    let nodes = self.inlines(children);
                    out.extend(nodes.into_iter().map(|n| into_code(n, tag)));
                    return;
                }
            }
            Inline::Html { tag, children, .. } => {
                html(Node::new(node::SPAN), tag).children(self.inlines(children))
            }
            Inline::Link {
                kind,
                target,
                children,
                trail,
                ..
            } => {
                let mut content = self.inlines(children);
                let url = if *kind == LinkKind::Internal {
                    page_url(target)
                } else {
                    target.clone()
                };
                let implicit = content.is_empty();
                if implicit {
                    content.push(text(target.strip_prefix(':').unwrap_or(target)));
                }
                if !trail.is_empty() {
                    content.push(text(trail));
                }
                let mut n = Node::new(node::LINK).children(content);
                n = match kind {
                    LinkKind::Internal => n.prop("mediawiki:target", target.as_str()),
                    LinkKind::Bare => n.prop("mediawiki:bare", true),
                    LinkKind::External => n,
                };
                if implicit {
                    n = n.prop("mediawiki:implicit", true);
                }
                with_attrs(n.prop(prop::URL, url), "mediawiki:trail", trail)
            }
            Inline::Image {
                namespace,
                target,
                options,
                caption,
                ..
            } => {
                let caption = self.inlines(caption);
                let mut alt = String::new();
                flat_text(&caption, &mut alt);
                if alt.is_empty()
                    && let Some(a) = options.iter().find_map(|o| o.trim().strip_prefix("alt="))
                {
                    alt = a.to_string();
                }
                let mut n = Node::new(node::IMAGE)
                    .prop(prop::URL, page_url(target))
                    .prop(prop::ALT, alt)
                    .prop("mediawiki:target", format!("{namespace}:{target}"));
                if !options.is_empty() {
                    n = n.prop("mediawiki:options", options.join("|"));
                }
                n.children(caption)
            }
            Inline::LineBreak { attrs, .. } => html_attrs(Node::new(node::LINE_BREAK), attrs),
            Inline::SoftBreak { .. } => Node::new(node::SOFT_BREAK),
            Inline::FootnoteRef {
                label,
                attrs,
                content,
                ..
            } => {
                let n = match content {
                    Some(content) => Node::new(node::FOOTNOTE_DEF)
                        .child(Node::new(node::PARAGRAPH).children(self.inlines(content))),
                    None => Node::new(node::FOOTNOTE_REF),
                };
                let n = with_attrs(n, prop::LABEL, label);
                with_attrs(n, "mediawiki:attrs", attrs)
            }
            Inline::MathInline { attrs, source, .. } => with_attrs(
                Node::new("math_inline").prop("math:source", source.as_str()),
                "mediawiki:attrs",
                attrs,
            ),
            Inline::Nowiki { content, .. } if !content.is_empty() => {
                text(content).prop("mediawiki:nowiki", true)
            }
            Inline::Extension {
                tag,
                content: Some(content),
                ..
            } if matches!(tag.name.as_ref(), "syntaxhighlight" | "source") => {
                let n = Node::new(node::CODE)
                    .prop(prop::CONTENT, content.as_str())
                    .prop("mediawiki:raw", inline_markup(inline));
                match attribute(&tag.attrs, "lang") {
                    Some(lang) => n.prop(prop::LANGUAGE, lang),
                    None => n,
                }
            }
            Inline::Template { .. }
            | Inline::Nowiki { .. }
            | Inline::MagicWord { .. }
            | Inline::Comment { .. }
            | Inline::Extension { .. }
            | Inline::RawInline { .. } => raw(node::RAW_INLINE, inline_markup(inline)),
        };
        out.push(at(n, inline.span()));
    }
}

/// Push code formatting down to the text, since a `code` node holds only text.
fn into_code(mut n: Node, tag: &HtmlTag<'_>) -> Node {
    if n.kind.as_str() == node::TEXT {
        let content = n.props.get_str(prop::CONTENT).unwrap_or("").to_string();
        let mut code = html(Node::new(node::CODE), tag).prop(prop::CONTENT, content);
        code.span = n.span;
        return code;
    }
    n.children = std::mem::take(&mut n.children)
        .into_iter()
        .map(|c| into_code(c, tag))
        .collect();
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(input: &str) -> Node {
        let doc = parse(input).unwrap().value;
        doc.content.children[0].clone()
    }

    #[test]
    fn heading() {
        let n = first("== Heading ==");
        assert_eq!(n.kind.as_str(), node::HEADING);
        assert_eq!(n.props.get_int(prop::LEVEL), Some(2));
    }

    #[test]
    fn list() {
        let n = first("* Item 1\n* Item 2");
        assert_eq!(n.kind.as_str(), node::LIST);
        assert_eq!(n.props.get_bool(prop::ORDERED), Some(false));
        assert_eq!(n.children.len(), 2);
    }

    #[test]
    fn link_target() {
        let link = first("[[Main Page|text]]").children[0].clone();
        assert_eq!(link.props.get_str(prop::URL), Some("Main_Page"));
        assert_eq!(link.props.get_str("mediawiki:target"), Some("Main Page"));
    }

    #[test]
    fn diagnostics_become_warnings() {
        assert!(!parse("'''open").unwrap().warnings.is_empty());
        assert!(!parse("a</sub>").unwrap().warnings.is_empty());
        assert!(parse("'''closed'''").unwrap().warnings.is_empty());
    }

    #[test]
    fn markup_in_preformatted_text_warns() {
        assert!(!parse(" a ''b''").unwrap().warnings.is_empty());
    }
}
