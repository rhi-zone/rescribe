//! Translation of a rescribe [`Document`] to `commonmark-fmt`'s AST, shared by
//! the writers for the Markdown dialects. `commonmark-fmt` does the writing.
//!
//! What a dialect can't express keeps its content and gives a warning.

use std::collections::{HashMap, HashSet};

use commonmark_fmt::{
    Block, CmDoc, CodeBlockStyle, ColumnAlignment, DefinitionListItem, EmphasisMarker, FrontMatter,
    HardBreakStyle, HeadingStyle, Inline, LinkDef, LinkKind, ListItem, ListKind, OrderedMarker,
    Span, StrikethroughMarker, TableCell, TableRow, ThematicBreakMarker, plain_text,
};
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, PropValue, Severity, WarningKind,
};
use rescribe_format_api::Emit as _;
use rescribe_std::{node, prop};

use crate::{front_matter, read_back};

/// What the output may contain, which is what the matching reader reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    /// CommonMark with every extension `commonmark-fmt` has: tables, task lists,
    /// strikethrough, front matter, footnotes, definition lists and math.
    Extended,
    /// The same, with a warning for each extension used.
    CommonMark,
    /// CommonMark with tables, task lists and strikethrough.
    Gfm,
    /// No extensions, and no fenced code blocks.
    Strict,
}

impl Dialect {
    fn is_extended(self) -> bool {
        matches!(self, Dialect::Extended | Dialect::CommonMark)
    }
}

/// Write a document in a dialect.
pub fn emit(doc: &Document, dialect: Dialect) -> ConversionResult<Vec<u8>> {
    let mut translator = Translator::new(doc, dialect);
    let ast = translator.document(doc);
    let output = ast.emit();
    if !translator.has_raw_markdown && !read_back::is_same(&ast, &output) {
        translator.lost(
            WarningKind::Simplified("markdown".to_string()),
            "something in the document has no Markdown form; the output reads back differently",
        );
    }
    ConversionResult::with_warnings(output, translator.warnings)
}

const NO_SPAN: Span = Span::NONE;

/// The most columns or rows a cell is taken to span, against absurd values.
const MAX_CELL_SPAN: i64 = 1000;

/// Where a node can occur.
#[derive(Clone, Copy, PartialEq)]
enum Level {
    Block,
    Inline,
    /// As its siblings are.
    Either,
}

fn level(n: &Node) -> Level {
    match n.kind.as_str() {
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
        | "mmd:citation"
        | "mmd:cross_reference" => Level::Inline,
        node::PARAGRAPH
        | node::HEADING
        | node::CODE_BLOCK
        | node::BLOCKQUOTE
        | node::LIST
        | node::LIST_ITEM
        | node::TABLE
        | node::TABLE_HEAD
        | node::TABLE_BODY
        | node::TABLE_FOOT
        | node::TABLE_ROW
        | node::TABLE_CELL
        | node::TABLE_HEADER
        | node::FIGURE
        | node::CAPTION
        | node::HORIZONTAL_RULE
        | node::DIV
        | node::RAW_BLOCK
        | node::DEFINITION_LIST
        | node::DEFINITION_TERM
        | node::DEFINITION_DESC
        | "mmd:citation_def"
        | "mmd:glossary_def"
        | "mmd:abbreviation_def" => Level::Block,
        // Without a label, it is a footnote given in place.
        node::FOOTNOTE_DEF if footnote_label(n).is_empty() => Level::Inline,
        _ => Level::Either,
    }
}

fn has_block_child(n: &Node) -> bool {
    n.children.iter().any(|c| level(c) == Level::Block)
}

/// Whitespace, such as HTML has between blocks.
fn is_blank(n: &Node) -> bool {
    match n.kind.as_str() {
        node::TEXT => n
            .props
            .get_str(prop::CONTENT)
            .is_none_or(|t| t.trim().is_empty()),
        node::SOFT_BREAK => true,
        _ => false,
    }
}

fn string(n: &Node, key: &str) -> String {
    n.props.get_str(key).unwrap_or_default().to_string()
}

/// The text of a node such as code. Some readers put it in child nodes.
fn content(n: &Node) -> String {
    match n.props.get_str(prop::CONTENT) {
        Some(content) => content.to_string(),
        None => n.children.iter().map(content).collect(),
    }
}

fn math_source(n: &Node) -> Option<&str> {
    let source = n.props.get_str("math:source");
    source.or_else(|| n.props.get_str(prop::CONTENT))
}

fn footnote_label(n: &Node) -> &str {
    let label = n.props.get_str(prop::LABEL).filter(|l| !l.is_empty());
    label
        .or_else(|| n.props.get_str(prop::ID))
        .unwrap_or_default()
}

/// Whether a footnote label can be written as it is.
fn is_valid_label(label: &str) -> bool {
    let mut chars = label.chars().peekable();
    let mut after_space = true;
    while let Some(c) = chars.next() {
        let space = c == ' ';
        match c {
            ' ' if after_space => return false,
            ' ' => {}
            '\\' if chars.next_if(char::is_ascii_punctuation).is_some() => {}
            '[' | ']' | '\\' => return false,
            _ if c.is_whitespace() || c.is_control() => return false,
            _ => {}
        }
        after_space = space;
    }
    !after_space && label.len() < 1000
}

/// Labels of link definitions match regardless of case and amount of space.
fn normalize_label(label: &str) -> String {
    let words: Vec<_> = label.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

fn text(content: impl Into<String>) -> Inline {
    Inline::Text {
        content: content.into(),
        span: NO_SPAN,
    }
}

fn html(content: &str) -> Inline {
    Inline::HtmlInline {
        content: content.to_string(),
        span: NO_SPAN,
    }
}

fn paragraph(inlines: Vec<Inline>) -> Block {
    Block::Paragraph {
        inlines,
        span: NO_SPAN,
    }
}

fn with_line_ending(mut content: String) -> String {
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content
}

fn is_break(inline: &Inline) -> bool {
    matches!(inline, Inline::SoftBreak { .. } | Inline::HardBreak { .. })
}

fn contains_break(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inline| match inline {
        Inline::Emphasis { inlines, .. }
        | Inline::Strong { inlines, .. }
        | Inline::Strikethrough { inlines, .. }
        | Inline::Link { inlines, .. }
        | Inline::Image { inlines, .. } => contains_break(inlines),
        other => is_break(other),
    })
}

/// Put text before the content of `blocks`.
fn prefix(blocks: &mut Vec<Block>, label: String) {
    if let Some(Block::Paragraph { inlines, .. }) = blocks.first_mut() {
        if let Some(Inline::Text { content, .. }) = inlines.first_mut() {
            content.insert_str(0, &label);
        } else {
            inlines.insert(0, text(label));
        }
    } else {
        blocks.insert(0, paragraph(vec![text(label.trim_end())]));
    }
}

/// `items` with what `separator` gives between them.
fn join(items: Vec<Vec<Inline>>, separator: impl Fn() -> Inline) -> Vec<Inline> {
    let mut out = Vec::new();
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            out.push(separator());
        }
        out.extend(item);
    }
    out
}

struct Cell {
    inlines: Vec<Inline>,
    alignment: Option<ColumnAlignment>,
}

struct Row {
    cells: Vec<Cell>,
    is_header: bool,
}

fn alignment(name: &str) -> ColumnAlignment {
    match name {
        "left" => ColumnAlignment::Left,
        "center" => ColumnAlignment::Center,
        "right" => ColumnAlignment::Right,
        _ => ColumnAlignment::None,
    }
}

struct Translator {
    dialect: Dialect,
    warnings: Vec<FidelityWarning>,
    /// Kinds and properties already warned about.
    reported: HashSet<(String, String)>,
    /// Destinations and titles by normalized label.
    link_defs: HashMap<String, (String, Option<String>)>,
    /// Definitions of footnotes that were given in place.
    footnotes: Vec<Block>,
    /// Labels of footnote references in the document.
    referenced: HashSet<String>,
    /// Every footnote label in the document or output.
    labels: HashSet<String>,
    /// Labels that had to be replaced.
    renamed: HashMap<String, String>,
    /// Inside something that can't contain line breaks.
    one_line: bool,
    in_link: bool,
    has_raw_markdown: bool,
}

impl Translator {
    fn new(doc: &Document, dialect: Dialect) -> Self {
        let mut translator = Translator {
            dialect,
            warnings: Vec::new(),
            reported: HashSet::new(),
            link_defs: HashMap::new(),
            footnotes: Vec::new(),
            referenced: HashSet::new(),
            labels: HashSet::new(),
            renamed: HashMap::new(),
            one_line: false,
            in_link: false,
            has_raw_markdown: false,
        };
        let mut nodes = vec![&doc.content];
        while let Some(n) = nodes.pop() {
            let is_reference = n.kind.as_str() == node::FOOTNOTE_REF;
            if is_reference || n.kind.as_str() == node::FOOTNOTE_DEF {
                let label = footnote_label(n).to_string();
                if is_reference {
                    translator.referenced.insert(label.clone());
                }
                translator.labels.insert(label);
            }
            nodes.extend(&n.children);
        }
        translator
    }

    // ── Warnings ─────────────────────────────────────────────────────────────

    fn lost(&mut self, kind: WarningKind, message: impl Into<String>) {
        self.warnings
            .push(FidelityWarning::new(Severity::Minor, kind, message));
    }

    fn unsupported(&mut self, n: &Node) {
        let kind = n.kind.as_str();
        self.lost(
            WarningKind::UnsupportedNode(kind.to_string()),
            format!("this Markdown dialect has no {kind:?}; its content is kept"),
        );
    }

    fn simplified(&mut self, what: &str, message: &str) {
        self.lost(WarningKind::Simplified(what.to_string()), message);
    }

    /// Note the use of something plain CommonMark doesn't have, warning about it
    /// once if that is what the output should be.
    fn extension(&mut self, name: &str) {
        if self.dialect == Dialect::CommonMark
            && self
                .reported
                .insert(("extension".to_string(), name.to_string()))
        {
            self.lost(
                WarningKind::UnsupportedNode(name.to_string()),
                format!("plain CommonMark has no {name}; an extension's syntax is used"),
            );
        }
    }

    /// Warn about properties other than those in `written`, once for each kind
    /// of node.
    fn check_props(&mut self, n: &Node, written: &[&str]) {
        let mut keys: Vec<_> = n.props.iter().map(|(key, _)| key.as_str()).collect();
        keys.retain(|key| !written.contains(key));
        keys.sort_unstable();
        for key in keys {
            let kind = n.kind.as_str();
            if self.reported.insert((kind.to_string(), key.to_string())) {
                self.lost(
                    WarningKind::UnsupportedProperty(key.to_string()),
                    format!("{key:?} of {kind:?} is not written"),
                );
            }
        }
    }

    // ── Document ─────────────────────────────────────────────────────────────

    fn document(&mut self, doc: &Document) -> CmDoc {
        let root = &doc.content;
        self.check_props(
            root,
            &[
                front_matter::CONTENT,
                front_matter::FORMAT,
                "md:link_definitions",
            ],
        );
        let link_defs = self.link_definitions(root);

        let mut blocks = Vec::new();
        let (front_matter, changed) = front_matter::of(doc);
        if changed {
            self.simplified(
                "front_matter",
                "the metadata was changed, so the front matter is written anew, as YAML",
            );
        }
        let mut frontmatter = None;
        if let Some((kind, content)) = front_matter {
            if self.dialect.is_extended() {
                self.extension("front matter");
                frontmatter = Some(FrontMatter {
                    kind,
                    content,
                    span: NO_SPAN,
                });
            } else {
                self.simplified("metadata", "metadata is written as an HTML comment");
                let content = with_line_ending(content.replace("-->", "-- >"));
                blocks.push(Block::HtmlBlock {
                    content: format!("<!--\n{content}-->\n"),
                    span: NO_SPAN,
                });
            }
        }
        self.blocks_into(&root.children, &mut blocks);
        blocks.append(&mut self.footnotes);
        CmDoc {
            blocks,
            link_defs,
            frontmatter,
        }
    }

    fn link_definitions(&mut self, root: &Node) -> Vec<LinkDef> {
        let Some(PropValue::List(entries)) = root.props.get("md:link_definitions") else {
            return Vec::new();
        };
        let mut defs = Vec::new();
        for entry in entries {
            let get = |key: &str| match entry {
                PropValue::Map(entry) => match entry.get(key) {
                    Some(PropValue::String(value)) => Some(value.clone()),
                    _ => None,
                },
                _ => None,
            };
            let (Some(label), Some(url)) = (get("label"), get("url")) else {
                self.lost(
                    WarningKind::UnsupportedProperty("md:link_definitions".to_string()),
                    "a link definition has no label or no URL",
                );
                continue;
            };
            let title = get("title");
            // The first definition of a label counts.
            self.link_defs
                .entry(normalize_label(&label))
                .or_insert_with(|| (url.clone(), title.clone()));
            defs.push(LinkDef {
                label,
                url,
                title,
                span: NO_SPAN,
            });
        }
        defs
    }

    // ── Blocks ───────────────────────────────────────────────────────────────

    fn blocks(&mut self, nodes: &[Node]) -> Vec<Block> {
        let mut out = Vec::new();
        self.blocks_into(nodes, &mut out);
        out
    }

    /// Runs of inlines among blocks become paragraphs.
    fn blocks_into(&mut self, nodes: &[Node], out: &mut Vec<Block>) {
        let has_inlines = nodes
            .iter()
            .any(|n| level(n) == Level::Inline && !is_blank(n));
        let is_inline = |n: &Node| match level(n) {
            Level::Inline => true,
            Level::Block => false,
            Level::Either => {
                has_inlines && (n.kind.as_str() == node::FOOTNOTE_DEF || !has_block_child(n))
            }
        };
        for run in nodes.chunk_by(|a, b| is_inline(a) == is_inline(b)) {
            if !is_inline(&run[0]) {
                for n in run {
                    self.block(n, out);
                }
            } else if !run.iter().all(is_blank) {
                self.paragraph(run, out);
            }
        }
    }

    fn paragraph(&mut self, nodes: &[Node], out: &mut Vec<Block>) {
        let inlines = self.leaf(nodes);
        if inlines.is_empty() {
            self.simplified(node::PARAGRAPH, "an empty paragraph is left out");
        } else {
            out.push(paragraph(inlines));
        }
    }

    /// The content of a paragraph or the like, which can't have line breaks at
    /// either end.
    fn leaf(&mut self, nodes: &[Node]) -> Vec<Inline> {
        let mut inlines = self.inlines(nodes);
        let end = inlines.iter().rposition(|i| !is_break(i));
        let after = inlines.split_off(end.map_or(0, |end| end + 1));
        let start = inlines.iter().position(|i| !is_break(i)).unwrap_or(0);
        let before = inlines.drain(..start);
        if before
            .chain(after)
            .any(|i| matches!(i, Inline::HardBreak { .. }))
        {
            self.simplified(
                node::LINE_BREAK,
                "a line break at the start or end of a block is left out",
            );
        }
        inlines
    }

    fn block(&mut self, n: &Node, out: &mut Vec<Block>) {
        let span = NO_SPAN;
        match n.kind.as_str() {
            node::PARAGRAPH => {
                self.check_props(n, &[]);
                if has_block_child(n) {
                    self.blocks_into(&n.children, out);
                } else {
                    self.paragraph(&n.children, out);
                }
            }
            node::HEADING => out.push(self.heading(n)),
            node::CODE_BLOCK => self.code_block(n, out),
            node::RAW_BLOCK => self.raw_block(n, out),
            node::BLOCKQUOTE => {
                self.check_props(n, &[]);
                let blocks = self.blocks(&n.children);
                out.push(Block::Blockquote { blocks, span });
            }
            node::LIST => self.list(n, out),
            node::HORIZONTAL_RULE => {
                self.check_props(n, &[prop::MD_BREAK_CHAR]);
                out.push(Block::ThematicBreak {
                    marker: match n.props.get_str(prop::MD_BREAK_CHAR) {
                        Some("*") => ThematicBreakMarker::Asterisk,
                        Some("_") => ThematicBreakMarker::Underscore,
                        _ => ThematicBreakMarker::Hyphen,
                    },
                    span,
                });
            }
            node::TABLE => self.table(n, out),
            node::DEFINITION_LIST => self.definition_list(n, out),
            node::FOOTNOTE_DEF => {
                let definition = self.footnote_definition(n);
                out.extend(definition);
            }
            node::DIV => {
                self.check_props(n, &[]);
                self.simplified(node::DIV, "only the content of a div is written");
                self.blocks_into(&n.children, out);
            }
            "mmd:citation_def" | "mmd:glossary_def" | "mmd:abbreviation_def" => {
                self.unsupported(n);
                let sigil = match n.kind.as_str() {
                    "mmd:glossary_def" => '?',
                    "mmd:abbreviation_def" => '>',
                    _ => '#',
                };
                let mut blocks = self.blocks(&n.children);
                prefix(&mut blocks, format!("[{sigil}{}]: ", string(n, prop::ID)));
                out.append(&mut blocks);
            }
            "math_display" | "math_block" => {
                let mut inlines = Vec::new();
                self.inline(n, &mut inlines);
                if !inlines.is_empty() {
                    out.push(paragraph(inlines));
                }
            }
            _ => {
                self.unsupported(n);
                self.check_props(n, &[prop::CONTENT]);
                if let Some(content) = n.props.get_str(prop::CONTENT)
                    && !content.is_empty()
                {
                    out.push(paragraph(vec![text(content)]));
                }
                self.blocks_into(&n.children, out);
            }
        }
    }

    fn heading(&mut self, n: &Node) -> Block {
        self.check_props(n, &[prop::LEVEL, prop::MD_HEADING_STYLE]);
        let level = n.props.get_int(prop::LEVEL).unwrap_or(1);
        let written = level.clamp(1, 6) as u8;
        if i64::from(written) != level {
            self.simplified(
                node::HEADING,
                &format!("a heading of level {level} is written as level {written}"),
            );
        }
        let can_underline = written <= 2;
        let inlines = self.in_line(self.one_line || !can_underline, |t| t.leaf(&n.children));
        // Only underlined headings can span lines.
        let underlined =
            n.props.get_str(prop::MD_HEADING_STYLE) == Some("setext") || contains_break(&inlines);
        Block::Heading {
            level: written,
            style: if can_underline && underlined && !inlines.is_empty() {
                HeadingStyle::Setext
            } else {
                HeadingStyle::Atx
            },
            inlines,
            span: NO_SPAN,
        }
    }

    /// Run `f` where line breaks are allowed or not.
    fn in_line<T>(&mut self, one_line: bool, f: impl FnOnce(&mut Self) -> T) -> T {
        let outer = std::mem::replace(&mut self.one_line, one_line);
        let result = f(self);
        self.one_line = outer;
        result
    }

    fn code_block(&mut self, n: &Node, out: &mut Vec<Block>) {
        self.check_props(
            n,
            &[
                prop::CONTENT,
                prop::LANGUAGE,
                prop::MD_FENCE_CHAR,
                prop::MD_FENCE_LENGTH,
                "md:code_block_style",
            ],
        );
        let style = if n.props.get_str("md:code_block_style") == Some("indented") {
            CodeBlockStyle::Indented
        } else if n.props.get_str(prop::MD_FENCE_CHAR) == Some("~") {
            CodeBlockStyle::Tildes
        } else {
            CodeBlockStyle::Backticks
        };
        let language = n.props.get_str(prop::LANGUAGE).filter(|l| !l.is_empty());
        self.push_code_block(content(n), language.map(str::to_string), style, out);
    }

    fn push_code_block(
        &mut self,
        content: String,
        mut language: Option<String>,
        mut style: CodeBlockStyle,
        out: &mut Vec<Block>,
    ) {
        if self.dialect == Dialect::Strict {
            if let Some(language) = language.take() {
                self.lost(
                    WarningKind::UnsupportedProperty(prop::LANGUAGE.to_string()),
                    format!("the language {language:?} of a code block is not written"),
                );
            }
            style = CodeBlockStyle::Indented;
            if matches!(
                out.last(),
                Some(Block::List { .. } | Block::CodeBlock { .. })
            ) {
                self.simplified(
                    node::CODE_BLOCK,
                    "an empty HTML comment keeps a code block apart from what is before it",
                );
                out.push(Block::HtmlBlock {
                    content: "<!-- -->\n".to_string(),
                    span: NO_SPAN,
                });
            }
            let blank = |line: Option<&str>| line.is_none_or(|l| l.trim().is_empty());
            if blank(content.lines().next()) || blank(content.lines().next_back()) {
                self.simplified(
                    node::CODE_BLOCK,
                    "code that starts or ends with a blank line is written between fences",
                );
            }
        }
        out.push(Block::CodeBlock {
            language,
            content: with_line_ending(content),
            style,
            span: NO_SPAN,
        });
    }

    fn raw_block(&mut self, n: &Node, out: &mut Vec<Block>) {
        self.check_props(n, &[prop::FORMAT, prop::CONTENT]);
        let content = content(n);
        let format = self.raw_format(n);
        if let Some(format) = format {
            return self.push_code_block(content, Some(format), CodeBlockStyle::Backticks, out);
        }
        let content = content.trim_matches('\n');
        if !content.is_empty() {
            out.push(Block::HtmlBlock {
                content: format!("{content}\n"),
                span: NO_SPAN,
            });
        }
    }

    /// The format of raw content that can't be written as it is, with a warning.
    fn raw_format(&mut self, n: &Node) -> Option<String> {
        let format = n.props.get_str(prop::FORMAT).unwrap_or("html");
        match format {
            "html" | "html4" | "html5" => None,
            "markdown" | "commonmark" | "gfm" | "md" => {
                self.has_raw_markdown = true;
                None
            }
            _ => {
                self.lost(
                    WarningKind::FeatureLost("raw_format".to_string()),
                    format!("raw {format} is written as code"),
                );
                Some(format.to_string())
            }
        }
    }

    fn list(&mut self, n: &Node, out: &mut Vec<Block>) {
        self.check_props(
            n,
            &[
                prop::ORDERED,
                prop::START,
                prop::TIGHT,
                prop::MD_LIST_MARKER,
            ],
        );
        let marker = n.props.get_str(prop::MD_LIST_MARKER).unwrap_or_default();
        let kind = if n.props.get_bool(prop::ORDERED).unwrap_or(false) {
            let start = n.props.get_int(prop::START).unwrap_or(1);
            let written = start.clamp(0, 999_999_999);
            if written != start {
                self.simplified(
                    node::LIST,
                    &format!("a list that starts at {start} is written from {written}"),
                );
            }
            ListKind::Ordered {
                start: written.unsigned_abs(),
                marker: match marker {
                    ")" => OrderedMarker::Paren,
                    _ => OrderedMarker::Period,
                },
            }
        } else {
            ListKind::Unordered {
                marker: marker.chars().next().unwrap_or('-'),
            }
        };

        let mut items: Vec<ListItem> = Vec::new();
        for child in n.children.iter().filter(|c| !is_blank(c)) {
            let mut item = ListItem {
                number: None,
                blocks: Vec::new(),
                span: NO_SPAN,
                checked: None,
            };
            if child.kind.as_str() == node::LIST_ITEM {
                self.check_props(child, &[prop::CHECKED]);
                item.blocks = self.blocks(&child.children);
                item.checked = child.props.get_bool(prop::CHECKED);
                if item.checked.is_some() {
                    self.extension("task lists");
                }
            } else {
                self.block_or_inline(child, &mut item.blocks);
                if child.kind.as_str() == node::LIST
                    && let Some(last) = items.last_mut()
                {
                    last.blocks.append(&mut item.blocks);
                    continue;
                }
            }
            if self.dialect == Dialect::Strict
                && let Some(checked) = item.checked.take()
            {
                self.simplified(prop::CHECKED, "a checkbox is written as text");
                let checkbox = if checked { "[x] " } else { "[ ] " };
                prefix(&mut item.blocks, checkbox.to_string());
            }
            items.push(item);
        }
        if items.is_empty() {
            return self.simplified(node::LIST, "a list without items is left out");
        }

        // Some readers don't say, but give the items of loose lists paragraphs.
        let mut tight = n.props.get_bool(prop::TIGHT).unwrap_or_else(|| {
            let can_be_loose = items.len() > 1 || items.iter().any(|item| item.blocks.len() > 1);
            !can_be_loose || !has_paragraphs(&n.children)
        });
        let has_code = |item: &ListItem| {
            let mut later = item.blocks.iter().skip(1);
            later.any(|b| matches!(b, Block::CodeBlock { .. }))
        };
        if tight && self.dialect == Dialect::Strict && items.iter().any(has_code) {
            self.simplified(
                prop::TIGHT,
                "a list with indented code in it can't be tight",
            );
            tight = false;
        }
        out.push(Block::List {
            kind,
            items,
            tight,
            span: NO_SPAN,
        });
    }

    fn block_or_inline(&mut self, n: &Node, out: &mut Vec<Block>) {
        self.blocks_into(std::slice::from_ref(n), out);
    }

    fn definition_list(&mut self, n: &Node, out: &mut Vec<Block>) {
        self.check_props(n, &[prop::TIGHT]);
        let supported = self.dialect.is_extended();
        if !supported {
            self.unsupported(n);
        }
        let mut items: Vec<DefinitionListItem> = Vec::new();
        for child in n.children.iter().filter(|c| !is_blank(c)) {
            if child.kind.as_str() == node::DEFINITION_TERM {
                self.check_props(child, &[]);
                items.push(DefinitionListItem {
                    term: self.in_line(true, |t| t.leaf(&child.children)),
                    definitions: Vec::new(),
                    span: NO_SPAN,
                });
                continue;
            }
            let definition = if child.kind.as_str() == node::DEFINITION_DESC {
                self.check_props(child, &[]);
                self.blocks(&child.children)
            } else {
                let mut blocks = Vec::new();
                self.block_or_inline(child, &mut blocks);
                blocks
            };
            match items.last_mut() {
                Some(item) => item.definitions.push(definition),
                None => items.push(DefinitionListItem {
                    term: Vec::new(),
                    definitions: vec![definition],
                    span: NO_SPAN,
                }),
            }
        }
        if supported && !items.is_empty() {
            self.extension("definition lists");
            out.push(Block::DefinitionList {
                items,
                tight: n
                    .props
                    .get_bool(prop::TIGHT)
                    .unwrap_or_else(|| !has_paragraphs(&n.children)),
                span: NO_SPAN,
            });
            return;
        }
        for item in items {
            if !item.term.is_empty() {
                out.push(paragraph(item.term));
            }
            out.extend(item.definitions.into_iter().flatten());
        }
    }

    // ── Footnotes ────────────────────────────────────────────────────────────

    fn new_label(&mut self) -> String {
        let mut number = self.renamed.len() + self.footnotes.len() + 1;
        while !self.labels.insert(number.to_string()) {
            number += 1;
        }
        number.to_string()
    }

    fn written_label(&mut self, label: &str) -> String {
        if is_valid_label(label) {
            return label.to_string();
        }
        if let Some(written) = self.renamed.get(label) {
            return written.clone();
        }
        let written = self.new_label();
        self.simplified(
            prop::LABEL,
            &format!("the footnote label {label:?} is written as {written:?}"),
        );
        self.renamed.insert(label.to_string(), written.clone());
        written
    }

    fn footnote_definition(&mut self, n: &Node) -> Vec<Block> {
        self.check_props(n, &[prop::LABEL, prop::ID]);
        let label = self.written_label(footnote_label(n));
        self.labeled_footnote(n, label)
    }

    fn labeled_footnote(&mut self, n: &Node, label: String) -> Vec<Block> {
        let in_link = std::mem::take(&mut self.in_link);
        let mut blocks = self.in_line(false, |t| t.blocks(&n.children));
        self.in_link = in_link;
        if self.dialect.is_extended() {
            self.extension("footnotes");
            return vec![Block::FootnoteDefinition {
                label,
                blocks,
                span: NO_SPAN,
            }];
        }
        self.unsupported(n);
        prefix(&mut blocks, format!("[^{label}]: "));
        blocks
    }

    fn footnote_reference(&mut self, label: String, out: &mut Vec<Inline>) {
        if self.dialect.is_extended() {
            let span = NO_SPAN;
            self.extension("footnotes");
            self.push(out, Inline::FootnoteReference { label, span });
        } else {
            self.lost(
                WarningKind::UnsupportedNode(node::FOOTNOTE_REF.to_string()),
                "a footnote reference is written as text",
            );
            self.push(out, text(format!("[^{label}]")));
        }
    }

    // ── Tables ───────────────────────────────────────────────────────────────

    fn table(&mut self, n: &Node, out: &mut Vec<Block>) {
        self.check_props(n, &["column_alignments"]);
        let mut rows: Vec<Row> = Vec::new();
        // How many more rows the cell above each column spans.
        let mut covered = Vec::new();
        for child in n.children.iter().filter(|c| !is_blank(c)) {
            match child.kind.as_str() {
                node::TABLE_ROW => rows.push(self.table_row(child, false, &mut covered)),
                part @ (node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT) => {
                    self.check_props(child, &[]);
                    if part == node::TABLE_FOOT {
                        self.simplified(part, "a table's footer is written as part of its body");
                    }
                    for row in child.children.iter().filter(|c| !is_blank(c)) {
                        rows.push(self.table_row(row, part == node::TABLE_HEAD, &mut covered));
                    }
                }
                _ => {
                    self.simplified(
                        child.kind.as_str(),
                        "a table's caption is written as a paragraph before it",
                    );
                    self.check_props(child, &[]);
                    self.blocks_into(&child.children, out);
                }
            }
        }

        let columns = rows.iter().map(|r| r.cells.len()).max().unwrap_or(0);
        if columns == 0 {
            return self.simplified(node::TABLE, "a table without cells is left out");
        }
        if self.dialect == Dialect::Strict {
            self.unsupported(n);
            for row in rows {
                let cells = row.cells.into_iter().map(|cell| cell.inlines).collect();
                let mut inlines = Vec::new();
                for inline in join(cells, || text(" | ")) {
                    self.push(&mut inlines, inline);
                }
                if !inlines.is_empty() {
                    out.push(paragraph(inlines));
                }
            }
            return;
        }

        self.extension("tables");
        let mut alignments: Vec<_> = match n.props.get_str("column_alignments") {
            Some(names) => names
                .split(',')
                .map(|name| alignment(name.trim()))
                .collect(),
            None => (0..columns)
                .map(|column| {
                    let mut cells = rows.iter().filter_map(|row| row.cells.get(column));
                    let first = cells.find_map(|cell| cell.alignment);
                    first.unwrap_or(ColumnAlignment::None)
                })
                .collect(),
        };
        alignments.resize(columns, ColumnAlignment::None);
        let differs = |row: &Row| {
            let mut cells = row.cells.iter().zip(&alignments);
            cells.any(|(cell, column)| cell.alignment.is_some_and(|a| a != *column))
        };
        if rows.iter().any(differs) {
            self.simplified(
                prop::STYLE_ALIGN,
                "the cells of a table column are all aligned the same way",
            );
        }

        if !rows[0].is_header {
            self.simplified(node::TABLE, "a table without a header gets an empty one");
            let cells = Vec::new();
            let is_header = true;
            rows.insert(0, Row { cells, is_header });
        }
        if rows[1..].iter().any(|row| row.is_header) {
            self.simplified(
                node::TABLE_HEAD,
                "only the first header row of a table is written as one",
            );
        }
        let mut rows = rows.into_iter().map(|row| {
            let mut cells: Vec<_> = row
                .cells
                .into_iter()
                .map(|cell| TableCell {
                    inlines: cell.inlines,
                    span: NO_SPAN,
                })
                .collect();
            cells.resize_with(columns, || TableCell {
                inlines: Vec::new(),
                span: NO_SPAN,
            });
            TableRow {
                cells,
                span: NO_SPAN,
            }
        });
        if let Some(head) = rows.next() {
            out.push(Block::Table {
                alignments,
                head,
                rows: rows.collect(),
                span: NO_SPAN,
            });
        }
    }

    fn table_row(&mut self, n: &Node, in_head: bool, covered: &mut Vec<usize>) -> Row {
        fn skip_covered(cells: &mut Vec<Cell>, covered: &mut [usize]) {
            while let Some(rows @ 1..) = covered.get_mut(cells.len()) {
                *rows -= 1;
                cells.push(Cell {
                    inlines: Vec::new(),
                    alignment: None,
                });
            }
        }

        self.check_props(n, &[]);
        let mut cells = Vec::new();
        let children: Vec<_> = n.children.iter().filter(|c| !is_blank(c)).collect();
        let is_header_cell = |c: &&Node| c.kind.as_str() == node::TABLE_HEADER;
        let is_header = in_head || (!children.is_empty() && children.iter().all(is_header_cell));
        if !is_header && children.iter().any(is_header_cell) {
            self.simplified(
                node::TABLE_HEADER,
                "a row's header cell is written as any other",
            );
        }
        for child in children {
            self.check_props(
                child,
                &[prop::COLSPAN, prop::ROWSPAN, prop::STYLE_ALIGN, prop::ALIGN],
            );
            skip_covered(&mut cells, covered);
            let mut size = |key: &str| {
                let size = child.props.get_int(key).unwrap_or(1);
                if size > 1 {
                    self.lost(
                        WarningKind::UnsupportedProperty(key.to_string()),
                        format!("a cell's {key} is written as empty cells"),
                    );
                }
                size.clamp(1, MAX_CELL_SPAN) as usize
            };
            let (width, height) = (size(prop::COLSPAN), size(prop::ROWSPAN));
            let align = child.props.get_str(prop::STYLE_ALIGN);
            let align = align.or_else(|| child.props.get_str(prop::ALIGN));
            let first = cells.len();
            cells.push(Cell {
                inlines: self.in_line(true, |t| t.table_cell(child)),
                alignment: align.map(alignment),
            });
            cells.resize_with(first + width, || Cell {
                inlines: Vec::new(),
                alignment: None,
            });
            if covered.len() < cells.len() {
                covered.resize(cells.len(), 0);
            }
            covered[first..]
                .iter_mut()
                .take(width)
                .for_each(|rows| *rows = height - 1);
        }
        skip_covered(&mut cells, covered);
        Row { cells, is_header }
    }

    fn table_cell(&mut self, n: &Node) -> Vec<Inline> {
        if !has_block_child(n) {
            return self.leaf(&n.children);
        }
        let blocks = self.blocks(&n.children);
        if !matches!(blocks[..], [] | [Block::Paragraph { .. }]) {
            self.simplified(
                node::TABLE_CELL,
                "blocks in a table cell are written as lines",
            );
        }
        let lines = self.lines(blocks);
        join(lines, || html("<br />"))
    }

    /// Blocks as lines of inlines, for where there can't be blocks.
    fn lines(&mut self, blocks: Vec<Block>) -> Vec<Vec<Inline>> {
        let mut out = Vec::new();
        for block in blocks {
            match block {
                Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => {
                    out.push(inlines);
                }
                Block::CodeBlock { content, .. } => {
                    let lines = content.lines().filter(|line| !line.is_empty());
                    out.extend(lines.map(|line| {
                        vec![Inline::Code {
                            content: line.to_string(),
                            span: NO_SPAN,
                        }]
                    }));
                }
                Block::HtmlBlock { content, .. } => {
                    out.push(vec![html(&content.trim().replace('\n', " "))]);
                }
                Block::Blockquote { blocks, .. } => out.extend(self.lines(blocks)),
                Block::List { kind, items, .. } => {
                    for (i, item) in items.into_iter().enumerate() {
                        let marker = match kind {
                            ListKind::Unordered { .. } => "- ".to_string(),
                            ListKind::Ordered { start, .. } => format!("{}. ", start + i as u64),
                        };
                        let checkbox = match item.checked {
                            Some(true) => "[x] ",
                            Some(false) => "[ ] ",
                            None => "",
                        };
                        let mut blocks = item.blocks;
                        prefix(&mut blocks, format!("{marker}{checkbox}"));
                        out.extend(self.lines(blocks));
                    }
                }
                Block::ThematicBreak { .. } => {}
                Block::Table { head, rows, .. } => {
                    for row in std::iter::once(head).chain(rows) {
                        let cells = row.cells.into_iter().map(|cell| cell.inlines).collect();
                        out.push(join(cells, || text(" | ")));
                    }
                }
                Block::DefinitionList { items, .. } => {
                    for item in items {
                        out.push(item.term);
                        for definition in item.definitions {
                            out.extend(self.lines(definition));
                        }
                    }
                }
                definition @ Block::FootnoteDefinition { .. } => self.footnotes.push(definition),
            }
        }
        out.retain(|line| !line.is_empty());
        out
    }

    // ── Inlines ──────────────────────────────────────────────────────────────

    fn inlines(&mut self, nodes: &[Node]) -> Vec<Inline> {
        let mut out = Vec::new();
        for n in nodes {
            self.inline(n, &mut out);
        }
        out
    }

    /// Add an inline, joining it with the one before if they can't be apart.
    fn push(&mut self, out: &mut Vec<Inline>, inline: Inline) {
        match (out.last_mut(), inline) {
            (_, Inline::Text { content, .. }) if content.is_empty() => {}
            // Escaping depends on what is next to a character.
            (
                Some(Inline::Text {
                    content: before, ..
                }),
                Inline::Text { content, .. },
            ) => {
                before.push_str(&content);
            }
            (
                Some(Inline::Code {
                    content: before, ..
                }),
                Inline::Code { content, .. },
            ) => {
                before.push_str(&content);
                self.simplified(node::CODE, "adjacent code spans are written as one");
            }
            (
                Some(Inline::Strikethrough {
                    inlines: before, ..
                }),
                Inline::Strikethrough { inlines, .. },
            ) => {
                let mut joined = std::mem::take(before);
                for inline in inlines {
                    self.push(&mut joined, inline);
                }
                *before = joined;
            }
            // Two line endings would be a blank line.
            (Some(before), Inline::SoftBreak { .. }) if is_break(before) => {}
            (Some(before @ Inline::SoftBreak { .. }), hard @ Inline::HardBreak { .. }) => {
                *before = hard;
            }
            (_, inline) => out.push(inline),
        }
    }

    /// Add what `make` puts around the content of `n`. Line breaks at the edges
    /// go outside, as delimiters don't work next to them.
    fn wrap(
        &mut self,
        n: &Node,
        out: &mut Vec<Inline>,
        make: impl FnOnce(&mut Self, Vec<Inline>) -> Inline,
    ) {
        let mut inlines = self.inlines(&n.children);
        let end = inlines.iter().rposition(|i| !is_break(i));
        let after = inlines.split_off(end.map_or(0, |end| end + 1));
        let start = inlines.iter().position(|i| !is_break(i)).unwrap_or(0);
        for inline in inlines.drain(..start) {
            self.push(out, inline);
        }
        if inlines.is_empty() && n.kind.as_str() != node::LINK {
            let kind = n.kind.as_str();
            self.simplified(kind, &format!("{kind} without content is left out"));
        } else {
            let inline = make(self, inlines);
            self.push(out, inline);
        }
        for inline in after {
            self.push(out, inline);
        }
    }

    /// Write a node as an HTML element.
    fn element(&mut self, n: &Node, tag: &str, out: &mut Vec<Inline>) {
        self.check_props(n, &[]);
        let kind = n.kind.as_str();
        self.simplified(kind, &format!("{kind} is written as an HTML element"));
        self.push(out, html(&format!("<{tag}>")));
        self.inlines_into(&n.children, out);
        self.push(out, html(&format!("</{tag}>")));
    }

    fn inlines_into(&mut self, nodes: &[Node], out: &mut Vec<Inline>) {
        for n in nodes {
            self.inline(n, out);
        }
    }

    fn inline(&mut self, n: &Node, out: &mut Vec<Inline>) {
        let span = NO_SPAN;
        match n.kind.as_str() {
            node::TEXT => {
                self.check_props(n, &[prop::CONTENT]);
                self.push(out, text(string(n, prop::CONTENT)));
            }
            node::SOFT_BREAK => {
                let inline = if self.one_line {
                    text(" ")
                } else {
                    Inline::SoftBreak { span }
                };
                self.push(out, inline);
            }
            node::LINE_BREAK if self.one_line => {
                self.simplified(
                    node::LINE_BREAK,
                    "a line break in a table cell, term or heading is written as HTML",
                );
                self.push(out, html("<br />"));
            }
            node::LINE_BREAK => {
                self.check_props(n, &[prop::MD_BREAK_CHAR]);
                let style = match n.props.get_str(prop::MD_BREAK_CHAR) {
                    Some("\\") => HardBreakStyle::Backslash,
                    _ => HardBreakStyle::Spaces,
                };
                self.push(out, Inline::HardBreak { style, span });
            }
            node::EMPHASIS => {
                self.check_props(n, &[prop::MD_EMPHASIS_MARKER]);
                let written = n.props.get_str(prop::MD_EMPHASIS_MARKER);
                self.wrap(n, out, |_, inlines| Inline::Emphasis {
                    marker: marker(written, &inlines, false),
                    inlines,
                    span,
                });
            }
            node::STRONG => {
                self.check_props(n, &[prop::MD_STRONG_MARKER]);
                let written = n.props.get_str(prop::MD_STRONG_MARKER);
                self.wrap(n, out, |_, inlines| Inline::Strong {
                    marker: marker(written, &inlines, true),
                    inlines,
                    span,
                });
            }
            node::STRIKEOUT if self.dialect == Dialect::Strict => self.element(n, "del", out),
            node::STRIKEOUT => {
                self.check_props(n, &["md:strikeout_marker"]);
                self.extension("strikethrough");
                let marker = match n.props.get_str("md:strikeout_marker") {
                    Some("~") => StrikethroughMarker::Single,
                    _ => StrikethroughMarker::Double,
                };
                self.wrap(n, out, |t, inlines| {
                    // Strikethrough directly in strikethrough says nothing new.
                    let mut flat = Vec::new();
                    for inline in inlines {
                        match inline {
                            Inline::Strikethrough { inlines, .. } => {
                                for inline in inlines {
                                    t.push(&mut flat, inline);
                                }
                            }
                            other => t.push(&mut flat, other),
                        }
                    }
                    Inline::Strikethrough {
                        marker,
                        inlines: flat,
                        span,
                    }
                });
            }
            node::UNDERLINE => self.element(n, "u", out),
            node::SUBSCRIPT => self.element(n, "sub", out),
            node::SUPERSCRIPT => self.element(n, "sup", out),
            node::CODE => {
                self.check_props(n, &[prop::CONTENT]);
                let content = content(n);
                if content.is_empty() {
                    self.simplified(node::CODE, "an empty code span is left out");
                } else {
                    self.push(out, Inline::Code { content, span });
                }
            }
            node::RAW_INLINE => {
                self.check_props(n, &[prop::FORMAT, prop::CONTENT]);
                let content = content(n);
                let inline = if self.raw_format(n).is_some() {
                    Inline::Code { content, span }
                } else {
                    Inline::HtmlInline { content, span }
                };
                self.push(out, inline);
            }
            node::LINK => self.link(n, out),
            node::IMAGE => self.image(n, out),
            node::FOOTNOTE_REF => {
                self.check_props(n, &[prop::LABEL, prop::ID]);
                let label = self.written_label(footnote_label(n));
                self.footnote_reference(label, out);
            }
            node::FOOTNOTE_DEF => {
                self.check_props(n, &[prop::LABEL, prop::ID]);
                let given = footnote_label(n);
                let label = if given.is_empty() {
                    self.new_label()
                } else {
                    self.written_label(given)
                };
                if given.is_empty() || !self.referenced.contains(given) {
                    self.footnote_reference(label.clone(), out);
                }
                let mut definition = self.labeled_footnote(n, label);
                self.footnotes.append(&mut definition);
            }
            "math_inline" | "math_display" | "math_block" if math_source(n).is_some() => {
                self.math(n, out);
            }
            node::SPAN => {
                self.check_props(n, &[]);
                self.inlines_into(&n.children, out);
            }
            node::QUOTED => {
                self.check_props(n, &[prop::QUOTE_TYPE]);
                self.simplified(node::QUOTED, "a quotation is written with quotation marks");
                let (open, close) = match n.props.get_str(prop::QUOTE_TYPE) {
                    Some("single") => ("\u{2018}", "\u{2019}"),
                    _ => ("\u{201c}", "\u{201d}"),
                };
                self.push(out, text(open));
                self.inlines_into(&n.children, out);
                self.push(out, text(close));
            }
            "mmd:citation" => {
                self.unsupported(n);
                let locator = string(n, "locator");
                if !n.children.is_empty() || !locator.is_empty() {
                    self.push(out, text("["));
                    self.children_or(n, locator, out);
                    self.push(out, text("]"));
                }
                self.push(out, text(format!("[#{}]", string(n, prop::LABEL))));
            }
            "mmd:cross_reference" => {
                self.unsupported(n);
                self.push(out, text("["));
                self.children_or(n, string(n, "target"), out);
                self.push(out, text("]"));
            }
            _ if level(n) == Level::Block => {
                let blocks = self.blocks(std::slice::from_ref(n));
                if n.kind.as_str() != node::PARAGRAPH {
                    self.simplified(
                        n.kind.as_str(),
                        "a block where there can't be one is written as text",
                    );
                }
                for line in self.lines(blocks) {
                    if !out.is_empty() {
                        let between = if self.one_line {
                            text(" ")
                        } else {
                            Inline::SoftBreak { span }
                        };
                        self.push(out, between);
                    }
                    for inline in line {
                        self.push(out, inline);
                    }
                }
            }
            _ => {
                self.unsupported(n);
                self.check_props(n, &[prop::CONTENT]);
                self.push(out, text(string(n, prop::CONTENT)));
                self.inlines_into(&n.children, out);
            }
        }
    }

    fn children_or(&mut self, n: &Node, plain: String, out: &mut Vec<Inline>) {
        if n.children.is_empty() {
            self.push(out, text(plain));
        } else {
            self.inlines_into(&n.children, out);
        }
    }

    fn math(&mut self, n: &Node, out: &mut Vec<Inline>) {
        self.check_props(n, &["math:format", "math:source", prop::CONTENT]);
        let source = math_source(n).unwrap_or_default().to_string();
        let is_display = n.kind.as_str() != "math_inline";
        let span = NO_SPAN;
        let format = n.props.get_str("math:format").unwrap_or("latex");
        if !matches!(format, "latex" | "tex") {
            self.lost(
                WarningKind::UnsupportedNode(n.kind.as_str().to_string()),
                format!("math in {format} is written as code"),
            );
            let content = source;
            return self.push(out, Inline::Code { content, span });
        }
        let inline = if !self.dialect.is_extended() {
            self.unsupported(n);
            let delimiter = if is_display { "$$" } else { "$" };
            text(format!("{delimiter}{source}{delimiter}"))
        } else if is_display {
            self.extension("math");
            Inline::DisplayMath { source, span }
        } else {
            self.extension("math");
            Inline::InlineMath { source, span }
        };
        self.push(out, inline);
    }

    fn link(&mut self, n: &Node, out: &mut Vec<Inline>) {
        if self.in_link {
            self.check_props(n, &[]);
            self.simplified(node::LINK, "of a link in a link, only the text is written");
            return self.inlines_into(&n.children, out);
        }
        self.check_props(
            n,
            &[prop::URL, prop::TITLE, "md:link_kind", "md:link_label"],
        );
        self.in_link = true;
        self.wrap(n, out, |t, inlines| {
            let url = string(n, prop::URL);
            let title = n.props.get_str(prop::TITLE).map(str::to_string);
            let is_target = |text: &str| text == url || url.strip_prefix("mailto:") == Some(text);
            let kind = match t.link_kind(n, &url, &title) {
                LinkKind::Autolink
                    if title.is_some()
                        || !matches!(&inlines[..], [Inline::Text { content, .. }]
                            if is_target(content)) =>
                {
                    LinkKind::Inline
                }
                kind => kind,
            };
            Inline::Link {
                inlines,
                url,
                title,
                kind,
                span: NO_SPAN,
            }
        });
        self.in_link = false;
    }

    fn image(&mut self, n: &Node, out: &mut Vec<Inline>) {
        self.check_props(
            n,
            &[
                prop::URL,
                prop::TITLE,
                prop::ALT,
                "md:link_kind",
                "md:link_label",
            ],
        );
        let alt = n.props.get_str(prop::ALT);
        // Links can be inside a description, whatever is around the image.
        let in_link = std::mem::take(&mut self.in_link);
        let mut inlines = self.leaf(&n.children);
        self.in_link = in_link;
        if inlines.is_empty() {
            self.push(&mut inlines, text(alt.unwrap_or_default()));
        } else if alt.is_some_and(|alt| alt != plain_text(&inlines)) {
            self.simplified(
                prop::ALT,
                "an image's description is written, not its alt text",
            );
        }
        let url = string(n, prop::URL);
        let title = n.props.get_str(prop::TITLE).map(str::to_string);
        let kind = match self.link_kind(n, &url, &title) {
            LinkKind::Autolink => LinkKind::Inline,
            kind => kind,
        };
        let image = Inline::Image {
            inlines,
            url,
            title,
            kind,
            span: NO_SPAN,
        };
        self.push(out, image);
    }

    /// How to write a link. A reference is only written as one if its definition
    /// still says the same.
    fn link_kind(&self, n: &Node, url: &str, title: &Option<String>) -> LinkKind {
        let label = n.props.get_str("md:link_label").filter(|label| {
            let definition = self.link_defs.get(&normalize_label(label));
            definition.is_some_and(|(def_url, def_title)| def_url == url && def_title == title)
        });
        match (n.props.get_str("md:link_kind"), label.map(str::to_string)) {
            (Some("autolink"), _) => LinkKind::Autolink,
            (Some("full"), Some(label)) => LinkKind::Full { label },
            (Some("collapsed"), Some(label)) => LinkKind::Collapsed { label },
            (Some("shortcut"), Some(label)) => LinkKind::Shortcut { label },
            _ => LinkKind::Inline,
        }
    }
}

/// Whether any item or definition has a paragraph of its own.
fn has_paragraphs(items: &[Node]) -> bool {
    items
        .iter()
        .flat_map(|item| &item.children)
        .any(|child| child.kind.as_str() == node::PARAGRAPH)
}

/// The recorded delimiter, or one that stays apart from those of spans at the
/// edges: `**a**` would be strong, not emphasis in emphasis.
fn marker(recorded: Option<&str>, inlines: &[Inline], strong: bool) -> EmphasisMarker {
    match recorded {
        Some("_" | "__") => return EmphasisMarker::Underscore,
        Some(_) => return EmphasisMarker::Asterisk,
        None => {}
    }
    // `***a***` is strong in emphasis.
    if let [Inline::Strong { marker, .. }] = inlines
        && !strong
    {
        return *marker;
    }
    let touches = |inline: Option<&Inline>| {
        matches!(
            inline,
            Some(
                Inline::Emphasis {
                    marker: EmphasisMarker::Asterisk,
                    ..
                } | Inline::Strong {
                    marker: EmphasisMarker::Asterisk,
                    ..
                }
            )
        )
    };
    if touches(inlines.first()) || touches(inlines.last()) {
        EmphasisMarker::Underscore
    } else {
        EmphasisMarker::Asterisk
    }
}
