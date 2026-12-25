use super::{document_settings, key};
use crate::ast::{
    Alignment, Attribute, AttributeStyle, Block, BlockForm, CodeFence, Definition, DefinitionItem,
    Delimiter, Inline, ListItem, MarkuaDoc, MathFormat, QuizItemKind, ReferenceForm, Span,
    TableCell, TableRow,
};
use crate::scan;
use crate::settings::{SettingValue, settings_source};
use rescribe_core::{
    ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue, Severity,
    WarningKind,
};
use rescribe_format_api::Emit as _;
use rescribe_std::{node, prop};
use std::collections::BTreeSet;

/// Emit a document as Markua markup.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document as Markua markup with custom options.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut writer = Writer::default();
    let mut blocks = writer.blocks(std::slice::from_ref(&doc.content));
    blocks.append(&mut writer.notes);

    writer.settings(doc, &mut blocks);

    let output = MarkuaDoc {
        blocks,
        span: Span::NONE,
    }
    .emit();
    Ok(ConversionResult::with_warnings(output, writer.warnings))
}

#[derive(Default)]
struct Writer {
    warnings: Vec<FidelityWarning>,
    /// What has been warned about.
    reported: BTreeSet<String>,
    /// Definitions of notes that had their content inline.
    notes: Vec<Block>,
    underlines: bool,
}

/// Properties of a kind of node that reach the output, or that only say how the
/// source was written.
fn known(kind: &str) -> &'static [&'static str] {
    match kind {
        node::HEADING => &[prop::LEVEL, prop::MD_HEADING_STYLE],
        node::CODE_BLOCK => &[
            prop::CONTENT,
            prop::LANGUAGE,
            prop::MD_FENCE_CHAR,
            prop::MD_FENCE_LENGTH,
        ],
        "math_block" | "math_display" | "math_inline" => &[
            prop::CONTENT,
            prop::MD_FENCE_CHAR,
            key::MATH,
            key::MATH_FLAVOR,
        ],
        node::DIV => &[key::CLASS],
        node::LIST => &[
            prop::ORDERED,
            prop::START,
            prop::TIGHT,
            prop::MD_LIST_MARKER,
        ],
        node::LIST_ITEM => &[prop::CHECKED],
        node::TABLE_CELL | node::TABLE_HEADER => &[prop::STYLE_ALIGN],
        node::HORIZONTAL_RULE => &[prop::LAYOUT_PAGE_BREAK, prop::MD_BREAK_CHAR],
        node::FOOTNOTE_DEF | node::FOOTNOTE_REF => &[prop::LABEL],
        node::RAW_BLOCK | node::RAW_INLINE => &[prop::FORMAT, prop::CONTENT],
        node::STRONG => &[prop::MD_STRONG_MARKER],
        node::EMPHASIS => &[prop::MD_EMPHASIS_MARKER],
        node::LINK => &[prop::URL, prop::TITLE],
        node::IMAGE => &[prop::URL, prop::TITLE, prop::ALT],
        node::PARAGRAPH
        | node::BLOCKQUOTE
        | node::TABLE
        | node::TABLE_ROW
        | node::DEFINITION_LIST
        | node::DEFINITION_TERM
        | node::DEFINITION_DESC => &[],
        _ => &[prop::CONTENT],
    }
}

/// Whether an attribute list can be put on a kind of node.
fn takes_attributes(kind: &str) -> bool {
    !matches!(
        kind,
        node::LIST_ITEM
            | node::TABLE_ROW
            | node::TABLE_CELL
            | node::TABLE_HEADER
            | node::TABLE_HEAD
            | node::TABLE_BODY
            | node::TABLE_FOOT
            | node::DEFINITION_TERM
            | node::DEFINITION_DESC
    )
}

fn string(node: &Node, key: &str) -> String {
    node.props.get_str(key).unwrap_or_default().to_string()
}

fn flag(node: &Node, key: &str) -> bool {
    node.props.get_bool(key) == Some(true)
}

fn plain(content: impl Into<String>) -> Inline {
    Inline::Text(content.into(), Span::NONE)
}

fn attributes(list: &str) -> Vec<Attribute> {
    scan::attribute_list(&format!("{{{list}}}")).map_or_else(Vec::new, |(list, _)| list)
}

fn to_setting(value: &PropValue) -> SettingValue {
    SettingValue::Text(match value {
        PropValue::String(value) => value.clone(),
        PropValue::Int(value) => value.to_string(),
        PropValue::Float(value) => value.to_string(),
        PropValue::Bool(value) => value.to_string(),
        PropValue::List(items) => {
            return SettingValue::List(items.iter().map(to_setting).collect());
        }
        PropValue::Map(members) => {
            let mut members: Vec<_> = members
                .iter()
                .map(|(key, value)| (key.clone(), to_setting(value)))
                .collect();
            members.sort_by(|a, b| a.0.cmp(&b.0));
            return SettingValue::Map(members);
        }
    })
}

/// Whether nothing is written for these inlines.
fn is_empty(inlines: &[Inline]) -> bool {
    inlines.iter().all(|inline| match inline {
        Inline::Text(text, _) => text.is_empty(),
        Inline::SoftBreak(_) | Inline::LineBreak { .. } => true,
        Inline::Html(html, _) => html.is_empty(),
        Inline::Strong { children, .. }
        | Inline::Emphasis { children, .. }
        | Inline::Underline(children, _)
        | Inline::Strikethrough(children, _)
        | Inline::Subscript(children, _)
        | Inline::Superscript(children, _) => is_empty(children),
        _ => false,
    })
}

/// Whether the last thing in these inlines is a hard line break.
fn ends_in_break(inlines: &[Inline]) -> bool {
    for inline in inlines.iter().rev() {
        match inline {
            Inline::LineBreak { .. } => return true,
            Inline::Strong { children, .. }
            | Inline::Emphasis { children, .. }
            | Inline::Underline(children, _)
            | Inline::Strikethrough(children, _)
            | Inline::Subscript(children, _)
            | Inline::Superscript(children, _) => {
                if ends_in_break(children) {
                    return true;
                }
                if !is_empty(children) {
                    return false;
                }
            }
            _ if is_empty(std::slice::from_ref(inline)) => {}
            _ => return false,
        }
    }
    false
}

fn has_break(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inline| match inline {
        Inline::LineBreak { .. } => true,
        Inline::Strong { children, .. }
        | Inline::Emphasis { children, .. }
        | Inline::Link { children, .. }
        | Inline::Image { alt: children, .. }
        | Inline::Reference { children, .. }
        | Inline::Underline(children, _)
        | Inline::Strikethrough(children, _)
        | Inline::Subscript(children, _)
        | Inline::Superscript(children, _)
        | Inline::Span(children, _) => has_break(children),
        _ => false,
    })
}

/// The attribute lists of a node: as read, or made from `id` and `classes`.
fn attribute_lists(node: &Node) -> Vec<Vec<Attribute>> {
    if let Some(lists) = node.props.get_str(key::ATTRIBUTES) {
        return lists.split('\n').map(attributes).collect();
    }
    if node.props.contains(key::OPENER) {
        return Vec::new();
    }
    let mut list = Vec::new();
    for (name, key, style) in [
        (prop::ID, "id", AttributeStyle::IdSugar),
        (prop::CLASSES, "class", AttributeStyle::Unquoted),
    ] {
        let value = match node.props.get(name) {
            Some(PropValue::String(value)) => value.clone(),
            Some(PropValue::List(values)) => values
                .iter()
                .filter_map(|value| match value {
                    PropValue::String(value) => Some(value.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" "),
            _ => continue,
        };
        list.push(Attribute {
            key: key.to_string(),
            value,
            style,
        });
    }
    if list.is_empty() {
        Vec::new()
    } else {
        vec![list]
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

impl Writer {
    fn lost(&mut self, kind: WarningKind) {
        let message = match &kind {
            WarningKind::UnsupportedNode(name) => {
                format!("Markua has no `{name}`; its content is kept")
            }
            WarningKind::UnsupportedProperty(name) => format!("Markua has no property `{name}`"),
            WarningKind::Simplified(what) | WarningKind::FeatureLost(what) => what.clone(),
            WarningKind::ResourceFailed(_) => String::new(),
        };
        if self.reported.insert(message.clone()) {
            self.warnings
                .push(FidelityWarning::new(Severity::Minor, kind, message));
        }
    }

    fn simplified(&mut self, what: &str) {
        self.lost(WarningKind::Simplified(what.to_string()));
    }

    /// Add the metadata that the document's settings blocks do not have.
    fn settings(&mut self, doc: &Document, blocks: &mut Vec<Block>) {
        let present = document_settings(blocks);
        let current = |key: &str| {
            let last = present.iter().rev().find(|(name, _)| name == key);
            last.map(|(_, value)| value)
        };
        let mut settings: Vec<_> = doc
            .metadata
            .iter()
            .map(|(key, value)| (key.clone(), to_setting(value)))
            .filter(|(key, value)| current(key) != Some(value))
            .collect();
        settings.sort_by(|a, b| a.0.cmp(&b.0));
        for (key, _) in &present {
            if !key.is_empty() && !doc.metadata.contains(key) {
                self.simplified(&format!(
                    "`{key}` is not in the metadata, but a settings block still sets it"
                ));
            }
        }
        let key = "italicize-underlines";
        if self.underlines && !doc.metadata.contains(key) && current(key).is_none() {
            settings.push((key.to_string(), SettingValue::Text("false".to_string())));
        }
        if settings.is_empty() {
            return;
        }
        // Of settings that occur twice, the last one counts.
        let after = blocks
            .iter()
            .take_while(|block| {
                matches!(
                    block,
                    Block::Settings { .. }
                        | Block::AttributeList {
                            attached: false,
                            ..
                        }
                )
            })
            .count();
        blocks.insert(
            after,
            Block::Settings {
                content: settings_source(&settings),
                span: Span::NONE,
            },
        );
    }

    fn check_properties(&mut self, node: &Node) {
        let kind = node.kind.as_str();
        for (name, _) in node.props.iter() {
            let attribute = matches!(name.as_str(), prop::ID | prop::CLASSES);
            if !name.starts_with("markua:")
                && !known(kind).contains(&name.as_str())
                && !(attribute && takes_attributes(kind))
            {
                self.lost(WarningKind::UnsupportedProperty(name.clone()));
            }
        }
    }

    fn blocks(&mut self, nodes: &[Node]) -> Vec<Block> {
        let mut out = Vec::new();
        let mut rest = nodes;
        while let Some(node) = rest.first() {
            let inlines = rest.iter().take_while(|node| is_inline(node)).count();
            if inlines > 0 {
                out.push(self.paragraph(&rest[..inlines]));
                rest = &rest[inlines..];
                continue;
            }
            self.check_properties(node);
            let mut blocks = Vec::new();
            self.block(node, &mut blocks);
            rest = &rest[1..];
            let before = blocks.len();
            blocks.retain(
                |block| !matches!(block, Block::Paragraph { inlines, .. } if is_empty(inlines)),
            );
            if blocks.len() < before {
                self.simplified("an empty paragraph is left out");
            }
            let lists = attribute_lists(node);
            // A list goes to the block after it, so there has to be just one.
            let targets = blocks
                .iter()
                .filter(|block| !matches!(block, Block::AttributeList { attached: true, .. }))
                .count();
            if targets == 1 {
                out.extend(lists.into_iter().map(|attributes| Block::AttributeList {
                    attributes,
                    attached: true,
                    span: Span::NONE,
                }));
            } else if !lists.is_empty() {
                self.simplified(&format!(
                    "the attributes of a `{}` have no single block to go to",
                    node.kind.as_str()
                ));
            }
            out.append(&mut blocks);
        }
        out
    }

    fn paragraph(&mut self, nodes: &[Node]) -> Block {
        Block::Paragraph {
            inlines: self.lines(nodes),
            span: Span::NONE,
        }
    }

    /// The inlines of a block that can have several lines.
    fn lines(&mut self, nodes: &[Node]) -> Vec<Inline> {
        let inlines = self.inlines(nodes);
        if ends_in_break(&inlines) {
            self.simplified("a line break at the end of a block is left out");
        }
        inlines
    }

    /// The inlines of a block that is one line.
    fn line(&mut self, nodes: &[Node]) -> Vec<Inline> {
        let inlines = self.flat(nodes);
        if has_break(&inlines) {
            self.simplified("a line break in a heading, term or table cell becomes a space");
        }
        inlines
    }

    fn block(&mut self, node: &Node, out: &mut Vec<Block>) {
        let span = Span::NONE;
        let form = if flag(node, key::BRACES) {
            BlockForm::Braces
        } else {
            BlockForm::Prefix
        };
        let opener = node.props.get_str(key::OPENER);
        out.push(match node.kind.as_str() {
            node::PARAGRAPH => self.paragraph(&node.children),
            node::HEADING => {
                let level = node.props.get_int(prop::LEVEL).unwrap_or(1);
                if !(1..=6).contains(&level) {
                    self.simplified("a heading level is not from 1 to 6");
                }
                let level = level.clamp(1, 6) as u8;
                let setext =
                    level <= 2 && node.props.get_str(prop::MD_HEADING_STYLE) == Some("setext");
                Block::Heading {
                    level,
                    setext,
                    inlines: if setext {
                        self.lines(&node.children)
                    } else {
                        self.line(&node.children)
                    },
                    span,
                }
            }
            node::CODE_BLOCK => Block::CodeBlock {
                content: string(node, prop::CONTENT),
                language: node.props.get_str(prop::LANGUAGE).map(str::to_string),
                meta: node.props.get_str(key::META).map(str::to_string),
                fence: if flag(node, key::INDENTED) {
                    CodeFence::Indented
                } else if node.props.get_str(prop::MD_FENCE_CHAR) == Some("~") {
                    CodeFence::Tilde
                } else {
                    CodeFence::Backtick
                },
                span,
            },
            node::BLOCKQUOTE => Block::Blockquote {
                form,
                attributes: opener.map_or_else(Vec::new, attributes),
                children: self.blocks(&node.children),
                span,
            },
            node::DIV if node.props.contains(key::CLASS) => Block::SpecialBlock {
                block_type: string(node, key::CLASS),
                form,
                attributes: opener.map_or_else(Vec::new, attributes),
                children: self.blocks(&node.children),
                span,
            },
            node::LIST => self.list(node),
            node::TABLE => self.table(node),
            node::DEFINITION_LIST => self.definition_list(node),
            node::FOOTNOTE_DEF => Block::FootnoteDefinition {
                label: note_label(&string(node, prop::LABEL)),
                endnote: flag(node, key::ENDNOTE),
                children: self.blocks(&node.children),
                span,
            },
            node::HORIZONTAL_RULE if flag(node, prop::LAYOUT_PAGE_BREAK) => {
                Block::PageBreak { span }
            }
            node::HORIZONTAL_RULE => Block::HorizontalRule {
                marker: string(node, prop::MD_BREAK_CHAR)
                    .chars()
                    .next()
                    .unwrap_or('*'),
                span,
            },
            node::RAW_BLOCK => {
                let content = string(node, prop::CONTENT);
                match node.props.get_str(prop::FORMAT) {
                    Some(key::FORMAT) => {
                        return out.append(&mut crate::parse_str(&content).0.blocks);
                    }
                    Some("html") => Block::HtmlBlock { content, span },
                    format => {
                        self.simplified("raw content of another format becomes code");
                        Block::CodeBlock {
                            content,
                            language: format.map(str::to_string),
                            meta: None,
                            fence: CodeFence::Backtick,
                            span,
                        }
                    }
                }
            }
            "math_block" | "math_display" => Block::CodeBlock {
                content: math(node),
                language: match node.props.get_str(key::MATH_NAME) {
                    Some("") => None,
                    Some(name) => Some(name.to_string()),
                    None => Some(if is_asciimath(node) { "@" } else { "$" }.to_string()),
                },
                meta: node.props.get_str(key::META).map(str::to_string),
                fence: if flag(node, key::INDENTED) {
                    CodeFence::Indented
                } else if node.props.get_str(prop::MD_FENCE_CHAR) == Some("~") {
                    CodeFence::Tilde
                } else {
                    CodeFence::Backtick
                },
                span,
            },
            key::QUIZ_ITEM if node.props.get_str(key::KIND) == Some("hint") => Block::QuizHint {
                children: self.blocks(&node.children),
                span,
            },
            key::QUIZ_ITEM => {
                let number = string(node, key::NUMBER);
                Block::QuizItem {
                    kind: match node.props.get_str(key::KIND) {
                        Some("choice") => {
                            QuizItemKind::Choice(number.chars().next().unwrap_or('a'))
                        }
                        _ => QuizItemKind::Question(number),
                    },
                    inlines: self.lines(&node.children),
                    span,
                }
            }
            key::QUIZ_ANSWER if !node.children.is_empty() => Block::WrittenAnswer {
                children: self.blocks(&node.children),
                span,
            },
            key::QUIZ_ANSWER => Block::QuizAnswer {
                points: string(node, key::NUMBER),
                content: string(node, prop::CONTENT),
                span,
            },
            kind => {
                if kind != node::DOCUMENT {
                    self.lost(WarningKind::UnsupportedNode(kind.to_string()));
                }
                if let Some(content) = node.props.get_str(prop::CONTENT) {
                    out.push(Block::Paragraph {
                        inlines: vec![plain(content)],
                        span,
                    });
                }
                return out.append(&mut self.blocks(&node.children));
            }
        });
    }

    fn list(&mut self, node: &Node) -> Block {
        let ordered = flag(node, prop::ORDERED);
        let tight = node.props.get_bool(prop::TIGHT) != Some(false);
        let start = node.props.get_int(prop::START).unwrap_or(1);
        let start = u32::try_from(start).unwrap_or(1);
        let marker = string(node, prop::MD_LIST_MARKER).chars().next();
        let mut items = Vec::new();
        for (i, child) in node.children.iter().enumerate() {
            let mut children = if child.kind.as_str() == node::LIST_ITEM {
                self.check_properties(child);
                self.blocks(&child.children)
            } else {
                self.blocks(std::slice::from_ref(child))
            };
            if let Some(checked) = child.props.get_bool(prop::CHECKED) {
                self.lost(WarningKind::Simplified(
                    "Markua has no task lists; the box is text".to_string(),
                ));
                let text = plain(if checked { "[x] " } else { "[ ] " });
                if let Some(Block::Paragraph { inlines, .. }) = children.first_mut() {
                    inlines.insert(0, text);
                }
            }
            items.push(ListItem {
                number: ordered.then(|| start.saturating_add(i as u32)),
                preceded_by_blank: !tight && i > 0,
                gaps: if tight {
                    Vec::new()
                } else {
                    (1..children.len()).collect()
                },
                children,
                span: Span::NONE,
            });
        }
        Block::List {
            ordered,
            marker: marker.unwrap_or(if ordered { '.' } else { '-' }),
            items,
            span: Span::NONE,
        }
    }

    fn table(&mut self, node: &Node) -> Block {
        let mut rows: Vec<&Node> = Vec::new();
        let mut captions = Vec::new();
        for child in &node.children {
            match child.kind.as_str() {
                node::TABLE_ROW => rows.push(child),
                node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT => {
                    self.check_properties(child);
                    rows.extend(&child.children);
                }
                _ => captions.push(child),
            }
        }
        let align = |cell: &Node| match cell.props.get_str(prop::STYLE_ALIGN) {
            Some("left") => Alignment::Left,
            Some("center") => Alignment::Center,
            Some("right") => Alignment::Right,
            _ => Alignment::None,
        };
        let alignments = rows.first().map_or_else(Vec::<Alignment>::new, |row| {
            row.children.iter().map(align).collect()
        });
        let mut out = Vec::new();
        for row in rows {
            self.check_properties(row);
            let mut cells = Vec::new();
            for (column, cell) in row.children.iter().enumerate() {
                self.check_properties(cell);
                match alignments.get(column) {
                    Some(alignment) if *alignment != align(cell) => {
                        self.simplified("a column has the alignment of its first cell");
                    }
                    Some(_) => {}
                    None => self.simplified("a row has more cells than the first one"),
                }
                cells.push(TableCell {
                    inlines: self.line(&cell.children),
                    span: Span::NONE,
                });
            }
            out.push(TableRow {
                cells,
                span: Span::NONE,
            });
        }
        // A caption has no place in a table, so it becomes a last row.
        for caption in captions {
            self.lost(WarningKind::UnsupportedNode(caption.kind.0.clone()));
            out.push(TableRow {
                cells: vec![TableCell {
                    inlines: self.flat(std::slice::from_ref(caption)),
                    span: Span::NONE,
                }],
                span: Span::NONE,
            });
        }
        Block::Table {
            alignments,
            rows: out,
            span: Span::NONE,
        }
    }

    /// The inlines of nodes that may include blocks, for a place that has no
    /// room for blocks.
    fn flat(&mut self, nodes: &[Node]) -> Vec<Inline> {
        let mut out = Vec::new();
        for node in nodes {
            if is_inline(node) {
                self.inline(node, &mut out);
                continue;
            }
            if !out.is_empty() {
                self.lost(WarningKind::Simplified(
                    "blocks in a table cell or term are joined".to_string(),
                ));
                out.push(plain(" "));
            }
            if let Some(content) = node.props.get_str(prop::CONTENT) {
                out.push(Inline::Code(content.to_string(), Span::NONE));
            }
            out.append(&mut self.flat(&node.children));
        }
        out
    }

    fn definition_list(&mut self, node: &Node) -> Block {
        let mut items: Vec<DefinitionItem> = Vec::new();
        for child in &node.children {
            self.check_properties(child);
            if child.kind.as_str() == node::DEFINITION_TERM {
                items.push(DefinitionItem {
                    term: self.line(&child.children),
                    ..DefinitionItem::default()
                });
                continue;
            }
            let children = self.blocks(&child.children);
            if items.is_empty() {
                items.push(DefinitionItem::default());
            }
            if let Some(item) = items.last_mut() {
                item.definitions.push(Definition {
                    children,
                    span: Span::NONE,
                });
            }
        }
        // A term is only one if a definition follows.
        for item in &mut items {
            if item.definitions.is_empty() {
                item.definitions.push(Definition::default());
            }
        }
        Block::DefinitionList {
            items,
            span: Span::NONE,
        }
    }

    fn inlines(&mut self, nodes: &[Node]) -> Vec<Inline> {
        let mut out = Vec::new();
        for node in nodes {
            self.inline(node, &mut out);
        }
        out
    }

    fn inline(&mut self, node: &Node, out: &mut Vec<Inline>) {
        let span = Span::NONE;
        self.check_properties(node);
        let marker = |key| match node.props.get_str(key) {
            Some("_") => Delimiter::Underscore,
            _ => Delimiter::Asterisk,
        };
        let lists = attribute_lists(node);
        match node.kind.as_str() {
            node::TEXT => out.push(plain(string(node, prop::CONTENT))),
            node::STRONG => out.push(Inline::Strong {
                delimiter: marker(prop::MD_STRONG_MARKER),
                children: self.inlines(&node.children),
                span,
            }),
            node::EMPHASIS => out.push(Inline::Emphasis {
                delimiter: marker(prop::MD_EMPHASIS_MARKER),
                children: self.inlines(&node.children),
                span,
            }),
            node::UNDERLINE => {
                self.underlines = true;
                out.push(Inline::Underline(self.inlines(&node.children), span));
            }
            node::STRIKEOUT => {
                out.push(Inline::Strikethrough(self.inlines(&node.children), span));
            }
            node::SUBSCRIPT => out.push(Inline::Subscript(self.inlines(&node.children), span)),
            node::SUPERSCRIPT => out.push(Inline::Superscript(self.inlines(&node.children), span)),
            node::CODE => out.push(Inline::Code(string(node, prop::CONTENT), span)),
            "math_inline" => out.push(Inline::Math {
                content: math(node),
                format: if is_asciimath(node) {
                    MathFormat::AsciiMath
                } else {
                    MathFormat::Latex
                },
                span,
            }),
            node::LINK | node::IMAGE => out.push(self.link(node)),
            node::LINE_BREAK => out.push(Inline::LineBreak {
                backslash: true,
                span,
            }),
            node::SOFT_BREAK => out.push(Inline::SoftBreak(span)),
            node::RAW_INLINE => {
                let content = string(node, prop::CONTENT);
                match node.props.get_str(prop::FORMAT) {
                    Some("html") => out.push(Inline::Html(content, span)),
                    Some(key::FORMAT) => {
                        let list = content.trim_matches(['{', '}']);
                        out.push(Inline::AttributeList {
                            attributes: attributes(list),
                            span,
                        });
                    }
                    _ => {
                        self.lost(WarningKind::Simplified(
                            "raw content of another format becomes code".to_string(),
                        ));
                        out.push(Inline::Code(content, span));
                    }
                }
            }
            node::FOOTNOTE_REF => out.push(self.note(node)),
            node::SPAN if node.props.contains(key::EMOJI) => {
                out.push(Inline::Emoji(string(node, key::EMOJI), span));
            }
            node::SPAN if flag(node, key::BLANK) => {
                let content = node
                    .children
                    .first()
                    .map(|text| string(text, prop::CONTENT));
                let length = content.map_or(4, |content| content.len());
                out.push(Inline::Blank { length, span });
            }
            node::SPAN if !lists.is_empty() && !flag(node, key::WORD) => {
                out.push(Inline::Span(self.inlines(&node.children), span));
            }
            kind => {
                if kind != node::SPAN {
                    self.lost(WarningKind::UnsupportedNode(kind.to_string()));
                }
                if let Some(content) = node.props.get_str(prop::CONTENT) {
                    out.push(plain(content));
                }
                out.append(&mut self.flat(&node.children));
            }
        }
        for attributes in lists {
            out.push(Inline::AttributeList { attributes, span });
        }
    }

    fn link(&mut self, node: &Node) -> Inline {
        let span = Span::NONE;
        let url = string(node, prop::URL);
        let title = node.props.get_str(prop::TITLE).map(str::to_string);
        let image = node.kind.as_str() == node::IMAGE;
        let mut children = self.inlines(&node.children);
        if image && children.is_empty() {
            children.push(plain(string(node, prop::ALT)));
        }
        if flag(node, key::AUTOLINK) {
            let address = url.strip_prefix("mailto:");
            return Inline::Autolink {
                email: address.is_some(),
                url: address.unwrap_or(&url).to_string(),
                span,
            };
        }
        if let Some(label) = node.props.get_str(key::LABEL) {
            return Inline::Reference {
                label: label.to_string(),
                form: match node.props.get_str(key::REFERENCE) {
                    Some("collapsed") => ReferenceForm::Collapsed,
                    Some("shortcut") => ReferenceForm::Shortcut,
                    _ => ReferenceForm::Full,
                },
                image,
                children,
                span,
            };
        }
        if image {
            Inline::Image {
                url,
                title,
                alt: children,
                span,
            }
        } else {
            Inline::Link {
                url,
                title,
                children,
                span,
            }
        }
    }

    /// A note reference. If the note's content is in it, it becomes a
    /// definition at the end of the document.
    fn note(&mut self, node: &Node) -> Inline {
        let mut label = note_label(&string(node, prop::LABEL));
        if !node.children.is_empty() {
            if !node.props.contains(prop::LABEL) {
                label = format!("note-{}", self.notes.len() + 1);
            }
            let children = self.blocks(&node.children);
            self.notes.push(Block::FootnoteDefinition {
                label: label.clone(),
                endnote: false,
                children,
                span: Span::NONE,
            });
        }
        Inline::FootnoteRef {
            label,
            endnote: flag(node, key::ENDNOTE),
            span: Span::NONE,
        }
    }
}

/// Replace what Markua does not allow in note labels.
fn note_label(label: &str) -> String {
    if label.is_empty() {
        return "note".to_string();
    }
    let not_allowed = |c: char| c.is_ascii_whitespace() || matches!(c, '[' | ']' | '^');
    label.replace(not_allowed, "-")
}

fn math(node: &Node) -> String {
    let source = node.props.get_str(key::MATH);
    source.map_or_else(|| string(node, prop::CONTENT), str::to_string)
}

fn is_asciimath(node: &Node) -> bool {
    node.props.get_str(key::MATH_FLAVOR) == Some("asciimath")
}
