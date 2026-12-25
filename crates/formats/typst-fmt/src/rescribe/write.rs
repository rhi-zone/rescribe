//! `Document` to `TypstDoc`.

use std::collections::{HashMap, HashSet};

use crate::ast::shorthand_char;
use crate::{
    Block, BlockKind, Comment, DefinitionItem, Figure, Image, Inline, InlineKind, LinkForm,
    ListItem, RowKind, Span, Table, TableCell, TableRow, TypstDoc,
};
use rescribe_core::{
    ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue,
    ResourceId, ResourceMap, Severity, WarningKind,
};
use rescribe_format_api::Emit as _;
use rescribe_std::{node, prop};

/// Emit a document as Typst.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document as Typst with custom options.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut footnotes = Footnotes::default();
    footnotes.collect(&doc.content);
    let mut ctx = Converter {
        warnings: Vec::new(),
        warned: HashSet::new(),
        resources: &doc.resources,
        footnotes,
        open_notes: Vec::new(),
    };
    let mut blocks = ctx.metadata(doc);
    blocks.extend(ctx.blocks(&doc.content.children));
    for (id, resource) in &doc.resources {
        let name = resource.name.as_deref().unwrap_or(id.as_str());
        ctx.warnings.push(FidelityWarning::new(
            Severity::Major,
            WarningKind::ResourceFailed(id.clone()),
            format!("The data of {name:?} isn't part of the output"),
        ));
    }
    let ast = TypstDoc {
        blocks,
        span: Span::NONE,
    };
    Ok(ConversionResult::with_warnings(ast.emit(), ctx.warnings))
}

/// Typst has notes only where they are referenced, so definitions elsewhere
/// are looked up by label.
#[derive(Default)]
struct Footnotes<'a> {
    definitions: HashMap<&'a str, &'a Node>,
    referenced: Vec<&'a str>,
}

impl<'a> Footnotes<'a> {
    fn collect(&mut self, n: &'a Node) {
        if let Some(label) = n.props.get_str(prop::LABEL) {
            match n.kind.as_str() {
                node::FOOTNOTE_DEF => {
                    self.definitions.insert(label, n);
                }
                node::FOOTNOTE_REF => self.referenced.push(label),
                _ => {}
            }
        }
        for child in &n.children {
            self.collect(child);
        }
    }
}

struct Converter<'a> {
    warnings: Vec<FidelityWarning>,
    /// Kinds and properties that were warned about.
    warned: HashSet<(String, String)>,
    resources: &'a ResourceMap,
    footnotes: Footnotes<'a>,
    /// Labels of the notes being converted.
    open_notes: Vec<&'a str>,
}

fn string(n: &Node, key: &str) -> Option<String> {
    n.props.get_str(key).map(str::to_owned)
}

fn content(n: &Node) -> String {
    string(n, prop::CONTENT).unwrap_or_default()
}

fn count(n: &Node, key: &str) -> usize {
    n.props
        .get_int(key)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(1)
        .max(1)
}

/// A number of the full range of [`ListItem::number`].
fn item_number(n: &Node) -> Option<u64> {
    match n.props.get("typst:number")? {
        PropValue::Int(number) => u64::try_from(*number).ok(),
        PropValue::String(number) => number.parse().ok(),
        _ => None,
    }
}

fn string_literal(s: &str) -> String {
    let mut out = String::from('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A color as a Typst expression.
fn color(value: &str) -> Option<String> {
    const NAMES: &[&str] = &[
        "aqua", "black", "blue", "fuchsia", "gray", "green", "lime", "maroon", "navy", "olive",
        "orange", "purple", "red", "silver", "teal", "white", "yellow",
    ];
    if let Some(name) = NAMES.iter().find(|name| name.eq_ignore_ascii_case(value)) {
        return Some((*name).to_owned());
    }
    let digits = value.strip_prefix('#')?;
    (matches!(digits.len(), 3 | 4 | 6 | 8) && digits.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("rgb(\"#{digits}\")"))
}

/// A font size as a Typst length.
fn length(value: &str) -> Option<String> {
    let number = ["pt", "mm", "cm", "in", "em"]
        .iter()
        .find_map(|unit| value.strip_suffix(unit))?;
    let digits = number.replacen('.', "", 1);
    (number.starts_with(|c: char| c.is_ascii_digit()) && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| value.to_owned())
}

fn alignment(n: &Node) -> Option<&str> {
    n.props
        .get_str(prop::STYLE_ALIGN)
        .filter(|a| matches!(*a, "left" | "center" | "right" | "start" | "end"))
}

fn is_block_kind(kind: &str) -> bool {
    matches!(
        kind,
        node::DOCUMENT
            | node::PARAGRAPH
            | node::HEADING
            | node::CODE_BLOCK
            | node::BLOCKQUOTE
            | node::LIST
            | node::LIST_ITEM
            | node::TABLE
            | node::FIGURE
            | node::HORIZONTAL_RULE
            | node::DIV
            | node::RAW_BLOCK
            | node::DEFINITION_LIST
    )
}

fn is_inline_kind(kind: &str) -> bool {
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
            | node::LINE_BREAK
            | node::SOFT_BREAK
            | node::SPAN
            | node::RAW_INLINE
            | node::FOOTNOTE_REF
            | node::FOOTNOTE_DEF
            | node::SMALL_CAPS
            | node::ALL_CAPS
            | node::HIDDEN
            | node::QUOTED
            | node::CITE
            | "math_inline"
            | "math_block"
            | "math_display"
    )
}

/// Append text in the form the readers would produce it.
fn push_text(out: &mut Vec<Inline>, text: &str) {
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push(InlineKind::SoftBreak.into());
        }
        if line.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(Inline {
                kind: InlineKind::Text(last),
                ..
            }) => last.push_str(line),
            _ => out.push(InlineKind::Text(line.to_owned()).into()),
        }
    }
}

fn append(out: &mut Vec<Inline>, more: Vec<Inline>) {
    for inline in more {
        match inline.kind {
            InlineKind::Text(text) => push_text(out, &text),
            _ => out.push(inline),
        }
    }
}

/// Remove whitespace where it has no effect.
fn trim(mut body: Vec<Inline>) -> Vec<Inline> {
    fn is_blank(inline: &mut Inline, start: bool) -> bool {
        match &mut inline.kind {
            InlineKind::SoftBreak => true,
            InlineKind::Text(text) => {
                let trimmed = if start {
                    text.trim_start_matches(' ')
                } else {
                    text.trim_end_matches(' ')
                };
                if trimmed.len() < text.len() {
                    *text = trimmed.to_owned();
                }
                text.is_empty()
            }
            _ => false,
        }
    }
    while body.last_mut().is_some_and(|i| is_blank(i, false)) {
        body.pop();
    }
    let blank = body
        .iter_mut()
        .position(|i| !is_blank(i, true))
        .unwrap_or(body.len());
    body.drain(..blank);
    body
}

/// Whether the content can't be in `*..*` or `_.._`, which end with the
/// paragraph.
fn has_blocks(body: &[Inline]) -> bool {
    body.iter()
        .any(|i| matches!(i.kind, InlineKind::Block(_) | InlineKind::Parbreak))
}

fn is_label(name: &str) -> bool {
    typst_syntax::is_valid_label_literal_id(name)
}

impl<'a> Converter<'a> {
    fn warn(&mut self, kind: &str, message: String) {
        self.warnings.push(FidelityWarning::new(
            Severity::Minor,
            WarningKind::UnsupportedNode(kind.to_owned()),
            message,
        ));
    }

    /// Warn about the properties of `n` that have no part in the output.
    fn check(&mut self, n: &Node, known: &[&str]) {
        for (name, _) in n.props.iter() {
            let kept = name.starts_with("typst:") || known.contains(&name.as_str());
            if !kept && self.warned.insert((n.kind.to_string(), name.clone())) {
                self.warnings.push(FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::UnsupportedProperty(name.clone()),
                    format!("Property {name} of {} is not written", n.kind.as_str()),
                ));
            }
        }
    }

    /// Title and author as a set rule, and warnings for the rest.
    fn metadata(&mut self, doc: &Document) -> Vec<Block> {
        let mut args = Vec::new();
        for name in ["title", "author"] {
            if let Some(value) = doc.metadata.get_str(name) {
                args.push(format!("{name}: {}", string_literal(value)));
            }
        }
        for (name, value) in doc.metadata.iter() {
            let written = matches!(name.as_str(), "title" | "author")
                && matches!(value, PropValue::String(_));
            if !written {
                self.warnings.push(FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::UnsupportedProperty(name.clone()),
                    format!("Metadata {name:?} is not written"),
                ));
            }
        }
        if args.is_empty() {
            return Vec::new();
        }
        vec![BlockKind::Raw(format!("#set document({})", args.join(", "))).into()]
    }

    /// Equations can only hold Typst's own notation; others are shown as code.
    fn math(&mut self, n: &Node, display: bool) -> InlineKind {
        self.check(n, &["math:source", "math:format"]);
        let source = string(n, "math:source").unwrap_or_default();
        let format = n.props.get_str("math:format");
        if format == Some("typst") {
            return if display {
                InlineKind::MathDisplay(source.trim().to_owned())
            } else {
                InlineKind::MathInline(source)
            };
        }
        self.warnings.push(FidelityWarning::new(
            Severity::Major,
            WarningKind::Simplified(n.kind.to_string()),
            format!(
                "Math in {} was written as code, since it isn't in Typst's notation",
                format.unwrap_or("an unknown format")
            ),
        ));
        InlineKind::Code {
            lang: format.map(str::to_owned),
            content: source,
            fence: if format.is_some() { 3 } else { 1 },
        }
    }

    fn image(&mut self, n: &Node) -> Image {
        self.check(n, &[prop::URL, prop::ALT, prop::RESOURCE_ID, prop::ID]);
        let resource = || {
            let id = n.props.get_str(prop::RESOURCE_ID)?;
            let resource = self.resources.get(&ResourceId::from_string(id));
            Some(
                resource
                    .and_then(|r| r.name.clone())
                    .unwrap_or_else(|| id.to_owned()),
            )
        };
        Image {
            url: string(n, prop::URL)
                .filter(|url| !url.is_empty())
                .or_else(resource)
                .unwrap_or_default(),
            alt: string(n, prop::ALT).filter(|alt| !alt.is_empty()),
            args: string(n, "typst:args"),
        }
    }

    /// Children of a block container; stray inline nodes become paragraphs.
    fn blocks(&mut self, nodes: &'a [Node]) -> Vec<Block> {
        let mut out = Vec::new();
        let mut run = 0;
        while run < nodes.len() {
            let len = nodes[run..]
                .iter()
                .take_while(|n| is_inline_kind(n.kind.as_str()))
                .count();
            if len > 0 {
                let body = trim(self.inlines(&nodes[run..run + len]));
                if !body.is_empty() {
                    out.push(BlockKind::Paragraph(body).into());
                }
                run += len;
            } else {
                self.block(&nodes[run], &mut out);
                run += 1;
            }
        }
        out
    }

    fn block(&mut self, n: &'a Node, out: &mut Vec<Block>) {
        let args = string(n, "typst:args");
        match n.kind.as_str() {
            node::PARAGRAPH if alignment(n).is_some() => {
                self.check(n, &[prop::ID, prop::STYLE_ALIGN]);
            }
            node::HEADING => self.check(n, &[prop::ID, prop::LEVEL]),
            node::CODE_BLOCK => self.check(n, &[prop::ID, prop::LANGUAGE, prop::CONTENT]),
            node::LIST => self.check(n, &[prop::ID, prop::ORDERED, prop::START, prop::TIGHT]),
            node::DEFINITION_LIST => self.check(n, &[prop::ID, prop::TIGHT]),
            node::TABLE => self.check(n, &[prop::ID, "columns"]),
            node::RAW_BLOCK => self.check(n, &[prop::ID, prop::FORMAT, prop::CONTENT]),
            // It has more properties and checks them itself.
            node::IMAGE => {}
            _ => self.check(n, &[prop::ID]),
        }
        let kind = match n.kind.as_str() {
            node::DIV if n.props.contains("typst:call") => BlockKind::Call {
                name: string(n, "typst:call").unwrap_or_default(),
                args,
                body: self.blocks(&n.children),
            },
            // Without an element of its own, the label would name the last
            // one inside.
            node::DIV if n.props.get_str(prop::ID).is_some_and(is_label) => BlockKind::Call {
                name: "block".to_owned(),
                args: None,
                body: self.blocks(&n.children),
            },
            node::DOCUMENT | node::DIV => {
                out.extend(self.blocks(&n.children));
                if n.props.contains(prop::ID) {
                    self.label(n, out);
                }
                return;
            }
            node::PARAGRAPH => {
                let paragraph = BlockKind::Paragraph(trim(self.inlines(&n.children)));
                match alignment(n) {
                    Some(alignment) => BlockKind::Call {
                        name: "align".to_owned(),
                        args: Some(alignment.to_owned()),
                        body: vec![paragraph.into()],
                    },
                    None => paragraph,
                }
            }

            node::HEADING => BlockKind::Heading {
                level: count(n, prop::LEVEL),
                body: trim(self.inlines(&n.children)),
            },
            node::CODE_BLOCK => BlockKind::CodeBlock {
                lang: string(n, prop::LANGUAGE).filter(|l| !l.is_empty()),
                content: content(n),
                fence: self.fence(n, 3),
            },
            node::BLOCKQUOTE => BlockKind::Quote {
                // `quote` is inline unless told otherwise or on its own.
                args: if args.is_none() && !n.props.contains("typst:function") {
                    Some("block: true".to_owned())
                } else {
                    args
                },
                body: self.blocks(&n.children),
            },
            node::LIST => self.list(n),
            node::DEFINITION_LIST => self.definitions(n),
            node::TABLE => {
                let mut rows = Vec::new();
                self.rows(&n.children, RowKind::Body, &mut rows);
                let widest = rows
                    .iter()
                    .map(|r: &TableRow| r.cells.iter().map(|c| c.colspan).sum::<usize>())
                    .max()
                    .unwrap_or(1);
                BlockKind::Table(Table {
                    columns: count(n, "columns").max(widest),
                    tracks: string(n, "typst:columns"),
                    args,
                    rows,
                })
            }
            node::FIGURE => self.figure(n, args),
            node::HORIZONTAL_RULE => BlockKind::HorizontalRule,
            node::IMAGE => BlockKind::Image(self.image(n)),
            node::RAW_BLOCK => match self.raw(n) {
                Some(source) if source.starts_with("//") || source.starts_with("/*") => {
                    BlockKind::Comment(source)
                }
                Some(source) => BlockKind::Raw(source),
                None => return,
            },
            other => {
                self.warn(other, format!("Unknown node type for Typst: {other}"));
                out.extend(self.blocks(&n.children));
                return;
            }
        };
        out.push(kind.into());
        self.label(n, out);
    }

    fn label(&mut self, n: &Node, out: &mut Vec<Block>) {
        let Some(id) = n.props.get_str(prop::ID) else {
            return;
        };
        if is_label(id) {
            out.push(BlockKind::Label(id.to_owned()).into());
        } else {
            self.warn(
                n.kind.as_str(),
                format!("{id:?} can't be written as a Typst label"),
            );
        }
    }

    fn fence(&self, n: &Node, default: usize) -> usize {
        n.props
            .get_int("typst:fence")
            .and_then(|f| usize::try_from(f).ok())
            .unwrap_or(default)
    }

    fn raw(&mut self, n: &Node) -> Option<String> {
        let format = n.props.get_str(prop::FORMAT).unwrap_or("");
        if format == "typst" {
            return Some(content(n));
        }
        self.warn(
            n.kind.as_str(),
            format!("Raw content in format {format:?} was left out of the Typst output"),
        );
        None
    }

    fn trailing_comments(&self, n: &Node) -> Vec<Comment> {
        // Comments were joined by newlines, which a block comment may contain
        // too; together they read the same.
        string(n, "typst:trailing-comments")
            .map(|text| Comment {
                text,
                span: Span::NONE,
            })
            .into_iter()
            .collect()
    }

    fn list(&mut self, n: &'a Node) -> BlockKind {
        let ordered = n.props.get_bool(prop::ORDERED).unwrap_or(false);
        let start = n
            .props
            .get_int(prop::START)
            .and_then(|v| u64::try_from(v).ok());
        let mut items = Vec::new();
        for (i, item) in n.children.iter().enumerate() {
            let number = item_number(item).or(start.filter(|&s| i == 0 && s != 1));
            let blocks = if item.kind.as_str() == node::LIST_ITEM {
                self.check(item, &[prop::CHECKED]);
                self.blocks(&item.children)
            } else {
                self.blocks(std::slice::from_ref(item))
            };
            if let Some(checked) = item.props.get_bool(prop::CHECKED) {
                self.warn(
                    node::LIST_ITEM,
                    format!("Typst has no task list items (checked: {checked})"),
                );
            }
            items.push(ListItem {
                number: number.filter(|_| ordered),
                blocks,
                trailing_comments: self.trailing_comments(item),
                span: Span::NONE,
            });
        }
        BlockKind::List {
            ordered,
            tight: n.props.get_bool(prop::TIGHT).unwrap_or(true),
            items,
        }
    }

    fn definitions(&mut self, n: &'a Node) -> BlockKind {
        let mut items: Vec<DefinitionItem> = Vec::new();
        let mut has_desc = true;
        for child in &n.children {
            let body = trim(self.inlines(&child.children));
            if child.kind.as_str() == node::DEFINITION_TERM {
                self.check(child, &[]);
                items.push(DefinitionItem {
                    term: body,
                    ..Default::default()
                });
                has_desc = false;
                continue;
            }
            if child.kind.as_str() != node::DEFINITION_DESC {
                self.warn(
                    child.kind.as_str(),
                    "Unexpected node in a definition list".to_owned(),
                );
            }
            self.check(child, &[]);
            let trailing_comments = self.trailing_comments(child);
            match items.last_mut() {
                Some(item) => {
                    // Typst has one description per term.
                    if has_desc {
                        item.desc.push(InlineKind::Parbreak.into());
                    }
                    item.desc.extend(body);
                    item.trailing_comments.extend(trailing_comments);
                }
                None => items.push(DefinitionItem {
                    desc: body,
                    trailing_comments,
                    ..Default::default()
                }),
            }
            has_desc = true;
        }
        BlockKind::DefinitionList {
            tight: n.props.get_bool(prop::TIGHT).unwrap_or(true),
            items,
        }
    }

    fn rows(&mut self, nodes: &'a [Node], kind: RowKind, out: &mut Vec<TableRow>) {
        for n in nodes {
            match n.kind.as_str() {
                node::TABLE_HEAD => self.rows(&n.children, RowKind::Header, out),
                node::TABLE_BODY => self.rows(&n.children, RowKind::Body, out),
                node::TABLE_FOOT => self.rows(&n.children, RowKind::Footer, out),
                node::TABLE_ROW => {
                    let all_headers = !n.children.is_empty()
                        && n.children
                            .iter()
                            .all(|c| c.kind.as_str() == node::TABLE_HEADER);
                    let kind = match n.props.get_str("typst:row") {
                        Some("header") => RowKind::Header,
                        Some("footer") => RowKind::Footer,
                        // Typst's header is at the top of the table.
                        _ if all_headers && out.iter().all(|r| r.kind == RowKind::Header) => {
                            RowKind::Header
                        }
                        _ => kind,
                    };
                    self.check(n, &[]);
                    let cells = n.children.iter().map(|cell| {
                        let mut known = vec![prop::COLSPAN, prop::ROWSPAN];
                        let mut args = string(cell, "typst:args");
                        if args.is_none()
                            && let Some(alignment) = alignment(cell)
                        {
                            args = Some(format!("align: {alignment}"));
                            known.push(prop::STYLE_ALIGN);
                        }
                        self.check(cell, &known);
                        TableCell {
                            colspan: count(cell, prop::COLSPAN),
                            rowspan: count(cell, prop::ROWSPAN),
                            args,
                            content: trim(self.inlines(&cell.children)),
                            span: Span::NONE,
                        }
                    });
                    out.push(TableRow {
                        kind,
                        cells: cells.collect(),
                        span: Span::NONE,
                    });
                }
                other => self.warn(other, format!("Unexpected {other} in a table")),
            }
        }
    }

    fn figure(&mut self, n: &'a Node, args: Option<String>) -> BlockKind {
        let mut body = Vec::new();
        let mut caption: Option<Vec<Inline>> = None;
        for child in &n.children {
            if child.kind.as_str() == node::CAPTION {
                self.check(child, &[]);
                let more = trim(self.inlines(&child.children));
                match &mut caption {
                    Some(caption) => {
                        caption.push(InlineKind::Parbreak.into());
                        caption.extend(more);
                    }
                    None => caption = Some(more),
                }
            } else {
                body.extend(self.blocks(std::slice::from_ref(child)));
            }
        }
        let direct = match &body[..] {
            [] => true,
            [only] => matches!(only.kind, BlockKind::Image(_) | BlockKind::Table(_)),
            _ => false,
        };
        BlockKind::Figure(Figure {
            body,
            content: !direct,
            caption,
            args,
        })
    }

    /// Children of an inline container; paragraphs in it are separated by
    /// blank lines.
    fn inlines(&mut self, nodes: &'a [Node]) -> Vec<Inline> {
        let mut out: Vec<Inline> = Vec::new();
        let mut after_paragraph = false;
        for n in nodes {
            let is_paragraph = n.kind.as_str() == node::PARAGRAPH;
            let text_before = out
                .last()
                .is_some_and(|i| !matches!(i.kind, InlineKind::Block(_)));
            if (after_paragraph || is_paragraph)
                && text_before
                && (is_paragraph || !is_block_kind(n.kind.as_str()))
            {
                out.push(InlineKind::Parbreak.into());
            }
            after_paragraph = is_paragraph;
            if is_paragraph {
                self.check(n, &[]);
                let body = trim(self.inlines(&n.children));
                append(&mut out, body);
            } else {
                let more = self.inline(n);
                append(&mut out, more);
            }
        }
        out
    }

    fn footnote(&mut self, body: &'a [Node]) -> InlineKind {
        InlineKind::Footnote(trim(self.inlines(body)))
    }

    fn inline(&mut self, n: &'a Node) -> Vec<Inline> {
        let call = n.props.get_bool("typst:function").unwrap_or(false);
        match n.kind.as_str() {
            node::TEXT => self.check(n, &[prop::CONTENT]),
            node::CODE => self.check(n, &[prop::CONTENT, prop::LANGUAGE]),
            node::LINK => self.check(n, &[prop::URL, prop::TITLE]),
            node::QUOTED => self.check(n, &[prop::QUOTE_TYPE]),
            node::FOOTNOTE_REF | node::FOOTNOTE_DEF => self.check(n, &[prop::LABEL]),
            node::RAW_INLINE => self.check(n, &[prop::FORMAT, prop::CONTENT]),
            // These have more properties and check them themselves.
            node::SPAN | node::IMAGE | "math_inline" | "math_block" | "math_display" => {}
            kind if is_block_kind(kind) => {}
            _ => self.check(n, &[]),
        }
        let kind = match n.kind.as_str() {
            _ if n.props.contains("typst:call") && !is_block_kind(n.kind.as_str()) => {
                InlineKind::Call {
                    name: string(n, "typst:call").unwrap_or_default(),
                    args: string(n, "typst:args"),
                    body: self.inlines(&n.children),
                }
            }
            node::SPAN => {
                let mut body = self.inlines(&n.children);
                let mut known = vec![prop::ID];
                let mut args = Vec::new();
                let styles = [
                    (
                        "font",
                        prop::STYLE_FONT,
                        string(n, prop::STYLE_FONT).map(|s| string_literal(&s)),
                    ),
                    (
                        "size",
                        prop::STYLE_SIZE,
                        n.props.get_str(prop::STYLE_SIZE).and_then(length),
                    ),
                    (
                        "fill",
                        prop::STYLE_COLOR,
                        n.props.get_str(prop::STYLE_COLOR).and_then(color),
                    ),
                ];
                for (name, prop, value) in styles {
                    if let Some(value) = value {
                        args.push(format!("{name}: {value}"));
                        known.push(prop);
                    }
                }
                self.check(n, &known);
                if !args.is_empty() {
                    body = vec![
                        InlineKind::Call {
                            name: "text".to_owned(),
                            args: Some(args.join(", ")),
                            body,
                        }
                        .into(),
                    ];
                }
                if let Some(id) = n.props.get_str(prop::ID) {
                    if is_label(id) {
                        if !body.is_empty() {
                            body = vec![
                                InlineKind::Call {
                                    name: "box".to_owned(),
                                    args: None,
                                    body,
                                }
                                .into(),
                            ];
                        }
                        body.push(InlineKind::Label(id.to_owned()).into());
                    } else {
                        self.warn(
                            node::SPAN,
                            format!("{id:?} can't be written as a Typst label"),
                        );
                    }
                }
                return body;
            }
            node::TEXT => {
                let text = content(n);
                let shorthand = string(n, "typst:shorthand")
                    .filter(|s| shorthand_char(s).is_some_and(|c| text == String::from(c)));
                if let Some(shorthand) = shorthand {
                    InlineKind::Shorthand(shorthand)
                } else if n.props.contains("typst:smartquote") && (text == "\"" || text == "'") {
                    InlineKind::SmartQuote {
                        double: text == "\"",
                    }
                } else {
                    InlineKind::Text(text)
                }
            }
            node::EMPHASIS => {
                let body = self.inlines(&n.children);
                InlineKind::Emph {
                    call: call || has_blocks(&body),
                    body,
                }
            }
            node::STRONG => {
                let body = self.inlines(&n.children);
                InlineKind::Strong {
                    call: call || has_blocks(&body),
                    body,
                }
            }

            node::STRIKEOUT => InlineKind::Strike(self.inlines(&n.children)),
            node::UNDERLINE => InlineKind::Underline(self.inlines(&n.children)),
            node::SUBSCRIPT => InlineKind::Subscript(self.inlines(&n.children)),
            node::SUPERSCRIPT => InlineKind::Superscript(self.inlines(&n.children)),
            node::SMALL_CAPS => InlineKind::SmallCaps(self.inlines(&n.children)),
            node::ALL_CAPS => InlineKind::Call {
                name: "upper".to_owned(),
                args: None,
                body: self.inlines(&n.children),
            },
            node::HIDDEN => InlineKind::Call {
                name: "hide".to_owned(),
                args: None,
                body: self.inlines(&n.children),
            },
            node::CODE => InlineKind::Code {
                lang: string(n, prop::LANGUAGE),
                content: content(n),
                fence: self.fence(
                    n,
                    if n.props.contains(prop::LANGUAGE) {
                        3
                    } else {
                        1
                    },
                ),
            },
            node::LINK => self.link(n),
            node::IMAGE => InlineKind::Image(self.image(n)),
            node::LINE_BREAK => InlineKind::LineBreak,
            node::SOFT_BREAK => InlineKind::SoftBreak,
            node::FOOTNOTE_REF => {
                let label = n.props.get_str(prop::LABEL).unwrap_or("");
                let definition = self.footnotes.definitions.get(label).copied();
                match definition {
                    Some(definition) if !self.open_notes.contains(&label) => {
                        self.open_notes.push(label);
                        let note = self.footnote(&definition.children);
                        self.open_notes.pop();
                        note
                    }
                    _ => {
                        self.warn(
                            node::FOOTNOTE_REF,
                            format!("Footnote {label:?} has no usable definition"),
                        );
                        InlineKind::Text(format!("[{label}]"))
                    }
                }
            }
            node::FOOTNOTE_DEF => {
                let label = n.props.get_str(prop::LABEL);
                if label.is_some_and(|l| self.footnotes.referenced.contains(&l)) {
                    return Vec::new();
                }
                self.footnote(&n.children)
            }
            node::QUOTED => {
                let double = n.props.get_str(prop::QUOTE_TYPE) != Some("single");
                let mut body = vec![InlineKind::SmartQuote { double }.into()];
                body.extend(self.inlines(&n.children));
                body.push(InlineKind::SmartQuote { double }.into());
                return body;
            }
            "math_inline" => self.math(n, false),
            "math_block" | "math_display" => self.math(n, true),
            node::RAW_INLINE => match self.raw(n) {
                Some(source) if source == "#parbreak()" => InlineKind::Parbreak,
                Some(source) if source.starts_with("//") || source.starts_with("/*") => {
                    InlineKind::Comment(source)
                }
                Some(source) => InlineKind::Raw(source),
                None => return Vec::new(),
            },
            kind if is_block_kind(kind) => {
                let mut blocks = Vec::new();
                self.block(n, &mut blocks);
                return blocks
                    .into_iter()
                    .map(|b| InlineKind::Block(Box::new(b)).into())
                    .collect();
            }
            other => {
                self.warn(other, format!("Unknown node type for Typst: {other}"));
                return self.inlines(&n.children);
            }
        };
        vec![kind.into()]
    }

    fn link(&mut self, n: &'a Node) -> InlineKind {
        if let Some(target) = string(n, "typst:ref") {
            let supplement = (!n.children.is_empty()).then(|| trim(self.inlines(&n.children)));
            return InlineKind::Ref { target, supplement };
        }
        let url = string(n, prop::URL).unwrap_or_default();
        if let Some(title) = n.props.get_str(prop::TITLE) {
            self.warn(node::LINK, format!("Typst has no link titles ({title:?})"));
        }
        let body = self.inlines(&n.children);
        let body_is_url = matches!(
            &body[..],
            [Inline { kind: InlineKind::Text(text), .. }] if *text == url
        );
        let form = match n.props.get_str("typst:link") {
            Some("bare") if body_is_url => LinkForm::Bare,
            Some("call") if body_is_url => LinkForm::Call,
            _ if body.is_empty() => LinkForm::Call,
            _ => LinkForm::CallWithBody,
        };
        InlineKind::Link {
            url,
            form,
            body: if form == LinkForm::CallWithBody {
                body
            } else {
                Vec::new()
            },
        }
    }
}

#[cfg(all(test, feature = "reader-ast"))]
mod tests {
    use super::*;
    use rescribe_std::builder::*;

    fn emit_str(doc: &Document) -> String {
        String::from_utf8(emit(doc).unwrap().value).unwrap()
    }

    #[test]
    fn constructs() {
        let doc = doc(|d| {
            d.heading(2, |h| h.text("Title"))
                .para(|p| {
                    p.em(|e| e.text("a"))
                        .strong(|s| s.text("b"))
                        .link("https://e.com", |l| l.text("c"))
                })
                .bullet_list(|l| l.item(|i| i.text("one")).item(|i| i.text("two")))
        });
        assert_eq!(
            emit_str(&doc),
            "== Title\n\n_a_*b*#link(\"https://e.com\")[c]\n\n- one\n- two\n"
        );
    }

    fn text(s: &str) -> Node {
        Node::new(node::TEXT).prop(prop::CONTENT, s)
    }

    /// The output for one block, and how many warnings there were.
    fn emit_node(n: Node) -> (String, usize) {
        let doc = Document::new().with_content(Node::new(node::DOCUMENT).child(n));
        let result = emit(&doc).unwrap();
        (
            String::from_utf8(result.value).unwrap(),
            result.warnings.len(),
        )
    }

    #[test]
    fn foreign_math_is_not_typst_math() {
        let math = |format: Option<&str>| {
            let n = Node::new("math_inline").prop("math:source", "\\frac{a}{b}");
            let n = match format {
                Some(format) => n.prop("math:format", format),
                None => n,
            };
            emit_node(Node::new(node::PARAGRAPH).child(n))
        };
        let expected = |s: &str, warnings| (s.to_owned(), warnings);
        assert_eq!(
            math(Some("latex")),
            expected("```latex \\frac{a}{b}```\n", 1)
        );
        assert_eq!(math(None), expected("`\\frac{a}{b}`\n", 1));
        assert_eq!(math(Some("typst")), expected("$\\frac{a}{b}$\n", 0));
    }

    #[test]
    fn styles_and_ids() {
        let span = Node::new(node::SPAN)
            .prop(prop::STYLE_COLOR, "#ff0000")
            .prop(prop::STYLE_SIZE, "12pt")
            .prop(prop::STYLE_FONT, "Arial")
            .child(text("a"));
        let paragraph = Node::new(node::PARAGRAPH)
            .prop(prop::STYLE_ALIGN, "center")
            .child(span);
        let div = Node::new(node::DIV).prop(prop::ID, "x").child(paragraph);
        assert_eq!(
            emit_node(div),
            (
                "#block[#align(center)[#text(font: \"Arial\", size: 12pt, fill: rgb(\"#ff0000\"))[a]]]\n\n<x>\n"
                    .to_owned(),
                0
            )
        );
    }

    #[test]
    fn unwritten_properties_are_reported() {
        let n = Node::new(node::PARAGRAPH)
            .prop("html:class", "c")
            .prop(prop::STYLE_ALIGN, "justify")
            .child(text("a"));
        assert_eq!(emit_node(n), ("a\n".to_owned(), 2));
        let n = Node::new(node::IMAGE)
            .prop(prop::RESOURCE_ID, "r1")
            .prop(prop::TITLE, "t");
        assert_eq!(emit_node(n), ("#image(\"r1\")\n".to_owned(), 1));
    }

    #[test]
    fn metadata() {
        let mut doc = Document::new().with_content(Node::new(node::DOCUMENT));
        doc.metadata.set("title", "A \"b\"");
        doc.metadata.set("date", "today");
        let result = emit(&doc).unwrap();
        assert_eq!(
            String::from_utf8(result.value).unwrap(),
            "#set document(title: \"A \\\"b\\\"\")\n"
        );
        assert_eq!(result.warnings.len(), 1);
    }

    #[test]
    fn paragraphs_in_strong() {
        let paragraph = |s| Node::new(node::PARAGRAPH).child(text(s));
        let strong = Node::new(node::STRONG).children([paragraph("a"), paragraph("b")]);
        assert_eq!(
            emit_node(Node::new(node::PARAGRAPH).child(strong)),
            ("#strong[a\n\nb]\n".to_owned(), 0)
        );
    }

    #[test]
    fn text_is_escaped() {
        let doc = doc(|d| d.para(|p| p.text("- #a *b*")));
        assert_eq!(emit_str(&doc), "\\- \\#a \\*b\\*\n");
    }

    #[test]
    fn syntax_survives_the_document() {
        for input in [
            "a -- \"b\" @c[d] https://e.com ~\n",
            "= A\n<a>\n\n#set text(1pt)\n\n#align(center)[x]\n",
            "#quote(attribution: [x])[y]\n\n// c\n\n2. a\n3. b\n",
        ] {
            let doc = super::super::parse(input).unwrap().value;
            assert_eq!(emit_str(&doc), input);
        }
    }
}
