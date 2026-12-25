use std::collections::{HashMap, HashSet};

use rescribe_core::{
    ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue, Severity,
    WarningKind,
};
use rescribe_std::{node, prop};

use super::{props, shown_url};
use crate::emit::add_brackets;
use crate::inline::acronym_len;
use crate::syntax;
use crate::{
    Align, Block, BlockAttrs, DefinitionItem, DefinitionStyle, Inline, ListItem, PhraseKind,
    RowGroup, RowGroupKind, Span, TableCaption, TableCell, TableRow, TextileDoc, VAlign,
};

/// Emit a document as Textile markup.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document as Textile markup with custom options.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut w = Converter::default();
    for (key, _) in doc.metadata.iter() {
        w.lost_property(key);
    }
    let textile = TextileDoc {
        blocks: w.blocks(&doc.content.children),
        span: Span::NONE,
    };
    let output = crate::emit::emit(&textile).into_bytes();
    Ok(ConversionResult::with_warnings(output, w.warnings))
}

const NONE: Span = Span::NONE;

/// Properties that some node is translated from.
const KNOWN: &[&str] = &[
    prop::LEVEL,
    prop::ORDERED,
    prop::LANGUAGE,
    prop::URL,
    prop::TITLE,
    prop::ALT,
    prop::CONTENT,
    prop::ID,
    prop::CLASSES,
    prop::START,
    prop::TIGHT,
    prop::FORMAT,
    prop::LABEL,
    prop::ALIGN,
    prop::COLSPAN,
    prop::ROWSPAN,
    prop::STYLE_ALIGN,
    "style",
    "lang",
];

#[derive(Default)]
struct Converter {
    warnings: Vec<FidelityWarning>,
    /// Endnote labels by the label they were made from.
    labels: HashMap<String, String>,
    used_labels: HashSet<String>,
    /// The phrases that are open, within the open link if there is one.
    phrases: Vec<PhraseKind>,
    in_link: bool,
}

fn string(node: &Node, key: &str) -> Option<String> {
    match node.props.get(key)? {
        PropValue::String(s) => Some(s.clone()),
        PropValue::List(items) => {
            let items: Vec<_> = items
                .iter()
                .filter_map(|v| match v {
                    PropValue::String(s) => Some(s.as_str()),
                    _ => None,
                })
                .collect();
            Some(items.join(" "))
        }
        _ => None,
    }
}

fn flag(node: &Node, key: &str) -> bool {
    node.props.get_bool(key).unwrap_or(false)
}

fn number<T: TryFrom<i64>>(node: &Node, key: &str) -> Option<T> {
    node.props.get_int(key).and_then(|n| n.try_into().ok())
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
    )
}

impl Converter {
    fn warn(&mut self, severity: Severity, kind: WarningKind, message: String) {
        self.warnings
            .push(FidelityWarning::new(severity, kind, message));
    }

    fn lost_property(&mut self, key: &str) {
        let message = format!("Textile has no way to express `{key}`");
        self.warn(
            Severity::Minor,
            WarningKind::UnsupportedProperty(key.into()),
            message,
        );
    }

    fn lost_node(&mut self, kind: &str, message: &str) {
        self.warn(
            Severity::Major,
            WarningKind::UnsupportedNode(kind.into()),
            format!("`{kind}`: {message}"),
        );
    }

    fn check_props(&mut self, node: &Node) {
        for (key, _) in node.props.iter() {
            if !KNOWN.contains(&key.as_str()) && !key.starts_with("textile:") {
                self.lost_property(key);
            }
        }
    }

    fn attrs(&mut self, node: &Node) -> BlockAttrs {
        let align = string(node, prop::STYLE_ALIGN).or_else(|| string(node, prop::ALIGN));
        let value = |key| string(node, key).filter(|s| !s.is_empty());
        let attrs = BlockAttrs {
            class: value(prop::CLASSES),
            id: value(prop::ID),
            style: value("style"),
            lang: value("lang"),
            align: align.as_deref().and_then(Align::from_name),
            valign: string(node, props::VALIGN)
                .as_deref()
                .and_then(VAlign::from_name),
            indent_left: number(node, props::INDENT_LEFT).unwrap_or(0),
            indent_right: number(node, props::INDENT_RIGHT).unwrap_or(0),
        };
        self.check_attrs(&attrs);
        attrs
    }

    fn check_attrs(&mut self, attrs: &BlockAttrs) {
        if !syntax::are_writable(attrs) {
            let message = "brackets, `#` or line breaks removed from an attribute";
            let kind = WarningKind::Simplified("attributes".into());
            self.warn(Severity::Minor, kind, message.into());
        }
    }

    /// Attributes where there can be neither alignment nor padding.
    fn inline_attrs(&mut self, node: &Node) -> BlockAttrs {
        let all = self.attrs(node);
        let attrs = BlockAttrs {
            align: None,
            valign: None,
            indent_left: 0,
            indent_right: 0,
            ..all.clone()
        };
        if attrs != all {
            self.lost_property(prop::ALIGN);
        }
        attrs
    }

    /// Put a list's attributes on its first item, where they are written. The
    /// item's own, if any, become the list's when it has none.
    fn list_attrs(&mut self, list: &Node, first: Option<&mut BlockAttrs>) {
        let attrs = self.inline_attrs(list);
        if let Some(first) = first {
            if !first.is_empty() {
                let kind = WarningKind::Simplified(list.kind.as_str().into());
                let message = "a first item's attributes are its list's";
                self.warn(Severity::Minor, kind, message.into());
            }
            if !attrs.is_empty() {
                *first = attrs;
            }
        }
    }

    /// Check text that is written between parentheses.
    fn title(&mut self, title: Option<String>) -> Option<String> {
        if let Some(title) = &title
            && (title.contains(')') || title.split('\n').any(syntax::is_blank))
        {
            let kind = WarningKind::Simplified(prop::TITLE.into());
            let message = "a title can't contain `)` or blank lines";
            self.warn(Severity::Minor, kind, message.into());
        }
        title
    }

    /// Check content that is written without escaping.
    fn verbatim(&mut self, kind: &str, content: Option<String>) -> String {
        let content = content.unwrap_or_default();
        if syntax::changes_verbatim(&content) {
            let kind = WarningKind::Simplified(kind.into());
            let message = "white space changed so that the content isn't read as something else";
            self.warn(Severity::Minor, kind, message.into());
        }
        content
    }

    /// Textile numbers its footnotes; other labels make endnotes, in `Err`.
    fn note_label(&mut self, label: &str) -> Result<String, String> {
        if !label.is_empty() && label.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(label.into());
        }
        if let Some(known) = self.labels.get(label) {
            return Err(known.clone());
        }
        let wanted = label.strip_prefix('#').unwrap_or(label);
        let valid: String = wanted
            .chars()
            .map(|c| {
                if c.is_whitespace() || "%<*!@#^([{].".contains(c) {
                    '-'
                } else {
                    c
                }
            })
            .collect();
        let base = if valid.is_empty() { "note" } else { &valid };
        let mut unique = base.to_string();
        let mut n = 1;
        while !self.used_labels.insert(unique.clone()) {
            n += 1;
            unique = format!("{base}-{n}");
        }
        if unique != wanted {
            let kind = WarningKind::Simplified(prop::LABEL.into());
            self.warn(
                Severity::Minor,
                kind,
                format!("note label `{label}` written `{unique}`"),
            );
        }
        self.labels.insert(label.into(), unique.clone());
        Err(unique)
    }

    /// Inline nodes among the blocks are put into paragraphs.
    fn blocks(&mut self, nodes: &[Node]) -> Vec<Block> {
        let mut out = Vec::new();
        for run in nodes.chunk_by(|a, b| is_inline(a) && is_inline(b)) {
            if is_inline(&run[0]) {
                out.push(Block::Paragraph {
                    inlines: self.inlines(run),
                    attrs: BlockAttrs::default(),
                    bare: false,
                    span: NONE,
                });
            } else {
                self.block(&run[0], &mut out);
            }
        }
        out
    }

    /// Blocks of a quotation, item or cell, which can't hold all kinds.
    fn nested(&mut self, parent: &str, nodes: &[Node]) -> Vec<Block> {
        let blocks = self.blocks(nodes);
        let in_quote = parent == node::BLOCKQUOTE;
        let in_cell = matches!(parent, node::TABLE_CELL | node::TABLE_HEADER);
        let fits = |(i, b): (usize, &Block)| match b {
            // Without a blank line before it, a paragraph continues the last.
            Block::Paragraph { attrs, bare, .. } => {
                attrs.is_empty() && !bare && (in_quote || i == 0)
            }
            Block::List { .. } => true,
            Block::DefinitionList { style, .. } => {
                in_quote || *style == DefinitionStyle::Textile || in_cell && i + 1 == blocks.len()
            }
            Block::LinkAlias { .. } => !in_cell,
            Block::Table { .. } | Block::HorizontalRule { .. } => in_quote,
            _ => false,
        };
        if !blocks.iter().enumerate().all(fits) {
            let message = format!("blocks within `{parent}` written as lines of its text");
            self.warn(
                Severity::Major,
                WarningKind::Simplified(parent.into()),
                message,
            );
        }
        blocks
    }

    fn block(&mut self, n: &Node, out: &mut Vec<Block>) {
        self.check_props(n);
        let span = NONE;
        let kind = n.kind.as_str();
        out.push(match kind {
            node::PARAGRAPH => {
                let attrs = self.attrs(n);
                Block::Paragraph {
                    inlines: self.inlines(&n.children),
                    bare: flag(n, props::BARE) && attrs.is_empty(),
                    attrs,
                    span,
                }
            }
            node::DIV if flag(n, props::BARE) => Block::Paragraph {
                inlines: self.inlines(&n.children),
                attrs: BlockAttrs::default(),
                bare: true,
                span,
            },
            node::HEADING => Block::Heading {
                level: number::<u8>(n, prop::LEVEL).unwrap_or(1).clamp(1, 6),
                inlines: self.inlines(&n.children),
                attrs: self.attrs(n),
                span,
            },
            node::CODE_BLOCK => {
                let mut attrs = self.attrs(n);
                if let Some(language) = string(n, prop::LANGUAGE).filter(|s| !s.is_empty()) {
                    // `bc(language).` is the convention, but the class may be
                    // taken, or the language not be a valid one.
                    let class = BlockAttrs {
                        class: Some(language.clone()),
                        ..BlockAttrs::default()
                    };
                    if attrs.class.is_none() && syntax::are_valid(&class) {
                        attrs.class = Some(language);
                    } else {
                        if attrs.lang.is_some() {
                            self.lost_property("lang");
                        }
                        attrs.lang = Some(language);
                    }
                    self.check_attrs(&attrs);
                }
                Block::CodeBlock {
                    content: self.verbatim(kind, string(n, prop::CONTENT)),
                    preformatted: flag(n, props::PREFORMATTED),
                    attrs,
                    span,
                }
            }
            node::BLOCKQUOTE => Block::Blockquote {
                blocks: self.nested(kind, &n.children),
                attrs: self.attrs(n),
                cite: string(n, props::CITE_URL),
                extended: flag(n, props::EXTENDED),
                span,
            },
            node::LIST => {
                let mut items: Vec<_> = n.children.iter().map(|item| self.item(item)).collect();
                self.list_attrs(n, items.first_mut().map(|item| &mut item.attrs));
                if let Some(first) = items.first_mut() {
                    first.number = if flag(n, props::CONTINUED) {
                        Some("_".into())
                    } else {
                        let start = number::<u64>(n, prop::START).map(|n| n.to_string());
                        start.or_else(|| string(n, props::NUMBER))
                    };
                }
                Block::List {
                    ordered: flag(n, prop::ORDERED),
                    items,
                    span,
                }
            }
            node::TABLE => self.table(n),
            node::HORIZONTAL_RULE => Block::HorizontalRule { span },
            node::FOOTNOTE_DEF => self.note(n),
            props::NOTE_LIST_NODE => {
                let char_of = |key| string(n, key).and_then(|s| s.chars().next());
                Block::NoteList {
                    attrs: self.attrs(n),
                    start: char_of(prop::START),
                    backlinks: char_of(props::BACKLINKS),
                    unreferenced: flag(n, props::UNREFERENCED),
                    span,
                }
            }
            node::DEFINITION_LIST => self.definitions(n),
            props::LINK_ALIAS_NODE => Block::LinkAlias {
                name: string(n, prop::LABEL).unwrap_or_default(),
                url: string(n, prop::URL).unwrap_or_default(),
                span,
            },
            props::COMMENT_NODE => Block::Comment {
                content: self.verbatim(kind, string(n, prop::CONTENT)),
                span,
            },
            node::RAW_BLOCK => {
                let content = string(n, prop::CONTENT);
                match string(n, prop::FORMAT).as_deref() {
                    Some("html") if content.as_deref().is_some_and(syntax::is_html_block) => {
                        Block::Html {
                            content: content.unwrap_or_default(),
                            span,
                        }
                    }
                    Some("textile" | "html") => Block::Raw {
                        content: self.verbatim(kind, content),
                        span,
                    },
                    _ => return self.lost_node(kind, "raw content for another format left out"),
                }
            }
            _ => {
                if n.children.is_empty() {
                    return self.lost_node(kind, "left out");
                }
                self.lost_node(kind, "only its content is kept");
                return out.extend(self.blocks(&n.children));
            }
        });
    }

    fn item(&mut self, item: &Node) -> ListItem {
        self.check_props(item);
        ListItem {
            attrs: self.inline_attrs(item),
            number: string(item, props::NUMBER),
            blocks: self.nested(node::LIST_ITEM, &item.children),
            span: NONE,
        }
    }

    fn definitions(&mut self, n: &Node) -> Block {
        let redcloth = flag(n, props::REDCLOTH);
        let mut items = Vec::new();
        for item in &n.children {
            self.check_props(item);
            let blocks = self.nested(item.kind.as_str(), &item.children);
            let is_term = item.kind.as_str() == node::DEFINITION_TERM;
            if redcloth && !matches!(blocks[..], [] | [Block::Paragraph { .. }]) {
                let kind = item.kind.as_str();
                let message = "blocks written as lines of its text";
                self.warn(
                    Severity::Major,
                    WarningKind::Simplified(kind.into()),
                    message.into(),
                );
            }
            items.push(DefinitionItem {
                is_term,
                attrs: self.inline_attrs(item),
                blocks,
                span: NONE,
            });
        }
        let has_attrs = if redcloth {
            items
                .iter()
                .any(|item| !item.is_term && !item.attrs.is_empty())
                || !self.inline_attrs(n).is_empty()
        } else {
            self.list_attrs(n, items.first_mut().map(|item| &mut item.attrs));
            false
        };
        if has_attrs {
            let kind = WarningKind::Simplified(node::DEFINITION_LIST.into());
            let message = "only terms can have attributes in a list of this style";
            self.warn(Severity::Minor, kind, message.into());
        }
        Block::DefinitionList {
            style: if redcloth {
                DefinitionStyle::RedCloth
            } else {
                DefinitionStyle::Textile
            },
            items,
            span: NONE,
        }
    }

    fn note(&mut self, n: &Node) -> Block {
        let label = string(n, prop::LABEL).unwrap_or_default();
        let (inlines, span) = (self.inlines(&n.children), NONE);
        match self.note_label(&label) {
            Ok(label) => Block::FootnoteDef {
                label,
                attrs: self.attrs(n),
                inlines,
                span,
            },
            Err(label) => Block::NoteDef {
                label,
                backlinks: string(n, props::BACKLINKS).and_then(|s| s.chars().next()),
                attrs: self.inline_attrs(n),
                inlines,
                span,
            },
        }
    }

    fn table(&mut self, n: &Node) -> Block {
        let mut rows = Vec::new();
        let mut caption = None;
        for child in &n.children {
            self.check_props(child);
            let kind = match child.kind.as_str() {
                node::TABLE_HEAD => RowGroupKind::Head,
                node::TABLE_BODY => RowGroupKind::Body,
                node::TABLE_FOOT => RowGroupKind::Foot,
                node::CAPTION => {
                    caption = Some(TableCaption {
                        attrs: self.attrs(child),
                        inlines: self.inlines(&child.children),
                        span: NONE,
                    });
                    continue;
                }
                _ => {
                    rows.push(self.row(child));
                    continue;
                }
            };
            let first = rows.len();
            rows.extend(child.children.iter().map(|row| self.row(row)));
            if rows.len() == first {
                rows.push(TableRow::default());
            }
            rows[first].group = Some(RowGroup {
                kind,
                attrs: self.attrs(child),
            });
        }
        Block::Table {
            attrs: self.attrs(n),
            summary: string(n, props::SUMMARY),
            caption,
            columns: string(n, props::COLUMNS),
            rows,
            span: NONE,
        }
    }

    fn row(&mut self, row: &Node) -> TableRow {
        let cells = row.children.iter().map(|cell| {
            self.check_props(cell);
            TableCell {
                is_header: cell.kind.as_str() == node::TABLE_HEADER,
                attrs: self.attrs(cell),
                colspan: number(cell, prop::COLSPAN),
                rowspan: number(cell, prop::ROWSPAN),
                blocks: self.nested(cell.kind.as_str(), &cell.children),
                span: NONE,
            }
        });
        TableRow {
            cells: cells.collect(),
            attrs: self.attrs(row),
            group: None,
            span: NONE,
        }
    }

    fn inlines(&mut self, nodes: &[Node]) -> Vec<Inline> {
        let mut out = Vec::new();
        for n in nodes {
            let after_space = match out.last() {
                None | Some(Inline::LineBreak(_) | Inline::SoftBreak(_)) => true,
                Some(Inline::Text(s, _)) => s.ends_with([' ', '\t', '\n']),
                _ => false,
            };
            self.inline(n, &mut out);
            if after_space && matches!(out.last(), Some(Inline::FootnoteRef { .. })) {
                let message = "a footnote reference is only recognized directly after text";
                let kind = WarningKind::Simplified(node::FOOTNOTE_REF.into());
                self.warn(Severity::Minor, kind, message.into());
            }
        }
        add_brackets(&mut out);
        out
    }

    fn inline(&mut self, n: &Node, out: &mut Vec<Inline>) {
        self.check_props(n);
        let span = NONE;
        let content = || string(n, prop::CONTENT).unwrap_or_default();
        let bracketed = flag(n, props::BRACKETED);
        let other_delimiter = n.props.contains(props::DELIMITER);
        let phrase = match n.kind.as_str() {
            node::STRONG if other_delimiter => PhraseKind::Bold,
            node::STRONG => PhraseKind::Strong,
            node::EMPHASIS if other_delimiter => PhraseKind::Italic,
            node::EMPHASIS => PhraseKind::Emphasis,
            node::STRIKEOUT => PhraseKind::Deleted,
            node::UNDERLINE => PhraseKind::Inserted,
            node::SUPERSCRIPT => PhraseKind::Superscript,
            node::SUBSCRIPT => PhraseKind::Subscript,
            node::SPAN => {
                if let Some(acronym) = self.acronym(n) {
                    return out.push(acronym);
                }
                if n.props.contains(prop::TITLE) {
                    self.lost_property(prop::TITLE);
                }
                if flag(n, props::CITE) {
                    PhraseKind::Citation
                } else {
                    PhraseKind::Span
                }
            }
            _ => return self.other_inline(n, content(), bracketed, out),
        };
        if self.phrases.contains(&phrase) {
            self.lost_node(n.kind.as_str(), "within another; only its content is kept");
            return n.children.iter().for_each(|child| self.inline(child, out));
        }
        self.phrases.push(phrase);
        let mut children = self.inlines(&n.children);
        self.phrases.pop();
        if children.is_empty() {
            // Without content the delimiters would be text.
            return self.lost_node(n.kind.as_str(), "empty; left out");
        }
        // `**` next to `*` would be one run.
        let last = children.len() - 1;
        for i in [0, last] {
            if let Inline::Phrase {
                kind, bracketed, ..
            } = &mut children[i]
                && kind.delimiter()[..1] == phrase.delimiter()[..1]
            {
                *bracketed = true;
            }
        }
        let cite = string(n, props::CITE_URL);
        if cite
            .as_ref()
            .is_some_and(|url| !syntax::is_phrase_cite(url, phrase))
        {
            self.lost_property(props::CITE_URL);
        }
        out.push(Inline::Phrase {
            kind: phrase,
            attrs: self.inline_attrs(n),
            cite,
            bracketed,
            children,
            span,
        });
    }

    /// A span as an acronym, if it is one and its text looks like one.
    fn acronym(&mut self, n: &Node) -> Option<Inline> {
        let [child] = &n.children[..] else {
            return None;
        };
        let text = string(child, prop::CONTENT)?;
        let title = string(n, prop::TITLE).filter(|t| !t.is_empty())?;
        let (bytes, chars) = acronym_len(&text);
        let fits = flag(n, props::ABBR)
            && child.kind.as_str() == node::TEXT
            && bytes == text.len()
            && chars >= 3
            && text.starts_with(char::is_uppercase);
        fits.then(|| Inline::Acronym {
            text,
            title: self.title(Some(title)).unwrap_or_default(),
            span: NONE,
        })
    }

    fn link(&mut self, n: &Node, bracketed: bool, out: &mut Vec<Inline>) {
        let target = string(n, prop::URL).unwrap_or_default();
        let alias = string(n, props::ALIAS);
        let shown = shown_url(&target, alias.is_some()).to_string();
        let url = alias.unwrap_or(target);
        if url.is_empty() || self.in_link {
            self.lost_node(
                node::LINK,
                "without a URL or in another; only its content is kept",
            );
            return n.children.iter().for_each(|child| self.inline(child, out));
        }
        let attrs = self.inline_attrs(n);
        let title = self.title(string(n, prop::TITLE).filter(|t| !t.is_empty()));
        let children = match &n.children[..] {
            [image]
                if flag(n, props::IMAGE_LINK)
                    && image.kind.as_str() == node::IMAGE
                    && attrs.is_empty()
                    && title.is_none() =>
            {
                self.check_props(image);
                return out.extend(self.image(image, Some(url), bracketed));
            }
            [text]
                if flag(n, props::SELF_LINK)
                    && text.kind.as_str() == node::TEXT
                    && string(text, prop::CONTENT) == Some(shown) =>
            {
                Vec::new()
            }
            children => {
                let phrases = std::mem::take(&mut self.phrases);
                self.in_link = true;
                let children = self.inlines(children);
                self.in_link = false;
                self.phrases = phrases;
                if children.is_empty() {
                    let kind = WarningKind::Simplified(node::LINK.into());
                    let message = "a link without text shows its URL";
                    self.warn(Severity::Minor, kind, message.into());
                }
                children
            }
        };
        out.push(Inline::Link {
            url,
            title,
            attrs,
            bracketed,
            children,
            span: NONE,
        });
    }

    fn image(&mut self, n: &Node, href: Option<String>, bracketed: bool) -> Option<Inline> {
        let Some(url) = string(n, prop::URL).filter(|url| !url.is_empty()) else {
            self.lost_node(node::IMAGE, "without a URL; left out");
            return None;
        };
        Some(Inline::Image {
            url,
            alt: self.title(string(n, prop::ALT).filter(|alt| !alt.is_empty())),
            attrs: self.attrs(n),
            href,
            bracketed,
            span: NONE,
        })
    }

    fn other_inline(&mut self, n: &Node, content: String, bracketed: bool, out: &mut Vec<Inline>) {
        let span = NONE;
        let kind = n.kind.as_str();
        out.push(match kind {
            node::TEXT => Inline::Text(content, span),
            node::CODE => Inline::Code(content, span),
            node::LINK => return self.link(n, bracketed, out),
            node::IMAGE => return out.extend(self.image(n, None, bracketed)),
            node::LINE_BREAK => Inline::LineBreak(span),
            node::SOFT_BREAK => Inline::SoftBreak(span),
            node::FOOTNOTE_REF => {
                let linked = !flag(n, props::UNLINKED);
                match self.note_label(&string(n, prop::LABEL).unwrap_or_default()) {
                    Ok(label) => Inline::FootnoteRef {
                        label,
                        linked,
                        span,
                    },
                    Err(label) => Inline::NoteRef {
                        label,
                        attrs: self.inline_attrs(n),
                        linked,
                        span,
                    },
                }
            }
            node::RAW_INLINE => match string(n, prop::FORMAT).as_deref() {
                Some("html") if crate::syntax::is_html_inline(&content) => {
                    Inline::Html(content, span)
                }
                Some("textile" | "html") => Inline::Raw(content, span),
                _ => return self.lost_node(kind, "raw content for another format left out"),
            },
            _ => {
                let text = n.props.get_str(prop::CONTENT);
                self.lost_node(kind, "only its content is kept");
                if !out.is_empty() && !is_inline(n) && kind != node::PARAGRAPH {
                    out.push(Inline::LineBreak(span));
                }
                if let Some(text) = text {
                    out.push(Inline::Text(text.into(), span));
                }
                for child in &n.children {
                    self.inline(child, out);
                }
                return;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use rescribe_std::builder::*;

    use super::*;

    fn emit_str(doc: &Document) -> String {
        String::from_utf8(emit(doc).unwrap().value).unwrap()
    }

    #[test]
    fn writes_what_it_reads() {
        for input in [
            "h1(c). A *b* _c_ **d** [~e~]f",
            "p(x)>. \"a(t)\":al !b.png(c)!:http://x.org/ \"$\":al",
            "[al]http://x.org/",
            "#5 a\n## b\n# c",
            "bq.. a\n\nb",
            "bc(rust). fn main()",
            "bc[rust](x). a",
            "table. S\n|=. c\n|^.\n|_. a|\n|~.\n|\\2. b|",
            "a[1] b[#x]\n\nfn1. c\n\nnote#x. d\n\nnotelist:a.",
            "; a\n: b",
            "- a := b",
            "###. x",
            "ABC(def) ==<b>== <i>x</i>\ny\n z",
            "*(x) a\n*(y) b\n** c",
            ";(x) a\n: b\n:: c",
            "|* a\n* b|- c := d|\"e|f\":u|",
            "* \"x\":h\n[h]http://h.com/",
            "bc[c++]. a\n\nbc[c#]. b",
            "\"$\":http://x.org/a \"&#36;\":u !a.png!:http://x.org/ \"!a.png!\":u",
            "??:http://x.org/ T??",
            " a\n\n<div>\na\n</div>\n\n<hr />\n\np. <div>",
        ] {
            let output = emit(&super::super::parse(input).unwrap().value).unwrap();
            assert_eq!(output.warnings.len(), 0, "{input}: {:?}", output.warnings);
            let reparsed = crate::parse::parse(std::str::from_utf8(&output.value).unwrap());
            assert_eq!(
                crate::parse::parse(input).0.strip_spans(),
                reparsed.0.strip_spans(),
                "{input}"
            );
        }
    }

    #[test]
    fn loose_inlines_become_paragraphs() {
        let doc = doc(|d| d.bullet_list(|l| l.item(|i| i.text("one")).item(|i| i.text("two"))));
        assert_eq!(emit_str(&doc), "* one\n* two\n\n");
    }

    #[test]
    fn a_paragraph_of_line_breaks_stays_a_paragraph() {
        let doc = document(paragraph(Node::new(node::LINE_BREAK)));
        assert_eq!(emit_str(&doc), "p. <br />\n\n");
    }

    fn paragraph(inline: Node) -> Node {
        Node::new(node::PARAGRAPH).child(inline)
    }

    fn text(s: &str) -> Node {
        Node::new(node::TEXT).prop(prop::CONTENT, s)
    }

    fn document(block: Node) -> Document {
        Document::new().with_content(Node::new(node::DOCUMENT).child(block))
    }

    /// Kinds and text of the nodes, with neighboring text joined.
    fn outline(n: &Node) -> String {
        let own = n.props.get_str(prop::CONTENT).unwrap_or_default();
        if n.kind.as_str() == node::TEXT {
            return own.into();
        }
        let children: String = n.children.iter().map(outline).collect();
        format!("<{} {own}{children}>", n.kind.as_str())
    }

    #[test]
    fn text_that_looks_like_markup_stays_text() {
        let texts = [
            "ab**",
            "***",
            "ab***",
            "***ab",
            "ab__",
            "\u{65e5}__",
            "__a",
            "$",
            "*a*",
            "* a",
            "# a",
            "** a",
            "- a := b",
            "; a",
            ": a",
            ":x y",
            "a|b",
            "|a|",
            "(a)b",
            "{a}b",
            "[a]b",
            "h1. a",
            "p. a",
            "table. a",
            "_. a",
            "=. a",
            "\"a\":b",
            "!a!",
            "@a@",
            "==a==",
            "<b>",
            "<div>",
            "<hr />",
            "&amp;",
            "[1]",
            "[#a]",
            "[a]http://x.org/",
            "ABC(d)",
            "---",
            "a(b)",
            "notelist.",
            "note#a. b",
            "bq. a",
            "??a",
            "%a%",
            "?",
            "a\"",
            "a!",
            "a@",
            "a=",
            "$ a",
            ".a",
        ];
        let block = |kind: &str| Node::new(kind);
        for s in texts {
            let list =
                |item: &str| block(node::DEFINITION_LIST).child(Node::new(item).child(text(s)));
            let cell = block(node::TABLE_CELL).child(text(s));
            let row = block(node::TABLE_ROW)
                .child(cell)
                .child(block(node::TABLE_CELL).child(text(s)));
            let item = block(node::LIST_ITEM).child(paragraph(text(s)));
            let mut blocks = vec![
                paragraph(text(s)),
                block(node::HEADING).prop(prop::LEVEL, 1).child(text(s)),
                block(node::LIST).prop(prop::ORDERED, false).child(item),
                block(node::BLOCKQUOTE).child(paragraph(text(s))),
                block(node::TABLE).child(row),
                list(node::DEFINITION_TERM),
                list(node::DEFINITION_DESC),
            ];
            for kind in [
                node::STRONG,
                node::EMPHASIS,
                node::STRIKEOUT,
                node::UNDERLINE,
                node::SUPERSCRIPT,
                node::SUBSCRIPT,
                node::SPAN,
                node::LINK,
            ] {
                let mut inline = Node::new(kind).child(text(s));
                if kind == node::LINK {
                    inline = inline.prop(prop::URL, "http://x.org/");
                }
                blocks.push(paragraph(inline));
            }
            for block in blocks {
                let doc = document(block);
                let output = emit_str(&doc);
                let again = super::super::parse(&output).unwrap().value;
                assert_eq!(outline(&again.content), outline(&doc.content), "{output}");
            }
        }
    }

    #[test]
    fn note_labels_stay_distinct() {
        let mut converter = Converter::default();
        for (label, expected) in [
            ("a.b", "a-b"),
            ("a-b", "a-b-2"),
            ("a.b", "a-b"),
            ("#c", "c"),
        ] {
            assert_eq!(converter.note_label(label), Err(expected.to_string()));
        }
        assert_eq!(converter.note_label("7"), Ok("7".into()));
        assert_eq!(converter.warnings.len(), 2);
    }

    #[test]
    fn languages_are_kept() {
        for (language, expected) in [
            ("rust", "bc(rust). x"),
            ("c++", "bc[c++]. x"),
            ("c#", "bc[c#]. x"),
        ] {
            let code = Node::new(node::CODE_BLOCK)
                .prop(prop::LANGUAGE, language)
                .prop(prop::CONTENT, "x");
            let result = emit(&document(code)).unwrap();
            assert_eq!(result.value, format!("{expected}\n\n").into_bytes());
            assert_eq!(result.warnings.len(), 0);
        }
    }

    #[test]
    fn what_cannot_be_written_gives_a_warning() {
        let code = |content: &str| Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content);
        let strong = |child: Node| Node::new(node::STRONG).child(child);
        for block in [
            code("x\n\np. y"),
            code("\nx"),
            code("x").prop(prop::LANGUAGE, "a]+"),
            paragraph(text("x")).prop(prop::CLASSES, "a)b"),
            paragraph(strong(strong(text("x")))),
            paragraph(
                Node::new(node::SPAN)
                    .prop(prop::TITLE, "t")
                    .child(text("x")),
            ),
            paragraph(
                Node::new(node::IMAGE)
                    .prop(prop::URL, "u")
                    .prop(prop::ALT, "a)"),
            ),
            paragraph(Node::new(node::LINK).prop(prop::URL, "u")),
            Node::new(node::LIST).child(
                Node::new(node::LIST_ITEM)
                    .prop(prop::CLASSES, "c")
                    .child(paragraph(text("x"))),
            ),
        ] {
            let doc = document(block);
            assert_eq!(emit(&doc).unwrap().warnings.len(), 1, "{doc:?}");
        }
    }

    #[test]
    fn losses_are_reported() {
        let node = Node::new("div").child(
            Node::new(node::PARAGRAPH)
                .prop("style:color", "red")
                .child(Node::new(node::TEXT).prop(prop::CONTENT, "x")),
        );
        let doc = Document::new().with_content(Node::new(node::DOCUMENT).child(node));
        let result = emit(&doc).unwrap();
        assert_eq!(result.value, b"x\n\n");
        assert_eq!(result.warnings.len(), 2);
    }
}
