use super::{document_settings, key};
use crate::ast::{
    Alignment, Attribute, Block, BlockForm, CodeFence, Delimiter, Inline, MarkuaDoc, MathFormat,
    QuizItemKind, ReferenceForm, is_tight, normalize_label,
};
use crate::emit::collect_inline_text;
use crate::settings::SettingValue;
use crate::writer::attribute_pairs;
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, PropValue,
    Properties, Severity, Span, WarningKind,
};
use rescribe_format_api::{Emit as _, Parse as _};
use rescribe_std::{node, prop};
use std::collections::HashMap;

/// Parse Markua markup.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse Markua markup with custom options.
pub fn parse_with_options(
    input: &str,
    options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    let (doc, diagnostics) = MarkuaDoc::parse(input.as_bytes());
    let mut reader = Reader {
        spans: options.preserve_source_info,
        targets: HashMap::new(),
    };
    let mut metadata = Properties::new();
    for (key, value) in document_settings(&doc.blocks) {
        if !key.is_empty() {
            metadata.set(key, setting(value));
        }
    }
    reader.collect_targets(&doc.blocks);
    let root = Node::new(node::DOCUMENT).children(reader.blocks(&doc.blocks));
    let warnings = diagnostics
        .into_iter()
        .map(|d| {
            FidelityWarning::new(
                Severity::Minor,
                WarningKind::Simplified(d.code.to_string()),
                d.message,
            )
            .at(Span {
                start: d.span.start,
                end: d.span.end,
            })
        })
        .collect();
    Ok(ConversionResult::with_warnings(
        Document::new().with_content(root).with_metadata(metadata),
        warnings,
    ))
}

struct Reader {
    spans: bool,
    /// URLs and titles by normalized label.
    targets: HashMap<String, (String, Option<String>)>,
}

fn setting(value: SettingValue) -> PropValue {
    match value {
        SettingValue::Text(text) => PropValue::String(text),
        SettingValue::List(items) => PropValue::List(items.into_iter().map(setting).collect()),
        SettingValue::Map(members) => PropValue::Map(
            members
                .into_iter()
                .map(|(key, value)| (key, setting(value)))
                .collect(),
        ),
    }
}

/// Whether the name of a code block's format means math, and if so whether
/// AsciiMath.
fn math_format(name: &str) -> Option<bool> {
    match name {
        "$" | "latexmath" => Some(false),
        "@" | "asciimath" => Some(true),
        _ => None,
    }
}

fn text(content: impl Into<String>) -> Node {
    Node::new(node::TEXT).prop(prop::CONTENT, content.into())
}

/// Set the properties of an attribute list that rescribe has names for.
fn set_attributes(node: &mut Node, attributes: &[Attribute]) {
    for Attribute { key, value, .. } in attributes {
        let name = match key.as_str() {
            "id" => prop::ID,
            "class" => prop::CLASSES,
            _ => continue,
        };
        // Of duplicate keys, the first counts.
        if !node.props.contains(name) {
            node.props.set(name, value.clone());
        }
    }
}

impl Reader {
    fn collect_targets(&mut self, blocks: &[Block]) {
        for block in blocks {
            match block {
                Block::LinkDefinition {
                    label, url, title, ..
                } => {
                    self.targets
                        .entry(normalize_label(label))
                        .or_insert_with(|| (url.clone(), title.clone()));
                }
                Block::Blockquote { children, .. }
                | Block::SpecialBlock { children, .. }
                | Block::QuizHint { children, .. }
                | Block::WrittenAnswer { children, .. }
                | Block::FootnoteDefinition { children, .. } => self.collect_targets(children),
                Block::List { items, .. } => {
                    for item in items {
                        self.collect_targets(&item.children);
                    }
                }
                Block::DefinitionList { items, .. } => {
                    for definition in items.iter().flat_map(|item| &item.definitions) {
                        self.collect_targets(&definition.children);
                    }
                }
                _ => {}
            }
        }
    }

    fn at(&self, mut node: Node, span: crate::Span) -> Node {
        if self.spans {
            node = node.span(Span {
                start: span.start,
                end: span.end,
            });
        }
        node
    }

    fn blocks(&mut self, blocks: &[Block]) -> Vec<Node> {
        let mut out = Vec::new();
        let mut pending: Vec<&Vec<Attribute>> = Vec::new();
        for (i, block) in blocks.iter().enumerate() {
            if let Block::AttributeList {
                attributes,
                attached: true,
                ..
            } = block
                && i + 1 < blocks.len()
            {
                pending.push(attributes);
                continue;
            }
            let mut node = self.block(block);
            if let Block::CodeBlock {
                content,
                language: None,
                ..
            } = block
                && let Some(asciimath) = pending
                    .iter()
                    .rev()
                    .find_map(|list| list.iter().find(|a| a.key == "format"))
                    .and_then(|format| math_format(&format.value))
            {
                math_block(&mut node, content, asciimath, Some(""));
            }
            if !pending.is_empty() {
                // The list nearest to the block counts first.
                for attributes in pending.iter().rev() {
                    set_attributes(&mut node, attributes);
                }
                let lists: Vec<_> = pending.drain(..).map(|a| attribute_pairs(a)).collect();
                node = node.prop(key::ATTRIBUTES, lists.join("\n"));
            }
            out.push(node);
        }
        out
    }

    fn raw(block: &Block) -> Node {
        let doc = MarkuaDoc {
            blocks: vec![block.clone()],
            ..MarkuaDoc::default()
        };
        let source = String::from_utf8_lossy(&doc.emit()).trim_end().to_string();
        Node::new(node::RAW_BLOCK)
            .prop(prop::FORMAT, key::FORMAT)
            .prop(prop::CONTENT, source)
    }

    fn block(&mut self, block: &Block) -> Node {
        let node = match block {
            Block::Paragraph { inlines, .. } => {
                Node::new(node::PARAGRAPH).children(self.inlines(inlines))
            }
            Block::Heading {
                level,
                setext,
                inlines,
                ..
            } => {
                let node = Node::new(node::HEADING)
                    .prop(prop::LEVEL, i64::from(*level))
                    .children(self.inlines(inlines));
                if *setext {
                    node.prop(prop::MD_HEADING_STYLE, "setext")
                } else {
                    node
                }
            }
            Block::CodeBlock {
                content,
                language,
                meta,
                fence,
                ..
            } => {
                let mut node = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content.clone());
                if let Some(language) = language {
                    node = node.prop(prop::LANGUAGE, language.clone());
                }
                if let Some(meta) = meta {
                    node = node.prop(key::META, meta.clone());
                }
                match fence {
                    CodeFence::Backtick => {}
                    CodeFence::Tilde => node.props.set(prop::MD_FENCE_CHAR, "~"),
                    CodeFence::Indented => node.props.set(key::INDENTED, true),
                }
                if let Some(language) = language
                    && let Some(asciimath) = math_format(language)
                {
                    let name = (language.len() > 1).then_some(language.as_str());
                    math_block(&mut node, content, asciimath, name);
                }
                node
            }
            Block::HtmlBlock { content, .. } => Node::new(node::RAW_BLOCK)
                .prop(prop::FORMAT, "html")
                .prop(prop::CONTENT, content.clone()),
            Block::Blockquote {
                form,
                attributes,
                children,
                ..
            } => {
                let node = Node::new(node::BLOCKQUOTE).children(self.blocks(children));
                with_form(node, *form, attributes)
            }
            Block::SpecialBlock {
                block_type,
                form,
                attributes,
                children,
                ..
            } => {
                let node = Node::new(node::DIV)
                    .prop(key::CLASS, block_type.clone())
                    .children(self.blocks(children));
                with_form(node, *form, attributes)
            }
            Block::List {
                ordered,
                marker,
                items,
                ..
            } => {
                let mut node = Node::new(node::LIST)
                    .prop(prop::ORDERED, *ordered)
                    .prop(prop::TIGHT, is_tight(items))
                    .prop(prop::MD_LIST_MARKER, marker.to_string());
                if let Some(start) = items.first().and_then(|item| item.number) {
                    node = node.prop(prop::START, i64::from(start));
                }
                for item in items {
                    let child = Node::new(node::LIST_ITEM).children(self.blocks(&item.children));
                    node.children.push(self.at(child, item.span));
                }
                node
            }
            Block::DefinitionList { items, .. } => {
                let mut node = Node::new(node::DEFINITION_LIST);
                for item in items {
                    let term = Node::new(node::DEFINITION_TERM).children(self.inlines(&item.term));
                    node.children.push(self.at(term, item.span));
                    for definition in &item.definitions {
                        let child = Node::new(node::DEFINITION_DESC)
                            .children(self.blocks(&definition.children));
                        node.children.push(self.at(child, definition.span));
                    }
                }
                node
            }
            Block::FootnoteDefinition {
                label,
                endnote,
                children,
                ..
            } => {
                let children = self.blocks(children);
                note(node::FOOTNOTE_DEF, label, *endnote).children(children)
            }
            Block::Table {
                alignments, rows, ..
            } => {
                let mut node = Node::new(node::TABLE);
                for (i, row) in rows.iter().enumerate() {
                    let kind = if i == 0 {
                        node::TABLE_HEADER
                    } else {
                        node::TABLE_CELL
                    };
                    let mut cells = Node::new(node::TABLE_ROW);
                    for (column, cell) in row.cells.iter().enumerate() {
                        let mut child = Node::new(kind).children(self.inlines(&cell.inlines));
                        match alignments.get(column) {
                            Some(Alignment::Left) => child.props.set(prop::STYLE_ALIGN, "left"),
                            Some(Alignment::Center) => child.props.set(prop::STYLE_ALIGN, "center"),
                            Some(Alignment::Right) => child.props.set(prop::STYLE_ALIGN, "right"),
                            _ => {}
                        }
                        cells.children.push(self.at(child, cell.span));
                    }
                    node.children.push(self.at(cells, row.span));
                }
                node
            }
            Block::HorizontalRule { marker, .. } => {
                Node::new(node::HORIZONTAL_RULE).prop(prop::MD_BREAK_CHAR, marker.to_string())
            }
            Block::PageBreak { .. } => {
                Node::new(node::HORIZONTAL_RULE).prop(prop::LAYOUT_PAGE_BREAK, true)
            }
            Block::Settings { .. }
            | Block::Directive { .. }
            | Block::AttributeList { .. }
            | Block::MalformedBraces { .. }
            | Block::LinkDefinition { .. } => Self::raw(block),
            Block::QuizItem { kind, inlines, .. } => {
                let node = Node::new(key::QUIZ_ITEM);
                match kind {
                    QuizItemKind::Question(number) => node
                        .prop(key::KIND, "question")
                        .prop(key::NUMBER, number.clone()),
                    QuizItemKind::Choice(letter) => node
                        .prop(key::KIND, "choice")
                        .prop(key::NUMBER, letter.to_string()),
                }
                .children(self.inlines(inlines))
            }
            Block::QuizHint { children, .. } => Node::new(key::QUIZ_ITEM)
                .prop(key::KIND, "hint")
                .children(self.blocks(children)),
            Block::WrittenAnswer { children, .. } => {
                Node::new(key::QUIZ_ANSWER).children(self.blocks(children))
            }
            Block::QuizAnswer {
                points, content, ..
            } => Node::new(key::QUIZ_ANSWER)
                .prop(key::NUMBER, points.clone())
                .prop(prop::CONTENT, content.clone()),
        };
        self.at(node, block.span())
    }

    fn inlines(&mut self, inlines: &[Inline]) -> Vec<Node> {
        let mut out = Vec::new();
        for inline in inlines {
            self.inline(inline, &mut out);
        }
        out
    }

    fn inline(&mut self, inline: &Inline, out: &mut Vec<Node>) {
        let node = match inline {
            Inline::Text(content, _) => text(content.clone()),
            Inline::Substitution(substitution, _) => text(substitution.rendered()),
            Inline::Strong {
                delimiter,
                children,
                ..
            } => {
                let node = Node::new(node::STRONG).children(self.inlines(children));
                match delimiter {
                    Delimiter::Asterisk => node,
                    Delimiter::Underscore => node.prop(prop::MD_STRONG_MARKER, "_"),
                }
            }
            Inline::Emphasis {
                delimiter,
                children,
                ..
            } => {
                let node = Node::new(node::EMPHASIS).children(self.inlines(children));
                match delimiter {
                    Delimiter::Asterisk => node,
                    Delimiter::Underscore => node.prop(prop::MD_EMPHASIS_MARKER, "_"),
                }
            }
            Inline::Underline(c, _) => Node::new(node::UNDERLINE).children(self.inlines(c)),
            Inline::Strikethrough(c, _) => Node::new(node::STRIKEOUT).children(self.inlines(c)),
            Inline::Subscript(c, _) => Node::new(node::SUBSCRIPT).children(self.inlines(c)),
            Inline::Superscript(c, _) => Node::new(node::SUPERSCRIPT).children(self.inlines(c)),
            Inline::Span(c, _) => Node::new(node::SPAN).children(self.inlines(c)),
            Inline::Code(content, _) => Node::new(node::CODE).prop(prop::CONTENT, content.clone()),
            Inline::Math {
                content, format, ..
            } => {
                let node = Node::new("math_inline").prop(key::MATH, content.clone());
                match format {
                    MathFormat::Latex => node,
                    MathFormat::AsciiMath => node.prop(key::MATH_FLAVOR, "asciimath"),
                }
            }
            Inline::Link {
                url,
                title,
                children,
                ..
            } => target(node::LINK, url, title.as_ref()).children(self.inlines(children)),
            Inline::Image {
                url, title, alt, ..
            } => self.image(target(node::IMAGE, url, title.as_ref()), alt),
            Inline::Reference {
                label,
                form,
                image,
                children,
                ..
            } => {
                let Some((url, title)) = self.targets.get(&normalize_label(label)).cloned() else {
                    // Without a definition, it is the text it looks like.
                    out.push(text(if *image { "![" } else { "[" }));
                    out.extend(self.inlines(children));
                    out.push(text(match form {
                        ReferenceForm::Full => format!("][{label}]"),
                        ReferenceForm::Collapsed => "][]".to_string(),
                        ReferenceForm::Shortcut => "]".to_string(),
                    }));
                    return;
                };
                let node = if *image {
                    self.image(target(node::IMAGE, &url, title.as_ref()), children)
                } else {
                    target(node::LINK, &url, title.as_ref()).children(self.inlines(children))
                };
                node.prop(key::LABEL, label.clone()).prop(
                    key::REFERENCE,
                    match form {
                        ReferenceForm::Full => "full",
                        ReferenceForm::Collapsed => "collapsed",
                        ReferenceForm::Shortcut => "shortcut",
                    },
                )
            }
            Inline::Autolink { url, email, .. } => {
                let scheme = if *email { "mailto:" } else { "" };
                Node::new(node::LINK)
                    .prop(prop::URL, format!("{scheme}{url}"))
                    .prop(key::AUTOLINK, true)
                    .child(text(url.clone()))
            }
            Inline::FootnoteRef { label, endnote, .. } => note(node::FOOTNOTE_REF, label, *endnote),
            Inline::AttributeList { attributes, .. } => return attach(attributes, out),
            Inline::Emoji(name, _) => Node::new(node::SPAN)
                .prop(key::EMOJI, name.clone())
                .child(text(format!(":{name}:"))),
            Inline::Blank { length, .. } => Node::new(node::SPAN)
                .prop(key::BLANK, true)
                .child(text("_".repeat(*length))),
            Inline::Html(content, _) => Node::new(node::RAW_INLINE)
                .prop(prop::FORMAT, "html")
                .prop(prop::CONTENT, content.clone()),
            Inline::LineBreak { .. } => Node::new(node::LINE_BREAK),
            Inline::SoftBreak(_) => Node::new(node::SOFT_BREAK),
        };
        out.push(self.at(node, inline.span()));
    }

    fn image(&mut self, node: Node, alt: &[Inline]) -> Node {
        let node = node.prop(prop::ALT, collect_inline_text(alt));
        if alt.iter().all(|inline| matches!(inline, Inline::Text(..))) {
            node
        } else {
            node.children(self.inlines(alt))
        }
    }
}

fn with_form(node: Node, form: BlockForm, attributes: &[Attribute]) -> Node {
    let mut node = match form {
        BlockForm::Prefix => node,
        BlockForm::Braces => node.prop(key::BRACES, true),
    };
    if !attributes.is_empty() {
        set_attributes(&mut node, attributes);
        node = node.prop(key::OPENER, attribute_pairs(attributes));
    }
    node
}

fn note(kind: &str, label: &str, endnote: bool) -> Node {
    let node = Node::new(kind).prop(prop::LABEL, label);
    if endnote {
        node.prop(key::ENDNOTE, true)
    } else {
        node
    }
}

fn target(kind: &str, url: &str, title: Option<&String>) -> Node {
    let node = Node::new(kind).prop(prop::URL, url);
    match title {
        Some(title) => node.prop(prop::TITLE, title.clone()),
        None => node,
    }
}

fn math_block(node: &mut Node, content: &str, asciimath: bool, name: Option<&str>) {
    node.kind = "math_block".into();
    node.props.remove(prop::CONTENT);
    node.props.remove(prop::LANGUAGE);
    node.props.set(key::MATH, content);
    if asciimath {
        node.props.set(key::MATH_FLAVOR, "asciimath");
    }
    if let Some(name) = name {
        node.props.set(key::MATH_NAME, name);
    }
}

/// Put an attribute list on the last node, or on the last word if that is text.
fn attach(attributes: &[Attribute], out: &mut Vec<Node>) {
    let Some(mut node) = out.pop() else {
        let list = format!("{{{}}}", attribute_pairs(attributes));
        out.push(
            Node::new(node::RAW_INLINE)
                .prop(prop::FORMAT, key::FORMAT)
                .prop(prop::CONTENT, list),
        );
        return;
    };
    let content = node.props.get_str(prop::CONTENT).unwrap_or_default();
    if node.kind.as_str() == node::TEXT {
        let word = content.rfind(char::is_whitespace).map_or(0, |at| {
            at + content[at..].chars().next().map_or(0, char::len_utf8)
        });
        let (before, word) = content.split_at(word);
        let word = text(word);
        if !before.is_empty() {
            out.push(text(before));
        }
        node = Node::new(node::SPAN).prop(key::WORD, true).child(word);
    }
    set_attributes(&mut node, attributes);
    let mut lists = attribute_pairs(attributes);
    if let Some(previous) = node.props.get_str(key::ATTRIBUTES) {
        lists = format!("{previous}\n{lists}");
    }
    out.push(node.prop(key::ATTRIBUTES, lists));
}
