use std::collections::{HashMap, HashSet};

use rescribe_core::{
    ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue, Severity,
    WarningKind,
};
use rescribe_std::{node, prop};

use super::*;
use crate::machine::starts;
use crate::scan::{anchor_name, image_target};
use crate::writer::{joins, label};
use crate::{
    Block, BlockSyntax, CodeBlockSyntax, ColumnAlign, CommentSyntax, DefinitionItem, Directive,
    HeadingAnchor, Inline, ListItem, ListKind, MarkupSyntax, MuseDoc, NumberStyle, RegionKind,
    RowKind, SpanKind, TableCell, TableRow, VerseLine, VerseSyntax,
};

const NONE: crate::Span = crate::Span::NONE;

/// Emit a document as Muse markup.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document as Muse markup with custom options.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut c = Converter::default();
    c.number_notes(&doc.content);
    let muse = MuseDoc {
        directives: c.directives(doc),
        blocks: c.blocks(&doc.content.children),
        span: NONE,
    };
    let bytes = crate::emit::build(&muse).into_bytes();
    Ok(ConversionResult::with_warnings(bytes, c.warnings))
}

#[derive(Default)]
struct Converter {
    warnings: Vec<FidelityWarning>,
    /// Muse numbers for footnote labels that aren't numbers.
    notes: HashMap<String, String>,
    /// Whether the current block is in a list item or footnote.
    in_item: bool,
    /// Extra indentation for a list, if it doesn't say.
    list_indent: usize,
    /// Whether the current text can't have line breaks, and so no anchors.
    one_line: bool,
}

fn text(s: &str) -> Inline {
    Inline::Text(s.to_owned(), NONE)
}

fn is_note_number(label: &str) -> bool {
    label.starts_with(|c: char| ('1'..='9').contains(&c))
        && label.bytes().all(|b| b.is_ascii_digit())
}

fn string(node: &Node, key: &str) -> Option<String> {
    node.props.get_str(key).map(str::to_owned)
}

fn content(node: &Node) -> String {
    string(node, prop::CONTENT).unwrap_or_default()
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
            | MATH
    )
}

fn words(node: &Node, out: &mut String) {
    if matches!(node.kind.as_str(), node::SOFT_BREAK | node::LINE_BREAK) {
        out.push(' ');
    }
    if let Some(s) = node.props.get_str(prop::CONTENT) {
        out.push_str(s);
    }
    for child in &node.children {
        words(child, out);
    }
}

/// Properties that something is done with, or that say nothing new.
fn known(kind: &str) -> &'static [&'static str] {
    match kind {
        node::TEXT | node::CODE => &[prop::CONTENT],
        node::PARAGRAPH => &[prop::STYLE_ALIGN],
        node::HEADING => &[prop::LEVEL, prop::ID],
        node::CODE_BLOCK => &[prop::CONTENT, prop::LANGUAGE],
        node::RAW_BLOCK | node::RAW_INLINE => &[prop::CONTENT, prop::FORMAT],
        node::LIST => &[prop::ORDERED, prop::START, prop::LIST_STYLE],
        node::TABLE_CELL | node::TABLE_HEADER => &[prop::STYLE_ALIGN, prop::COLSPAN, prop::ROWSPAN],
        node::FOOTNOTE_REF | node::FOOTNOTE_DEF => &[prop::LABEL],
        node::LINK => &[prop::URL],
        node::IMAGE => &[prop::URL, prop::ALT],
        MATH => &[MATH_SOURCE],
        node::DIV => &[prop::ID, prop::CLASSES, prop::LAYOUT_PAGE_BREAK],
        node::SPAN => &[prop::ID, prop::CLASSES, DIR, LANG],
        _ => &[],
    }
}

fn is_attribute(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn is_paragraph_in(align: &str) -> bool {
    matches!(align, "center" | "right")
}

impl Converter {
    /// Warn about the properties of a node that nothing is done with.
    fn check(&mut self, n: &Node) {
        let kind = n.kind.as_str();
        let known = known(kind);
        let mut lost: Vec<&str> = n
            .props
            .iter()
            .map(|(key, _)| key.as_str())
            .filter(|key| !known.contains(key) && !key.starts_with("muse:"))
            .filter(|key| {
                let align = n.props.get_str(prop::STYLE_ALIGN);
                let is_align = *key == prop::STYLE_ALIGN;
                let is_font = *key == prop::STYLE_FONT;
                !(kind == node::DIV
                    && (key.strip_prefix("html:").is_some_and(is_attribute)
                        || is_align && align.is_some_and(is_paragraph_in))
                    || kind == node::SPAN && is_font && n.props.get_str(SPAN) == Some("sans-serif")
                    || is_align && align == Some("left"))
            })
            .collect();
        if kind == node::PARAGRAPH && n.props.get_str(prop::STYLE_ALIGN) == Some("justify") {
            lost.push(prop::STYLE_ALIGN);
        }
        lost.sort_unstable();
        for key in lost {
            self.warn(
                WarningKind::UnsupportedProperty(key.to_owned()),
                format!("{key} on a {kind} is dropped"),
            );
        }
    }

    /// Warn if raw content would end early or change, which Muse has no escape
    /// for.
    fn check_raw(&mut self, kind: &str, content: &str, tag: &str) {
        if content.contains(&format!("</{tag}>")) {
            let message = format!("content includes </{tag}>, which ends it early in Muse");
            self.warn(WarningKind::Simplified(kind.to_owned()), message);
        }
        if content.contains('\n') {
            let message = format!("line breaks in <{tag}> become spaces");
            self.warn(WarningKind::Simplified(kind.to_owned()), message);
        }
    }
    fn warn(&mut self, kind: WarningKind, message: impl Into<String>) {
        self.warnings
            .push(FidelityWarning::new(Severity::Minor, kind, message));
    }

    fn number_notes(&mut self, root: &Node) {
        let mut labels = Vec::new();
        let mut pending = vec![root];
        while let Some(n) = pending.pop() {
            if matches!(n.kind.as_str(), node::FOOTNOTE_REF | node::FOOTNOTE_DEF)
                && n.props.get_bool(SECONDARY) != Some(true)
                && let Some(label) = n.props.get_str(prop::LABEL)
            {
                labels.push(label);
            }
            pending.extend(n.children.iter().rev());
        }
        let used: HashSet<&str> = labels
            .iter()
            .copied()
            .filter(|l| is_note_number(l))
            .collect();
        let mut free = (1u32..)
            .map(|n| n.to_string())
            .filter(|n| !used.contains(n.as_str()));
        for label in labels {
            if !is_note_number(label)
                && !self.notes.contains_key(label)
                && let Some(number) = free.next()
            {
                self.notes.insert(label.to_owned(), number);
            }
        }
    }

    fn note_label(&self, n: &Node) -> (String, bool) {
        let label = n.props.get_str(prop::LABEL).unwrap_or("1");
        if n.props.get_bool(SECONDARY) == Some(true) {
            let number = label.trim_start_matches('{').trim_end_matches('}');
            return (number.to_owned(), true);
        }
        let label = self.notes.get(label).map_or(label, String::as_str);
        (label.to_owned(), false)
    }

    fn directives(&mut self, doc: &Document) -> Vec<Directive> {
        let mut list = Vec::new();
        for (key, value) in doc.metadata.iter() {
            let name = match key.as_str() {
                "description" if !doc.metadata.contains("desc") => "desc",
                key => key,
            };
            let value = match value {
                PropValue::String(s) => s.clone(),
                PropValue::Int(n) => n.to_string(),
                PropValue::Float(n) => n.to_string(),
                PropValue::Bool(b) => b.to_string(),
                _ => {
                    let kind = WarningKind::UnsupportedProperty(key.to_string());
                    self.warn(kind, format!("metadata {key} is structured; dropped"));
                    continue;
                }
            };
            let valid = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
            if name.is_empty() || !name.bytes().all(valid) {
                let kind = WarningKind::UnsupportedProperty(key.to_string());
                self.warn(kind, format!("{key} can't be a directive name; dropped"));
                continue;
            }
            list.push(Directive {
                name: name.to_owned(),
                value,
                span: NONE,
            });
        }
        let rank = |d: &Directive| {
            let first = ["title", "author", "date", "desc", "keywords"];
            first
                .iter()
                .position(|n| *n == d.name)
                .unwrap_or(first.len())
        };
        list.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name)));
        list
    }

    /// Convert a sequence of nodes, gathering stray inline nodes into
    /// paragraphs.
    fn blocks(&mut self, nodes: &[Node]) -> Vec<Block> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < nodes.len() {
            let run = nodes[i..].iter().take_while(|n| is_inline(n)).count();
            if run > 0 {
                out.push(Block::Paragraph {
                    inlines: self.inlines(&nodes[i..i + run]),
                    span: NONE,
                });
                i += run;
            } else {
                self.block(&nodes[i], &mut out);
                i += 1;
            }
        }
        for pair in out.windows(2) {
            if run_together(&pair[0], &pair[1]) {
                self.warn(
                    WarningKind::Simplified(node::LIST.into()),
                    "a comment keeps this list apart from the one before it",
                );
            }
        }
        out
    }

    fn item(&mut self, nodes: &[Node]) -> Vec<Block> {
        self.within(true, 0, nodes)
    }

    /// Convert blocks inside a tag, where block markup works even in a list.
    fn tagged(&mut self, nodes: &[Node]) -> Vec<Block> {
        self.within(false, 0, nodes)
    }

    fn within(&mut self, in_item: bool, list_indent: usize, nodes: &[Node]) -> Vec<Block> {
        let outer = (self.in_item, self.list_indent);
        (self.in_item, self.list_indent) = (in_item, list_indent);
        let blocks = self.blocks(nodes);
        (self.in_item, self.list_indent) = outer;
        blocks
    }

    fn indent(&self, n: &Node) -> usize {
        n.props
            .get_int(INDENT)
            .and_then(|i| usize::try_from(i).ok())
            .map_or(self.list_indent, |i| i.min(80))
    }

    fn line(&mut self, nodes: &[Node]) -> Vec<Inline> {
        let outer = std::mem::replace(&mut self.one_line, true);
        let inlines = self.inlines(nodes);
        self.one_line = outer;
        inlines
    }

    fn block(&mut self, n: &Node, out: &mut Vec<Block>) {
        self.check(n);
        let syntax = n.props.get_str(SYNTAX);
        let block_syntax = match syntax {
            Some("indent") => BlockSyntax::Indent,
            _ => BlockSyntax::Tag,
        };
        let block = match n.kind.as_str() {
            node::PARAGRAPH => {
                let paragraph = Block::Paragraph {
                    inlines: self.inlines(&n.children),
                    span: NONE,
                };
                match n.props.get_str(prop::STYLE_ALIGN) {
                    Some("center") => Block::CenteredBlock {
                        children: vec![paragraph],
                        syntax: BlockSyntax::Indent,
                        span: NONE,
                    },
                    Some("right") => Block::RightBlock {
                        children: vec![paragraph],
                        syntax: BlockSyntax::Indent,
                        span: NONE,
                    },
                    _ => paragraph,
                }
            }
            node::HEADING if self.in_item => {
                let kind = WarningKind::Simplified(node::HEADING.into());
                self.warn(kind, "a list item can't hold a heading; written as bold");
                self.anchor_name(n);
                Block::Paragraph {
                    inlines: vec![Inline::Bold(
                        self.inlines(&n.children),
                        MarkupSyntax::Punctuation,
                        NONE,
                    )],
                    span: NONE,
                }
            }
            node::HEADING => {
                let level = n.props.get_int(prop::LEVEL).unwrap_or(1).clamp(1, 255) as u8;
                Block::Heading {
                    level,
                    anchor: self.anchor_name(n).map(|name| HeadingAnchor {
                        name,
                        below: n.props.get_str(ANCHOR) == Some("below"),
                    }),
                    inlines: self.inlines(&n.children),
                    span: NONE,
                }
            }
            node::CODE_BLOCK => match (string(n, prop::LANGUAGE), syntax) {
                (None, Some(s)) if s != "src" => Block::CodeBlock {
                    content: content(n),
                    syntax: match s {
                        "braces" => CodeBlockSyntax::Braces,
                        _ => CodeBlockSyntax::Tag,
                    },
                    span: NONE,
                },
                (None, None) => Block::CodeBlock {
                    content: content(n),
                    syntax: CodeBlockSyntax::Tag,
                    span: NONE,
                },
                (lang, _) => Block::SrcBlock {
                    lang,
                    content: content(n),
                    span: NONE,
                },
            },
            node::BLOCKQUOTE if n.props.get_str(BLOCK_TYPE) == Some("verse") => Block::Verse {
                lines: self.verse(&n.children),
                syntax: match syntax {
                    Some("marker") => VerseSyntax::Marker,
                    _ => VerseSyntax::Tag,
                },
                span: NONE,
            },
            node::BLOCKQUOTE => Block::Blockquote {
                children: self.tagged(&n.children),
                syntax: block_syntax,
                span: NONE,
            },
            node::LIST => self.list(n),
            node::DEFINITION_LIST => self.definitions(n),
            node::HORIZONTAL_RULE => Block::HorizontalRule { span: NONE },
            node::RAW_BLOCK => match n.props.get_str(RAW) {
                Some("comment") => Block::Comment {
                    content: content(n),
                    syntax: match syntax {
                        Some("line") => CommentSyntax::Line,
                        _ => CommentSyntax::Tag,
                    },
                    span: NONE,
                },
                Some("evaluated") => Block::Evaluated {
                    source: content(n),
                    span: NONE,
                },
                Some("grid-table") => Block::GridTable {
                    content: content(n),
                    span: NONE,
                },
                _ => Block::LiteralBlock {
                    style: string(n, prop::FORMAT),
                    exact: n.props.get_bool(EXACT) == Some(true),
                    content: content(n),
                    span: NONE,
                },
            },
            node::TABLE => self.table(n),
            node::FOOTNOTE_DEF => {
                let (label, secondary) = self.note_label(n);
                Block::FootnoteDef {
                    label,
                    secondary,
                    children: self.item(&n.children),
                    span: NONE,
                }
            }
            node::DIV => return self.div(n, block_syntax, out),
            node::DOCUMENT | node::FIGURE => return out.extend(self.blocks(&n.children)),
            node::CAPTION => Block::Paragraph {
                inlines: self.inlines(&n.children),
                span: NONE,
            },
            kind => {
                self.warn(
                    WarningKind::UnsupportedNode(kind.to_owned()),
                    format!("Muse has no {kind}; only its content is written"),
                );
                if let Some(s) = n.props.get_str(prop::CONTENT) {
                    out.push(Block::Paragraph {
                        inlines: vec![text(s)],
                        span: NONE,
                    });
                }
                return out.extend(self.blocks(&n.children));
            }
        };
        let closer = match &block {
            Block::SrcBlock { content, .. } => content.contains("</src>"),
            Block::LiteralBlock { content, .. } => content.contains("</literal>"),
            Block::Comment { content, .. } => content.contains("</comment>"),
            Block::CodeBlock { content, .. } => {
                content.contains("</example>") && content.lines().any(|l| l.trim() == "}}}")
            }
            _ => false,
        };
        if closer {
            let kind = WarningKind::Simplified(n.kind.as_str().to_owned());
            self.warn(
                kind,
                "content includes the tag that ends the block early in Muse",
            );
        }
        out.push(block);
    }

    fn div(&mut self, n: &Node, syntax: BlockSyntax, out: &mut Vec<Block>) {
        let props = &n.props;
        if props.contains(prop::LAYOUT_PAGE_BREAK) {
            out.push(Block::PageBreak { span: NONE });
            return out.extend(self.blocks(&n.children));
        }
        // Innermost first. Muse has a tag for each, so they nest.
        let align = props
            .get_str(prop::STYLE_ALIGN)
            .filter(|a| is_paragraph_in(a));
        let as_div = props.get_str(SYNTAX) == Some("div");
        let mut attrs: Vec<(String, String)> = Vec::new();
        for (key, value) in props.iter() {
            let name = match key.as_str() {
                prop::ID => "id",
                prop::CLASSES => "class",
                DIR | LANG if !as_div => continue,
                key => match key.strip_prefix("html:") {
                    Some(name) if is_attribute(name) => name,
                    _ => continue,
                },
            };
            let PropValue::String(value) = value else {
                self.warn(
                    WarningKind::UnsupportedProperty(key.clone()),
                    format!("{key} isn't text; dropped"),
                );
                continue;
            };
            if value.contains(['"', '<', '>', '\n']) {
                self.warn(
                    WarningKind::Simplified(key.clone()),
                    format!(
                        "characters of {key} that Muse can't have in an attribute are replaced"
                    ),
                );
            }
            attrs.push((name.to_owned(), value.clone()));
        }
        // `id` and `class` first, then by name.
        attrs.sort_by_key(|(name, _)| (name != "id", name != "class", name.clone()));
        let mut regions = Vec::new();
        match &attrs[..] {
            [(name, class)] if !as_div && name == "class" && class == "biblio" => {
                regions.push(RegionKind::Biblio);
            }
            [(name, class)] if !as_div && name == "class" && class == "play" => {
                regions.push(RegionKind::Play);
            }
            [] if !as_div => {}
            _ => regions.push(RegionKind::Div(attrs)),
        }
        if !as_div {
            regions.extend(self.language(n).map(RegionKind::Language));
            match props.get_str(DIR) {
                Some("rtl") => regions.push(RegionKind::RightToLeft),
                Some("ltr") => regions.push(RegionKind::LeftToRight),
                Some(_) => self.warn(
                    WarningKind::UnsupportedProperty(DIR.into()),
                    "unknown text direction; dropped",
                ),
                None => {}
            }
        }
        if align.is_none() && regions.is_empty() {
            return out.extend(self.blocks(&n.children));
        }
        let mut children = self.tagged(&n.children);
        match align {
            Some("center") => {
                children = vec![Block::CenteredBlock {
                    children,
                    syntax,
                    span: NONE,
                }];
            }
            Some(_) => {
                children = vec![Block::RightBlock {
                    children,
                    syntax,
                    span: NONE,
                }];
            }
            None => {}
        }
        for kind in regions {
            children = vec![Block::Region {
                kind,
                children,
                span: NONE,
            }];
        }
        out.extend(children);
    }

    /// The language of a node, if Muse can tag it.
    fn language(&mut self, n: &Node) -> Option<String> {
        let lang = string(n, LANG)?;
        if is_language(&lang) {
            return Some(lang);
        }
        self.warn(
            WarningKind::UnsupportedProperty(LANG.into()),
            format!("{lang:?} can't be a language tag in Muse; dropped"),
        );
        None
    }

    /// The id of a node, if Muse can have an anchor with this name.
    fn anchor_name(&mut self, n: &Node) -> Option<String> {
        let name = string(n, prop::ID)?;
        let valid = anchor_name(name.as_bytes(), 0) == Some(name.len());
        if valid && !self.one_line && !(self.in_item && n.kind.as_str() == node::HEADING) {
            return Some(name);
        }
        self.warn(
            WarningKind::UnsupportedProperty(prop::ID.into()),
            format!("no place for an anchor named {name:?}; dropped"),
        );
        None
    }

    fn list(&mut self, n: &Node) -> Block {
        let kind = if n.props.get_bool(prop::ORDERED) == Some(true) {
            let start = n.props.get_int(prop::START).unwrap_or(1);
            let start = u32::try_from(start).unwrap_or(1);
            let style = match n.props.get_str(prop::LIST_STYLE) {
                Some("lower-alpha") => NumberStyle::LowerAlpha,
                Some("upper-alpha") => NumberStyle::UpperAlpha,
                Some("lower-roman") => NumberStyle::LowerRoman,
                Some("upper-roman") => NumberStyle::UpperRoman,
                _ => NumberStyle::Decimal,
            };
            if label(style, start).is_some_and(|l| starts(style, start, &l)) {
                ListKind::Ordered { style, start }
            } else {
                self.warn(
                    WarningKind::Simplified(prop::LIST_STYLE.into()),
                    "a Muse list can't start at this letter or Roman numeral; numbered instead",
                );
                ListKind::Ordered {
                    style: NumberStyle::Decimal,
                    start,
                }
            }
        } else {
            ListKind::Bullet
        };
        let nested = nested_indent(kind);
        let mut items = Vec::new();
        for child in &n.children {
            let children = if child.kind.as_str() == node::LIST_ITEM {
                self.check(child);
                self.within(true, nested, &child.children)
            } else {
                self.within(true, nested, std::slice::from_ref(child))
            };
            items.push(ListItem {
                children,
                span: NONE,
            });
        }
        Block::List {
            kind,
            indent: self.indent(n),
            items,
            span: NONE,
        }
    }

    fn definitions(&mut self, n: &Node) -> Block {
        let mut items: Vec<DefinitionItem> = Vec::new();
        for child in &n.children {
            if matches!(
                child.kind.as_str(),
                node::DEFINITION_TERM | node::DEFINITION_DESC
            ) {
                self.check(child);
            }
            if child.kind.as_str() == node::DEFINITION_TERM {
                items.push(DefinitionItem {
                    term: self.line(&child.children),
                    descriptions: Vec::new(),
                    span: NONE,
                });
                continue;
            }
            let description = if child.kind.as_str() == node::DEFINITION_DESC {
                self.item(&child.children)
            } else {
                self.item(std::slice::from_ref(child))
            };
            if items.is_empty() {
                items.push(DefinitionItem {
                    term: Vec::new(),
                    descriptions: Vec::new(),
                    span: NONE,
                });
            }
            if let Some(item) = items.last_mut() {
                item.descriptions.push(description);
            }
        }
        Block::DefinitionList {
            indent: self.indent(n),
            items,
            span: NONE,
        }
    }

    fn verse(&mut self, stanzas: &[Node]) -> Vec<VerseLine> {
        let mut lines = Vec::new();
        for (i, stanza) in stanzas.iter().enumerate() {
            if i > 0 {
                lines.push(VerseLine {
                    indent: 0,
                    inlines: Vec::new(),
                    span: NONE,
                });
            }
            if stanza.children.is_empty() {
                continue;
            }
            let is_break =
                |n: &Node| matches!(n.kind.as_str(), node::LINE_BREAK | node::SOFT_BREAK);
            for line in stanza.children.split(is_break) {
                let mut inlines = self.line(line);
                let mut indent = 0;
                if let Some(Inline::Text(s, _)) = inlines.first_mut() {
                    let rest = s.trim_start_matches('\u{a0}');
                    indent = s[..s.len() - rest.len()].chars().count();
                    *s = rest.to_owned();
                }
                if matches!(inlines.first(), Some(Inline::Text(s, _)) if s.is_empty()) {
                    inlines.remove(0);
                }
                lines.push(VerseLine {
                    indent,
                    inlines,
                    span: NONE,
                });
            }
        }
        lines
    }

    fn table(&mut self, n: &Node) -> Block {
        let mut rows = Vec::new();
        self.rows(&n.children, false, &mut rows);
        Self::separators(n, &mut rows);
        let mut nodes = Vec::new();
        row_nodes(&n.children, &mut nodes);
        let has_columns = |n: &Node| n.props.contains(ALIGNMENT);
        if !has_columns(n) && !nodes.iter().any(|n| has_columns(n)) {
            self.align_columns(&nodes, &mut rows);
        }
        Block::Table { rows, span: NONE }
    }

    /// Write the alignment of cells as a row that applies to whole columns.
    fn align_columns(&mut self, nodes: &[&Node], rows: &mut Vec<TableRow>) {
        let align = |cell: &Node| match cell.props.get_str(prop::STYLE_ALIGN) {
            Some("left") => ColumnAlign::Left,
            Some("right") => ColumnAlign::Right,
            Some("center") => ColumnAlign::Center,
            _ => ColumnAlign::Unspecified,
        };
        // The row can also go below the header, and then leaves it out.
        let below = rows.first().is_some_and(|r| r.kind == RowKind::Header)
            && nodes.len() > 1
            && nodes[0]
                .children
                .iter()
                .all(|c| align(c) == ColumnAlign::Unspecified);
        let mut columns: Vec<ColumnAlign> = Vec::new();
        let mut mixed = false;
        for (r, row) in nodes.iter().skip(usize::from(below)).enumerate() {
            for (i, cell) in row.children.iter().enumerate() {
                let align = align(cell);
                match columns.get(i) {
                    None => {
                        mixed |= r > 0 && align != ColumnAlign::Unspecified;
                        columns.push(align);
                    }
                    Some(column) => mixed |= *column != align,
                }
            }
        }
        if mixed {
            self.warn(
                WarningKind::Simplified(prop::STYLE_ALIGN.into()),
                "Muse can only align whole columns; the alignment of their first cells is used",
            );
        }
        if columns.iter().any(|c| *c != ColumnAlign::Unspecified) {
            let row = TableRow {
                kind: RowKind::Alignment(columns),
                cells: Vec::new(),
                span: NONE,
            };
            rows.insert(usize::from(below), row);
        }
    }

    /// Restore the alignment row and rules that come before a row.
    fn separators(n: &Node, rows: &mut Vec<TableRow>) {
        let mut push = |kind| {
            rows.push(TableRow {
                kind,
                cells: Vec::new(),
                span: NONE,
            });
        };
        if let Some(names) = n.props.get_str(ALIGNMENT) {
            let columns = names.split(',').map(|name| match name {
                "left" => ColumnAlign::Left,
                "right" => ColumnAlign::Right,
                "center" => ColumnAlign::Center,
                name => match name.parse() {
                    Ok(percent) => ColumnAlign::Width(percent),
                    Err(_) => ColumnAlign::Unspecified,
                },
            });
            push(RowKind::Alignment(columns.collect()));
        }
        for _ in 0..n.props.get_int(RULES).unwrap_or(0) {
            push(RowKind::Rule);
        }
    }

    fn rows(&mut self, nodes: &[Node], footer: bool, rows: &mut Vec<TableRow>) {
        for n in nodes {
            match n.kind.as_str() {
                node::TABLE_HEAD | node::TABLE_BODY => self.rows(&n.children, false, rows),
                node::TABLE_FOOT => self.rows(&n.children, true, rows),
                node::CAPTION => {
                    Self::separators(n, rows);
                    let inlines = self.cell(&n.children);
                    rows.push(TableRow {
                        kind: RowKind::Caption,
                        cells: vec![TableCell {
                            inlines,
                            span: NONE,
                        }],
                        span: NONE,
                    });
                }
                _ => {
                    self.check(n);
                    Self::separators(n, rows);
                    let is_header = |c: &Node| c.kind.as_str() == node::TABLE_HEADER;
                    let kind = if footer || n.props.get_str(ROW) == Some("footer") {
                        RowKind::Footer
                    } else if !n.children.is_empty() && n.children.iter().all(is_header) {
                        RowKind::Header
                    } else {
                        RowKind::Body
                    };
                    let mut cells = Vec::new();
                    for cell in &n.children {
                        self.check(cell);
                        for span in [prop::COLSPAN, prop::ROWSPAN] {
                            if cell.props.get_int(span).unwrap_or(1) > 1 {
                                let kind = WarningKind::UnsupportedProperty(span.into());
                                self.warn(kind, "Muse cells can't span columns or rows");
                            }
                        }
                        cells.push(TableCell {
                            inlines: self.cell(&cell.children),
                            span: NONE,
                        });
                    }
                    rows.push(TableRow {
                        kind,
                        cells,
                        span: NONE,
                    });
                }
            }
        }
    }

    /// Cells hold a single line, so blocks in them are joined by `<br>`.
    fn cell(&mut self, nodes: &[Node]) -> Vec<Inline> {
        if nodes.iter().all(is_inline) {
            return self.line(nodes);
        }
        let mut out = Vec::new();
        for n in nodes {
            if !out.is_empty() {
                out.push(Inline::LineBreak(NONE));
            }
            if is_inline(n) {
                out.extend(self.line(std::slice::from_ref(n)));
            } else if n.children.iter().all(is_inline) && !n.children.is_empty() {
                if n.kind.as_str() != node::PARAGRAPH {
                    let kind = WarningKind::Simplified(n.kind.as_str().to_owned());
                    self.warn(kind, "Muse cells can only hold text");
                }
                out.extend(self.line(&n.children));
            } else {
                let kind = WarningKind::Simplified(n.kind.as_str().to_owned());
                self.warn(kind, "Muse cells can only hold text");
                let mut s = String::new();
                words(n, &mut s);
                if n.children.is_empty() {
                    out.push(text(&s));
                } else {
                    out.extend(self.cell(&n.children));
                }
            }
        }
        out
    }

    fn inlines(&mut self, nodes: &[Node]) -> Vec<Inline> {
        let mut out = Vec::new();
        for (i, n) in nodes.iter().enumerate() {
            let alnum = |n: &Node, last: bool| {
                let s = n.props.get_str(prop::CONTENT).unwrap_or("");
                let c = if last {
                    s.chars().next_back()
                } else {
                    s.chars().next()
                };
                n.kind.as_str() == node::TEXT && c.is_some_and(char::is_alphanumeric)
            };
            let in_word = (i > 0 && alnum(&nodes[i - 1], true))
                || nodes.get(i + 1).is_some_and(|n| alnum(n, false));
            self.inline(n, in_word, &mut out);
        }
        out
    }

    fn inline(&mut self, n: &Node, in_word: bool, out: &mut Vec<Inline>) {
        self.check(n);
        // Punctuation only marks up whole words.
        let syntax = if in_word || n.props.get_str(SYNTAX) == Some("tag") {
            MarkupSyntax::Tag
        } else {
            MarkupSyntax::Punctuation
        };
        let inline = match n.kind.as_str() {
            node::TEXT if n.props.get_str(SPAN) == Some("nbsp") => Inline::NonBreakingSpace(NONE),
            node::TEXT => text(n.props.get_str(prop::CONTENT).unwrap_or("")),
            node::STRONG => Inline::Bold(self.inlines(&n.children), syntax, NONE),
            node::EMPHASIS => Inline::Italic(self.inlines(&n.children), syntax, NONE),
            node::CODE => {
                self.check_raw(node::CODE, &content(n), "code");
                Inline::Code(content(n), syntax, NONE)
            }
            node::UNDERLINE => Inline::Underline(self.inlines(&n.children), NONE),
            node::STRIKEOUT => Inline::Strikethrough(self.inlines(&n.children), NONE),
            node::SUPERSCRIPT => Inline::Superscript(self.inlines(&n.children), NONE),
            node::SUBSCRIPT => Inline::Subscript(self.inlines(&n.children), NONE),
            node::SMALL_CAPS => Inline::Span {
                kind: SpanKind::SmallCaps,
                children: self.inlines(&n.children),
                span: NONE,
            },
            node::SOFT_BREAK => Inline::SoftBreak(NONE),
            node::LINE_BREAK => Inline::LineBreak(NONE),
            node::LINK => self.link(n),
            node::IMAGE => self.image(n),
            node::FOOTNOTE_REF => {
                let (label, secondary) = self.note_label(n);
                Inline::FootnoteRef {
                    label,
                    secondary,
                    span: NONE,
                }
            }
            node::RAW_INLINE if n.props.get_str(RAW) == Some("evaluated") => Inline::Evaluated {
                source: content(n),
                span: NONE,
            },
            node::RAW_INLINE => {
                self.check_raw(node::RAW_INLINE, &content(n), "literal");
                Inline::Literal {
                    style: string(n, prop::FORMAT),
                    exact: n.props.get_bool(EXACT) == Some(true),
                    content: content(n),
                    span: NONE,
                }
            }
            MATH => {
                let source = string(n, MATH_SOURCE).unwrap_or_default();
                self.check_raw(MATH, &source, "math");
                Inline::Math(source, NONE)
            }
            node::CITE => {
                let mut s = String::new();
                words(n, &mut s);
                self.check_raw(node::CITE, &s, "cite");
                Inline::Cite {
                    kind: string(n, CITE_TYPE),
                    content: s,
                    span: NONE,
                }
            }
            node::SPAN => return self.span(n, out),
            kind => {
                self.warn(
                    WarningKind::UnsupportedNode(kind.to_owned()),
                    format!("Muse has no {kind}; only its content is written"),
                );
                if let Some(s) = n.props.get_str(prop::CONTENT) {
                    out.push(text(s));
                }
                return out.extend(self.inlines(&n.children));
            }
        };
        out.push(inline);
    }

    fn link(&mut self, n: &Node) -> Inline {
        let url = string(n, prop::URL).unwrap_or_default();
        let is_url = |c: &Node| {
            c.kind.as_str() == node::TEXT && c.props.get_str(prop::CONTENT) == Some(url.as_str())
        };
        let children = if matches!(&n.children[..], [only] if is_url(only)) {
            Vec::new()
        } else {
            self.line(&n.children)
        };
        Inline::Link {
            url,
            children,
            span: NONE,
        }
    }

    fn image(&mut self, n: &Node) -> Inline {
        let src = string(n, prop::URL).unwrap_or_default();
        if image_target(&src).is_none() {
            let kind = WarningKind::Simplified(node::IMAGE.into());
            self.warn(
                kind,
                format!("{src} doesn't end like an image in Muse; reads back as a link"),
            );
        }
        let children = if n.children.is_empty() {
            let alt = n.props.get_str(prop::ALT).filter(|a| !a.is_empty());
            alt.map(text).into_iter().collect()
        } else {
            self.line(&n.children)
        };
        Inline::Image {
            src,
            options: string(n, OPTIONS),
            children,
            span: NONE,
        }
    }

    fn span(&mut self, n: &Node, out: &mut Vec<Inline>) {
        out.extend(
            self.anchor_name(n)
                .map(|name| Inline::Anchor { name, span: NONE }),
        );
        if let Some(ruby) = string(n, RUBY) {
            let mut base = String::new();
            words(n, &mut base);
            if base.contains('|') {
                self.warn(
                    WarningKind::Simplified(RUBY.into()),
                    "a | in the base of a ruby annotation ends it early in Muse",
                );
            }
            self.check_raw(node::SPAN, &format!("{base}{ruby}"), "ruby");
            return out.push(Inline::Ruby {
                base,
                text: ruby,
                span: NONE,
            });
        }
        // Innermost first. Muse has a tag for each, so they nest.
        let mut kinds = Vec::new();
        if n.props.get_str(SPAN) == Some("sans-serif") {
            kinds.push(SpanKind::SansSerif);
        }
        kinds.extend(string(n, prop::CLASSES).map(SpanKind::Class));
        kinds.extend(self.language(n).map(SpanKind::Language));
        match n.props.get_str(DIR) {
            Some("rtl") => kinds.push(SpanKind::RightToLeft),
            Some("ltr") => kinds.push(SpanKind::LeftToRight),
            Some(_) => self.warn(
                WarningKind::UnsupportedProperty(DIR.into()),
                "unknown text direction; dropped",
            ),
            None => {}
        }
        let mut children = self.inlines(&n.children);
        for kind in kinds {
            children = vec![Inline::Span {
                kind,
                children,
                span: NONE,
            }];
        }
        out.extend(children);
    }
}

/// The rows of a table that hold cells.
fn row_nodes<'n>(nodes: &'n [Node], out: &mut Vec<&'n Node>) {
    for n in nodes {
        match n.kind.as_str() {
            node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT => row_nodes(&n.children, out),
            node::CAPTION => {}
            _ => out.push(n),
        }
    }
}

/// Whether the second of two blocks would continue the first.
fn run_together(a: &Block, b: &Block) -> bool {
    let list = |block: &Block| match block {
        Block::List {
            kind,
            indent,
            items,
            ..
        } => {
            let count = u32::try_from(items.len()).unwrap_or(u32::MAX);
            let last = match kind {
                ListKind::Ordered { start, .. } => start.saturating_add(count.saturating_sub(1)),
                ListKind::Bullet => 0,
            };
            Some((Some(*kind), last, *indent))
        }
        Block::DefinitionList { indent, .. } => Some((None, 0, *indent)),
        _ => None,
    };
    let (Some((kind, last, indent)), Some((next, _, next_indent))) = (list(a), list(b)) else {
        return false;
    };
    next_indent > indent + 1 || (next_indent + 1 >= indent && joins(kind, last, next))
}

fn is_language(code: &str) -> bool {
    !code.is_empty() && code.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-')
}
