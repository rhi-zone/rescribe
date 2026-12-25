//! `DjotDoc` to `Document`.

use super::{RAW_FORMAT, key};
use crate::refs::plain_text;
use crate::*;
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, PropValue, Severity as Loss,
    WarningKind,
};
use rescribe_std::{node, prop};

/// Parse Djot text into a document.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    let (doc, _) = parse_str(input);
    let references = References::new(&doc);
    let mut reader = Reader {
        heading_ids: references.heading_ids().iter(),
        references: &references,
        warnings: Vec::new(),
    };
    let children = reader.blocks(&doc.blocks);
    let document = Document::new().with_content(Node::new(node::DOCUMENT).children(children));
    Ok(ConversionResult::with_warnings(document, reader.warnings))
}

struct Reader<'d> {
    references: &'d References<'d>,
    heading_ids: std::slice::Iter<'d, String>,
    warnings: Vec<FidelityWarning>,
}

fn strings<'a>(items: impl IntoIterator<Item = &'a String>) -> PropValue {
    PropValue::List(items.into_iter().map(|s| s.clone().into()).collect())
}

fn with_attr(mut node: Node, attr: &Attr) -> Node {
    if let Some(id) = &attr.id {
        node = node.prop(prop::ID, id.clone());
    }
    if !attr.classes.is_empty() {
        let mut classes = node.props.get_str(key::CLASS).unwrap_or("").to_string();
        for class in &attr.classes {
            if !classes.is_empty() {
                classes.push(' ');
            }
            classes.push_str(class);
        }
        node = node.prop(key::CLASS, classes);
    }
    if let Some(title) = attr.get("title") {
        node = node.prop(prop::TITLE, title.to_string());
    }
    let others = attr.kv.iter().filter(|(k, _)| k != "title");
    let others: Vec<PropValue> = others
        .flat_map(|(k, v)| [k.clone().into(), v.clone().into()])
        .collect();
    if !others.is_empty() {
        node = node.prop(key::ATTRIBUTES, PropValue::List(others));
    }
    if !attr.comments.is_empty() {
        node = node.prop(key::COMMENTS, strings(&attr.comments));
    }
    node
}

fn content_node(kind: &str, content: &str) -> Node {
    Node::new(kind).prop(prop::CONTENT, content.to_string())
}

/// The Djot source of a single block.
fn source_of(block: Block) -> String {
    let doc = DjotDoc {
        blocks: vec![block],
    };
    String::from_utf8_lossy(&doc.emit()).into_owned()
}

fn fence_source(fence: Fence) -> String {
    match fence.marker {
        FenceMarker::Backtick => "`".repeat(fence.len),
        FenceMarker::Tilde => "~".repeat(fence.len),
    }
}

fn separator(alignments: &[Alignment]) -> String {
    alignments
        .iter()
        .map(|alignment| match alignment {
            Alignment::Left => 'l',
            Alignment::Right => 'r',
            Alignment::Center => 'c',
            Alignment::Default => 'd',
        })
        .collect()
}

fn bullet(style: BulletStyle) -> &'static str {
    match style {
        BulletStyle::Dash => "-",
        BulletStyle::Star => "*",
        BulletStyle::Plus => "+",
    }
}

fn ordered_marker(style: OrderedStyle, delimiter: OrderedDelimiter) -> String {
    let label = match style {
        OrderedStyle::Decimal => '1',
        OrderedStyle::LowerAlpha => 'a',
        OrderedStyle::UpperAlpha => 'A',
        OrderedStyle::LowerRoman => 'i',
        OrderedStyle::UpperRoman => 'I',
    };
    match delimiter {
        OrderedDelimiter::Period => format!("{label}."),
        OrderedDelimiter::Paren => format!("{label})"),
        OrderedDelimiter::Enclosed => format!("({label})"),
    }
}

impl Reader<'_> {
    fn blocks(&mut self, blocks: &[Block]) -> Vec<Node> {
        blocks.iter().map(|block| self.block(block)).collect()
    }

    fn block(&mut self, block: &Block) -> Node {
        match block {
            Block::Paragraph { inlines, attr, .. } => with_attr(
                Node::new(node::PARAGRAPH).children(self.inlines(inlines)),
                attr,
            ),
            Block::Heading {
                level,
                inlines,
                attr,
                ..
            } => {
                let id = self.heading_ids.next().cloned().unwrap_or_default();
                let mut heading = Node::new(node::HEADING)
                    .prop(prop::LEVEL, *level as i64)
                    .prop(prop::ID, id)
                    .children(self.inlines(inlines));
                if attr.id.is_none() {
                    heading = heading.prop(key::AUTO_ID, true);
                }
                with_attr(heading, attr)
            }
            Block::Blockquote { blocks, attr, .. } => with_attr(
                Node::new(node::BLOCKQUOTE).children(self.blocks(blocks)),
                attr,
            ),
            Block::List {
                kind,
                items,
                tight,
                attr,
                ..
            } => {
                let list = Node::new(node::LIST).prop(prop::TIGHT, *tight);
                let list = match kind {
                    ListKind::Bullet(style) => list
                        .prop(prop::ORDERED, false)
                        .prop(key::MARKER, bullet(*style)),
                    ListKind::Task(style) => list
                        .prop(prop::ORDERED, false)
                        .prop(key::MARKER, bullet(*style))
                        .prop(key::TASK, true),
                    ListKind::Ordered {
                        style,
                        delimiter,
                        start,
                    } => {
                        let list = list
                            .prop(prop::ORDERED, true)
                            .prop(key::MARKER, ordered_marker(*style, *delimiter));
                        if *start == 1 {
                            list
                        } else {
                            list.prop(prop::START, *start as i64)
                        }
                    }
                };
                let start = match kind {
                    ListKind::Ordered { start, .. } => *start,
                    _ => 0,
                };
                let items: Vec<Node> = (start..=u32::MAX)
                    .zip(items)
                    .map(|(next, item)| self.item(item, next))
                    .collect();

                with_attr(list.children(items), attr)
            }
            Block::CodeBlock {
                language,
                content,
                fence,
                attr,
                ..
            } => {
                let mut code =
                    content_node(node::CODE_BLOCK, content).prop(key::FENCE, fence_source(*fence));
                if let Some(language) = language {
                    code = code.prop(prop::LANGUAGE, language.clone());
                }
                with_attr(code, attr)
            }
            Block::RawBlock {
                format,
                content,
                fence,
                attr,
                ..
            } => with_attr(
                content_node(node::RAW_BLOCK, content)
                    .prop(prop::FORMAT, format.clone())
                    .prop(key::FENCE, fence_source(*fence)),
                attr,
            ),
            Block::Div {
                class,
                colons,
                blocks,
                attr,
                ..
            } => {
                let mut div = Node::new(node::DIV)
                    .prop(key::FENCE, ":".repeat(*colons))
                    .children(self.blocks(blocks));
                if let Some(class) = class {
                    div = div
                        .prop(key::CLASS, class.clone())
                        .prop(key::DIV_CLASS, class.clone());
                }
                let div = with_attr(div, attr);
                match div.props.get_str(key::CLASS).map(str::to_string) {
                    Some(classes) => div.prop(prop::CLASSES, classes),
                    None => div,
                }
            }
            Block::Table {
                caption,
                alignments,
                rows,
                attr,
                ..
            } => {
                let mut children = Vec::new();
                if let Some(caption) = caption {
                    children.push(
                        Node::new(node::PARAGRAPH)
                            .prop(key::ROLE, "caption")
                            .children(self.inlines(caption)),
                    );
                }
                children.extend(rows.iter().map(|row| self.row(row)));
                let mut table = Node::new(node::TABLE).children(children);
                if !alignments.is_empty() {
                    table = table.prop(key::SEPARATOR, separator(alignments));
                }
                with_attr(table, attr)
            }
            Block::ThematicBreak { marker, attr, .. } => {
                let marker = match marker {
                    ThematicMarker::Star => "*",
                    ThematicMarker::Dash => "-",
                };
                let rule = Node::new(node::HORIZONTAL_RULE).prop(key::MARKER, marker);
                with_attr(rule, attr)
            }
            Block::DefinitionList { items, attr, .. } => {
                let mut children = Vec::new();
                for item in items {
                    let term = self.inlines(&item.term);
                    children.push(with_attr(
                        Node::new(node::DEFINITION_TERM).children(term),
                        &item.term_attr,
                    ));
                    children.push(
                        Node::new(node::DEFINITION_DESC).children(self.blocks(&item.definitions)),
                    );
                }
                with_attr(Node::new(node::DEFINITION_LIST).children(children), attr)
            }
            Block::FootnoteDef(def) => with_attr(
                Node::new(node::FOOTNOTE_DEF)
                    .prop(prop::LABEL, def.label.clone())
                    .children(self.blocks(&def.blocks)),
                &def.attr,
            ),
            Block::LinkDef(_) | Block::Attributes { .. } => {
                content_node(node::RAW_BLOCK, &source_of(block.clone()))
                    .prop(prop::FORMAT, RAW_FORMAT)
            }
        }
    }

    fn item(&mut self, item: &ListItem, next: u32) -> Node {
        let mut node = Node::new(node::LIST_ITEM).children(self.blocks(&item.blocks));
        if let Some(checked) = item.checked {
            node = node.prop(prop::CHECKED, checked);
        }
        if let Some(number) = item.number.filter(|&number| number != next) {
            node = node.prop(key::NUMBER, number as i64);
        }
        if item.blank_before {
            node = node.prop(key::BLANK_BEFORE, true);
        }
        if !item.blank_lines.is_empty() {
            let lines = item.blank_lines.iter().map(|&at| (at as i64).into());
            node = node.prop(key::BLANK_LINES, PropValue::List(lines.collect()));
        }
        node
    }

    fn row(&mut self, row: &TableRow) -> Node {
        let kind = if row.is_header() {
            node::TABLE_HEADER
        } else {
            node::TABLE_CELL
        };
        let cells: Vec<Node> = row
            .cells
            .iter()
            .map(|cell| {
                let node = Node::new(kind).children(self.inlines(&cell.inlines));
                match cell.alignment {
                    Alignment::Left => node.prop(prop::STYLE_ALIGN, "left"),
                    Alignment::Right => node.prop(prop::STYLE_ALIGN, "right"),
                    Alignment::Center => node.prop(prop::STYLE_ALIGN, "center"),
                    Alignment::Default => node,
                }
            })
            .collect();
        let node = Node::new(node::TABLE_ROW).children(cells);
        match &row.separator {
            Some(alignments) => node.prop(key::SEPARATOR, separator(alignments)),
            None => node,
        }
    }

    fn inlines(&mut self, inlines: &[Inline]) -> Vec<Node> {
        inlines.iter().map(|inline| self.inline(inline)).collect()
    }

    fn container(&mut self, kind: &str, inlines: &[Inline], braced: bool, attr: &Attr) -> Node {
        let mut node = Node::new(kind).children(self.inlines(inlines));
        if braced {
            node = node.prop(key::BRACED, true);
        }
        with_attr(node, attr)
    }

    fn inline(&mut self, inline: &Inline) -> Node {
        match inline {
            Inline::Text { content, .. } => content_node(node::TEXT, content),
            Inline::SoftBreak { .. } => Node::new(node::SOFT_BREAK),
            Inline::HardBreak { .. } => Node::new(node::LINE_BREAK),
            Inline::NonBreakingSpace { .. } => {
                content_node(node::TEXT, "\u{a0}").prop(key::SOURCE, "\\ ")
            }
            Inline::SmartPunct { kind, braced, .. } => {
                content_node(node::TEXT, &kind.as_char().to_string())
                    .prop(key::SOURCE, kind.source(*braced))
            }
            Inline::Emphasis {
                inlines,
                braced,
                attr,
                ..
            } => self.container(node::EMPHASIS, inlines, *braced, attr),
            Inline::Strong {
                inlines,
                braced,
                attr,
                ..
            } => self.container(node::STRONG, inlines, *braced, attr),
            Inline::Subscript {
                inlines,
                braced,
                attr,
                ..
            } => self.container(node::SUBSCRIPT, inlines, *braced, attr),
            Inline::Superscript {
                inlines,
                braced,
                attr,
                ..
            } => self.container(node::SUPERSCRIPT, inlines, *braced, attr),
            Inline::Delete { inlines, attr, .. } => {
                self.container(node::STRIKEOUT, inlines, false, attr)
            }
            Inline::Insert { inlines, attr, .. } => {
                self.container(node::UNDERLINE, inlines, false, attr)
            }
            Inline::Highlight { inlines, attr, .. } => with_attr(
                Node::new(node::SPAN)
                    .prop(key::CLASS, "mark")
                    .prop(key::MARK, true)
                    .children(self.inlines(inlines)),
                attr,
            ),
            Inline::Quoted {
                kind,
                inlines,
                braced,
                attr,
                ..
            } => {
                let kind = match kind {
                    QuoteKind::Single => "single",
                    QuoteKind::Double => "double",
                };
                self.container(node::QUOTED, inlines, *braced, attr)
                    .prop(prop::QUOTE_TYPE, kind)
            }
            Inline::Verbatim { content, attr, .. } => {
                with_attr(content_node(node::CODE, content), attr)
            }
            Inline::MathInline { content, attr, .. } => math(key::MATH_INLINE, content, attr),
            Inline::MathDisplay { content, attr, .. } => math(key::MATH_DISPLAY, content, attr),
            Inline::RawInline {
                format,
                content,
                attr,
                ..
            } => with_attr(
                content_node(node::RAW_INLINE, content)
                    .prop(prop::FORMAT, format.clone())
                    .prop(key::FENCE, "`"),
                attr,
            ),
            Inline::Link {
                inlines,
                target,
                attr,
                ..
            } => {
                let link = Node::new(node::LINK).children(self.inlines(inlines));
                self.with_target(link, target, attr)
            }
            Inline::Image {
                inlines,
                target,
                attr,
                ..
            } => {
                let mut alt = String::new();
                plain_text(inlines, &mut alt);
                let mut image = Node::new(node::IMAGE);
                if !matches!(&inlines[..], [] | [Inline::Text { .. }]) {
                    let source = source_of(Block::Paragraph {
                        inlines: inlines.clone(),
                        attr: Attr::default(),
                        span: Span::NONE,
                    });
                    image = image.prop(key::DESCRIPTION, source);
                }
                if !alt.is_empty() {
                    image = image.prop(prop::ALT, alt);
                }
                self.with_target(image, target, attr)
            }
            Inline::Span {
                inlines,
                bare,
                attr,
                ..
            } => {
                let mut span = Node::new(node::SPAN).children(self.inlines(inlines));
                if *bare {
                    span = span.prop(key::BARE, true);
                }
                if !attr.classes.is_empty() {
                    span = span.prop(prop::CLASSES, attr.classes.join(" "));
                }
                with_attr(span, attr)
            }
            Inline::FootnoteRef { label, attr, .. } => with_attr(
                Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, label.clone()),
                attr,
            ),
            Inline::Symbol { name, attr, .. } => with_attr(
                content_node(node::TEXT, &format!(":{name}:")).prop(key::SYMBOL, name.clone()),
                attr,
            ),
            Inline::Autolink {
                url,
                is_email,
                attr,
                ..
            } => {
                let target = if *is_email {
                    format!("mailto:{url}")
                } else {
                    url.clone()
                };
                with_attr(
                    Node::new(node::LINK)
                        .prop(prop::URL, target)
                        .prop(key::AUTOLINK, true)
                        .child(content_node(node::TEXT, url)),
                    attr,
                )
            }
            Inline::Attributes { attr, span } => {
                let block = Block::Attributes {
                    attr: attr.clone(),
                    span: *span,
                };
                content_node(node::RAW_INLINE, source_of(block).trim_end())
                    .prop(prop::FORMAT, RAW_FORMAT)
            }
        }
    }

    /// Resolve a link target. Attributes on a link definition apply to the
    /// links that use it, except where those have their own.
    fn with_target(&mut self, node: Node, target: &LinkTarget, attr: &Attr) -> Node {
        let url = self.references.resolve(target);
        let (LinkTarget::Reference(label) | LinkTarget::Collapsed(label)) = target else {
            return with_attr(node.prop(prop::URL, url.unwrap_or_default()), attr);
        };
        if url.is_none() {
            self.warnings.push(FidelityWarning::new(
                Loss::Minor,
                WarningKind::FeatureLost("djot:reference".to_string()),
                format!("reference [{label}] is not defined"),
            ));
        }
        let mut node = node.prop(prop::URL, url.unwrap_or_default()).prop(
            key::REFERENCE,
            match target {
                LinkTarget::Reference(label) => label.clone(),
                _ => String::new(),
            },
        );
        let mut attr = attr.clone();
        let mut inherited: Vec<PropValue> = Vec::new();
        if let Some(definition) = self.references.definition(label) {
            let from = &definition.attr;
            if attr.id.is_none() && from.id.is_some() {
                attr.id.clone_from(&from.id);
                inherited.push("id".into());
            }
            if attr.classes.is_empty() && !from.classes.is_empty() {
                attr.classes.clone_from(&from.classes);
                inherited.push("class".into());
            }
            for (name, value) in &from.kv {
                if attr.get(name).is_none() {
                    attr.kv.push((name.clone(), value.clone()));
                    inherited.push(name.clone().into());
                }
            }
        }
        if !inherited.is_empty() {
            node = node.prop(key::INHERITED, PropValue::List(inherited));
        }
        with_attr(node, &attr)
    }
}

fn math(kind: &str, source: &str, attr: &Attr) -> Node {
    with_attr(
        Node::new(kind)
            .prop(key::MATH_SOURCE, source.to_string())
            .prop(key::MATH_FORMAT, "latex"),
        attr,
    )
}
