use std::collections::{HashMap, HashSet};

use super::read::{Reader, float_argument, is_code_block, numbering, plain_text};
use super::*;
use crate::{
    ArgCommand, Conditional, DefinitionItem, DefinitionTerm, Environment, HeadingKind, ListItem,
    NoteCommand, RawCommand, RawInlineCommand, Style, SymbolKind, TableCell, TableCommand,
    TableRow,
};
use rescribe_core::{
    ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue, Severity,
    WarningKind,
};
use rescribe_std::{node, prop};

const NONE: Span = Span::NONE;

/// Emit a document to Texinfo format.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document to Texinfo format with options.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut translator = Translator::default();
    translator.collect_notes(&doc.content);

    let mut blocks = vec![directive(
        "\\input",
        doc.metadata.get_str(INPUT).unwrap_or("texinfo"),
    )];
    if let Some(title) = doc.metadata.get_str(prop::TITLE) {
        let source = doc.metadata.get_str(TITLE_SOURCE).map(parse_inlines);
        let inlines = source.filter(|s| plain_text(s, false).trim() == title);
        let inlines = inlines.unwrap_or_else(|| translator.text(title));
        blocks.push(text_line("settitle", inlines));
    }
    let mut lost: Vec<&String> = doc.metadata.iter().map(|(name, _)| name).collect();
    lost.retain(|name| ![prop::TITLE, INPUT, TITLE_SOURCE, TRAILER].contains(&name.as_str()));
    lost.sort();
    for name in lost {
        translator.warn(
            Severity::Major,
            WarningKind::UnsupportedProperty(name.clone()),
            "metadata other than the title is not written",
        );
    }
    translator.blocks(&doc.content.children, &mut blocks);
    translator.remaining_notes(&mut blocks);
    blocks.push(directive("bye", ""));
    for line in doc.metadata.get_str(TRAILER).unwrap_or("").lines() {
        blocks.push(directive("", line));
    }

    let output = blocks_source(blocks);
    Ok(ConversionResult::with_warnings(
        output.into_bytes(),
        translator.warnings,
    ))
}

fn plain(s: &str) -> Inline {
    Inline::Text(s.to_string(), NONE)
}

fn directive(name: &str, argument: &str) -> Block {
    Block::Directive {
        name: name.to_string(),
        argument: argument.to_string(),
        span: NONE,
    }
}

fn text_line(command: &str, inlines: Vec<Inline>) -> Block {
    Block::TextLine {
        command: command.to_string(),
        inlines,
        span: NONE,
    }
}

fn paragraph(inlines: Vec<Inline>) -> Block {
    Block::Paragraph {
        inlines,
        span: NONE,
    }
}

fn environment(command: Environment, argument: Vec<Inline>, children: Vec<Block>) -> Block {
    Block::Environment {
        command,
        argument,
        children,
        span: NONE,
    }
}

fn conditional(command: Conditional, argument: Option<&str>) -> Block {
    Block::Conditional {
        command,
        argument: argument.map(str::to_string),
        span: NONE,
    }
}

fn inline_conditional(command: Conditional, argument: Option<&str>) -> Inline {
    Inline::Conditional {
        command,
        argument: argument.map(str::to_string),
        span: NONE,
    }
}

fn styled(style: Style, children: Vec<Inline>) -> Inline {
    Inline::Styled {
        style,
        children,
        span: NONE,
    }
}

fn raw_block(command: RawCommand, content: &str) -> Block {
    let mut content = content.to_string();
    if !content.is_empty() {
        content.push('\n');
    }
    Block::RawBlock {
        command,
        argument: String::new(),
        content,
        span: NONE,
    }
}

/// Notes in notes go no deeper than this, however long a chain of references is.
const MAX_NOTE_DEPTH: usize = 8;

/// How many columns the argument of `@multitable` provides for: a number for each, or an example
/// of the text in braces. Words outside of braces do not count.
fn column_count(argument: &str) -> usize {
    if let Some(fractions) = argument.trim().strip_prefix("@columnfractions") {
        return fractions.split_whitespace().count();
    }
    let mut depth = 0usize;
    let mut count = 0;
    // Whether a brace here would not belong to a command.
    let mut apart = true;
    let mut chars = argument.chars();
    while let Some(c) = chars.next() {
        match c {
            '@' => {
                chars.next();
            }
            '{' => {
                count += usize::from(depth == 0 && apart);
                depth += 1;
            }
            '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        apart = c == '}' || c.is_whitespace();
    }
    count
}

/// Parse blocks. The end of a conditional is one even if its beginning is not in `source`.
fn parse_raw_blocks(source: &str) -> Vec<Block> {
    let mut blocks = parse_blocks(source);
    for block in &mut blocks {
        if let Block::Directive { name, argument, .. } = block
            && name == "end"
            && let Some(command) = Conditional::from_name(argument)
        {
            *block = conditional(command, None);
        }
    }
    blocks
}

fn is_block(node: &Node) -> bool {
    matches!(
        node.kind.as_str(),
        node::PARAGRAPH
            | node::HEADING
            | node::CODE_BLOCK
            | node::BLOCKQUOTE
            | node::LIST
            | node::LIST_ITEM
            | node::TABLE
            | node::FIGURE
            | node::CAPTION
            | node::HORIZONTAL_RULE
            | node::DIV
            | node::RAW_BLOCK
            | node::DEFINITION_LIST
            | node::DOCUMENT
            | "math_display"
            | "menu"
            | "float"
            | "noindent"
            | "indent"
    )
}

/// The properties of a node that have a place in Texinfo.
fn written_props(kind: &str) -> &'static [&'static str] {
    match kind {
        node::PARAGRAPH => &[prop::STYLE_ALIGN],
        node::HEADING => &[prop::LEVEL],
        node::LIST => &[prop::ORDERED, prop::START, prop::LIST_STYLE, prop::TIGHT],
        node::CODE_BLOCK => &[prop::CONTENT, prop::LANGUAGE],
        node::RAW_BLOCK | node::RAW_INLINE => &[prop::FORMAT, prop::CONTENT],
        node::LINK => &[prop::URL],
        node::IMAGE => &[prop::URL, prop::ALT, "width", "height"],
        node::FOOTNOTE_DEF | node::FOOTNOTE_REF | "float" | node::FIGURE => &[prop::LABEL],
        "math_inline" | "math_display" => &[MATH_SOURCE],
        "symbol" => &["symbol", prop::CONTENT],
        "anchor" => &[prop::ID],
        _ => &[prop::CONTENT],
    }
}

/// Divide a file name into the parts that `@image` takes, the second with its dot.
fn split_extension(url: &str) -> (&str, &str) {
    let name = url.rfind('/').map_or(0, |n| n + 1);
    match url[name..].rfind('.') {
        Some(dot)
            if dot > 0
                && dot + 1 < url.len() - name
                && url[name + dot + 1..]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric()) =>
        {
            url.split_at(name + dot)
        }
        _ => (url, ""),
    }
}

#[derive(Default)]
struct Translator<'a> {
    warnings: Vec<FidelityWarning>,
    /// Node kinds and their properties that have been warned about.
    warned: HashSet<(&'a str, &'a str)>,
    /// Footnotes defined apart from their references. Of several with one label, the first counts.
    notes: HashMap<&'a str, &'a Node>,
    /// The labels of `notes`, in order.
    labels: Vec<&'a str>,
    references: HashSet<&'a str>,
    /// Labels of the footnotes written where they are referred to.
    written: HashSet<&'a str>,
    note_depth: usize,
    /// Writing code, in which dashes and quotation marks stand for themselves.
    code: bool,
}

impl<'a> Translator<'a> {
    fn collect_notes(&mut self, node: &'a Node) {
        if let Some(label) = node.props.get_str(prop::LABEL) {
            match node.kind.as_str() {
                node::FOOTNOTE_DEF => {
                    self.notes.entry(label).or_insert_with(|| {
                        self.labels.push(label);
                        node
                    });
                }
                node::FOOTNOTE_REF => {
                    self.references.insert(label);
                }
                _ => {}
            }
        }
        for child in &node.children {
            self.collect_notes(child);
        }
    }

    /// Whether the node is a footnote that is written where it is referred to.
    fn is_written_elsewhere(&self, node: &Node) -> bool {
        node.kind.as_str() == node::FOOTNOTE_DEF
            && node.props.get_str(prop::LABEL).is_some_and(|label| {
                self.references.contains(label)
                    && self
                        .notes
                        .get(label)
                        .is_some_and(|n| std::ptr::eq(*n, node))
            })
    }

    /// Write the footnotes that only other footnotes refer to, which nothing has led to.
    fn remaining_notes(&mut self, out: &mut Vec<Block>) {
        for label in std::mem::take(&mut self.labels) {
            if self.references.contains(label)
                && self.written.insert(label)
                && let Some(note) = self.notes.get(label).copied()
            {
                self.warn(
                    Severity::Minor,
                    WarningKind::Simplified(node::FOOTNOTE_DEF.into()),
                    "no reference to the footnote could be written; put it at the end",
                );
                out.push(paragraph(vec![self.note(note, NoteCommand::Footnote)]));
            }
        }
    }

    fn warn(&mut self, severity: Severity, kind: WarningKind, message: &str) {
        self.warnings
            .push(FidelityWarning::new(severity, kind, message));
    }

    /// Warn about properties that will not be written.
    fn check_props(&mut self, node: &'a Node) {
        let kind = node.kind.as_str();
        let written = written_props(kind);
        let mut lost: Vec<&'a str> = node.props.iter().map(|(name, _)| name.as_str()).collect();
        lost.retain(|name| !name.starts_with("texinfo:") && !written.contains(name));
        lost.sort_unstable();
        for name in lost {
            if self.warned.insert((kind, name)) {
                self.warn(
                    Severity::Minor,
                    WarningKind::UnsupportedProperty(name.to_string()),
                    &format!("{kind} nodes are written without it"),
                );
            }
        }
    }

    fn with_code<T>(&mut self, code: bool, write: impl FnOnce(&mut Self) -> T) -> T {
        let outer = std::mem::replace(&mut self.code, code);
        let result = write(self);
        self.code = outer;
        result
    }

    // ── Blocks ───────────────────────────────────────────────────────────────

    /// Translate blocks; runs of inline nodes among them become paragraphs.
    fn blocks(&mut self, nodes: &'a [Node], out: &mut Vec<Block>) {
        let mut run = Vec::new();
        for node in nodes {
            if self.is_written_elsewhere(node) {
                continue;
            }
            if !is_block(node) {
                self.inline(node, &mut run);
                continue;
            }
            if !run.is_empty() {
                out.push(paragraph(std::mem::take(&mut run)));
            }
            let start = out.len();
            self.block(node, out);
            if node.props.get_bool(JOINED) == Some(true) {
                join_paragraphs(out, start);
            }
        }
        if !run.is_empty() {
            out.push(paragraph(run));
        }
    }

    fn child_blocks(&mut self, node: &'a Node) -> Vec<Block> {
        let mut blocks = Vec::new();
        self.blocks(&node.children, &mut blocks);
        blocks
    }

    fn block(&mut self, node: &'a Node, out: &mut Vec<Block>) {
        let string = |name: &str| node.props.get_str(name);
        if let Some(source) = string(SOURCE) {
            let blocks = parse_blocks(source);
            if Reader::new(false).blocks(&blocks) == std::slice::from_ref(node) {
                out.extend(blocks);
                return;
            }
        }
        self.check_props(node);
        let command = string(COMMAND);
        let argument = || string(ARGUMENT).map(parse_inlines).unwrap_or_default();
        let lead = || string(LEAD).map(parse_blocks).unwrap_or_default();
        let content = string(prop::CONTENT).unwrap_or("");
        match node.kind.as_str() {
            node::HEADING => self.heading(node, command, out),
            node::PARAGRAPH => self.paragraph(node, command, out),
            node::CODE_BLOCK => self.code_block(node, command, content, out),
            node::BLOCKQUOTE => {
                let command = command.and_then(Environment::from_name);
                let command = command.unwrap_or(Environment::Quotation);
                let children = self.child_blocks(node);
                out.push(environment(command, argument(), children));
            }
            node::LIST => {
                let ordered = node.props.get_bool(prop::ORDERED).unwrap_or(false);
                let items = node.children.iter().map(|item| {
                    self.check_props(item);
                    ListItem {
                        children: self.child_blocks(item),
                        span: NONE,
                    }
                });
                out.push(Block::List {
                    ordered,
                    items: items.collect(),
                    marker: list_marker(node, ordered),
                    lead: lead(),
                    span: NONE,
                });
            }
            node::DEFINITION_LIST => {
                if let Some(command) = command.and_then(Environment::from_name) {
                    let block = self.definition(node, command);
                    out.push(block);
                    return;
                }
                let format = string(ARGUMENT).unwrap_or("@asis");
                out.push(Block::DefinitionList {
                    command: command
                        .and_then(TableCommand::from_name)
                        .unwrap_or(TableCommand::Table),
                    format: format.to_string(),
                    lead: lead(),
                    items: self.definition_items(&node.children, is_code_format(format)),
                    span: NONE,
                });
            }
            node::TABLE => {
                let mut rows = Vec::new();
                self.table_rows(&node.children, false, &mut rows, out);
                let columns = rows.iter().map(|row| row.cells.len()).max().unwrap_or(0);
                let own = string(ARGUMENT).filter(|own| column_count(own) >= columns);
                let fractions = || {
                    let fraction = format!(" {:.3}", 1.0 / columns.max(1) as f64);
                    format!("@columnfractions{}", fraction.repeat(columns))
                };
                out.push(Block::Table {
                    columns: own.map_or_else(fractions, str::to_string),
                    lead: lead(),
                    rows,
                    span: NONE,
                });
            }
            node::HORIZONTAL_RULE => {
                self.warn(
                    Severity::Minor,
                    WarningKind::Simplified("horizontal_rule".into()),
                    "Texinfo has no horizontal rule; wrote centered asterisks",
                );
                out.push(text_line("center", vec![plain("* * *")]));
            }
            node::RAW_BLOCK => {
                let format = string(prop::FORMAT).unwrap_or("");
                if format == "texinfo" {
                    out.extend(parse_raw_blocks(content));
                } else if let Some(command) = Conditional::from_name(format) {
                    out.push(conditional(command, Some("")));
                    out.extend(parse_raw_blocks(content));
                    out.push(conditional(command, None));
                } else if let Some(command) = RawCommand::from_name(format) {
                    out.push(raw_block(command, &crate::raw::encode(content)));
                } else {
                    self.warn_raw(format);
                }
            }
            "math_display" => {
                let source = crate::raw::encode_math(string(MATH_SOURCE).unwrap_or(""));
                out.push(raw_block(RawCommand::DisplayMath, &source));
            }
            "menu" => self.menu(node, command, out),
            node::DIV | "float" | node::FIGURE => {
                if let Some(command) = command.and_then(Conditional::from_name) {
                    out.push(conditional(command, Some(string(ARGUMENT).unwrap_or(""))));
                    self.blocks(&node.children, out);
                    out.push(conditional(command, None));
                    return;
                }
                let children = self.child_blocks(node);
                if node.kind.as_str() != node::DIV {
                    let argument = self.float_argument(node);
                    out.push(environment(Environment::Float, argument, children));
                } else if let Some(command) = command.and_then(Environment::from_name) {
                    out.push(environment(command, argument(), children));
                } else {
                    out.extend(children);
                }
            }
            node::CAPTION => {
                let note = self.note(node, NoteCommand::Caption);
                out.push(paragraph(vec![note]));
            }
            "noindent" | "indent" => out.push(directive(node.kind.as_str(), "")),
            _ => self.blocks(&node.children, out),
        }
    }

    fn heading(&mut self, node: &'a Node, command: Option<&str>, out: &mut Vec<Block>) {
        let level = node.props.get_int(prop::LEVEL).unwrap_or(1);
        if level > 4 {
            self.warn(
                Severity::Minor,
                WarningKind::Simplified("heading".into()),
                "Texinfo has four heading levels; a deeper one became @subsubsection",
            );
        }
        let level = level.clamp(1, 4) as u8;
        if let Some(line) = node.props.get_str(NODE) {
            out.push(directive("node", line));
        }
        let (own_level, kind) = command
            .and_then(HeadingKind::from_command)
            .unwrap_or((level, HeadingKind::Numbered));
        out.push(Block::Heading {
            // Nodes have level 1 for the commands of level 0.
            level: if own_level.max(1) == level {
                own_level
            } else {
                level
            },
            kind,
            inlines: self.inlines(&node.children),
            span: NONE,
        });
    }

    fn paragraph(&mut self, node: &'a Node, command: Option<&str>, out: &mut Vec<Block>) {
        let align = node.props.get_str(prop::STYLE_ALIGN);
        let inlines = self.inlines(&node.children);
        match (command, align) {
            (Some(command), _) if command != "center" => out.push(text_line(command, inlines)),
            (_, Some("center")) => {
                // The command takes one line.
                for line in inlines.split(|i| matches!(i, Inline::LineBreak { .. })) {
                    out.push(text_line("center", line.to_vec()));
                }
            }
            (_, Some("right")) => out.push(environment(
                Environment::FlushRight,
                Vec::new(),
                vec![paragraph(inlines)],
            )),
            (_, align) => {
                if !matches!(align, None | Some("left" | "start" | "justify")) {
                    self.warn(
                        Severity::Minor,
                        WarningKind::UnsupportedProperty(prop::STYLE_ALIGN.into()),
                        "unknown alignment",
                    );
                }
                out.push(paragraph(inlines));
            }
        }
    }

    fn code_block(
        &mut self,
        node: &Node,
        command: Option<&str>,
        content: &str,
        out: &mut Vec<Block>,
    ) {
        if command == Some(RawCommand::Verbatim.name()) {
            out.push(raw_block(RawCommand::Verbatim, content));
            return;
        }
        let command = command
            .and_then(Environment::from_name)
            .unwrap_or(Environment::Example);
        let language = node.props.get_str(prop::LANGUAGE);
        let language = language.filter(|_| command == Environment::Example);
        let mut children = Vec::new();
        if !content.is_empty() {
            let text = format!("{content}\n");
            children.push(Block::Preformatted {
                inlines: self.with_code(is_code_block(command), |t| t.text(&text)),
                span: NONE,
            });
        }
        let argument = language.map(plain).into_iter().collect();
        out.push(environment(command, argument, children));
    }

    /// The argument of `@float`, from its source if that still agrees with the node.
    fn float_argument(&mut self, node: &Node) -> Vec<Inline> {
        let string = |name: &str| node.props.get_str(name).unwrap_or("");
        let (kind, label) = (string(FLOAT_TYPE), string(prop::LABEL));
        let source = parse_inlines(string(ARGUMENT));
        if float_argument(&source) == (kind.to_string(), label.to_string()) {
            return source;
        }
        let mut argument = self.text(kind);
        if !label.is_empty() {
            argument.push(plain(&format!(",{label}")));
        }
        argument
    }

    fn menu(&mut self, node: &'a Node, command: Option<&str>, out: &mut Vec<Block>) {
        let mut children = Vec::new();
        let mut rest = node.children.as_slice();
        while let Some((child, after)) = rest.split_first() {
            if let Some(source) = child.props.get_str(SOURCE) {
                let blocks = parse_menu(source);
                let (nodes, _) = Reader::new(false).menu(&blocks);
                if !nodes.is_empty() && rest.starts_with(&nodes) {
                    children.extend(blocks);
                    rest = &rest[nodes.len()..];
                    continue;
                }
            }
            rest = after;
            if let Some(before) = child.props.get_str(BEFORE) {
                children.extend(parse_menu(before));
            }
            let mut text = String::new();
            collect_text(child, &mut text);
            match (child.kind.as_str(), children.last_mut()) {
                (node::DEFINITION_TERM, _) => {
                    let name = child.props.get_str(ENTRY);
                    // The node name would end at these.
                    let fits = !text.contains(',') && !text.contains(". ");
                    if name.is_some() && !fits {
                        self.warn(
                            Severity::Minor,
                            WarningKind::UnsupportedProperty(ENTRY.into()),
                            "the node name of a menu entry leaves no room for another name",
                        );
                    }
                    let name = name.filter(|_| fits);
                    children.push(Block::MenuEntry {
                        name: name.map(str::to_string),
                        // The reader gives the name as it is in the source.
                        node: text,
                        separator: if name.is_some() { ".  " } else { "::  " }.to_string(),
                        description: vec![plain("\n")],
                        span: NONE,
                    });
                }
                (node::DEFINITION_DESC, Some(Block::MenuEntry { description, .. })) => {
                    *description = self.text(&format!("{text}\n"));
                }
                (node::PARAGRAPH, _) => children.push(Block::Preformatted {
                    inlines: self.text(&format!("{text}\n")),
                    span: NONE,
                }),
                _ => self.block(child, &mut children),
            }
        }
        let command = command.and_then(Environment::from_name);
        let command = command.unwrap_or(Environment::Menu);
        if let Some(blank) = node.props.get_str(TRAILER) {
            children.extend(parse_menu(blank));
        }
        let argument = node.props.get_str(ARGUMENT).map(parse_inlines);
        out.push(environment(command, argument.unwrap_or_default(), children));
    }

    /// The words of a definition line, some of which are code.
    fn definition_line(&mut self, command: &str, nodes: &'a [Node]) -> Vec<Inline> {
        let mut words = DefinitionWords::new(command);
        let mut out = Vec::new();
        for node in nodes {
            let string = |name: &str| node.props.get_str(name);
            let is_break = node.kind.as_str() == node::SOFT_BREAK || string("symbol") == Some("\n");
            if is_break {
                words.space();
                self.inline(node, &mut out);
            } else if node.kind.as_str() == node::TEXT && string(SOURCE).is_none() {
                self.check_props(node);
                for (part, code) in words.text(string(prop::CONTENT).unwrap_or("")) {
                    self.with_code(code, |t| t.push_text(part, &mut out));
                }
            } else {
                self.with_code(words.content(), |t| t.inline(node, &mut out));
            }
        }
        out
    }

    /// A definition command, or `@defblock`.
    fn definition(&mut self, node: &'a Node, command: Environment) -> Block {
        let mut argument = Vec::new();
        let mut children = Vec::new();
        for child in &node.children {
            if child.kind.as_str() != node::DEFINITION_TERM {
                self.blocks(&child.children, &mut children);
                continue;
            }
            let own = child.props.get_str(COMMAND);
            let line = own.unwrap_or(command.name());
            let inlines = self.definition_line(line, &child.children);
            match own {
                Some(line) => children.push(text_line(line, inlines)),
                None if argument.is_empty() => argument = inlines,
                None => children.push(text_line(&format!("{line}x"), inlines)),
            }
        }
        environment(command, argument, children)
    }

    fn definition_items(&mut self, nodes: &'a [Node], code: bool) -> Vec<DefinitionItem> {
        let mut items: Vec<DefinitionItem> = Vec::new();
        let mut in_terms = false;
        for node in nodes {
            self.check_props(node);
            if node.kind.as_str() == node::DEFINITION_TERM {
                let before = node.props.get_str(BEFORE).map(parse_raw_blocks);
                let term = DefinitionTerm {
                    itemx: in_terms || node.props.get_bool("texinfo:itemx").unwrap_or(false),
                    before: before.unwrap_or_default(),
                    inlines: self.with_code(code, |t| t.inlines(&node.children)),
                    span: NONE,
                };
                match items.last_mut() {
                    Some(item) if in_terms => item.terms.push(term),
                    _ => items.push(DefinitionItem {
                        terms: vec![term],
                        ..DefinitionItem::default()
                    }),
                }
                in_terms = true;
            } else {
                in_terms = false;
                if items.is_empty() {
                    items.push(DefinitionItem {
                        terms: vec![DefinitionTerm::default()],
                        ..DefinitionItem::default()
                    });
                }
                if let Some(item) = items.last_mut() {
                    self.blocks(&node.children, &mut item.children);
                }
            }
        }
        items
    }

    fn table_rows(
        &mut self,
        nodes: &'a [Node],
        in_head: bool,
        rows: &mut Vec<TableRow>,
        out: &mut Vec<Block>,
    ) {
        for node in nodes {
            self.check_props(node);
            match node.kind.as_str() {
                node::TABLE_ROW => {
                    let headers = node.children.iter();
                    let headers = headers
                        .filter(|cell| cell.kind.as_str() == node::TABLE_HEADER)
                        .count();
                    let is_header = in_head || (headers > 0 && headers == node.children.len());
                    if headers > 0 && !is_header {
                        self.warn(
                            Severity::Minor,
                            WarningKind::Simplified(node::TABLE_HEADER.into()),
                            "Texinfo has only whole rows of headers; wrote an ordinary cell",
                        );
                    }
                    let cells = node.children.iter().map(|cell| {
                        self.check_props(cell);
                        TableCell {
                            children: self.child_blocks(cell),
                            span: NONE,
                        }
                    });
                    rows.push(TableRow {
                        is_header,
                        cells: cells.collect(),
                        span: NONE,
                    });
                }
                node::TABLE_HEAD => self.table_rows(&node.children, true, rows, out),
                node::TABLE_BODY | node::TABLE_FOOT => {
                    self.table_rows(&node.children, false, rows, out);
                }
                // A caption belongs to a @float in Texinfo; without one it is text.
                _ => {
                    self.warn(
                        Severity::Minor,
                        WarningKind::Simplified(node.kind.as_str().to_string()),
                        "moved out of the table, as text before it",
                    );
                    self.blocks(&node.children, out);
                }
            }
        }
    }

    fn warn_raw(&mut self, format: &str) {
        self.warn(
            Severity::Major,
            WarningKind::FeatureLost(format!("raw content of format {format:?}")),
            "Texinfo cannot hold raw content of this format",
        );
    }

    // ── Inlines ──────────────────────────────────────────────────────────────

    /// Text that stands for these characters where it is written.
    fn text(&self, text: &str) -> Vec<Inline> {
        let mut out = Vec::new();
        self.push_text(text, &mut out);
        out
    }

    fn push_text(&self, text: &str, out: &mut Vec<Inline>) {
        if self.code {
            out.push(plain(text));
            return;
        }
        // Runs of these are read as one character, so where two that are apart would meet, the
        // second is written in another way.
        let mut last = match out.last() {
            Some(Inline::Text(before, _)) => before.chars().last(),
            _ => None,
        };
        let mut run = String::new();
        for c in text.chars() {
            let mut buffer = [0; 4];
            let ascii = match c {
                '\u{2014}' => "---",
                '\u{2013}' => "--",
                '\u{201c}' => "``",
                '\u{201d}' => "''",
                '\u{2018}' => "`",
                '\u{2019}' => "'",
                c => c.encode_utf8(&mut buffer),
            };
            let meets = matches!(last, Some('-' | '`' | '\'')) && ascii.chars().next() == last;
            // Alone, these two are quotation marks.
            if matches!(c, '`' | '\'') || (meets && c.is_ascii()) {
                if !run.is_empty() {
                    out.push(plain(&std::mem::take(&mut run)));
                }
                out.push(Inline::Command {
                    command: ArgCommand::Unicode,
                    args: vec![vec![plain(&format!("{:04X}", u32::from(c)))]],
                    span: NONE,
                });
                last = None;
                continue;
            }
            if meets {
                run.push(c);
            } else {
                run.push_str(ascii);
            }
            last = run.chars().last();
        }
        if !run.is_empty() {
            out.push(plain(&run));
        }
    }

    fn inlines(&mut self, nodes: &'a [Node]) -> Vec<Inline> {
        let mut out = Vec::new();
        for node in nodes {
            self.inline(node, &mut out);
        }
        out
    }

    fn note(&mut self, node: &'a Node, command: NoteCommand) -> Inline {
        let own = node.props.get_str(COMMAND).and_then(NoteCommand::from_name);
        self.note_depth += 1;
        let children = self.with_code(false, |t| t.child_blocks(node));
        self.note_depth -= 1;
        Inline::Note {
            command: own.unwrap_or(command),
            children,
            span: NONE,
        }
    }

    /// An inline command for text in another language, given in Texinfo's form of it.
    fn raw_inline(&mut self, command: RawInlineCommand, source: &str) -> Inline {
        // An empty line would end the paragraph, and the command with it.
        let is_empty = |line: &str| line.trim().is_empty();
        let mut content = source.to_string();
        if source.lines().any(is_empty) {
            let lines: Vec<&str> = source.lines().filter(|line| !is_empty(line)).collect();
            content = lines.join("\n");
            self.warn(
                Severity::Minor,
                WarningKind::Simplified(node::RAW_INLINE.into()),
                "removed empty lines, which raw content in a paragraph cannot have",
            );
        }
        Inline::Raw {
            command,
            content,
            span: NONE,
        }
    }

    /// Write Texinfo that is within a paragraph.
    fn raw_texinfo(&mut self, source: &str, out: &mut Vec<Inline>) {
        // Text before it makes what needs a line of its own, such as an index entry, part of
        // the paragraph.
        let mut before = 2;
        for block in parse_raw_blocks(&format!("x\n{source}")) {
            match block {
                Block::Paragraph { inlines, .. } => {
                    out.extend(inlines.into_iter().skip(std::mem::take(&mut before)));
                }
                // The end of a conditional whose beginning is not in `source`.
                Block::Conditional { command, .. } => {
                    push_line(out, inline_conditional(command, None));
                }
                Block::Directive { name, argument, .. } => push_line(
                    out,
                    Inline::Directive {
                        name,
                        argument,
                        span: NONE,
                    },
                ),
                Block::TextLine {
                    command, inlines, ..
                } => push_line(
                    out,
                    Inline::TextLine {
                        command,
                        children: inlines,
                        span: NONE,
                    },
                ),
                _ => self.warn(
                    Severity::Major,
                    WarningKind::FeatureLost(node::RAW_INLINE.into()),
                    "raw Texinfo within a paragraph has a block",
                ),
            }
        }
    }

    fn inline(&mut self, node: &'a Node, out: &mut Vec<Inline>) {
        let string = |name: &str| node.props.get_str(name);
        if let Some(source) = string(SOURCE) {
            let inlines = parse_inlines(source);
            if Reader::new(self.code).inlines(&inlines) == std::slice::from_ref(node) {
                out.extend(inlines);
                return;
            }
        }
        self.check_props(node);
        let kind = node.kind.as_str();
        let content = string(prop::CONTENT).unwrap_or("");
        if let Some((style, _)) = TEXT_STYLES.iter().find(|(_, k)| *k == kind)
            && string(prop::CONTENT).is_some()
        {
            let code = super::read::code_within(*style, self.code);
            out.push(styled(*style, self.with_code(code, |t| t.text(content))));
            return;
        }
        if let Some((style, _)) = CONTAINER_STYLES.iter().find(|(_, k)| *k == kind) {
            let code = super::read::code_within(*style, self.code);
            let children = self.with_code(code, |t| t.inlines(&node.children));
            out.push(styled(*style, children));
            return;
        }
        match kind {
            node::TEXT => self.push_text(content, out),
            node::FOOTNOTE_DEF => {
                if !self.is_written_elsewhere(node) {
                    out.push(self.note(node, NoteCommand::Footnote));
                }
            }
            node::CAPTION => out.push(self.note(node, NoteCommand::Caption)),
            node::LINE_BREAK => out.push(Inline::LineBreak { span: NONE }),
            node::SOFT_BREAK => out.push(Inline::SoftBreak { span: NONE }),
            node::FOOTNOTE_REF => {
                let label = string(prop::LABEL).unwrap_or("");
                match self.notes.get(label).copied() {
                    Some(note)
                        if self.note_depth < MAX_NOTE_DEPTH && self.written.insert(label) =>
                    {
                        out.push(self.note(note, NoteCommand::Footnote));
                    }
                    note => {
                        let message = if note.is_some() {
                            "Texinfo has one reference to a footnote; wrote its label for another"
                        } else {
                            "footnote reference without a definition"
                        };
                        self.warn(
                            Severity::Major,
                            WarningKind::FeatureLost(node::FOOTNOTE_REF.into()),
                            message,
                        );
                        out.push(styled(Style::Superscript, self.text(label)));
                    }
                }
            }
            "math_inline" => {
                let source = crate::raw::encode_math(string(MATH_SOURCE).unwrap_or(""));
                out.push(self.raw_inline(RawInlineCommand::Math, &source));
            }
            "symbol" => match string("symbol").and_then(SymbolKind::from_name) {
                Some(symbol) => out.push(Inline::Symbol(symbol, NONE)),
                None => self.push_text(content, out),
            },
            node::RAW_INLINE => match string(prop::FORMAT).unwrap_or("") {
                "texinfo" => self.raw_texinfo(content, out),
                format @ ("docbook" | "html" | "latex" | "tex" | "xml") => {
                    let source = format!("{format}, {}", crate::raw::encode(content));
                    out.push(self.raw_inline(RawInlineCommand::InlineRaw, &source));
                }
                format => match Conditional::from_name(format) {
                    Some(command) => {
                        push_line(out, inline_conditional(command, Some("")));
                        self.raw_texinfo(content, out);
                        push_line(out, inline_conditional(command, None));
                    }
                    None => self.warn_raw(format),
                },
            },
            _ => match self.command(node) {
                Some(command) => out.push(command),
                None => self.span(node, content, out),
            },
        }
    }

    /// Translate a node that stands for a command with arguments.
    fn command(&mut self, node: &'a Node) -> Option<Inline> {
        let string = |name: &str| node.props.get_str(name).unwrap_or("");
        let content = self.text(string(prop::CONTENT));
        let code = |name: &str| vec![plain(string(name))];
        let (command, mut args) = match node.kind.as_str() {
            node::LINK => {
                let command = ArgCommand::from_name(string(COMMAND));
                let command = command.filter(|c| *c == ArgCommand::Url);
                let url = string(prop::URL);
                let source = node.props.get_str(URL_SOURCE).map(parse_inlines);
                let source = source.filter(|s| plain_text(s, true).trim() == url);
                let mut args = vec![source.unwrap_or_else(|| code(prop::URL))];
                let is_url = |text: &Node| {
                    text.kind.as_str() == node::TEXT
                        && text.props.get_str(prop::CONTENT) == Some(url)
                };
                match (node.props.get_str(REPLACED_TEXT), node.children.as_slice()) {
                    (None, [text]) if is_url(text) => {}
                    (replaced, children) => {
                        args.extend(replaced.map(parse_inlines));
                        args.push(self.inlines(children));
                    }
                }
                (command.unwrap_or(ArgCommand::Uref), args)
            }
            node::IMAGE => {
                let (file, extension) = split_extension(string(prop::URL));
                let args = vec![
                    vec![plain(file)],
                    self.dimension(node, "width"),
                    self.dimension(node, "height"),
                    self.with_code(false, |t| t.text(string(prop::ALT))),
                    vec![plain(extension)],
                ];
                (ArgCommand::Image, args)
            }
            "email" => (ArgCommand::Email, vec![code(ADDRESS), content]),
            "anchor" => (ArgCommand::Anchor, vec![code(prop::ID)]),
            kind @ ("abbr" | "acronym") => {
                let expansion = self.text(string(EXPANSION));
                (ArgCommand::from_name(kind)?, vec![content, expansion])
            }
            "cross_ref" => {
                let command = ArgCommand::from_name(string(COMMAND)).unwrap_or(ArgCommand::Ref);
                if matches!(command, ArgCommand::InfoRef | ArgCommand::Link) {
                    (command, vec![code(NODE), content, code(MANUAL)])
                } else {
                    let printed = self.text(string(PRINTED_MANUAL));
                    let entry = self.text(string(ENTRY));
                    let title = if string(ENTRY) == string(prop::CONTENT) {
                        Vec::new()
                    } else {
                        content
                    };
                    let args = vec![code(NODE), entry, title, code(MANUAL), printed];
                    (command, args)
                }
            }
            _ => return None,
        };
        let is_empty = |arg: &Vec<Inline>| {
            arg.iter()
                .all(|i| matches!(i, Inline::Text(s, _) if s.is_empty()))
        };
        while args.len() > 1 && args.last().is_some_and(is_empty) {
            args.pop();
        }
        Some(Inline::Command {
            command,
            args,
            span: NONE,
        })
    }

    /// An image dimension, which Texinfo needs in a unit that also makes sense on paper.
    fn dimension(&mut self, node: &Node, name: &str) -> Vec<Inline> {
        let value = match node.props.get(name) {
            Some(PropValue::String(value)) => value.trim().to_string(),
            Some(PropValue::Int(value)) => value.to_string(),
            Some(PropValue::Float(value)) => value.to_string(),
            _ => return Vec::new(),
        };
        const UNITS: &[&str] = &[
            "pt", "pc", "bp", "in", "cm", "mm", "dd", "cc", "sp", "em", "ex",
        ];
        if value.is_empty() || UNITS.iter().any(|u| value.ends_with(u)) || value.contains('@') {
            return vec![plain(&value)];
        }
        self.warn(
            Severity::Minor,
            WarningKind::UnsupportedProperty(name.to_string()),
            "image size without a unit that Texinfo has",
        );
        Vec::new()
    }

    /// Translate a span, or a node of an unknown kind as if it were one.
    fn span(&mut self, node: &'a Node, content: &str, out: &mut Vec<Inline>) {
        let name = node.props.get_str(COMMAND);
        if let Some(command) = name.and_then(Conditional::from_name) {
            let argument = node.props.get_str(ARGUMENT).unwrap_or("");
            push_line(out, inline_conditional(command, Some(argument)));
            for child in &node.children {
                self.inline(child, out);
            }
            push_line(out, inline_conditional(command, None));
            return;
        }
        if let Some(style) = name.and_then(Style::from_name) {
            let code = super::read::code_within(style, self.code);
            let children = self.with_code(code, |t| t.inlines(&node.children));
            out.push(styled(style, children));
            return;
        }
        let kind = node.kind.as_str();
        if !matches!(kind, node::SPAN | node::PARAGRAPH) {
            self.warn(
                Severity::Minor,
                WarningKind::UnsupportedNode(kind.to_string()),
                "wrote only its text",
            );
        }
        let Some(name) = name else {
            self.push_text(content, out);
            for child in &node.children {
                self.inline(child, out);
            }
            return;
        };
        let children = self.inlines(&node.children);
        out.push(if name == GROUP {
            Inline::Group {
                children,
                span: NONE,
            }
        } else {
            Inline::Unknown {
                name: name.to_string(),
                children: Some(children),
                span: NONE,
            }
        });
    }
}

fn collect_text(node: &Node, out: &mut String) {
    out.push_str(node.props.get_str(prop::CONTENT).unwrap_or(""));
    for child in &node.children {
        collect_text(child, out);
    }
}

/// The argument for a list: its own, unless that no longer agrees with the other properties.
fn list_marker(list: &Node, ordered: bool) -> Option<String> {
    let own = list.props.get_str(ARGUMENT);
    let own_number = own.map(|marker| numbering(Node::new(node::LIST), marker).props);
    let is_number = own_number.as_ref().is_some_and(|props| !props.is_empty());
    if !ordered {
        let own = own.filter(|marker| marker.parse::<i64>().is_err());
        return Some(own.unwrap_or("@bullet").to_string());
    }
    let start = list.props.get_int(prop::START).unwrap_or(1);
    let style = list.props.get_str(prop::LIST_STYLE);
    if let Some(props) = own_number.filter(|_| is_number)
        && props.get_int(prop::START) == Some(start)
        && props.get_str(prop::LIST_STYLE) == style
    {
        return own.map(str::to_string);
    }
    let first = match style {
        Some("lower-alpha") => b'a',
        Some("upper-alpha") => b'A',
        _ => return (start != 1).then(|| start.to_string()),
    };
    let offset = u8::try_from(start - 1).ok().filter(|n| *n < 26)?;
    Some(char::from(first + offset).to_string())
}
