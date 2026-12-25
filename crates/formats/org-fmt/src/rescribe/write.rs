//! rescribe `Document` to [`OrgDoc`].

use super::read::cookie_row;
use crate::inline::Objects;
use crate::parse::{parse_inlines, parse_str};
use crate::{
    AffiliatedKeyword, Block, CheckboxState, Inline, LinkForm, ListItem, ListKind, MathDelimiter,
    OrgDoc, Span, TableCell, TableRow,
};
use rescribe_core::{
    ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue,
    Properties, Severity, WarningKind,
};
use rescribe_std::{node, prop};

const NO_SPAN: Span = Span::NONE;

/// Emit a document as Org-mode.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document as Org-mode with custom options.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut writer = Writer::default();
    let in_body = metadata_in_body(&doc.content.children);
    let mut blocks = writer.metadata(&doc.metadata, &in_body);
    blocks.extend(writer.blocks(&doc.content.children));
    blocks.append(&mut writer.footnotes);
    let (output, diagnostics) = OrgDoc { blocks }.emit_with_diagnostics();
    for diagnostic in diagnostics {
        writer.warn(
            Severity::Minor,
            WarningKind::Simplified(diagnostic.code.to_string()),
            diagnostic.message,
        );
    }
    Ok(ConversionResult::with_warnings(output, writer.warnings))
}

#[derive(Default)]
struct Writer {
    warnings: Vec<FidelityWarning>,
    /// Definitions Org only allows at the margin, for the end of the document.
    footnotes: Vec<Block>,
    /// Closing-line keys of the open containers: Org has no way to nest a
    /// container in one that closes the same way.
    open: Vec<String>,
    /// Inside a list item or footnote definition.
    indented: usize,
    /// Indentation that a list has here unless it says otherwise.
    list_indent: usize,
    /// Metadata that is no longer what a raw block in the body says.
    changed: Vec<String>,
}

fn text(s: impl Into<String>) -> Inline {
    Inline::Text {
        text: s.into(),
        span: NO_SPAN,
    }
}

fn paragraph(inlines: Vec<Inline>) -> Block {
    Block::Paragraph {
        inlines,
        span: NO_SPAN,
    }
}

fn str_prop(node: &Node, key: &str) -> Option<String> {
    node.props.get_str(key).map(str::to_string)
}

fn content(node: &Node) -> &str {
    node.props.get_str(prop::CONTENT).unwrap_or("")
}

/// Properties under `prefix` as pairs, one per line of their value, in a stable
/// order.
fn prefixed(props: &Properties, prefix: &str) -> Vec<(String, String)> {
    let mut pairs: Vec<(&str, &str)> = props
        .iter()
        .filter_map(|(key, _)| Some((key.strip_prefix(prefix)?, props.get_str(key)?)))
        .collect();
    pairs.sort_unstable();
    pairs
        .into_iter()
        .flat_map(|(key, value)| value.split('\n').map(move |v| (key.into(), v.into())))
        .collect()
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
            | node::HIDDEN
            | node::QUOTED
            | node::CITE
            | "math_inline"
            | "math_display"
    )
}

/// Labels are `[-_\w]+`.
fn label(node: &Node) -> String {
    let label = node.props.get_str(prop::LABEL).unwrap_or("");
    label
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

fn checkbox(node: &Node) -> Option<CheckboxState> {
    match (
        node.props.get_str("checkbox"),
        node.props.get_bool(prop::CHECKED),
    ) {
        (Some("partial"), _) => Some(CheckboxState::Partial),
        (_, Some(true)) | (Some("checked"), None) => Some(CheckboxState::Checked),
        (_, Some(false)) | (Some("unchecked"), None) => Some(CheckboxState::Unchecked),
        _ => None,
    }
}

fn code_content(node: &Node) -> String {
    let content = content(node);
    content.strip_suffix('\n').unwrap_or(content).to_string()
}

impl Writer {
    fn warn(&mut self, severity: Severity, kind: WarningKind, message: impl Into<String>) {
        self.warnings
            .push(FidelityWarning::new(severity, kind, message));
    }

    fn unsupported(&mut self, node: &Node, message: &str) {
        let kind = node.kind.as_str().to_string();
        let message = format!("{kind}: {message}");
        self.warn(Severity::Minor, WarningKind::UnsupportedNode(kind), message);
    }

    fn check_props(&mut self, node: &Node) {
        let aligns = node.props.get_str("org:block").is_some()
            || matches!(node.kind.as_str(), node::TABLE_CELL | node::TABLE_HEADER);
        let mut lost: Vec<&String> = node
            .props
            .iter()
            .map(|(key, _)| key)
            .filter(|key| {
                key.starts_with("style:") && !(aligns && *key == prop::STYLE_ALIGN)
                    || key.starts_with("layout:")
                    || matches!(key.as_str(), prop::CLASSES | prop::COLSPAN | prop::ROWSPAN)
                    || matches!(key.as_str(), prop::TITLE | prop::ALT)
                        && node.props.get_str(key).is_some_and(|v| !v.is_empty())
            })
            .collect();
        lost.sort_unstable();
        for key in lost {
            self.warn(
                Severity::Minor,
                WarningKind::UnsupportedProperty(key.clone()),
                format!("Org has no equivalent of `{key}` on {}", node.kind),
            );
        }
    }

    /// The lines at the top, which leave out what `in_body` says further down.
    fn metadata(&mut self, metadata: &Properties, in_body: &[(String, Vec<String>)]) -> Vec<Block> {
        let mut entries: Vec<(&str, Vec<String>)> = Vec::new();
        for (key, value) in metadata.iter().filter(|(key, _)| *key != "org:keywords") {
            match scalar(value) {
                Some(value) => {
                    entries.push((key, value.split('\n').map(str::to_string).collect()));
                }
                None => self.warn(
                    Severity::Major,
                    WarningKind::UnsupportedProperty(key.clone()),
                    format!("metadata `{key}` has no Org keyword form"),
                ),
            }
        }
        entries.sort_unstable();
        for (key, below) in in_body {
            match entries.iter_mut().find(|(k, _)| k == key) {
                Some((_, lines)) if lines.ends_with(below) => {
                    lines.truncate(lines.len() - below.len());
                }
                _ => self.changed.push(key.clone()),
            }
        }

        let mut blocks = Vec::new();
        let properties: Vec<(String, String)> = entries
            .iter()
            .filter_map(|(key, lines)| Some((key.strip_prefix("org:prop:")?, lines)))
            .flat_map(|(key, lines)| lines.iter().map(|line| (key.to_string(), line.clone())))
            .collect();
        if !properties.is_empty() {
            blocks.push(Block::PropertyDrawer {
                properties,
                span: NO_SPAN,
            });
        }
        entries.retain(|(key, _)| !key.starts_with("org:prop:"));
        let mut keyword = |key: &str, value: String| {
            blocks.push(Block::Keyword {
                key: key.to_string(),
                value,
                span: NO_SPAN,
            });
        };
        let order = metadata.get_str("org:keywords").unwrap_or("");
        for key in order.split(' ').filter(|key| !key.is_empty()) {
            let name = key.to_lowercase();
            if let Some((_, lines)) = entries.iter_mut().find(|(k, _)| **k == name)
                && !lines.is_empty()
            {
                keyword(key, lines.remove(0));
            }
        }
        for (key, lines) in entries {
            let key = key.replace(char::is_whitespace, "_").to_uppercase();
            lines.into_iter().for_each(|line| keyword(&key, line));
        }
        blocks
    }

    /// Runs of inline nodes among blocks become paragraphs.
    fn blocks(&mut self, nodes: &[Node]) -> Vec<Block> {
        let mut blocks = Vec::new();
        let mut rest = nodes;
        while let Some(first) = rest.first() {
            let run = rest
                .iter()
                .take_while(|n| is_inline(n.kind.as_str()))
                .count();
            if run > 0 {
                blocks.push(paragraph(self.inlines(&rest[..run])));
                rest = &rest[run..];
            } else {
                self.block(first, &mut blocks);
                rest = &rest[1..];
            }
        }
        blocks
    }

    /// Convert the contents of a container closed by `key`, or `None` if one is
    /// open already.
    fn container(&mut self, node: &Node, key: String) -> Option<Vec<Block>> {
        if self.open.contains(&key) {
            self.warn(
                Severity::Minor,
                WarningKind::Simplified(node.kind.as_str().to_string()),
                format!("Org cannot nest a container ending in `{key}` in another; flattened"),
            );
            return None;
        }
        self.open.push(key);
        let outer = std::mem::take(&mut self.list_indent);
        let children = self.blocks(&node.children);
        self.list_indent = outer;
        self.open.pop();
        Some(children)
    }

    fn indented_blocks(&mut self, node: &Node) -> Vec<Block> {
        self.indented_run(&node.children, 0)
    }

    /// The contents of a footnote definition or, with a `list_indent`, of a list
    /// item.
    fn indented_run(&mut self, nodes: &[Node], list_indent: usize) -> Vec<Block> {
        self.indented += 1;
        let outer = std::mem::replace(&mut self.list_indent, list_indent);
        let mut children = self.blocks(nodes);
        self.list_indent = outer;
        self.indented -= 1;
        separate_lists(&mut children);
        children
    }

    fn block(&mut self, node: &Node, out: &mut Vec<Block>) {
        self.check_props(node);
        let start = out.len();
        match node.kind.as_str() {
            node::PARAGRAPH => out.push(paragraph(self.inlines(&node.children))),
            node::HEADING => self.heading(node, out),
            node::CODE_BLOCK => out.push(code_block(node)),
            node::RAW_BLOCK => self.raw_block(node, out),
            node::HORIZONTAL_RULE => out.push(Block::HorizontalRule { span: NO_SPAN }),
            node::BLOCKQUOTE => self.greater_block(node, "QUOTE", out),
            node::DIV => self.div(node, out),
            node::LIST => out.push(self.list(node)),
            node::DEFINITION_LIST => out.push(self.definition_list(node)),
            node::TABLE => out.push(self.table(node)),
            node::FIGURE => return self.figure(node, out),
            node::FOOTNOTE_DEF => {
                let definition = Block::FootnoteDef {
                    label: label(node),
                    children: self.indented_blocks(node),
                    span: NO_SPAN,
                };
                if self.indented > 0 {
                    self.footnotes.push(definition);
                } else {
                    out.push(definition);
                }
            }
            node::DOCUMENT
            | node::LIST_ITEM
            | node::DEFINITION_TERM
            | node::DEFINITION_DESC
            | node::CAPTION => out.extend(self.blocks(&node.children)),
            _ => {
                self.unsupported(node, "no Org equivalent; only its contents are written");
                out.extend(self.blocks(&node.children));
            }
        }
        self.affiliate(node, Vec::new(), start, out);
    }

    /// Attach captions and the affiliated keywords kept in `node`'s properties
    /// to the first block written since `start`.
    fn affiliate(
        &mut self,
        node: &Node,
        mut keywords: Vec<AffiliatedKeyword>,
        start: usize,
        out: &mut Vec<Block>,
    ) {
        let name = str_prop(node, "org:name").map(|value| ("NAME".to_string(), value));
        let others = prefixed(&node.props, "org:affiliated:");
        for (key, value) in name.into_iter().chain(others) {
            let (key, option) = match key.strip_suffix(']').and_then(|k| k.split_once('[')) {
                Some((key, option)) => (key.to_string(), Some(option.to_string())),
                None => (key, None),
            };
            keywords.push(AffiliatedKeyword::Keyword {
                key,
                option,
                value,
                span: NO_SPAN,
            });
        }
        if keywords.is_empty() {
            return;
        }
        if start >= out.len() {
            out.push(paragraph(Vec::new()));
        }
        let block = std::mem::replace(&mut out[start], Block::HorizontalRule { span: NO_SPAN });
        out[start] = match block {
            // One element has one group of affiliated keywords.
            Block::Affiliated {
                keywords: inner,
                block,
                ..
            } => {
                keywords.extend(inner);
                Block::Affiliated {
                    keywords,
                    block,
                    span: NO_SPAN,
                }
            }
            block => Block::Affiliated {
                keywords,
                block: Box::new(block),
                span: NO_SPAN,
            },
        };
    }

    fn figure(&mut self, node: &Node, out: &mut Vec<Block>) {
        let start = out.len();
        let is_caption = |n: &&Node| n.kind.as_str() == node::CAPTION;
        let mut captions = Vec::new();
        for caption in node.children.iter().filter(is_caption) {
            captions.push(AffiliatedKeyword::Caption {
                short: str_prop(caption, "org:short"),
                inlines: self.inlines(&caption.children),
                span: NO_SPAN,
            });
        }
        let body: Vec<Node> = node
            .children
            .iter()
            .filter(|n| !is_caption(n))
            .cloned()
            .collect();
        out.extend(self.blocks(&body));
        if out.len() == start && !captions.is_empty() {
            self.unsupported(
                node,
                "a caption needs something to caption; written as text",
            );
            for caption in captions {
                if let AffiliatedKeyword::Caption { inlines, .. } = caption {
                    out.push(paragraph(inlines));
                }
            }
            return;
        }
        if out.len() > start + 1 {
            self.unsupported(node, "Org captions one element; the rest follows it");
        }
        self.affiliate(node, captions, start, out);
    }

    fn heading(&mut self, node: &Node, out: &mut Vec<Block>) {
        let inlines = self.inlines(&node.children);
        if self.indented > 0 || !self.open.is_empty() {
            self.unsupported(
                node,
                "Org has no headings inside other elements; written in bold",
            );
            return out.push(paragraph(vec![Inline::Bold(inlines, NO_SPAN)]));
        }
        let todo = str_prop(node, "org:todo");
        let tags: Vec<String> = node
            .props
            .get_str("org:tags")
            .map(|tags| tags.split(':').map(str::to_string).collect())
            .unwrap_or_default();
        out.push(Block::Heading {
            level: node.props.get_int(prop::LEVEL).unwrap_or(1).max(1) as usize,
            todo,
            priority: str_prop(node, "org:priority"),
            commented: node.props.get_bool("org:commented").unwrap_or(false),
            tags,
            inlines,
            span: NO_SPAN,
        });
        let entries: Vec<(String, String)> = ["SCHEDULED", "DEADLINE", "CLOSED"]
            .into_iter()
            .filter_map(|keyword| {
                let value = str_prop(node, &format!("org:{}", keyword.to_lowercase()))?;
                Some((keyword.to_string(), value))
            })
            .collect();
        if !entries.is_empty() {
            out.push(Block::Planning {
                entries,
                span: NO_SPAN,
            });
        }
        let properties = prefixed(&node.props, "org:prop:");
        if !properties.is_empty() {
            out.push(Block::PropertyDrawer {
                properties,
                span: NO_SPAN,
            });
        }
    }

    fn raw_block(&mut self, node: &Node, out: &mut Vec<Block>) {
        let content = content(node);
        match node.props.get_str(prop::FORMAT).unwrap_or("") {
            "org" if node.props.get_bool("org:metadata") == Some(true) => {
                let blocks = parse_str(content).0.blocks;
                out.extend(blocks.into_iter().filter(|block| {
                    let mut entries = metadata_entries(block);
                    !entries.any(|(key, _)| self.changed.contains(&key))
                }));
            }
            "org" => out.extend(parse_str(content).0.blocks),
            "" => {
                self.unsupported(node, "no format given; written as an example block");
                out.push(Block::Example {
                    parameters: None,
                    content: code_content(node),
                    span: NO_SPAN,
                });
            }
            "latex" if node.props.get_bool("org:environment") == Some(true) => {
                out.push(Block::LatexEnvironment {
                    source: content.to_string(),
                    span: NO_SPAN,
                });
            }
            format => out.push(Block::RawBlock {
                format: format.to_string(),
                parameters: str_prop(node, "org:parameters"),
                content: code_content(node),
                span: NO_SPAN,
            }),
        }
    }

    fn greater_block(&mut self, node: &Node, name: &str, out: &mut Vec<Block>) {
        let key = format!("#+end_{}", name.to_lowercase());
        match self.container(node, key) {
            Some(children) => out.push(Block::GreaterBlock {
                name: name.to_string(),
                parameters: str_prop(node, "org:parameters"),
                children,
                span: NO_SPAN,
            }),
            None => out.extend(self.blocks(&node.children)),
        }
    }

    fn div(&mut self, node: &Node, out: &mut Vec<Block>) {
        if let Some(name) = str_prop(node, "org:drawer") {
            match self.container(node, ":end:".to_string()) {
                Some(children) => out.push(Block::Drawer {
                    name,
                    children,
                    span: NO_SPAN,
                }),
                None => out.extend(self.blocks(&node.children)),
            }
        } else if let Some(arguments) = str_prop(node, "org:dynamic-block") {
            match self.container(node, "#+end:".to_string()) {
                Some(children) => out.push(Block::DynamicBlock {
                    arguments,
                    children,
                    span: NO_SPAN,
                }),
                None => out.extend(self.blocks(&node.children)),
            }
        } else if let Some(name) = str_prop(node, "org:block") {
            if name.eq_ignore_ascii_case("verse") {
                out.push(self.verse(node));
            } else {
                self.greater_block(node, &name, out);
            }
        } else {
            out.extend(self.blocks(&node.children));
        }
    }

    fn verse(&mut self, node: &Node) -> Block {
        let mut inlines = Vec::new();
        for (index, paragraph) in node.children.iter().enumerate() {
            if index > 0 {
                inlines.extend([(); 2].map(|()| Inline::SoftBreak { span: NO_SPAN }));
            }
            let explicit: Vec<bool> = paragraph
                .children
                .iter()
                .filter(|n| n.kind.as_str() == node::LINE_BREAK)
                .map(|n| n.props.contains("org:source"))
                .collect();
            let mut explicit = explicit.into_iter();
            for inline in self.inlines(&paragraph.children) {
                inlines.push(match inline {
                    Inline::LineBreak { .. } if explicit.next() != Some(true) => {
                        Inline::SoftBreak { span: NO_SPAN }
                    }
                    other => other,
                });
            }
        }
        Block::Verse {
            parameters: str_prop(node, "org:parameters"),
            inlines,
            span: NO_SPAN,
        }
    }

    fn list(&mut self, node: &Node) -> Block {
        let ordered = node.props.get_bool(prop::ORDERED).unwrap_or(false);
        let bullet = node.props.get_str("org:bullet");
        let start = node.props.get_int(prop::START).filter(|n| *n >= 0);
        let mut items = Vec::new();
        for (index, child) in node.children.iter().enumerate() {
            let number = start.unwrap_or(1) + index as i64;
            let first_counter = start.filter(|n| index == 0 && *n != 1);
            let is_item = child.kind.as_str() == node::LIST_ITEM;
            let bullet = match (ordered, child.props.get_str("org:bullet"), bullet) {
                (true, Some(own), _) if is_number_bullet(own) => own.to_string(),
                (true, _, Some(")")) => format!("{number})"),
                (true, _, _) => format!("{number}."),
                (false, own, shared) => plain_bullet(own.or(shared)),
            };
            let contents = if is_item {
                self.check_props(child);
                &child.children[..]
            } else {
                std::slice::from_ref(child)
            };
            let children = self.indented_run(contents, bullet.len() + 1);
            items.push(ListItem {
                bullet,
                counter: str_prop(child, "org:counter")
                    .or_else(|| first_counter.map(|n| n.to_string())),
                checkbox: checkbox(child),
                tag: child
                    .props
                    .get_str("org:tag")
                    .map(|tag| parse_inlines(tag, Objects::Standard)),
                children,
                span: NO_SPAN,
            });
        }
        Block::List {
            kind: if ordered {
                ListKind::Ordered
            } else {
                ListKind::Unordered
            },
            indent: self.indent_of(node, &items),
            items,
            span: NO_SPAN,
        }
    }

    fn indent_of(&self, list: &Node, items: &[ListItem]) -> usize {
        let least = usize::from(items.iter().any(|item| item.bullet == "*"));
        let given = list.props.get_int("org:indent");
        given
            .and_then(|indent| usize::try_from(indent).ok())
            .unwrap_or(self.list_indent)
            .max(least)
    }

    fn definition_list(&mut self, list: &Node) -> Block {
        let shared = list.props.get_str("org:bullet");
        let mut items: Vec<ListItem> = Vec::new();
        for node in &list.children {
            if node.kind.as_str() == node::DEFINITION_TERM {
                items.push(ListItem {
                    bullet: plain_bullet(node.props.get_str("org:bullet").or(shared)),
                    counter: str_prop(node, "org:counter"),
                    checkbox: checkbox(node),
                    tag: Some(self.inlines(&node.children)).filter(|tag| !tag.is_empty()),
                    children: Vec::new(),
                    span: NO_SPAN,
                });
                continue;
            }
            let children = self.indented_run(&node.children, 2);
            match items.last_mut() {
                Some(item) => item.children.extend(children),
                None => items.push(ListItem {
                    bullet: plain_bullet(shared),
                    counter: None,
                    checkbox: None,
                    tag: None,
                    children,
                    span: NO_SPAN,
                }),
            }
        }
        Block::List {
            kind: ListKind::Descriptive,
            indent: self.indent_of(list, &items),
            items,
            span: NO_SPAN,
        }
    }

    fn table(&mut self, node: &Node) -> Block {
        let mut rows = Vec::new();
        let mut header = 0;
        self.table_rows(&node.children, false, &mut rows, &mut header);
        let rules: Vec<usize> = match node.props.get_str("org:rules") {
            Some(rules) => rules
                .split(' ')
                .filter_map(|rule| rule.parse().ok())
                .collect(),
            None if header > 0 => vec![header],
            None => Vec::new(),
        };
        let cells = |cookies: Vec<String>| TableRow::Cells {
            cells: cookies
                .into_iter()
                .map(|cookie| TableCell {
                    inlines: if cookie.is_empty() {
                        Vec::new()
                    } else {
                        vec![text(cookie)]
                    },
                    span: NO_SPAN,
                })
                .collect(),
            span: NO_SPAN,
        };
        if let Some(cookies) = node.props.get_str("org:cookies") {
            for line in cookies.split('\n') {
                let mut parts = line.split('|').map(str::to_string);
                let at = parts.next().and_then(|at| at.parse().ok()).unwrap_or(0);
                rows.insert(rows.len().min(at), cells(parts.collect()));
            }
        } else if let Some(cookies) = alignment_cookies(node) {
            // Directly above the body, so that the header is still the rows
            // above the first rule.
            rows.insert(header, cells(cookies));
        }
        let mut with_rules = Vec::with_capacity(rows.len() + rules.len());
        let mut rules = rules.into_iter().peekable();
        let rule = || TableRow::Rule {
            text: None,
            span: NO_SPAN,
        };
        for (index, row) in rows.into_iter().enumerate() {
            while rules.next_if(|at| *at <= index).is_some() {
                with_rules.push(rule());
            }
            with_rules.push(row);
        }
        with_rules.extend(rules.map(|_| rule()));
        Block::Table {
            rows: with_rules,
            formulas: node
                .props
                .get_str("org:tblfm")
                .map(|formulas| formulas.split('\n').map(str::to_string).collect())
                .unwrap_or_default(),
            span: NO_SPAN,
        }
    }

    /// `header` counts the header rows at the top.
    fn table_rows(
        &mut self,
        nodes: &[Node],
        in_head: bool,
        rows: &mut Vec<TableRow>,
        header: &mut usize,
    ) {
        for node in nodes {
            match node.kind.as_str() {
                node::TABLE_HEAD => self.table_rows(&node.children, true, rows, header),
                node::TABLE_BODY | node::TABLE_FOOT => {
                    self.table_rows(&node.children, false, rows, header);
                }
                node::TABLE_ROW => {
                    let is_header = in_head
                        || !node.children.is_empty()
                            && node
                                .children
                                .iter()
                                .all(|cell| cell.kind.as_str() == node::TABLE_HEADER);
                    if is_header && *header == rows.len() {
                        *header += 1;
                    }
                    let mut cells = Vec::new();
                    for cell in &node.children {
                        self.check_props(cell);
                        cells.push(TableCell {
                            inlines: self.inlines(&cell.children),
                            span: NO_SPAN,
                        });
                    }
                    // Org would not take a row of cookies for content.
                    if cookie_row(&cells).is_some() {
                        for cell in &mut cells {
                            escape_cookie(&mut cell.inlines);
                        }
                    }
                    rows.push(TableRow::Cells {
                        cells,
                        span: NO_SPAN,
                    });
                }
                _ => self.unsupported(node, "not a table row; dropped"),
            }
        }
    }

    fn inlines(&mut self, nodes: &[Node]) -> Vec<Inline> {
        let mut out = Vec::new();
        for (index, node) in nodes.iter().enumerate() {
            if index > 0 && node.kind.as_str() == node::PARAGRAPH {
                out.push(Inline::LineBreak { span: NO_SPAN });
            }
            self.inline(node, &mut out);
        }
        out
    }

    fn inline(&mut self, node: &Node, out: &mut Vec<Inline>) {
        self.check_props(node);
        if node.kind.as_str() != node::LINE_BREAK
            && let Some(source) = node.props.get_str("org:source")
        {
            return out.extend(parse_inlines(source, Objects::Standard));
        }
        match node.kind.as_str() {
            node::TEXT => out.push(text(content(node))),
            node::STRONG => self.markup(node, Inline::Bold, out),
            node::EMPHASIS => self.markup(node, Inline::Italic, out),
            node::UNDERLINE => self.markup(node, Inline::Underline, out),
            node::STRIKEOUT => self.markup(node, Inline::Strikethrough, out),
            node::SUBSCRIPT => out.push(Inline::Subscript {
                children: self.inlines(&node.children),
                braced: node.props.get_bool("org:braced").unwrap_or(true),
                span: NO_SPAN,
            }),
            node::SUPERSCRIPT => out.push(Inline::Superscript {
                children: self.inlines(&node.children),
                braced: node.props.get_bool("org:braced").unwrap_or(true),
                span: NO_SPAN,
            }),
            node::CODE => self.code(node, out),
            node::LINK => self.link(node, out),
            node::IMAGE => out.push(Inline::Link {
                url: image_url(node),
                form: LinkForm::Bracket,
                children: Vec::new(),
                span: NO_SPAN,
            }),
            node::LINE_BREAK => out.push(Inline::LineBreak { span: NO_SPAN }),
            node::SOFT_BREAK => out.push(Inline::SoftBreak { span: NO_SPAN }),
            node::FOOTNOTE_REF => out.push(Inline::FootnoteRef {
                label: label(node),
                span: NO_SPAN,
            }),
            node::FOOTNOTE_DEF => self.inline_footnote(node, out),
            node::SPAN => self.span(node, out),
            node::RAW_INLINE => self.raw_inline(node, out),
            node::QUOTED => {
                let single = node.props.get_str(prop::QUOTE_TYPE) == Some("single");
                let quote = if single { "'" } else { "\"" };
                out.push(text(quote));
                out.extend(self.inlines(&node.children));
                out.push(text(quote));
            }
            "math_inline" | "math_display" => out.push(math(node)),
            node::PARAGRAPH => out.extend(self.inlines(&node.children)),
            _ => {
                self.unsupported(
                    node,
                    "no inline equivalent in Org; only its text is written",
                );
                if node.children.is_empty() {
                    out.push(text(content(node)));
                }
                out.extend(self.inlines(&node.children));
            }
        }
    }

    fn markup(
        &mut self,
        node: &Node,
        build: fn(Vec<Inline>, crate::Span) -> Inline,
        out: &mut Vec<Inline>,
    ) {
        let mut children = self.inlines(&node.children);
        // Blanks cannot be next to a marker, so they move out of the markup.
        let mut before = String::new();
        let mut after = String::new();
        if let Some(Inline::Text { text, .. }) = children.first_mut() {
            let trimmed = text.trim_start().len();
            before = text.drain(..text.len() - trimmed).collect();
        }
        if let Some(Inline::Text { text, .. }) = children.last_mut() {
            after = text.split_off(text.trim_end().len());
        }
        children.retain(|i| !matches!(i, Inline::Text { text, .. } if text.is_empty()));
        if !before.is_empty() {
            out.push(text(before));
        }
        if !children.is_empty() {
            out.push(build(children, NO_SPAN));
        }
        if !after.is_empty() {
            out.push(text(after));
        }
    }

    fn code(&mut self, node: &Node, out: &mut Vec<Inline>) {
        let content = content(node).to_string();
        if let Some(language) = str_prop(node, prop::LANGUAGE) {
            return out.push(Inline::SourceInline {
                language,
                header_args: str_prop(node, "org:header-args"),
                source: content,
                span: NO_SPAN,
            });
        }
        if content.is_empty() || content.trim() != content {
            self.unsupported(node, "Org code cannot be empty or have outer blanks");
            if content.trim().is_empty() {
                return out.push(text(content));
            }
        }
        out.push(Inline::Code {
            verbatim: node.props.get_str("org:marker") != Some("~"),
            content: content.trim().to_string(),
            span: NO_SPAN,
        });
    }

    fn link(&mut self, node: &Node, out: &mut Vec<Inline>) {
        if node.props.get_str("org:link-form") == Some("radio") {
            // Org makes the link from the text.
            return out.extend(self.inlines(&node.children));
        }
        let url = str_prop(node, prop::URL).unwrap_or_default();
        if url.is_empty() {
            self.unsupported(node, "no target; only its text is written");
            return out.extend(self.inlines(&node.children));
        }
        let shows_url = match &node.children[..] {
            [] => true,
            [only] => only.kind.as_str() == node::TEXT && content(only) == url,
            _ => false,
        };
        let children = match &node.children[..] {
            _ if shows_url => Vec::new(),
            [only] if only.kind.as_str() == node::IMAGE => vec![text(image_url(only))],
            children => self.inlines(children),
        };
        let form = match node.props.get_str("org:link-form") {
            Some("plain") if shows_url => LinkForm::Plain,
            Some("angle") if shows_url => LinkForm::Angle,
            _ => LinkForm::Bracket,
        };
        out.push(Inline::Link {
            url,
            form,
            children,
            span: NO_SPAN,
        });
    }

    fn inline_footnote(&mut self, node: &Node, out: &mut Vec<Inline>) {
        let label = label(node);
        let is_one_run = match &node.children[..] {
            [only] if only.kind.as_str() == node::PARAGRAPH => true,
            children => children.iter().all(|n| is_inline(n.kind.as_str())),
        };
        if is_one_run || label.is_empty() {
            return out.push(Inline::FootnoteDefinition {
                label,
                children: self.inlines(&node.children),
                span: NO_SPAN,
            });
        }
        let children = self.indented_blocks(node);
        self.footnotes.push(Block::FootnoteDef {
            label: label.clone(),
            children,
            span: NO_SPAN,
        });
        out.push(Inline::FootnoteRef {
            label,
            span: NO_SPAN,
        });
    }

    fn span(&mut self, node: &Node, out: &mut Vec<Inline>) {
        if let Some(active) = node.props.get_bool("org:timestamp-active") {
            return out.push(Inline::Timestamp {
                active,
                value: content(node).to_string(),
                end: str_prop(node, "org:timestamp-end"),
                span: NO_SPAN,
            });
        }
        if let Some(value) = str_prop(node, prop::ID) {
            if value.is_empty() || value.trim() != value || value.contains(['<', '>', '\n']) {
                self.unsupported(node, "this id cannot be an Org target");
            } else if node.props.get_bool("org:radio-target") == Some(true) {
                let children = match &node.children[..] {
                    [] => vec![text(value)],
                    children => self.inlines(children),
                };
                return out.push(Inline::RadioTarget {
                    children,
                    span: NO_SPAN,
                });
            } else {
                out.push(Inline::Target {
                    value,
                    span: NO_SPAN,
                });
            }
        }
        out.extend(self.inlines(&node.children));
    }

    fn raw_inline(&mut self, node: &Node, out: &mut Vec<Inline>) {
        let content = content(node);
        let backend = node.props.get_str(prop::FORMAT).unwrap_or("");
        if backend == "org" {
            return out.extend(parse_inlines(content, Objects::Standard));
        }
        if backend == "latex" {
            let parsed = parse_inlines(content, Objects::Standard);
            if matches!(&parsed[..], [Inline::LatexMacro { .. }]) {
                return out.extend(parsed);
            }
        }
        let backend_ok = !backend.is_empty()
            && backend
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-');
        if !backend_ok || content.contains("@@") {
            self.unsupported(node, "cannot be an export snippet; written as text");
            return out.push(text(content));
        }
        out.push(Inline::ExportSnippet {
            backend: backend.to_string(),
            value: content.to_string(),
            span: NO_SPAN,
        });
    }
}

/// Cookies for a table whose cells say how they are aligned. The first cell
/// that does decides for its column.
fn alignment_cookies(table: &Node) -> Option<Vec<String>> {
    fn collect(nodes: &[Node], columns: &mut Vec<String>) {
        for node in nodes {
            if node.kind.as_str() != node::TABLE_ROW {
                collect(&node.children, columns);
                continue;
            }
            for (column, cell) in node.children.iter().enumerate() {
                columns.resize(columns.len().max(column + 1), String::new());
                let align = cell.props.get_str(prop::STYLE_ALIGN);
                if columns[column].is_empty()
                    && let Some(cookie) = align.and_then(cookie_for)
                {
                    columns[column] = cookie.to_string();
                }
            }
        }
    }
    let mut columns = Vec::new();
    collect(&table.children, &mut columns);
    columns
        .iter()
        .any(|cookie| !cookie.is_empty())
        .then_some(columns)
}

fn cookie_for(align: &str) -> Option<&'static str> {
    match align {
        "left" => Some("<l>"),
        "center" => Some("<c>"),
        "right" => Some("<r>"),
        _ => None,
    }
}

fn scalar(value: &PropValue) -> Option<String> {
    match value {
        PropValue::String(s) => Some(s.clone()),
        PropValue::Int(i) => Some(i.to_string()),
        PropValue::Float(f) => Some(f.to_string()),
        PropValue::Bool(b) => Some(b.to_string()),
        PropValue::List(items) => {
            let items: Option<Vec<String>> = items.iter().map(scalar).collect();
            Some(items?.join(", "))
        }
        _ => None,
    }
}

fn code_block(node: &Node) -> Block {
    let content = code_content(node);
    let language = str_prop(node, prop::LANGUAGE).filter(|language| !language.is_empty());
    match node.props.get_str("org:block") {
        Some("fixed-width") if language.is_none() => Block::FixedWidth {
            content,
            span: NO_SPAN,
        },
        Some("src") | Some("fixed-width") => Block::CodeBlock {
            language,
            header_args: str_prop(node, "org:header-args"),
            content,
            span: NO_SPAN,
        },
        _ if language.is_some() => Block::CodeBlock {
            language: language.map(|l| l.replace(char::is_whitespace, "-")),
            header_args: str_prop(node, "org:header-args"),
            content,
            span: NO_SPAN,
        },
        _ => Block::Example {
            parameters: str_prop(node, "org:parameters"),
            content,
            span: NO_SPAN,
        },
    }
}

/// Org needs a relative path to look like one.
fn image_url(node: &Node) -> String {
    let url = node.props.get_str(prop::URL).unwrap_or("");
    if url.contains(':') || url.starts_with(['/', '.', '#']) {
        url.to_string()
    } else {
        format!("file:{url}")
    }
}

fn math(node: &Node) -> Inline {
    let source = node.props.get_str("math:source").unwrap_or("").trim();
    let display = node.kind.as_str() == "math_display";
    let fits_dollars = !source.is_empty()
        && !source.contains('$')
        && !source.starts_with(['.', ',', ';'])
        && !source.ends_with(['.', ',']);
    let delimiter = match node.props.get_str("org:delimiter") {
        Some("$$") if display => MathDelimiter::DoubleDollar,
        _ if display => MathDelimiter::Bracket,
        Some("\\(") => MathDelimiter::Paren,
        _ if fits_dollars && source.len() > 1 => MathDelimiter::Dollar,
        _ => MathDelimiter::Paren,
    };
    Inline::MathInline {
        source: source.to_string(),
        delimiter,
        span: NO_SPAN,
    }
}

/// Metadata that a `#+KEY:` line or property drawer in the document gives.
fn metadata_entries(block: &Block) -> impl Iterator<Item = (String, String)> {
    let entries = match block {
        Block::Keyword { key, value, .. } => vec![(key.to_lowercase(), value.clone())],
        Block::PropertyDrawer { properties, .. } => properties
            .iter()
            .map(|(key, value)| (format!("org:prop:{key}"), value.clone()))
            .collect(),
        _ => Vec::new(),
    };
    entries.into_iter()
}

/// The metadata in raw blocks that the reader marked, as lines by key.
fn metadata_in_body(nodes: &[Node]) -> Vec<(String, Vec<String>)> {
    let mut found: Vec<(String, Vec<String>)> = Vec::new();
    for node in nodes {
        if node.props.get_bool("org:metadata") != Some(true) {
            continue;
        }
        for (key, value) in parse_str(content(node))
            .0
            .blocks
            .iter()
            .flat_map(metadata_entries)
        {
            match found.iter_mut().find(|(k, _)| *k == key) {
                Some((_, lines)) => lines.push(value),
                None => found.push((key, vec![value])),
            }
        }
    }
    found
}

fn is_number_bullet(bullet: &str) -> bool {
    let digits = bullet.strip_suffix(['.', ')']).unwrap_or("");
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn plain_bullet(bullet: Option<&str>) -> String {
    bullet
        .filter(|bullet| matches!(*bullet, "+" | "*"))
        .unwrap_or("-")
        .to_string()
}

/// In a list item or footnote definition a list ends only at a line further
/// out, so of adjacent lists each must be further in than the next.
fn separate_lists(blocks: &mut [Block]) {
    let mut least = 0;
    let mut next_is_list = false;
    for block in blocks.iter_mut().rev() {
        let is_affiliated = matches!(block, Block::Affiliated { .. });
        let inner = match block {
            Block::Affiliated { block, .. } => &mut **block,
            block => block,
        };
        if let Block::List { indent, .. } = inner {
            if next_is_list {
                least += 1;
            }
            *indent = (*indent).max(least);
            least = *indent;
            next_is_list = !is_affiliated;
        } else {
            next_is_list = false;
        }
    }
}

/// Make a table cookie such as `<l>` text.
fn escape_cookie(inlines: &mut Vec<Inline>) {
    if let Some(Inline::Text { text, .. }) = inlines.first_mut()
        && text.starts_with('<')
    {
        text.remove(0);
        inlines.insert(
            0,
            Inline::Entity {
                name: "lt".to_string(),
                braces: true,
                span: NO_SPAN,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rescribe::builder::org;

    fn emit_str(doc: &Document) -> String {
        let result = emit(doc).unwrap();
        String::from_utf8(result.value).unwrap()
    }

    #[test]
    fn test_emit_paragraph() {
        let doc = org(|d| d.para(|i| i.text("Hello, world!")));
        let output = emit_str(&doc);
        assert!(output.contains("Hello, world!"));
    }

    #[test]
    fn test_emit_heading() {
        let doc = org(|d| d.heading(1, |i| i.text("Main Title")));
        let output = emit_str(&doc);
        assert!(output.contains("* Main Title"));
    }

    #[test]
    fn test_emit_heading_levels() {
        let doc = org(|d| {
            d.heading(1, |i| i.text("Level 1"))
                .heading(2, |i| i.text("Level 2"))
                .heading(3, |i| i.text("Level 3"))
        });
        let output = emit_str(&doc);
        assert!(output.contains("* Level 1"));
        assert!(output.contains("** Level 2"));
        assert!(output.contains("*** Level 3"));
    }

    #[test]
    fn test_emit_emphasis() {
        let doc = org(|d| d.para(|i| i.italic(|i| i.text("italic"))));
        let output = emit_str(&doc);
        assert!(output.contains("/italic/"));
    }

    #[test]
    fn test_emit_strong() {
        let doc = org(|d| d.para(|i| i.bold(|i| i.text("bold"))));
        let output = emit_str(&doc);
        assert!(output.contains("*bold*"));
    }

    #[test]
    fn test_emit_link() {
        let doc = org(|d| d.para(|i| i.link("https://example.com", |i| i.text("click"))));
        let output = emit_str(&doc);
        assert!(output.contains("[[https://example.com][click]]"));
    }

    #[test]
    fn test_emit_list() {
        let doc =
            org(|d| d.unordered_list(|l| l.item(|i| i.text("item 1")).item(|i| i.text("item 2"))));
        let output = emit_str(&doc);
        assert!(output.contains("- item 1"));
        assert!(output.contains("- item 2"));
    }

    #[test]
    fn test_emit_ordered_list() {
        let doc =
            org(|d| d.ordered_list(|l| l.item(|i| i.text("first")).item(|i| i.text("second"))));
        let output = emit_str(&doc);
        assert!(output.contains("1. first"));
        assert!(output.contains("2. second"));
    }

    #[test]
    fn test_emit_code_block() {
        let doc = org(|d| d.src_block("rust", "fn main() {}"));
        let output = emit_str(&doc);
        assert!(output.contains("#+BEGIN_SRC rust"));
        assert!(output.contains("fn main() {}"));
        assert!(output.contains("#+END_SRC"));
    }

    #[test]
    fn test_emit_blockquote() {
        let doc = org(|d| d.quote(|b| b.para(|i| i.text("A quote"))));
        let output = emit_str(&doc);
        assert!(output.contains("#+BEGIN_QUOTE"));
        assert!(output.contains("A quote"));
        assert!(output.contains("#+END_QUOTE"));
    }

    #[test]
    fn test_emit_image() {
        let doc = org(|d| d.para(|i| i.image("test.png")));
        let output = emit_str(&doc);
        assert!(output.contains("[[file:test.png]]"));
    }

    #[test]
    fn test_emit_inline_code() {
        let doc = org(|d| d.para(|i| i.verbatim("inline code")));
        let output = emit_str(&doc);
        assert!(output.contains("=inline code="));
    }

    /// The text of `nodes`, with other kinds of nodes marked.
    fn flatten(nodes: &[Node], out: &mut String) {
        for node in nodes {
            match node.kind.as_str() {
                node::TEXT => out.push_str(content(node)),
                node::SOFT_BREAK => out.push('\n'),
                kind => {
                    out.push_str(&format!("<{kind}:{}", content(node)));
                    flatten(&node.children, out);
                    out.push('>');
                }
            }
        }
    }

    /// Text that looks like markup, in every place that holds text, reads back
    /// as it was or comes with a warning.
    #[test]
    fn text_that_looks_like_markup_stays_text() {
        let samples = [
            "*",
            "**",
            "*a*",
            "/a/",
            "//",
            "_a_",
            "+a+",
            "=a=",
            "~a~",
            "{*}",
            "a_b",
            "a^{b}",
            "#",
            "# a",
            "-",
            "-----",
            "- a",
            "+",
            "+ a",
            "1. a",
            "1)",
            "|",
            "|a",
            "||",
            "* a",
            "]]",
            "]",
            "[[a]]",
            "[[a][b]]",
            "[fn:1]",
            "[fn:1] a",
            "[1/2]",
            "[cite:@a]",
            "<<a>>",
            "<2024-01-01>",
            "$a$",
            "$$a$$",
            "\\a",
            "\\",
            "\\\\",
            "\\(a\\)",
            "\\alpha",
            "@@a:b@@",
            "{{{a}}}",
            "src_a{b}",
            "call_a()",
            "http://a.b",
            "http://a.b.",
            ":a:",
            ": a",
            "a :: b",
            "[ ] a",
            "[@3] a",
            "#+a: b",
            "#+begin_quote",
            "#+end_quote",
            ":END:",
            "%%(a)",
            "TODO a",
            "COMMENT",
            "[#A] a",
            "a :b:",
            "CLOCK: => 1",
            "a|b",
            "<l>",
            "{",
            "}",
            " a",
            "a ",
        ];
        let shape = |kind: &'static str, text: &str| {
            let text = Node::new(node::TEXT).prop(prop::CONTENT, text);
            let paragraph = |nodes: Vec<Node>| Node::new(node::PARAGRAPH).children(nodes);
            let plain = |s: &str| Node::new(node::TEXT).prop(prop::CONTENT, s);
            match kind {
                "paragraph" => paragraph(vec![text]),
                "heading" => Node::new(node::HEADING).prop(prop::LEVEL, 1).child(text),
                "quote" => Node::new(node::BLOCKQUOTE).child(paragraph(vec![text])),
                "item" => Node::new(node::LIST)
                    .prop(prop::ORDERED, false)
                    .child(Node::new(node::LIST_ITEM).child(text)),
                "second line" => paragraph(vec![
                    plain("x"),
                    Node::new(node::SOFT_BREAK),
                    text,
                    plain("y"),
                ]),
                "cell" => Node::new(node::TABLE).child(
                    Node::new(node::TABLE_ROW)
                        .child(Node::new(node::TABLE_CELL).child(text))
                        .child(Node::new(node::TABLE_CELL).child(plain("z"))),
                ),
                "link" => paragraph(vec![
                    Node::new(node::LINK)
                        .prop(prop::URL, "http://e.x")
                        .child(text),
                ]),
                "code cell" => Node::new(node::TABLE).child(
                    Node::new(node::TABLE_ROW).child(
                        Node::new(node::TABLE_CELL)
                            .child(Node::new(node::CODE).prop(prop::CONTENT, content(&text))),
                    ),
                ),
                // Org reads a script only after a character.
                node::SUPERSCRIPT => paragraph(vec![plain("x"), Node::new(kind).child(text)]),
                kind => paragraph(vec![plain("x "), Node::new(kind).child(text), plain(" y")]),
            }
        };
        let kinds = [
            "paragraph",
            "heading",
            "quote",
            "item",
            "second line",
            "cell",
            "link",
            "code cell",
            node::STRONG,
            node::EMPHASIS,
            node::SUPERSCRIPT,
        ];
        let mut failures = String::new();
        for kind in kinds {
            for sample in samples {
                let nodes = vec![shape(kind, sample)];
                let doc =
                    Document::new().with_content(Node::new(node::DOCUMENT).children(nodes.clone()));
                let emitted = emit(&doc).unwrap();
                let written = String::from_utf8(emitted.value).unwrap();
                let read = crate::rescribe::parse(&written).unwrap().value;
                let (mut before, mut after) = (String::new(), String::new());
                flatten(&nodes, &mut before);
                flatten(&read.content.children, &mut after);
                if before != after && emitted.warnings.is_empty() {
                    failures.push_str(&format!("{kind}: {sample:?} written {written:?}\n"));
                }
            }
        }
        assert!(failures.is_empty(), "{failures}");
    }

    #[test]
    fn entities_need_no_warning() {
        for sample in ["*a*", "|a", "+", "a_b", "$a$", "<<a>>", "* a", "{*}"] {
            let doc = org(|d| {
                d.para(|i| i.bold(|i| i.text(sample)))
                    .para(|i| i.text(sample))
            });
            let emitted = emit(&doc).unwrap();
            assert!(
                emitted.warnings.is_empty(),
                "{sample}: {:?}",
                emitted.warnings
            );
        }
    }
}
