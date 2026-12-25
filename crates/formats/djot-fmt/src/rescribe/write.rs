//! `Document` to `DjotDoc`.

use super::{RAW_FORMAT, key};
use crate::writer::{block_info, info_word, inline_format};
use crate::*;
use rescribe_core::{
    ConversionResult, Document, EmitError, FidelityWarning, Node, PropValue, Severity as Loss,
    WarningKind,
};
use rescribe_std::{node, prop};

/// Emit a document as Djot.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut writer = Writer::default();
    for (name, _) in doc.metadata.iter() {
        writer.warn(
            WarningKind::UnsupportedProperty(name.clone()),
            format!("Djot has no document metadata: {name}"),
        );
    }
    let mut resources: Vec<_> = doc.resources.keys().collect();
    resources.sort_unstable_by_key(|id| id.as_str());
    for id in resources {
        writer.warn(
            WarningKind::ResourceFailed(id.clone()),
            format!("Djot cannot embed resources: {}", id.as_str()),
        );
    }
    let mut blocks = writer.blocks(std::slice::from_ref(&doc.content));
    blocks.append(&mut writer.notes);
    let bytes = DjotDoc { blocks }.emit();
    Ok(ConversionResult::with_warnings(bytes, writer.warnings))
}

#[derive(Default)]
struct Writer {
    warnings: Vec<FidelityWarning>,
    /// Definitions of footnotes found among inlines.
    notes: Vec<Block>,
    in_cell: bool,
}

const NONE: Span = Span::NONE;

fn text(content: impl Into<String>) -> Inline {
    Inline::Text {
        content: content.into(),
        span: NONE,
    }
}

fn paragraph(inlines: Vec<Inline>) -> Block {
    Block::Paragraph {
        inlines,
        attr: Attr::default(),
        span: NONE,
    }
}

fn string(node: &Node, name: &str) -> String {
    node.props.get_str(name).unwrap_or("").to_string()
}

fn flag(node: &Node, name: &str) -> bool {
    node.props.get_bool(name).unwrap_or(false)
}

fn list_strings(node: &Node, name: &str) -> Vec<String> {
    match node.props.get(name) {
        Some(PropValue::List(items)) => items
            .iter()
            .filter_map(|item| match item {
                PropValue::String(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn attr_of(node: &Node) -> Attr {
    let props = &node.props;
    let mut attr = Attr::default();
    let inherited = if props.contains(key::REFERENCE) {
        list_strings(node, key::INHERITED)
    } else {
        Vec::new()
    };
    let is_own = |name: &str| !inherited.iter().any(|inherited| inherited == name);
    if !flag(node, key::AUTO_ID) && is_own("id") {
        let id = props
            .get_str(prop::ID)
            .or_else(|| props.get_str(key::HTML_ID));
        attr.id = id.map(str::to_string);
    }
    let classes = props
        .get_str(key::CLASS)
        .or_else(|| props.get_str(prop::CLASSES));
    attr.classes = classes
        .filter(|_| is_own("class"))
        .unwrap_or("")
        .split_whitespace()
        .map(str::to_string)
        .collect();
    if let Some(title) = props.get_str(prop::TITLE)
        && is_own("title")
    {
        attr.kv.push(("title".to_string(), title.to_string()));
    }
    let mut others = list_strings(node, key::ATTRIBUTES).into_iter();
    while let (Some(name), Some(value)) = (others.next(), others.next()) {
        if is_own(&name) {
            attr.kv.push((name, value));
        }
    }
    attr.comments = list_strings(node, key::COMMENTS);
    attr
}

fn fence_of(node: &Node) -> Fence {
    let source = node.props.get_str(key::FENCE).unwrap_or("```");
    Fence {
        marker: if source.starts_with('~') {
            FenceMarker::Tilde
        } else {
            FenceMarker::Backtick
        },
        len: source.len(),
    }
}

/// Block content always ends its last line.
fn lines_of(node: &Node) -> String {
    let mut content = string(node, prop::CONTENT);
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content
}

fn alignment_of(cell: &Node) -> Alignment {
    match cell.props.get_str(prop::STYLE_ALIGN) {
        Some("left") => Alignment::Left,
        Some("right") => Alignment::Right,
        Some("center") => Alignment::Center,
        _ => Alignment::Default,
    }
}

fn separator_of(node: &Node) -> Option<Vec<Alignment>> {
    let source = node.props.get_str(key::SEPARATOR)?;
    let alignments = source.chars().map(|c| match c {
        'l' => Alignment::Left,
        'r' => Alignment::Right,
        'c' => Alignment::Center,
        _ => Alignment::Default,
    });
    Some(alignments.collect())
}

fn list_kind(list: &Node, is_task: bool) -> ListKind {
    let marker = list.props.get_str(key::MARKER).unwrap_or("");
    if !flag(list, prop::ORDERED) {
        let style = match marker {
            "*" => BulletStyle::Star,
            "+" => BulletStyle::Plus,
            _ => BulletStyle::Dash,
        };
        return if is_task {
            ListKind::Task(style)
        } else {
            ListKind::Bullet(style)
        };
    }
    let delimiter = match marker {
        m if m.starts_with('(') => OrderedDelimiter::Enclosed,
        m if m.ends_with(')') => OrderedDelimiter::Paren,
        _ => OrderedDelimiter::Period,
    };
    let style = match marker.trim_matches(['(', ')', '.']) {
        "a" => OrderedStyle::LowerAlpha,
        "A" => OrderedStyle::UpperAlpha,
        "i" => OrderedStyle::LowerRoman,
        "I" => OrderedStyle::UpperRoman,
        _ => OrderedStyle::Decimal,
    };
    let start = list.props.get_int(prop::START).unwrap_or(1);
    ListKind::Ordered {
        style,
        delimiter,
        start: start.clamp(0, u32::MAX as i64) as u32,
    }
}

/// Text that stands for a special character in the source.
fn special(source: &str) -> Option<Inline> {
    if source == "\\ " {
        return Some(Inline::NonBreakingSpace { span: NONE });
    }
    let braced = source.contains(['{', '}']);
    [
        SmartPunct::LeftSingleQuote,
        SmartPunct::RightSingleQuote,
        SmartPunct::LeftDoubleQuote,
        SmartPunct::RightDoubleQuote,
        SmartPunct::Ellipsis,
        SmartPunct::EnDash,
        SmartPunct::EmDash,
    ]
    .into_iter()
    .find(|kind| kind.source(braced) == source)
    .map(|kind| Inline::SmartPunct {
        kind,
        braced,
        span: NONE,
    })
}

/// The properties that get written for a node of this kind, apart from its
/// attributes.
fn written_props(kind: &str) -> &'static [&'static str] {
    match kind {
        node::PARAGRAPH | node::CAPTION => &[key::ROLE],
        node::HEADING => &[prop::LEVEL],
        node::LIST => &[
            prop::ORDERED,
            prop::START,
            prop::TIGHT,
            key::MARKER,
            key::TASK,
        ],
        node::LIST_ITEM => &[
            prop::CHECKED,
            key::NUMBER,
            key::BLANK_BEFORE,
            key::BLANK_LINES,
        ],
        node::CODE_BLOCK => &[prop::LANGUAGE, prop::CONTENT, key::FENCE],
        node::RAW_BLOCK | node::RAW_INLINE => &[prop::FORMAT, prop::CONTENT, key::FENCE],
        node::DIV => &[key::FENCE, key::DIV_CLASS],
        node::TABLE | node::TABLE_ROW => &[key::SEPARATOR],
        node::TABLE_CELL | node::TABLE_HEADER => &[prop::STYLE_ALIGN],
        node::HORIZONTAL_RULE => &[key::MARKER],
        node::FOOTNOTE_DEF | node::FOOTNOTE_REF => &[prop::LABEL],
        node::TEXT => &[prop::CONTENT, key::SOURCE, key::SYMBOL],
        node::EMPHASIS | node::STRONG | node::SUBSCRIPT | node::SUPERSCRIPT => &[key::BRACED],
        node::QUOTED => &[prop::QUOTE_TYPE, key::BRACED],
        node::SPAN => &[key::MARK, key::BARE],
        key::MATH_INLINE | key::MATH_DISPLAY | "math:inline" | "math:display" => {
            &[prop::CONTENT, key::MATH_SOURCE, key::MATH_FORMAT]
        }
        node::LINK => &[prop::URL, key::AUTOLINK, key::REFERENCE, key::INHERITED],
        node::IMAGE => &[
            prop::URL,
            prop::ALT,
            key::DESCRIPTION,
            key::REFERENCE,
            key::INHERITED,
        ],
        // Of an unknown node, just the content is kept.
        _ => &[prop::CONTENT],
    }
}

/// Whether what [`attr_of`] reads from the node gets written.
fn takes_attributes(node: &Node) -> bool {
    match node.kind.as_str() {
        node::TEXT => node.props.contains(key::SYMBOL),
        node::PARAGRAPH
        | node::CAPTION
        | node::HEADING
        | node::BLOCKQUOTE
        | node::LIST
        | node::CODE_BLOCK
        | node::RAW_BLOCK
        | node::DIV
        | node::TABLE
        | node::HORIZONTAL_RULE
        | node::DEFINITION_LIST
        | node::DEFINITION_TERM
        | node::FOOTNOTE_DEF => true,
        node::SOFT_BREAK
        | node::LINE_BREAK
        | node::SMALL_CAPS
        | node::ALL_CAPS
        | node::HIDDEN
        | node::CITE => false,
        _ => is_inline(node),
    }
}

/// Whether verbatim content keeps its white space when written: blank lines
/// cannot occur in a paragraph, blanks at the start of a line are skipped, and
/// one between a backtick and the delimiter is not content.
fn keeps_lines(content: &str, in_cell: bool) -> bool {
    let mut lines = content.split('\n');
    lines.next();
    let count = content.matches('\n').count();
    !content.contains('\r')
        && !(in_cell && count > 0)
        && !content.starts_with(" `")
        && !content.ends_with("` ")
        && lines.enumerate().all(|(index, line)| {
            !line.starts_with([' ', '\t']) && !(line.is_empty() && index + 1 < count)
        })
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
            | key::MATH_INLINE
            | key::MATH_DISPLAY
            | "math:inline"
            | "math:display"
    )
}

impl Writer {
    fn warn(&mut self, kind: WarningKind, message: String) {
        self.warnings
            .push(FidelityWarning::new(Loss::Minor, kind, message));
    }

    fn unsupported(&mut self, node: &Node) {
        let kind = node.kind.as_str();
        self.warn(
            WarningKind::UnsupportedNode(kind.to_string()),
            format!("Djot has no equivalent of {kind}; its content is kept"),
        );
    }

    fn lost_prop(&mut self, node: &Node, name: &str) {
        self.warn(
            WarningKind::UnsupportedProperty(name.to_string()),
            format!("Djot cannot express {name} on {}", node.kind.as_str()),
        );
    }

    fn simplified(&mut self, what: &str, message: &str) {
        self.warn(WarningKind::Simplified(what.to_string()), message.into());
    }

    fn check_props(&mut self, node: &Node) {
        const ATTRIBUTES: [&str; 8] = [
            prop::ID,
            prop::CLASSES,
            prop::TITLE,
            key::HTML_ID,
            key::CLASS,
            key::AUTO_ID,
            key::ATTRIBUTES,
            key::COMMENTS,
        ];
        let written = written_props(node.kind.as_str());
        let takes_attributes = takes_attributes(node);
        let mut lost: Vec<&str> = node
            .props
            .iter()
            .filter(|(name, value)| {
                let name = name.as_str();
                let spans_one = matches!(name, prop::COLSPAN | prop::ROWSPAN)
                    && matches!(value, PropValue::Int(..=1));
                let other_role = name == key::ROLE && string(node, name) != "caption";
                other_role
                    || !(spans_one
                        || written.contains(&name)
                        || takes_attributes && ATTRIBUTES.contains(&name))
            })
            .map(|(name, _)| name.as_str())
            .collect();
        lost.sort_unstable();
        for name in lost {
            self.lost_prop(node, name);
        }
        if written.contains(&key::MATH_FORMAT)
            && node
                .props
                .get_str(key::MATH_FORMAT)
                .is_some_and(|format| !matches!(format, "latex" | "tex"))
        {
            self.lost_prop(node, key::MATH_FORMAT);
        }
    }

    /// Warn if `name` has a value that gets written as `written` instead.
    fn check_word(&mut self, node: &Node, name: &str, written: impl Fn(&str) -> String) {
        if let Some(value) = node.props.get_str(name) {
            let written = written(value);
            if written.is_empty() || written != value {
                self.simplified(name, &format!("{name} {value:?} is written as {written:?}"));
            }
        }
    }

    fn label(&mut self, node: &Node) -> String {
        let label = |label: &str| {
            let words: Vec<&str> = label.split_whitespace().collect();
            match words.join(" ").replace(']', "-") {
                label if label.is_empty() => "-".to_string(),
                label => label,
            }
        };
        self.check_word(node, prop::LABEL, label);
        label(node.props.get_str(prop::LABEL).unwrap_or(""))
    }

    fn verbatim(&mut self, content: String) -> String {
        if !keeps_lines(&content, self.in_cell) {
            self.simplified(
                "whitespace",
                "blank lines, indentation or line breaks in verbatim are lost",
            );
        }
        content
    }

    /// Convert nodes in block position. Runs of inline nodes become
    /// paragraphs.
    fn blocks(&mut self, nodes: &[Node]) -> Vec<Block> {
        let mut out = Vec::new();
        for run in nodes.chunk_by(|a, b| is_inline(a) && is_inline(b)) {
            if is_inline(&run[0]) {
                out.push(paragraph(self.line(run)));
            } else {
                self.block(&run[0], &mut out);
            }
        }
        out
    }

    fn block(&mut self, node: &Node, out: &mut Vec<Block>) {
        self.check_props(node);
        let mut attr = attr_of(node);
        let span = NONE;
        out.push(match node.kind.as_str() {
            node::DOCUMENT => return out.append(&mut self.blocks(&node.children)),
            node::PARAGRAPH => {
                let inlines = self.line(&node.children);
                if inlines.is_empty() {
                    self.simplified(node::PARAGRAPH, "Djot has no empty paragraphs");
                    if !attr.is_empty() {
                        out.push(Block::Attributes { attr, span });
                    }
                    return;
                }
                Block::Paragraph {
                    inlines,
                    attr,
                    span,
                }
            }
            node::HEADING => Block::Heading {
                level: node.props.get_int(prop::LEVEL).unwrap_or(1).clamp(1, 255) as u8,
                inlines: self.line(&node.children),
                attr,
                span,
            },
            node::BLOCKQUOTE => Block::Blockquote {
                blocks: self.blocks(&node.children),
                attr,
                span,
            },
            node::LIST => {
                let is_task = flag(node, key::TASK)
                    || node
                        .children
                        .iter()
                        .any(|item| item.props.contains(prop::CHECKED));
                let kind = list_kind(node, is_task);
                let items: Vec<ListItem> =
                    node.children.iter().map(|item| self.item(item)).collect();
                let tight = node.props.get_bool(prop::TIGHT);
                let needs_blank = |pair: &[Block]| match (&pair[0], &pair[1]) {
                    (_, Block::List { .. } | Block::DefinitionList { .. }) => false,
                    (Block::Heading { level: a, .. }, Block::Heading { level: b, .. }) => a == b,
                    (Block::Paragraph { .. } | Block::Heading { .. }, _) => true,
                    _ => false,
                };
                if tight == Some(true)
                    && items
                        .iter()
                        .any(|item| item.blocks.windows(2).any(needs_blank))
                {
                    self.simplified(
                        prop::TIGHT,
                        "the list becomes loose, as text in an item has to be followed by a blank line",
                    );
                }
                Block::List {
                    items,
                    kind,
                    tight: tight.unwrap_or(true),
                    attr,
                    span,
                }
            }
            node::CODE_BLOCK => {
                let language = node
                    .props
                    .get_str(prop::LANGUAGE)
                    .filter(|language| !language.is_empty());
                if language.is_some() {
                    self.check_word(node, prop::LANGUAGE, block_info);
                }
                Block::CodeBlock {
                    language: language.map(str::to_string),
                    content: lines_of(node),
                    fence: fence_of(node),
                    attr,
                    span,
                }
            }
            node::RAW_BLOCK => {
                let format = string(node, prop::FORMAT);
                if format == RAW_FORMAT && !node.props.contains(key::FENCE) {
                    let (mut doc, _) = parse_str(&string(node, prop::CONTENT));
                    return out.append(&mut doc.blocks);
                }
                if !format.is_empty() {
                    self.check_word(node, prop::FORMAT, info_word);
                }
                Block::RawBlock {
                    format,
                    content: lines_of(node),
                    fence: fence_of(node),
                    attr,
                    span,
                }
            }
            node::DIV => {
                // Without a record of which class was on the fence, the first
                // goes there.
                let class = (!attr.classes.is_empty()
                    && (node.props.contains(key::DIV_CLASS) || !node.props.contains(key::FENCE)))
                .then(|| attr.classes.remove(0));
                Block::Div {
                    class,
                    colons: node.props.get_str(key::FENCE).map_or(3, str::len),
                    blocks: self.blocks(&node.children),
                    attr,
                    span,
                }
            }
            node::TABLE => self.table(node, attr),
            node::HORIZONTAL_RULE => Block::ThematicBreak {
                marker: match node.props.get_str(key::MARKER) {
                    Some("-") => ThematicMarker::Dash,
                    _ => ThematicMarker::Star,
                },
                attr,
                span,
            },
            node::DEFINITION_LIST => Block::DefinitionList {
                items: self.definitions(&node.children),
                attr,
                span,
            },
            node::FOOTNOTE_DEF => Block::FootnoteDef(FootnoteDef {
                label: self.label(node),
                blocks: self.blocks(&node.children),
                attr,
                span,
            }),
            _ => {
                self.unsupported(node);
                if let Some(content) = node.props.get_str(prop::CONTENT) {
                    out.push(paragraph(vec![text(content)]));
                }
                return out.append(&mut self.blocks(&node.children));
            }
        });
    }

    fn item(&mut self, node: &Node) -> ListItem {
        let blocks = if node.kind.as_str() == node::LIST_ITEM {
            self.check_props(node);
            self.blocks(&node.children)
        } else {
            self.blocks(std::slice::from_ref(node))
        };
        let blank_lines = match node.props.get(key::BLANK_LINES) {
            Some(PropValue::List(lines)) => lines
                .iter()
                .filter_map(|line| match line {
                    PropValue::Int(at) => usize::try_from(*at).ok(),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        ListItem {
            blocks,
            checked: node.props.get_bool(prop::CHECKED),
            number: node
                .props
                .get_int(key::NUMBER)
                .and_then(|number| u32::try_from(number).ok()),
            blank_before: flag(node, key::BLANK_BEFORE),
            blank_lines,
            span: NONE,
        }
    }

    fn definitions(&mut self, nodes: &[Node]) -> Vec<DefItem> {
        let mut items: Vec<DefItem> = Vec::new();
        let mut described = false;
        for node in nodes {
            let is_term = node.kind.as_str() == node::DEFINITION_TERM;
            if !is_term && described {
                self.simplified(
                    node::DEFINITION_DESC,
                    "a term can only have one definition; several are joined",
                );
            }
            described = !is_term;
            if is_term || items.is_empty() {
                items.push(DefItem {
                    term: Vec::new(),
                    term_attr: Attr::default(),
                    definitions: Vec::new(),
                    span: NONE,
                });
            }
            let Some(item) = items.last_mut() else {
                continue;
            };
            if is_term {
                self.check_props(node);
                item.term = self.line(&node.children);
                item.term_attr = attr_of(node);
            } else if node.kind.as_str() == node::DEFINITION_DESC {
                self.check_props(node);
                item.definitions.append(&mut self.blocks(&node.children));
            } else {
                let mut blocks = self.blocks(std::slice::from_ref(node));
                item.definitions.append(&mut blocks);
            }
        }
        items
    }

    fn cell(&mut self, cell: &Node) -> TableCell {
        self.check_props(cell);
        let outer = std::mem::replace(&mut self.in_cell, true);
        let inlines = self.inlines(&cell.children);
        self.in_cell = outer;
        TableCell {
            inlines,
            alignment: alignment_of(cell),
            span: NONE,
        }
    }

    fn table(&mut self, node: &Node, attr: Attr) -> Block {
        for section in &node.children {
            match section.kind.as_str() {
                node::TABLE_HEAD | node::TABLE_BODY => self.check_props(section),
                node::TABLE_FOOT => {
                    self.check_props(section);
                    self.unsupported(section);
                }
                _ => {}
            }
        }
        let mut caption: Option<Vec<Inline>> = None;
        let mut rows: Vec<TableRow> = Vec::new();
        let sections = node.children.iter().flat_map(|child| {
            let is_section = matches!(
                child.kind.as_str(),
                node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT
            );
            let in_head = child.kind.as_str() == node::TABLE_HEAD;
            let nodes = if is_section {
                &child.children[..]
            } else {
                std::slice::from_ref(child)
            };
            nodes.iter().map(move |row| (row, in_head))
        });
        for (child, in_head) in sections {
            if child.kind.as_str() != node::TABLE_ROW {
                let mut inlines = self.line(std::slice::from_ref(child));
                match &mut caption {
                    None => caption = Some(inlines),
                    Some(caption) => {
                        self.simplified(node::CAPTION, "a table's captions are joined");
                        caption.push(Inline::SoftBreak { span: NONE });
                        caption.append(&mut inlines);
                    }
                }
                continue;
            }
            self.check_props(child);
            let is_header = in_head
                || !child.children.is_empty()
                    && child
                        .children
                        .iter()
                        .all(|cell| cell.kind.as_str() == node::TABLE_HEADER);
            if !is_header
                && child
                    .children
                    .iter()
                    .any(|cell| cell.kind.as_str() == node::TABLE_HEADER)
            {
                self.simplified(node::TABLE_HEADER, "only whole rows can be headers");
            }
            let cells: Vec<TableCell> = child.children.iter().map(|cell| self.cell(cell)).collect();
            let separator = separator_of(child)
                .or_else(|| is_header.then(|| cells.iter().map(|cell| cell.alignment).collect()));
            rows.push(TableRow {
                cells,
                separator,
                span: NONE,
            });
        }
        let alignments = separator_of(node).unwrap_or_else(|| match rows.first() {
            Some(row)
                if !row.is_header()
                    && row.cells.iter().any(|c| c.alignment != Alignment::Default) =>
            {
                row.cells.iter().map(|cell| cell.alignment).collect()
            }
            _ => Vec::new(),
        });
        let mut governing = &alignments;
        let mut misaligned = false;
        for row in &rows {
            governing = row.separator.as_ref().unwrap_or(governing);
            misaligned |= row.cells.iter().enumerate().any(|(index, cell)| {
                cell.alignment != governing.get(index).copied().unwrap_or_default()
            });
        }
        if misaligned {
            self.simplified(
                prop::STYLE_ALIGN,
                "cells are aligned like the header above them",
            );
        }
        Block::Table {
            caption,
            alignments,
            rows,
            attr,
            span: NONE,
        }
    }

    /// The inline content of a block, which can end in unclosed verbatim and
    /// so in an empty one.
    fn line(&mut self, nodes: &[Node]) -> Vec<Inline> {
        let mut out = Vec::new();
        for node in nodes {
            self.inline(node, &mut out);
        }
        let last = out.pop_if(|last| match last {
            Inline::Verbatim { content, attr, .. }
            | Inline::MathInline { content, attr, .. }
            | Inline::MathDisplay { content, attr, .. } => content.is_empty() && attr.is_empty(),
            _ => false,
        });
        self.drop_empty(&mut out);
        out.extend(last);
        out
    }

    fn inlines(&mut self, nodes: &[Node]) -> Vec<Inline> {
        let mut out = Vec::new();
        for node in nodes {
            self.inline(node, &mut out);
        }
        self.drop_empty(&mut out);
        out
    }

    /// Remove inlines that Djot cannot express without content, or reduce
    /// them to a span if they have attributes.
    fn drop_empty(&mut self, inlines: &mut Vec<Inline>) {
        inlines.retain_mut(|inline| {
            let (kind, attr) = match inline {
                Inline::Emphasis { inlines, attr, .. } if inlines.is_empty() => {
                    (node::EMPHASIS, attr)
                }
                Inline::Strong { inlines, attr, .. } if inlines.is_empty() => (node::STRONG, attr),
                Inline::Delete { inlines, attr, .. } if inlines.is_empty() => {
                    (node::STRIKEOUT, attr)
                }
                Inline::Insert { inlines, attr, .. } if inlines.is_empty() => {
                    (node::UNDERLINE, attr)
                }
                Inline::Highlight { inlines, attr, .. } if inlines.is_empty() => (node::SPAN, attr),
                Inline::Subscript { inlines, attr, .. } if inlines.is_empty() => {
                    (node::SUBSCRIPT, attr)
                }
                Inline::Superscript { inlines, attr, .. } if inlines.is_empty() => {
                    (node::SUPERSCRIPT, attr)
                }
                Inline::Verbatim { content, attr, .. } if content.is_empty() => (node::CODE, attr),
                Inline::MathInline { content, attr, .. } if content.is_empty() => {
                    (key::MATH_INLINE, attr)
                }
                Inline::MathDisplay { content, attr, .. } if content.is_empty() => {
                    (key::MATH_DISPLAY, attr)
                }
                Inline::RawInline { content, attr, .. } if content.is_empty() => {
                    (node::RAW_INLINE, attr)
                }
                _ => return true,
            };
            let attr = std::mem::take(attr);
            self.simplified(kind, &format!("Djot cannot express an empty {kind}"));
            let keep = !attr.is_empty();
            if keep {
                *inline = Inline::Span {
                    inlines: Vec::new(),
                    bare: false,
                    attr,
                    span: NONE,
                };
            }
            keep
        });
    }

    fn inline(&mut self, node: &Node, out: &mut Vec<Inline>) {
        self.check_props(node);
        let mut attr = attr_of(node);
        let span = NONE;
        let braced = flag(node, key::BRACED);
        let content = || string(node, prop::CONTENT);
        out.push(match node.kind.as_str() {
            node::TEXT => {
                if let Some(name) = node.props.get_str(key::SYMBOL) {
                    let name = name.to_string();
                    Inline::Symbol { name, attr, span }
                } else {
                    let special = node.props.get_str(key::SOURCE).and_then(special);
                    special.unwrap_or_else(|| text(content()))
                }
            }
            node::SOFT_BREAK => Inline::SoftBreak { span },
            node::LINE_BREAK => {
                if self.in_cell {
                    self.simplified(node::LINE_BREAK, "a line break in a cell becomes a space");
                }
                Inline::HardBreak { span }
            }
            node::EMPHASIS => Inline::Emphasis {
                inlines: self.inlines(&node.children),
                braced,
                attr,
                span,
            },
            node::STRONG => Inline::Strong {
                inlines: self.inlines(&node.children),
                braced,
                attr,
                span,
            },
            node::SUBSCRIPT => Inline::Subscript {
                inlines: self.inlines(&node.children),
                braced,
                attr,
                span,
            },
            node::SUPERSCRIPT => Inline::Superscript {
                inlines: self.inlines(&node.children),
                braced,
                attr,
                span,
            },
            node::STRIKEOUT => Inline::Delete {
                inlines: self.inlines(&node.children),
                attr,
                span,
            },
            node::UNDERLINE => Inline::Insert {
                inlines: self.inlines(&node.children),
                attr,
                span,
            },
            node::QUOTED => Inline::Quoted {
                kind: match node.props.get_str(prop::QUOTE_TYPE) {
                    Some("single") => QuoteKind::Single,
                    _ => QuoteKind::Double,
                },
                inlines: self.inlines(&node.children),
                braced,
                attr,
                span,
            },
            node::SPAN => {
                let inlines = self.inlines(&node.children);
                if flag(node, key::MARK) {
                    attr.classes.retain({
                        let mut first = true;
                        move |class| !(std::mem::take(&mut first) && class == "mark")
                    });
                    Inline::Highlight {
                        inlines,
                        attr,
                        span,
                    }
                } else {
                    Inline::Span {
                        inlines,
                        bare: flag(node, key::BARE),
                        attr,
                        span,
                    }
                }
            }
            node::CODE => Inline::Verbatim {
                content: self.verbatim(content()),
                attr,
                span,
            },
            kind @ (key::MATH_INLINE | key::MATH_DISPLAY | "math:inline" | "math:display") => {
                let source = node.props.get_str(key::MATH_SOURCE);
                let content = self.verbatim(source.map_or_else(content, str::to_string));
                if matches!(kind, key::MATH_INLINE | "math:inline") {
                    Inline::MathInline {
                        content,
                        attr,
                        span,
                    }
                } else {
                    Inline::MathDisplay {
                        content,
                        attr,
                        span,
                    }
                }
            }
            node::RAW_INLINE => {
                let format = string(node, prop::FORMAT);
                if format == RAW_FORMAT && !node.props.contains(key::FENCE) {
                    for block in parse_str(&content()).0.blocks {
                        match block {
                            Block::Paragraph { mut inlines, .. } => out.append(&mut inlines),
                            Block::Attributes { attr, span } => {
                                out.push(Inline::Attributes { attr, span });
                            }
                            block => self.notes.push(block),
                        }
                    }
                    return;
                }
                self.check_word(node, prop::FORMAT, inline_format);
                Inline::RawInline {
                    format,
                    content: self.verbatim(content()),
                    attr,
                    span,
                }
            }
            node::LINK if flag(node, key::AUTOLINK) => {
                let url = string(node, prop::URL);
                let address = url.strip_prefix("mailto:");
                Inline::Autolink {
                    url: address.unwrap_or(&url).to_string(),
                    is_email: address.is_some(),
                    attr,
                    span,
                }
            }
            node::LINK => Inline::Link {
                inlines: self.inlines(&node.children),
                target: target_of(node),
                attr,
                span,
            },
            node::IMAGE => {
                let inlines = match node.props.get_str(key::DESCRIPTION).map(parse_str) {
                    Some((doc, _)) => match doc.blocks.into_iter().next() {
                        Some(Block::Paragraph { inlines, .. }) => inlines,
                        _ => Vec::new(),
                    },
                    None => match string(node, prop::ALT) {
                        alt if alt.is_empty() => Vec::new(),
                        alt => vec![text(alt)],
                    },
                };
                Inline::Image {
                    inlines,
                    target: target_of(node),
                    attr,
                    span,
                }
            }
            node::FOOTNOTE_REF => Inline::FootnoteRef {
                label: self.label(node),
                attr,
                span,
            },
            node::FOOTNOTE_DEF => {
                let mut note = Vec::new();
                let outer = std::mem::take(&mut self.in_cell);
                self.block(node, &mut note);
                self.in_cell = outer;
                self.notes.append(&mut note);
                Inline::FootnoteRef {
                    label: self.label(node),
                    attr: Attr::default(),
                    span,
                }
            }
            // Block structure where Djot only allows inlines, as in a cell.
            node::PARAGRAPH | node::CAPTION => {
                if !out.is_empty() {
                    self.simplified(node::PARAGRAPH, "paragraphs in one line of text are joined");
                    out.push(Inline::SoftBreak { span });
                }
                let mut inlines = self.inlines(&node.children);
                if !attr.is_empty() {
                    let bare = false;
                    inlines = vec![Inline::Span {
                        inlines,
                        bare,
                        attr,
                        span,
                    }];
                }
                return out.append(&mut inlines);
            }
            _ => {
                self.unsupported(node);
                if node.props.contains(prop::CONTENT) {
                    out.push(text(content()));
                }
                return out.append(&mut self.inlines(&node.children));
            }
        });
    }
}

fn target_of(node: &Node) -> LinkTarget {
    match node.props.get_str(key::REFERENCE) {
        None => LinkTarget::Url(string(node, prop::URL)),
        Some("") => LinkTarget::Collapsed(String::new()),
        Some(label) => LinkTarget::Reference(label.to_string()),
    }
}
