//! `Document` to AST.

use super::*;
use crate::emit::emit_blocks;
use crate::writer::macro_can_hold;
use crate::{
    Block, DefinitionItem, Diagnostic, Inline, ListItem, Params, Span, TableCell, TableRow,
    parse_params,
};
use rescribe_core::{
    ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue, Severity,
    WarningKind,
};
use rescribe_std::{node, prop};
use std::collections::{BTreeSet, HashMap};

/// Emit a document to XWiki markup.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document to XWiki markup with options.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut converter = Converter::default();
    converter.survey(&doc.content);
    for (key, _) in doc.metadata.iter() {
        let kind = WarningKind::FeatureLost(format!("metadata {key}"));
        converter.warn(kind, "XWiki source has no metadata");
    }
    if !doc.resources.is_empty() {
        let kind = WarningKind::FeatureLost("resources".into());
        converter.warn(kind, "XWiki source can't embed files");
    }
    let mut blocks = converter.blocks(&doc.content.children);
    converter.unused_footnotes(&mut blocks);
    let (output, diagnostics) = emit_blocks(&blocks);
    converter.report(diagnostics);
    Ok(ConversionResult::with_warnings(output, converter.warnings))
}

const NONE: Span = Span::NONE;

fn string(node: &Node, key: &str) -> String {
    node.props.get_str(key).unwrap_or_default().to_string()
}

fn is_set(node: &Node, key: &str) -> bool {
    node.props.get_bool(key).unwrap_or(false)
}

fn is_math(node: &Node) -> bool {
    matches!(
        node.kind.as_str(),
        "math_inline" | "math_display" | "math_block"
    ) && node.props.get_str(MATH_SOURCE).is_some()
}

fn set(params: &mut Params, key: &str, value: impl Into<String>) {
    let value = value.into();
    match params.iter_mut().find(|(k, _)| k == key) {
        Some((_, old)) => *old = value,
        None => params.push((key.into(), value)),
    }
}

/// XWiki parameters of a node, including the ones for its general properties.
fn params(node: &Node) -> Params {
    let mut params = parse_params(node.props.get_str(PARAMS).unwrap_or_default());
    for (name, key) in [
        (prop::TITLE, "title"),
        (prop::ID, "id"),
        (prop::CLASSES, "class"),
    ] {
        if let Some(value) = node.props.get_str(name)
            && !(value.is_empty() && name != prop::TITLE)
        {
            set(&mut params, key, value);
        }
    }
    for (name, key) in [
        (prop::COLSPAN, "colspan"),
        (prop::ROWSPAN, "rowspan"),
        (prop::START, "start"),
    ] {
        if let Some(n) = node.props.get_int(name)
            && (n != 1 || params.iter().any(|(k, _)| k == key))
        {
            set(&mut params, key, n.to_string());
        }
    }

    let style = params.iter().find(|(key, _)| key == "style");
    let old = style.map(|(_, style)| style.clone()).unwrap_or_default();
    let mut style: Vec<(&str, &str)> = declarations(&old).collect();
    let mut changed = false;
    for (name, css) in CSS.into_iter().chain([(prop::ALIGN, "text-align")]) {
        let Some(value) = node.props.get_str(name).filter(|&v| v != "default") else {
            continue;
        };
        match style
            .iter_mut()
            .rev()
            .find(|(property, _)| *property == css)
        {
            Some((_, old)) if *old == value => continue,
            Some((_, old)) => *old = value,
            None => style.push((css, value)),
        }
        changed = true;
    }
    if changed {
        let style: Vec<String> = style.iter().map(|(p, v)| format!("{p}: {v}")).collect();
        set(&mut params, "style", style.join("; "));
    }
    params
}

/// Whether the writer makes use of this property.
fn is_known(node: &Node, key: &str, value: &PropValue) -> bool {
    let kind = node.kind.as_str();
    let keys: &[&str] = match kind {
        node::HEADING => &[prop::LEVEL],
        node::CODE_BLOCK => &[prop::CONTENT, prop::LANGUAGE, VERBATIM, UNCLOSED],
        node::LIST => &[prop::ORDERED, prop::START],
        node::TABLE_CELL | node::TABLE_HEADER => &[prop::COLSPAN, prop::ROWSPAN, prop::ALIGN, BANG],
        node::BLOCKQUOTE => &[QUOTE_LINES, MACRO_PARAMS],
        node::RAW_BLOCK | node::RAW_INLINE => &[
            prop::CONTENT,
            prop::FORMAT,
            MACRO_NAME,
            MACRO_PARAMS,
            UNCLOSED,
        ],
        node::DIV => &[EMPTY_LINES],
        node::CODE => &[prop::CONTENT, VERBATIM, UNCLOSED, MACRO_NAME, MACRO_PARAMS],
        node::LINK => &[prop::URL, FREESTANDING, UNLABELED],
        node::IMAGE => &[prop::URL, prop::ALT, FREESTANDING],
        node::SPAN => &[MONOSPACE],
        node::FOOTNOTE_REF => &[prop::LABEL, MACRO_PARAMS],
        node::FOOTNOTE_DEF => &[prop::LABEL],
        node::QUOTED => &[prop::QUOTE_TYPE],
        _ if is_math(node) => &[MATH_SOURCE, MACRO_PARAMS],
        _ => &[prop::CONTENT],
    };
    if keys.contains(&key) {
        return true;
    }
    let takes_params = match kind {
        node::SPAN => !is_set(node, MONOSPACE),
        node::BLOCKQUOTE => is_set(node, QUOTE_LINES),
        _ => matches!(
            kind,
            node::HEADING
                | node::PARAGRAPH
                | node::CODE_BLOCK
                | node::TABLE
                | node::TABLE_ROW
                | node::TABLE_CELL
                | node::TABLE_HEADER
                | node::LIST
                | node::LIST_ITEM
                | node::DEFINITION_LIST
                | node::DEFINITION_TERM
                | node::DEFINITION_DESC
                | node::HORIZONTAL_RULE
                | node::DIV
                | node::LINK
                | node::IMAGE
                | node::FIGURE
        ),
    };
    takes_params
        && matches!(value, PropValue::String(_))
        && (matches!(key, PARAMS | prop::TITLE | prop::ID | prop::CLASSES)
            || CSS.iter().any(|(name, _)| *name == key))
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
            | node::FOOTNOTE_REF
            | node::SMALL_CAPS
            | node::ALL_CAPS
            | node::HIDDEN
            | node::QUOTED
            | node::CITE
            | "math_inline"
    ) || node.kind.as_str() == node::RAW_INLINE && !is_macro_block(node)
}

/// The reader's form of `{{name/}}` standing on its own.
fn is_macro_block(node: &Node) -> bool {
    node.props.contains(MACRO_NAME) && !node.props.contains(prop::CONTENT)
}

/// XWiki source that the reader did not take apart.
fn is_source(node: &Node) -> bool {
    node.props.get_str(prop::FORMAT) == Some("xwiki") && !node.props.contains(MACRO_NAME)
}

/// The text of a subtree of any depth, a line per block.
fn flat_text(root: &Node) -> String {
    let mut text = String::new();
    let mut todo = vec![root];
    while let Some(node) = todo.pop() {
        if !is_inline(node) && !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        let content = node.props.get_str(prop::CONTENT);
        text.push_str(
            content
                .or(node.props.get_str(MATH_SOURCE))
                .unwrap_or_default(),
        );
        if matches!(node.kind.as_str(), node::LINE_BREAK | node::SOFT_BREAK) {
            text.push('\n');
        }
        todo.extend(node.children.iter().rev());
    }
    text
}

fn paragraph(inlines: Vec<Inline>) -> Block {
    Block::Paragraph {
        inlines,
        params: Params::new(),
        span: NONE,
    }
}

fn group(blocks: Vec<Block>) -> Block {
    Block::Group {
        blocks,
        params: Params::new(),
        span: NONE,
    }
}

fn inline_group(blocks: Vec<Block>, params: Params) -> Inline {
    Inline::Group {
        blocks,
        params,
        span: NONE,
    }
}

/// Whether `>` lines can hold these blocks.
fn are_quote_lines(blocks: &[Block]) -> bool {
    let mut todo = vec![blocks];
    while let Some(blocks) = todo.pop() {
        for block in blocks {
            match block {
                Block::Paragraph { params, .. } if params.is_empty() => {}
                Block::Blockquote {
                    children, params, ..
                } if params.is_empty() => todo.push(children),
                _ => return false,
            }
        }
    }
    !blocks.is_empty()
}

#[derive(Default)]
struct Converter<'a> {
    warnings: Vec<FidelityWarning>,
    /// Footnote definitions in document order, until they are used.
    footnotes: Vec<Option<&'a Node>>,
    /// Index into `footnotes`.
    labels: HashMap<&'a str, usize>,
    depth: usize,
}

impl<'a> Converter<'a> {
    fn warn(&mut self, kind: WarningKind, message: &str) {
        self.warnings
            .push(FidelityWarning::new(Severity::Minor, kind, message));
    }

    fn unsupported(&mut self, kind: &str, message: &str) {
        self.warn(WarningKind::UnsupportedNode(kind.to_string()), message);
    }

    fn report(&mut self, diagnostics: Vec<Diagnostic>) {
        for d in diagnostics {
            self.warn(WarningKind::Simplified(d.code.to_string()), &d.message);
        }
    }

    /// Find the footnotes, and the properties that will be lost.
    fn survey(&mut self, root: &'a Node) {
        let mut lost = BTreeSet::new();
        let mut todo = vec![root];
        while let Some(node) = todo.pop() {
            if node.kind.as_str() == node::FOOTNOTE_DEF {
                let label = node.props.get_str(prop::LABEL).unwrap_or_default();
                self.labels.entry(label).or_insert(self.footnotes.len());
                self.footnotes.push(Some(node));
            }
            for (key, value) in node.props.iter() {
                if !is_known(node, key, value) {
                    lost.insert((node.kind.as_str(), key.as_str()));
                }
            }
            todo.extend(node.children.iter().rev());
        }
        for (kind, key) in lost {
            let message = format!("no XWiki equivalent on {kind}");
            self.warn(WarningKind::UnsupportedProperty(key.to_string()), &message);
        }
    }

    fn unused_footnotes(&mut self, out: &mut Vec<Block>) {
        for i in 0..self.footnotes.len() {
            let Some(definition) = self.footnotes[i].take() else {
                continue;
            };
            self.unsupported(
                node::FOOTNOTE_DEF,
                "nothing refers to the footnote; written as text at the end",
            );
            let label = definition.props.get_str(prop::LABEL).unwrap_or_default();
            let mut blocks = vec![paragraph(vec![Inline::Text(format!("[{label}]"), NONE)])];
            blocks.extend(self.blocks(&definition.children));
            out.push(group(blocks));
        }
    }

    /// Source for the content of a macro.
    fn source(&mut self, blocks: &[Block]) -> String {
        let (source, diagnostics) = emit_blocks(blocks);
        self.report(diagnostics);
        let source = String::from_utf8_lossy(&source);
        source.strip_suffix('\n').unwrap_or(&source).to_string()
    }

    fn blocks(&mut self, nodes: &'a [Node]) -> Vec<Block> {
        let mut out = Vec::new();
        for run in nodes.chunk_by(|a, b| is_inline(a) && is_inline(b)) {
            if is_inline(&run[0]) {
                out.push(paragraph(self.inlines(run)));
            } else {
                self.block(&run[0], &mut out);
            }
        }
        out
    }

    fn block(&mut self, node: &'a Node, out: &mut Vec<Block>) {
        if self.depth >= MAX_WRITE_DEPTH {
            self.unsupported(
                node.kind.as_str(),
                "nested too deeply; only the text is kept",
            );
            out.push(Block::VerbatimBlock {
                content: flat_text(node),
                params: Params::new(),
                closed: true,
                span: NONE,
            });
            return;
        }
        self.depth += 1;
        self.block_within_limit(node, out);
        self.depth -= 1;
    }

    fn block_within_limit(&mut self, node: &'a Node, out: &mut Vec<Block>) {
        let span = NONE;
        let closed = !is_set(node, UNCLOSED);
        let params = params(node);
        let block = match node.kind.as_str() {
            node::HEADING => Block::Heading {
                level: node.props.get_int(prop::LEVEL).unwrap_or(1).clamp(1, 6) as u8,
                inlines: self.inlines(&node.children),
                params,
                span,
            },
            node::PARAGRAPH => Block::Paragraph {
                inlines: self.inlines(&node.children),
                params,
                span,
            },
            node::CODE_BLOCK if is_set(node, VERBATIM) => {
                if node.props.contains(prop::LANGUAGE) {
                    self.unsupported(node::CODE_BLOCK, "`{{{ }}}` has no language");
                }
                Block::VerbatimBlock {
                    content: string(node, prop::CONTENT),
                    params,
                    closed,
                    span,
                }
            }
            node::CODE_BLOCK => Block::CodeBlock {
                content: string(node, prop::CONTENT),
                language: node.props.get_str(prop::LANGUAGE).map(Into::into),
                params,
                closed,
                span,
            },
            node::TABLE => Block::Table {
                rows: self.rows(node, out),
                params,
                span,
            },
            node::LIST => {
                let items: Vec<_> = node.children.iter().map(|item| self.item(item)).collect();
                self.check_first_item(items.first().map(|item| &item.params));
                Block::List {
                    ordered: is_set(node, prop::ORDERED),
                    items,
                    params,
                    span,
                }
            }
            node::DEFINITION_LIST => {
                let items: Vec<_> = node.children.iter().map(|n| self.definition(n)).collect();
                self.check_first_item(items.first().map(|item| &item.params));
                Block::DefinitionList {
                    items,
                    params,
                    span,
                }
            }
            node::HORIZONTAL_RULE => Block::HorizontalRule { params, span },
            node::BLOCKQUOTE => {
                let children = self.blocks(&node.children);
                if is_set(node, QUOTE_LINES) && are_quote_lines(&children) {
                    Block::Blockquote {
                        children,
                        params,
                        span,
                    }
                } else {
                    let source = self.source(&children);
                    let params = string(node, MACRO_PARAMS);
                    if macro_can_hold("quote", &params, &source) {
                        Block::MacroBlock {
                            name: "quote".into(),
                            params,
                            content: Some(source),
                            closed: true,
                            span,
                        }
                    } else {
                        let message = "`{{quote}}` can't hold this content; written as a group";
                        self.unsupported(node::BLOCKQUOTE, message);
                        group(children)
                    }
                }
            }
            node::RAW_BLOCK | node::RAW_INLINE if is_source(node) => {
                out.append(&mut crate::parse(&string(node, prop::CONTENT)).0.blocks);
                return;
            }
            node::RAW_BLOCK | node::RAW_INLINE => {
                let content = node.props.get_str(prop::CONTENT).map(str::to_string);
                let format = string(node, prop::FORMAT);
                let name = node.props.get_str(MACRO_NAME);
                if name.is_some() || format == "html" {
                    Block::MacroBlock {
                        name: name.map_or(format, Into::into),
                        params: string(node, MACRO_PARAMS),
                        content,
                        closed,
                        span,
                    }
                } else {
                    self.unsupported(node::RAW_BLOCK, "raw block of another format shown as code");
                    Block::CodeBlock {
                        content: content.unwrap_or_default(),
                        language: Some(format),
                        params,
                        closed,
                        span,
                    }
                }
            }
            node::DIV if node.props.contains(EMPTY_LINES) => Block::EmptyLines {
                count: node.props.get_int(EMPTY_LINES).unwrap_or(1).max(1) as usize,
                span,
            },
            node::DIV => Block::Group {
                blocks: self.blocks(&node.children),
                params,
                span,
            },
            node::FIGURE => match self.captioned_image(node) {
                Some(image) => Block::Paragraph {
                    inlines: vec![image],
                    params,
                    span,
                },
                None => Block::Group {
                    blocks: self.blocks(&node.children),
                    params,
                    span,
                },
            },
            _ if is_math(node) => Block::MacroBlock {
                name: "formula".into(),
                params: string(node, MACRO_PARAMS),
                content: Some(string(node, MATH_SOURCE)),
                closed: true,
                span,
            },
            node::FOOTNOTE_DEF => return,
            kind => {
                self.unsupported(kind, "no XWiki equivalent; only the text is kept");
                if let Some(content) = node.props.get_str(prop::CONTENT) {
                    out.push(Block::VerbatimBlock {
                        content: content.into(),
                        params: Params::new(),
                        closed: true,
                        span,
                    });
                }
                out.extend(self.blocks(&node.children));
                return;
            }
        };
        out.push(block);
    }

    /// Rows of a table, whether or not they are in sections. A caption goes
    /// before the table.
    fn rows(&mut self, table: &'a Node, out: &mut Vec<Block>) -> Vec<TableRow> {
        let mut rows = Vec::new();
        for child in &table.children {
            match child.kind.as_str() {
                node::TABLE_ROW => rows.push(TableRow {
                    cells: child.children.iter().map(|c| self.cell(c)).collect(),
                    params: params(child),
                    span: NONE,
                }),
                node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT => {
                    for row in &child.children {
                        rows.push(TableRow {
                            cells: row.children.iter().map(|c| self.cell(c)).collect(),
                            params: params(row),
                            span: NONE,
                        });
                    }
                }
                kind => {
                    self.unsupported(kind, "written as text before the table");
                    self.block(child, out);
                }
            }
        }
        rows
    }

    fn cell(&mut self, cell: &'a Node) -> TableCell {
        let single = cell.children.len() == 1;
        let mut inlines = Vec::new();
        for child in &cell.children {
            match child.kind.as_str() {
                node::PARAGRAPH if single && params(child).is_empty() => {
                    inlines.extend(self.inlines(&child.children));
                }
                node::DIV => inlines.extend(self.inline(child)),
                _ if is_inline(child) => inlines.extend(self.inline(child)),
                _ => {
                    let mut blocks = Vec::new();
                    self.block(child, &mut blocks);
                    inlines.push(inline_group(blocks, Params::new()));
                }
            }
        }
        TableCell {
            is_header: cell.kind.as_str() == node::TABLE_HEADER,
            bang: is_set(cell, BANG),
            inlines,
            params: params(cell),
            span: NONE,
        }
    }

    fn item(&mut self, item: &'a Node) -> ListItem {
        ListItem {
            blocks: group_unless(self.blocks(&item.children), |b| {
                matches!(b, Block::List { .. } | Block::DefinitionList { .. })
            }),
            params: params(item),
            span: NONE,
        }
    }

    fn definition(&mut self, item: &'a Node) -> DefinitionItem {
        let is_term = item.kind.as_str() == node::DEFINITION_TERM;
        DefinitionItem {
            is_term,
            blocks: group_unless(self.blocks(&item.children), |b| {
                !is_term && matches!(b, Block::DefinitionList { .. })
            }),
            params: params(item),
            span: NONE,
        }
    }

    fn check_first_item(&mut self, params: Option<&Params>) {
        if params.is_some_and(|params| !params.is_empty()) {
            let kind = WarningKind::UnsupportedProperty(PARAMS.into());
            self.warn(kind, "parameters of the first item apply to its list");
        }
    }

    fn captioned_image(&mut self, figure: &'a Node) -> Option<Inline> {
        let [image, caption] = figure.children.as_slice() else {
            return None;
        };
        if image.kind.as_str() != node::IMAGE || caption.kind.as_str() != node::CAPTION {
            return None;
        }
        Some(Inline::CaptionedImage {
            url: string(image, prop::URL),
            alt: image.props.get_str(prop::ALT).map(Into::into),
            params: params(image),
            caption: self.blocks(&caption.children),
            span: NONE,
        })
    }

    fn inlines(&mut self, nodes: &'a [Node]) -> Vec<Inline> {
        nodes.iter().flat_map(|n| self.inline(n)).collect()
    }

    fn inline(&mut self, node: &'a Node) -> Vec<Inline> {
        if self.depth >= MAX_WRITE_DEPTH && !node.children.is_empty() {
            self.unsupported(
                node.kind.as_str(),
                "nested too deeply; only the text is kept",
            );
            return vec![Inline::Verbatim {
                content: flat_text(node),
                closed: true,
                span: NONE,
            }];
        }
        self.depth += 1;
        let inlines = self.inline_within_limit(node);
        self.depth -= 1;
        inlines
    }

    fn inline_within_limit(&mut self, node: &'a Node) -> Vec<Inline> {
        let closed = !is_set(node, UNCLOSED);
        let text = |s: &str| Inline::Text(s.to_string(), NONE);
        vec![match node.kind.as_str() {
            node::TEXT => text(node.props.get_str(prop::CONTENT).unwrap_or_default()),
            node::STRONG => Inline::Bold(self.inlines(&node.children), NONE),
            node::EMPHASIS => Inline::Italic(self.inlines(&node.children), NONE),
            node::UNDERLINE => Inline::Underline(self.inlines(&node.children), NONE),
            node::STRIKEOUT => Inline::Strikeout(self.inlines(&node.children), NONE),
            node::SUPERSCRIPT => Inline::Superscript(self.inlines(&node.children), NONE),
            node::SUBSCRIPT => Inline::Subscript(self.inlines(&node.children), NONE),
            node::CODE if is_set(node, VERBATIM) => Inline::Verbatim {
                content: string(node, prop::CONTENT),
                closed,
                span: NONE,
            },
            node::CODE if node.props.contains(MACRO_NAME) => Inline::Macro {
                name: string(node, MACRO_NAME),
                params: string(node, MACRO_PARAMS),
                content: Some(string(node, prop::CONTENT)),
                closed,
                span: NONE,
            },
            node::CODE => Inline::Monospace(vec![text(&string(node, prop::CONTENT))], NONE),
            node::LINK => Inline::Link {
                url: string(node, prop::URL),
                label: if is_set(node, UNLABELED) {
                    Vec::new()
                } else {
                    self.inlines(&node.children)
                },
                params: params(node),
                freestanding: is_set(node, FREESTANDING),
                span: NONE,
            },
            node::IMAGE => Inline::Image {
                url: string(node, prop::URL),
                alt: node.props.get_str(prop::ALT).map(Into::into),
                params: params(node),
                freestanding: is_set(node, FREESTANDING),
                span: NONE,
            },
            node::LINE_BREAK => Inline::LineBreak { span: NONE },
            node::SOFT_BREAK => Inline::SoftBreak { span: NONE },
            node::SPAN if is_set(node, MONOSPACE) => {
                Inline::Monospace(self.inlines(&node.children), NONE)
            }
            node::SPAN => {
                let params = params(node);
                let children = self.inlines(&node.children);
                if params.is_empty() {
                    return children;
                }
                Inline::Format {
                    params,
                    children,
                    span: NONE,
                }
            }
            node::RAW_INLINE | node::RAW_BLOCK if is_source(node) => {
                let mut out = Vec::new();
                for mut block in crate::parse(&string(node, prop::CONTENT)).0.blocks {
                    match &mut block {
                        Block::Paragraph { inlines, .. } => out.append(inlines),
                        Block::Group { blocks, params, .. } => {
                            out.push(inline_group(std::mem::take(blocks), std::mem::take(params)));
                        }
                        _ => out.push(inline_group(vec![block], Params::new())),
                    }
                }
                return out;
            }
            node::RAW_INLINE => {
                let content = node.props.get_str(prop::CONTENT).map(str::to_string);
                let format = string(node, prop::FORMAT);
                let name = node.props.get_str(MACRO_NAME);
                if name.is_none() && format != "html" {
                    self.unsupported(node::RAW_INLINE, "raw text of another format shown as is");
                    return vec![Inline::Verbatim {
                        content: content.unwrap_or_default(),
                        closed,
                        span: NONE,
                    }];
                }
                Inline::Macro {
                    name: name.map_or(format, Into::into),
                    params: string(node, MACRO_PARAMS),
                    content,
                    closed,
                    span: NONE,
                }
            }
            node::DIV => inline_group(self.blocks(&node.children), params(node)),
            node::FIGURE => match self.captioned_image(node) {
                Some(image) => image,
                None => return self.inlines(&node.children),
            },
            node::FOOTNOTE_REF => {
                let label = node.props.get_str(prop::LABEL).unwrap_or_default();
                let index = self.labels.get(label).copied();
                let Some(definition) = index.and_then(|i| self.footnotes[i].take()) else {
                    let message = if index.is_some() {
                        "XWiki can't refer to a footnote again, or from within itself"
                    } else {
                        "footnote without definition"
                    };
                    self.unsupported(node::FOOTNOTE_REF, message);
                    return vec![text(&format!("[{label}]"))];
                };
                let blocks = self.blocks(&definition.children);
                Inline::Macro {
                    name: "footnote".into(),
                    params: string(node, MACRO_PARAMS),
                    content: Some(self.source(&blocks)),
                    closed: true,
                    span: NONE,
                }
            }
            node::FOOTNOTE_DEF => return Vec::new(),
            _ if is_math(node) => Inline::Macro {
                name: "formula".into(),
                params: string(node, MACRO_PARAMS),
                content: Some(string(node, MATH_SOURCE)),
                closed: true,
                span: NONE,
            },
            node::QUOTED => {
                let single = node.props.get_str(prop::QUOTE_TYPE) == Some("single");
                let (open, close) = if single {
                    ("‘", "’")
                } else {
                    ("“", "”")
                };
                let mut out = vec![text(open)];
                out.extend(self.inlines(&node.children));
                out.push(text(close));
                return out;
            }
            kind => {
                self.unsupported(kind, "no XWiki equivalent; only the text is kept");
                let content = node.props.get_str(prop::CONTENT).map(text);
                let mut out: Vec<Inline> = content.into_iter().collect();
                out.extend(self.inlines(&node.children));
                return out;
            }
        }]
    }
}

/// The content of an item is a run of inline content, groups, and nested lists
/// at the end. From the first block that doesn't fit, everything goes into one
/// group.
fn group_unless(mut blocks: Vec<Block>, may_nest: impl Fn(&Block) -> bool) -> Vec<Block> {
    let mut after_group = true;
    let fits = blocks.iter().take_while(|b| match b {
        Block::Paragraph { params, .. } => params.is_empty() && std::mem::take(&mut after_group),
        Block::Group { .. } => {
            after_group = true;
            true
        }
        _ => false,
    });
    let fits = fits.count();
    if blocks[fits..].iter().all(may_nest) {
        return blocks;
    }
    let rest = blocks.split_off(fits);
    blocks.push(group(rest));
    blocks
}
