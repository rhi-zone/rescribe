//! AST to `Document`.

use super::*;
use crate::emit::{emit_blocks, emit_inlines};
use crate::writer::pairs_source;
use crate::{Block, Diagnostic, Inline, Params, TableCell};
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, Severity,
    WarningKind,
};
use rescribe_std::{node, prop};

/// Parse XWiki markup into a document.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse XWiki markup with options.
pub fn parse_with_options(
    input: &str,
    _options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    let mut reader = Reader::default();
    let blocks = reader.parse(input);
    let mut children = reader.blocks(&blocks, 0);
    children.append(&mut reader.footnotes);
    let content = Node::new(node::DOCUMENT).children(children);
    Ok(ConversionResult::with_warnings(
        Document::new().with_content(content),
        reader.warnings,
    ))
}

#[derive(Default)]
struct Reader {
    warnings: Vec<FidelityWarning>,
    /// Definitions, for the end of the document.
    footnotes: Vec<Node>,
}

fn flag(node: Node, key: &str, on: bool) -> Node {
    if on { node.prop(key, true) } else { node }
}

fn text(content: &str) -> Node {
    Node::new(node::TEXT).prop(prop::CONTENT, content)
}

fn with_params(mut node: Node, params: &Params) -> Node {
    if params.is_empty() {
        return node;
    }
    let is_cell = matches!(node.kind.as_str(), node::TABLE_CELL | node::TABLE_HEADER);
    for (key, value) in params {
        match key.as_str() {
            "id" => node = node.prop(prop::ID, value.clone()),
            "class" => node = node.prop(prop::CLASSES, value.clone()),
            "style" => {
                for (property, value) in declarations(value) {
                    if let Some((name, _)) = CSS.iter().find(|(_, css)| *css == property) {
                        let is_align = *name == prop::STYLE_ALIGN;
                        let name = if is_align && is_cell {
                            prop::ALIGN
                        } else {
                            name
                        };
                        node = node.prop(name, value);
                    }
                }
            }
            _ => {}
        }
    }
    node.prop(PARAMS, pairs_source(params))
}

/// Move the parameter `key` to the property `name`.
fn lift(node: Node, params: &mut Params, key: &str, name: &str) -> Node {
    match params.iter().position(|(k, _)| k == key) {
        Some(i) => node.prop(name, params.remove(i).1),
        None => node,
    }
}

fn image(url: &str, alt: Option<&str>, params: &Params) -> Node {
    let mut params = params.clone();
    let mut node = Node::new(node::IMAGE).prop(prop::URL, url);
    if let Some(alt) = alt {
        node = node.prop(prop::ALT, alt);
    }
    node = lift(node, &mut params, "title", prop::TITLE);
    with_params(node, &params)
}

/// Source text to be parsed again by the writer.
fn raw_source(kind: &str, source: Vec<u8>) -> Node {
    let source = String::from_utf8_lossy(&source);
    Node::new(kind)
        .prop(prop::FORMAT, "xwiki")
        .prop(prop::CONTENT, source.strip_suffix('\n').unwrap_or(&source))
}

fn macro_params(node: Node, params: &str) -> Node {
    if params.is_empty() {
        node
    } else {
        node.prop(MACRO_PARAMS, params)
    }
}

/// A macro that is kept as such. `{{html}}` is raw HTML in any format.
fn raw_macro(kind: &str, name: &str, params: &str, content: Option<&str>, closed: bool) -> Node {
    let is_html = name == "html" && content.is_some();
    let mut node = Node::new(kind)
        .prop(prop::FORMAT, if is_html { "html" } else { "xwiki" })
        .prop(MACRO_NAME, name)
        .prop(MACRO_PARAMS, params);
    if let Some(content) = content {
        node = node.prop(prop::CONTENT, content);
    }
    flag(node, UNCLOSED, !closed)
}

fn formula(kind: &str, params: &str, content: &str) -> Node {
    macro_params(Node::new(kind).prop(MATH_SOURCE, content), params)
}

impl Reader {
    fn parse(&mut self, source: &str) -> Vec<Block> {
        let (doc, diagnostics) = crate::parse(source);
        let warning = |d: Diagnostic| {
            let kind = WarningKind::Simplified(d.code.to_string());
            FidelityWarning::new(Severity::Info, kind, d.message)
        };
        self.warnings.extend(diagnostics.into_iter().map(warning));
        doc.blocks
    }

    fn too_deep(&mut self) {
        self.warnings.push(FidelityWarning::new(
            Severity::Minor,
            WarningKind::Simplified("nesting".into()),
            "nested too deeply; kept as XWiki source",
        ));
    }

    fn blocks(&mut self, blocks: &[Block], depth: usize) -> Vec<Node> {
        if depth >= MAX_READ_DEPTH && !blocks.is_empty() {
            self.too_deep();
            return vec![raw_source(node::RAW_BLOCK, emit_blocks(blocks).0)];
        }
        blocks.iter().map(|b| self.block(b, depth + 1)).collect()
    }

    fn inlines(&mut self, inlines: &[Inline], depth: usize) -> Vec<Node> {
        let is_text = |i: &Inline| matches!(i, Inline::Text(..));
        if depth >= MAX_READ_DEPTH && !inlines.iter().all(is_text) {
            self.too_deep();
            return vec![raw_source(node::RAW_INLINE, emit_inlines(inlines))];
        }
        inlines.iter().map(|i| self.inline(i, depth + 1)).collect()
    }

    /// `depth` is that of the children, as everywhere below.
    fn block(&mut self, block: &Block, depth: usize) -> Node {
        match block {
            Block::Heading {
                level,
                inlines,
                params,
                ..
            } => {
                let node = Node::new(node::HEADING).prop(prop::LEVEL, i64::from(*level));
                with_params(node, params).children(self.inlines(inlines, depth))
            }
            Block::Paragraph {
                inlines, params, ..
            } => {
                if let [image @ Inline::CaptionedImage { .. }] = inlines.as_slice() {
                    return with_params(self.inline(image, depth), params);
                }
                with_params(Node::new(node::PARAGRAPH), params)
                    .children(self.inlines(inlines, depth))
            }
            Block::CodeBlock {
                content,
                language,
                params,
                closed,
                ..
            } => {
                let mut node = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content.clone());
                if let Some(language) = language {
                    node = node.prop(prop::LANGUAGE, language.clone());
                }
                flag(with_params(node, params), UNCLOSED, !closed)
            }
            Block::VerbatimBlock {
                content,
                params,
                closed,
                ..
            } => {
                let node = Node::new(node::CODE_BLOCK)
                    .prop(prop::CONTENT, content.clone())
                    .prop(VERBATIM, true);
                flag(with_params(node, params), UNCLOSED, !closed)
            }
            Block::Table { rows, params, .. } => {
                let mut table = with_params(Node::new(node::TABLE), params);
                for row in rows {
                    let cells: Vec<Node> = row.cells.iter().map(|c| self.cell(c, depth)).collect();
                    let row = with_params(Node::new(node::TABLE_ROW), &row.params);
                    table = table.child(row.children(cells));
                }
                table
            }
            Block::List {
                ordered,
                items,
                params,
                ..
            } => {
                let list = Node::new(node::LIST).prop(prop::ORDERED, *ordered);
                let mut list = with_params(list, params);
                let start = params.iter().find(|(key, _)| key == "start");
                if let Some(start) = start.and_then(|(_, n)| n.parse::<i64>().ok()) {
                    list = list.prop(prop::START, start);
                }
                for item in items {
                    let node = with_params(Node::new(node::LIST_ITEM), &item.params);
                    list = list.child(node.children(self.blocks(&item.blocks, depth)));
                }
                list
            }
            Block::DefinitionList { items, params, .. } => {
                let mut list = with_params(Node::new(node::DEFINITION_LIST), params);
                for item in items {
                    let node = if item.is_term {
                        Node::new(node::DEFINITION_TERM)
                    } else {
                        Node::new(node::DEFINITION_DESC)
                    };
                    let children = match item.blocks.as_slice() {
                        [Block::Paragraph { inlines, .. }] if item.is_term => {
                            self.inlines(inlines, depth)
                        }
                        blocks => self.blocks(blocks, depth),
                    };
                    list = list.child(with_params(node, &item.params).children(children));
                }
                list
            }
            Block::HorizontalRule { params, .. } => {
                with_params(Node::new(node::HORIZONTAL_RULE), params)
            }
            Block::Blockquote {
                children, params, ..
            } => {
                let node = Node::new(node::BLOCKQUOTE).prop(QUOTE_LINES, true);
                with_params(node, params).children(self.blocks(children, depth))
            }
            Block::Group { blocks, params, .. } => {
                with_params(Node::new(node::DIV), params).children(self.blocks(blocks, depth))
            }
            Block::MacroBlock {
                name,
                params,
                content,
                closed,
                ..
            } => match (name.as_str(), content.as_deref()) {
                ("quote", Some(content)) if *closed => {
                    let blocks = self.parse(content);
                    macro_params(Node::new(node::BLOCKQUOTE), params)
                        .children(self.blocks(&blocks, depth))
                }
                ("footnote", Some(content)) if *closed => {
                    Node::new(node::PARAGRAPH).child(self.footnote(params, content, depth))
                }
                ("formula", Some(content)) if *closed => formula("math_display", params, content),
                (_, Some(content)) => {
                    raw_macro(node::RAW_BLOCK, name, params, Some(content), *closed)
                }
                (_, None) => raw_macro(node::RAW_INLINE, name, params, None, *closed),
            },
            Block::EmptyLines { count, .. } => {
                Node::new(node::DIV).prop(EMPTY_LINES, i64::try_from(*count).unwrap_or(i64::MAX))
            }
        }
    }

    fn cell(&mut self, cell: &TableCell, depth: usize) -> Node {
        let mut node = Node::new(if cell.is_header {
            node::TABLE_HEADER
        } else {
            node::TABLE_CELL
        });
        let mut params = cell.params.clone();
        for (key, name) in [("colspan", prop::COLSPAN), ("rowspan", prop::ROWSPAN)] {
            let found = params.iter().position(|(k, _)| k == key);
            // A span of one is the default and stays a parameter.
            if let Some(i) = found
                && let Ok(n @ 2..) = params[i].1.parse::<i64>()
            {
                params.remove(i);
                node = node.prop(name, n);
            }
        }
        flag(with_params(node, &params), BANG, cell.bang)
            .children(self.inlines(&cell.inlines, depth))
    }

    /// The reference; the definition goes to the end of the document.
    fn footnote(&mut self, params: &str, content: &str, depth: usize) -> Node {
        let i = self.footnotes.len();
        let label = (i + 1).to_string();
        let definition = Node::new(node::FOOTNOTE_DEF).prop(prop::LABEL, label.clone());
        self.footnotes.push(definition);
        let blocks = self.parse(content);
        let children = self.blocks(&blocks, depth);
        self.footnotes[i].children = children;
        let reference = Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, label);
        macro_params(reference, params)
    }

    fn inline(&mut self, inline: &Inline, depth: usize) -> Node {
        let (kind, children) = match inline {
            Inline::Text(content, _) => return text(content),
            Inline::Bold(children, _) => (node::STRONG, children),
            Inline::Italic(children, _) => (node::EMPHASIS, children),
            Inline::Underline(children, _) => (node::UNDERLINE, children),
            Inline::Strikeout(children, _) => (node::STRIKEOUT, children),
            Inline::Superscript(children, _) => (node::SUPERSCRIPT, children),
            Inline::Subscript(children, _) => (node::SUBSCRIPT, children),
            Inline::Monospace(children, _) => {
                if let [Inline::Text(content, _)] = children.as_slice() {
                    return Node::new(node::CODE).prop(prop::CONTENT, content.clone());
                }
                let node = Node::new(node::SPAN).prop(MONOSPACE, true);
                return node.children(self.inlines(children, depth));
            }
            Inline::Format {
                params, children, ..
            } => {
                let node = with_params(Node::new(node::SPAN), params);
                return node.children(self.inlines(children, depth));
            }
            Inline::Verbatim {
                content, closed, ..
            } => {
                let node = Node::new(node::CODE)
                    .prop(prop::CONTENT, content.clone())
                    .prop(VERBATIM, true);
                return flag(node, UNCLOSED, !closed);
            }
            Inline::Link {
                url,
                label,
                params,
                freestanding,
                ..
            } => {
                let mut params = params.clone();
                let node = Node::new(node::LINK).prop(prop::URL, url.clone());
                let node = lift(node, &mut params, "title", prop::TITLE);
                let node = flag(with_params(node, &params), FREESTANDING, *freestanding);
                return if label.is_empty() {
                    node.prop(UNLABELED, true).child(text(url))
                } else {
                    node.children(self.inlines(label, depth))
                };
            }
            Inline::Image {
                url,
                alt,
                params,
                freestanding,
                ..
            } => {
                let node = image(url, alt.as_deref(), params);
                return flag(node, FREESTANDING, *freestanding);
            }
            Inline::CaptionedImage {
                url,
                alt,
                params,
                caption,
                ..
            } => {
                let caption = self.blocks(caption, depth);
                return Node::new(node::FIGURE)
                    .child(image(url, alt.as_deref(), params))
                    .child(Node::new(node::CAPTION).children(caption));
            }
            Inline::Macro {
                name,
                params,
                content,
                closed,
                ..
            } => {
                return match (name.as_str(), content.as_deref()) {
                    ("footnote", Some(content)) if *closed => self.footnote(params, content, depth),
                    ("formula", Some(content)) if *closed => {
                        formula("math_inline", params, content)
                    }
                    ("code", Some(content)) => {
                        let node = Node::new(node::CODE)
                            .prop(prop::CONTENT, content)
                            .prop(MACRO_NAME, "code");
                        flag(macro_params(node, params), UNCLOSED, !closed)
                    }
                    (_, content) => raw_macro(node::RAW_INLINE, name, params, content, *closed),
                };
            }
            Inline::Group { blocks, params, .. } => {
                let node = with_params(Node::new(node::DIV), params);
                return node.children(self.blocks(blocks, depth));
            }
            Inline::LineBreak { .. } => return Node::new(node::LINE_BREAK),
            Inline::SoftBreak { .. } => return Node::new(node::SOFT_BREAK),
        };
        Node::new(kind).children(self.inlines(children, depth))
    }
}
