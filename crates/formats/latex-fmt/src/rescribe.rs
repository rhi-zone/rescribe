//! Translation between [`LatexDoc`](crate::LatexDoc) and rescribe's
//! `Document`.
//!
//! # Reading
//!
//! Only what TeX's syntax settles is modeled:
//!
//! - blank lines and environments separate blocks
//! - text is `text`; `$...$` and `$$...$$` are `math_inline` and
//!   `math_display`
//! - a group is a `span`, or a `div` if it contains blocks
//! - an environment is a `div` with `latex:environment`
//! - commands with or without known arguments, comments, `&`, and verbatim
//!   material are `raw_inline`, or `raw_block` where nothing else is in the
//!   paragraph
//!
//! An unresolved command's arguments can't be told apart from groups after
//! it, so `\textbf{a}` is raw `\textbf` and a span containing "a".
//!
//! `~` is a `text` node of its own. Every other construct whose text is only
//! in a raw node or, for the arguments of an environment, in `latex:begin`
//! comes with a warning, since other formats leave that out. Comments and
//! definitions don't, because they aren't part of the document's text.
//!
//! # Round trip
//!
//! These properties hold the source a node stands for, so that writing gives
//! back what was read:
//!
//! - `latex:source`: the whole node. It is ignored if `content` was changed.
//! - `latex:begin`, `latex:end`: what surrounds the children
//! - `latex:before`: what is before a block, if that isn't the default (a
//!   blank line, or nothing for the first block)
//! - `latex:after`: on the root, what follows the last block

use crate::Span;
use crate::ast::{LatexDoc, Node as LatexNode, Severity as LatexSeverity};
use crate::emit::{emit_environment_begin, emit_environment_end, emit_one};
use crate::events::Event;
use crate::parse::parse as latex_parse;
use crate::structure::is_definer;
use crate::writer::Writer;
use rescribe_core::{
    ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, ParseError,
    ParseOptions, PropValue, Properties, Severity, WarningKind,
};
use rescribe_std::{node, prop};
use std::collections::{BTreeMap, BTreeSet};

const SOURCE: &str = "latex:source";
const BEGIN: &str = "latex:begin";
const END: &str = "latex:end";
const BEFORE: &str = "latex:before";
const AFTER: &str = "latex:after";
const ENVIRONMENT: &str = "latex:environment";

/// Comma-separated, as the Markdown readers write it.
const COLUMN_ALIGNMENTS: &str = "column_alignments";
const MATH_INLINE: &str = "math_inline";
const MATH_DISPLAY: &str = "math_display";
const MATH_SOURCE: &str = "math:source";
const MATH_FORMAT: &str = "math:format";

/// Deeper groups and environments become raw nodes, since code that walks a
/// `Document` recurses.
const MAX_DEPTH: usize = 64;

/// Parse LaTeX text into a rescribe `Document`.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse LaTeX text into a rescribe `Document`. No option affects LaTeX.
pub fn parse_with_options(
    input: &str,
    _options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    let (doc, diagnostics) = latex_parse(input);
    let mut warnings: Vec<_> = diagnostics
        .into_iter()
        .map(|d| {
            let severity = match d.severity {
                LatexSeverity::Info => Severity::Info,
                LatexSeverity::Warning => Severity::Minor,
                LatexSeverity::Error => Severity::Major,
            };
            FidelityWarning::new(
                severity,
                WarningKind::UnsupportedNode(d.code.to_string()),
                d.message,
            )
            .at(ir_span(d.span))
        })
        .collect();

    let (blocks, after) = read_blocks(&doc.nodes, 0, &mut warnings);
    let mut content = Node::new(node::DOCUMENT).children(blocks);
    if !after.is_empty() {
        content = content.prop(AFTER, after);
    }
    let document = Document {
        content,
        resources: Default::default(),
        metadata: Properties::new(),
        source: None,
    };
    Ok(ConversionResult::with_warnings(document, warnings))
}

/// Parse LaTeX into this crate's own tree.
pub fn parse_ast(input: &str) -> LatexDoc {
    latex_parse(input).0
}

fn ir_span(span: Span) -> rescribe_core::Span {
    rescribe_core::Span {
        start: span.start,
        end: span.end,
    }
}

// ---- reading ---------------------------------------------------------------

struct BlockReader<'w> {
    warnings: &'w mut Vec<FidelityWarning>,
    blocks: Vec<Node>,
    inlines: Vec<Node>,
    /// Source between the last block and the first of `inlines`.
    before: String,
}

/// Returns the blocks and the source after the last one.
fn read_blocks(
    nodes: &[LatexNode],
    depth: usize,
    warnings: &mut Vec<FidelityWarning>,
) -> (Vec<Node>, String) {
    let mut reader = BlockReader {
        warnings,
        blocks: Vec::new(),
        inlines: Vec::new(),
        before: String::new(),
    };
    for n in nodes {
        reader.read(n, depth);
    }
    reader.end_paragraph();
    (reader.blocks, reader.before)
}

impl BlockReader<'_> {
    fn read(&mut self, n: &LatexNode, depth: usize) {
        match n {
            LatexNode::ParBreak { value, .. } => {
                self.end_paragraph();
                self.before.push_str(value);
            }
            LatexNode::IgnoredSpace { value, .. } if self.inlines.is_empty() => {
                self.before.push_str(value);
            }
            LatexNode::Text { value, span } if self.inlines.is_empty() => {
                let text = value.trim_ascii_start();
                self.before.push_str(&value[..value.len() - text.len()]);
                if !text.is_empty() {
                    let start = span.end - text.len();
                    self.inlines
                        .push(text_node(text, Span::new(start, span.end)));
                }
            }
            LatexNode::Environment {
                name,
                begin_space,
                args,
                body,
                end_space,
                span,
                ..
            } => {
                self.end_paragraph();
                let is_verbatim = body
                    .iter()
                    .any(|child| matches!(child, LatexNode::Verbatim { .. }));
                let block = if is_verbatim || depth >= MAX_DEPTH {
                    if is_verbatim {
                        warn_raw(
                            self.warnings,
                            name,
                            "the text of a verbatim environment",
                            *span,
                        );
                    } else {
                        warn_deep(self.warnings, *span);
                    }
                    raw(node::RAW_BLOCK, emit_one(n))
                } else {
                    if !args.is_empty() {
                        let what = format!("the text of the arguments of environment '{name}'");
                        warn_raw(self.warnings, name, &what, *span);
                    }
                    let (children, mut end) = read_blocks(body, depth + 1, self.warnings);
                    if let Some(space) = end_space {
                        end.push_str(&emit_environment_end(name, space));
                    }
                    Node::new(node::DIV)
                        .prop(ENVIRONMENT, name.clone())
                        .prop(BEGIN, emit_environment_begin(name, begin_space, args))
                        .prop(END, end)
                        .children(children)
                };
                self.push_block(block.span(ir_span(*span)));
            }
            LatexNode::Group { body, closed, span } if depth < MAX_DEPTH && has_blocks(body) => {
                self.end_paragraph();
                let (children, mut end) = read_blocks(body, depth + 1, self.warnings);
                if *closed {
                    end.push('}');
                }
                let block = Node::new(node::DIV)
                    .prop(BEGIN, "{")
                    .prop(END, end)
                    .children(children);
                self.push_block(block.span(ir_span(*span)));
            }
            _ => read_inline(n, depth, &mut self.inlines, self.warnings),
        }
    }

    fn push_block(&mut self, mut block: Node) {
        let default = if self.blocks.is_empty() { "" } else { "\n\n" };
        let before = std::mem::take(&mut self.before);
        if before != default {
            block = block.prop(BEFORE, before);
        }
        self.blocks.push(block);
    }

    fn end_paragraph(&mut self) {
        let mut inlines = std::mem::take(&mut self.inlines);
        let mut after = String::new();
        while let Some(last) = inlines.last_mut() {
            if last.kind.as_str() != node::TEXT {
                break;
            }
            let content = last.props.get_str(prop::CONTENT).unwrap_or_default();
            let text = content.trim_ascii_end();
            after.insert_str(0, &content[text.len()..]);
            if text.is_empty() {
                inlines.pop();
                continue;
            }
            if text.len() < content.len() {
                let start = last.span.map_or(0, |span| span.start);
                *last = text_node(text, Span::new(start, start + text.len()));
            }
            break;
        }
        if let (Some(first), Some(last)) = (inlines.first(), inlines.last()) {
            let span = first
                .span
                .zip(last.span)
                .map(|(first, last)| rescribe_core::Span {
                    start: first.start,
                    end: last.end,
                });
            let mut block = match raw_source(&inlines) {
                Some(source) => raw(node::RAW_BLOCK, source),
                None => Node::new(node::PARAGRAPH).children(inlines),
            };
            block.span = span;
            self.push_block(block);
        }
        self.before.push_str(&after);
    }
}

/// The joined source of inlines that are all raw or whitespace.
fn raw_source(inlines: &[Node]) -> Option<String> {
    inlines
        .iter()
        .map(|n| {
            let content = n.props.get_str(prop::CONTENT).unwrap_or_default();
            match n.kind.as_str() {
                node::RAW_INLINE => Some(content),
                node::TEXT if content.trim_ascii().is_empty() => Some(content),
                _ => None,
            }
        })
        .collect()
}

fn has_blocks(nodes: &[LatexNode]) -> bool {
    nodes.iter().any(|n| match n {
        LatexNode::ParBreak { .. } | LatexNode::Environment { .. } => true,
        LatexNode::Group { body, .. } => has_blocks(body),
        _ => false,
    })
}

/// Reports that `what` is only in a raw node.
fn warn_raw(warnings: &mut Vec<FidelityWarning>, name: &str, what: &str, span: Span) {
    warnings.push(
        FidelityWarning::new(
            Severity::Minor,
            WarningKind::UnsupportedNode(format!("latex:{name}")),
            format!("{what} is kept as raw LaTeX, which other formats leave out"),
        )
        .at(ir_span(span)),
    );
}

fn warn_deep(warnings: &mut Vec<FidelityWarning>, span: Span) {
    let what = format!("content nested more than {MAX_DEPTH} levels deep");
    warn_raw(warnings, "nesting", &what, span);
}

fn read_inline(
    n: &LatexNode,
    depth: usize,
    out: &mut Vec<Node>,
    warnings: &mut Vec<FidelityWarning>,
) {
    let inline = match n {
        LatexNode::Text { value, span } => {
            out.push(text_node(value, *span));
            return;
        }
        LatexNode::Tie { span } => {
            warnings.push(
                FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::Simplified("latex:~".to_string()),
                    "the no-break space '~' is kept as a literal tilde",
                )
                .at(ir_span(*span)),
            );
            out.push(text_node("~", *span));
            return;
        }
        LatexNode::IgnoredSpace { value, span } => {
            // It belongs to the control word or comment before it.
            if let Some(last) = out.last_mut()
                && last.kind.as_str() == node::RAW_INLINE
            {
                let mut source = last.props.get_str(SOURCE).unwrap_or_default().to_string();
                source.push_str(value);
                last.props.set(prop::CONTENT, source.clone());
                last.props.set(SOURCE, source);
                if let Some(last) = &mut last.span {
                    last.end = span.end;
                }
                return;
            }
            raw(node::RAW_INLINE, value.clone())
        }
        LatexNode::MathInline { source, .. } => {
            Node::new(MATH_INLINE).prop(MATH_SOURCE, source.clone())
        }
        LatexNode::MathDisplay { source, .. } => {
            Node::new(MATH_DISPLAY).prop(MATH_SOURCE, source.clone())
        }
        LatexNode::Group { body, closed, .. } if depth < MAX_DEPTH && !has_blocks(body) => {
            let mut children = Vec::new();
            for child in body {
                read_inline(child, depth + 1, &mut children, warnings);
            }
            Node::new(node::SPAN)
                .prop(BEGIN, "{")
                .prop(END, if *closed { "}" } else { "" })
                .children(children)
        }
        _ => {
            match n {
                LatexNode::Group { span, .. } => warn_deep(warnings, *span),
                LatexNode::Command { name, span, .. } if !is_definer(name) => {
                    warn_raw(warnings, name, &format!("the use of '\\{name}'"), *span);
                }
                LatexNode::Verb { span, .. } => {
                    warn_raw(warnings, "verb", "the text of '\\verb'", *span);
                }
                LatexNode::AlignTab { span } => {
                    warn_raw(warnings, "&", "the column separator '&'", *span);
                }
                _ => {}
            }
            raw(node::RAW_INLINE, emit_one(n))
        }
    };
    out.push(inline.span(ir_span(n.span())));
}

fn raw(kind: &str, source: String) -> Node {
    Node::new(kind)
        .prop(prop::FORMAT, "latex")
        .prop(prop::CONTENT, source.clone())
        .prop(SOURCE, source)
}

fn text_node(text: &str, span: Span) -> Node {
    let mut n = Node::new(node::TEXT)
        .prop(prop::CONTENT, text)
        .span(ir_span(span));
    // Written as plain text, this would be escaped.
    if text.contains(needs_escape) || starts_with_bracket(text) {
        n = n.prop(SOURCE, text);
    }
    n
}

fn needs_escape(c: char) -> bool {
    matches!(
        c,
        '\\' | '{' | '}' | '$' | '&' | '%' | '#' | '_' | '^' | '~'
    )
}

/// `[` can be taken as an optional argument of the command before it.
fn starts_with_bracket(text: &str) -> bool {
    text.trim_ascii_start().starts_with('[')
}

// ---- writing ---------------------------------------------------------------

/// Emit a `Document` as LaTeX, without adding a preamble.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a `Document` as LaTeX, without adding a preamble. No option affects
/// LaTeX.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let out = write_document(doc);
    Ok(ConversionResult::with_warnings(
        out.writer.finish(),
        out.warnings,
    ))
}

/// Emit a complete document: the output of [`emit`] in a `document`
/// environment, after a preamble that loads the packages it uses. A document
/// that already has a `document` environment is emitted as it is.
pub fn emit_full_document(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let body = write_document(doc);
    let is_complete = doc
        .content
        .children
        .iter()
        .any(|n| n.props.get_str(ENVIRONMENT) == Some("document"));
    if is_complete {
        return Ok(ConversionResult::with_warnings(
            body.writer.finish(),
            body.warnings,
        ));
    }
    let mut full = Output::default();
    full.command("documentclass", |out| out.text("article"));
    full.text("\n");
    for package in &body.packages {
        full.command("usepackage", |out| out.text(package));
        full.text("\n");
    }
    full.environment("document", |out| {
        out.text("\n");
        out.writer
            .write_source(&String::from_utf8_lossy(&body.writer.finish()));
        out.text("\n");
    });
    full.text("\n");
    Ok(ConversionResult::with_warnings(
        full.writer.finish(),
        body.warnings,
    ))
}

struct Output {
    writer: Writer<Vec<u8>>,
    warnings: Vec<FidelityWarning>,
    packages: BTreeSet<&'static str>,
    /// Kinds and names of the properties left out, and how often.
    unwritten: BTreeMap<(String, String), usize>,
    /// Only whitespace was written since a `\\`, which takes a `*` or `[` after
    /// that as its own.
    after_line_break: bool,
}

impl Default for Output {
    fn default() -> Self {
        Output {
            writer: Writer::new(Vec::new()),
            warnings: Vec::new(),
            packages: BTreeSet::new(),
            unwritten: BTreeMap::new(),
            after_line_break: false,
        }
    }
}

fn write_document(doc: &Document) -> Output {
    let mut out = Output::default();
    out.unwritten("document", &doc.metadata, &[]);
    out.unwritten("document", &doc.content.props, &[]);
    out.blocks(&doc.content.children);
    if let Some(after) = doc.content.props.get_str(AFTER) {
        out.writer.write_source(after);
    }
    for ((kind, name), count) in std::mem::take(&mut out.unwritten) {
        let times = match count {
            1 => String::new(),
            _ => format!(" {count} times"),
        };
        let message = format!("the {kind} property '{name}' was left out{times}");
        out.warn(WarningKind::UnsupportedProperty(name), message);
    }
    out
}

fn is_block(n: &Node) -> bool {
    matches!(
        n.kind.as_str(),
        node::PARAGRAPH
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
            | node::DEFINITION_TERM
            | node::DEFINITION_DESC
    )
}

impl Output {
    fn control(&mut self, name: &str) {
        self.after_line_break = false;
        self.writer.write_event(Event::ControlSequence(name.into()));
    }

    /// Writes `text` unescaped.
    fn text(&mut self, text: &str) {
        self.writer.write_event(Event::Text(text.into()));
    }

    /// Writes source that isn't text.
    fn source(&mut self, source: &str) {
        self.after_line_break = false;
        self.writer.write_source(source);
    }

    /// Ends a line or table row.
    fn line_break(&mut self) {
        self.control("\\");
        self.after_line_break = true;
        self.text("\n");
    }

    /// Writes the start of `text` up to a character that the command before it
    /// would take, with braces around that, and returns the rest.
    fn protect_start<'t>(&mut self, text: &'t str, is_source: bool) -> &'t str {
        let start = text.trim_ascii_start();
        let Some(first) = start.bytes().next() else {
            return text;
        };
        let after_line_break = std::mem::take(&mut self.after_line_break);
        let is_taken = match first {
            b'[' => !is_source || after_line_break,
            b'*' => after_line_break,
            _ => false,
        };
        if !is_taken {
            return text;
        }
        self.plain(&text[..text.len() - start.len()]);
        self.group(|out| out.text(&start[..1]));
        &start[1..]
    }

    fn group(&mut self, body: impl FnOnce(&mut Self)) {
        self.after_line_break = false;
        self.writer.write_event(Event::GroupOpen);
        body(self);
        self.writer.write_event(Event::GroupClose);
    }

    fn command(&mut self, name: &str, argument: impl FnOnce(&mut Self)) {
        self.control(name);
        self.group(argument);
    }

    fn environment(&mut self, name: &str, body: impl FnOnce(&mut Self)) {
        self.after_line_break = false;
        self.writer.write_event(Event::EnvironmentBegin {
            name: name.into(),
            space: "".into(),
            defined: false,
        });
        body(self);
        self.after_line_break = false;
        self.writer.write_event(Event::EnvironmentEnd {
            name: name.into(),
            space: "".into(),
        });
    }

    fn escaped(&mut self, text: &str) {
        let mut text = self.protect_start(text, false);
        while let Some(at) = text.find(needs_escape) {
            self.plain(&text[..at]);
            let special = &text[at..at + 1];
            let word = match special {
                "\\" => Some("textbackslash"),
                "~" => Some("textasciitilde"),
                "^" => Some("textasciicircum"),
                _ => None,
            };
            match word {
                Some(word) => self.command(word, |_| {}),
                None => self.control(special),
            }
            text = &text[at + 1..];
        }
        self.plain(text);
    }

    fn plain(&mut self, text: &str) {
        if !text.is_empty() {
            self.text(text);
        }
    }

    fn url(&mut self, url: &str) {
        for part in url.split_inclusive(['%', '#', '{', '}', '\\']) {
            let plain = part.trim_end_matches(['%', '#', '{', '}', '\\']);
            self.plain(plain);
            let encoded = match &part[plain.len()..] {
                "" => continue,
                "#" => {
                    self.control("#");
                    continue;
                }
                "{" => "7B",
                "}" => "7D",
                "\\" => "5C",
                _ => "",
            };
            self.control("%");
            self.plain(encoded);
        }
    }

    fn warn(&mut self, kind: WarningKind, message: String) {
        self.warnings
            .push(FidelityWarning::new(Severity::Minor, kind, message));
    }

    /// Counts the properties of `kind` that aren't in `written`. Each name is
    /// reported once at the end, since the warnings have no position to tell
    /// them apart.
    fn unwritten(&mut self, kind: &str, props: &Properties, written: &[&str]) {
        for (name, value) in props.iter() {
            if !name.starts_with("latex:")
                && !written.contains(&name.as_str())
                && !matches!(value, PropValue::String(s) if s.is_empty())
            {
                let key = (kind.to_string(), name.clone());
                *self.unwritten.entry(key).or_default() += 1;
            }
        }
    }

    fn blocks(&mut self, blocks: &[Node]) {
        for (i, block) in blocks.iter().enumerate() {
            let default = if i == 0 { "" } else { "\n\n" };
            let before = block.props.get_str(BEFORE).unwrap_or(default);
            if i > 0 {
                self.after_line_break = false;
            }
            self.writer.write_source(before);
            self.node(block);
        }
    }

    fn children(&mut self, n: &Node) {
        if n.children.iter().any(is_block) {
            self.blocks(&n.children);
        } else {
            for child in &n.children {
                self.node(child);
            }
        }
    }

    fn node(&mut self, n: &Node) {
        let kind = n.kind.as_str();
        // The source stands for the node only as it was read.
        if let Some(source) = n.props.get_str(SOURCE)
            && matches!(kind, node::TEXT | node::RAW_INLINE | node::RAW_BLOCK)
            && n.props.get_str(prop::CONTENT) == Some(source)
        {
            self.unwritten(kind, &n.props, &[prop::CONTENT, prop::FORMAT]);
            if kind == node::TEXT {
                let rest = self.protect_start(source, true);
                self.writer.write_source(rest);
            } else {
                self.source(source);
            }
            return;
        }
        self.unwritten(kind, &n.props, written_props(n));
        if let Some(begin) = n.props.get_str(BEGIN)
            && matches!(kind, node::SPAN | node::DIV)
        {
            self.source(begin);
            self.children(n);
            self.source(n.props.get_str(END).unwrap_or_default());
            return;
        }
        let content = n.props.get_str(prop::CONTENT).unwrap_or_default();
        match kind {
            node::PARAGRAPH | node::SPAN | node::DIV => self.children(n),
            node::TEXT => self.escaped(content),
            node::STRONG => self.command("textbf", |out| out.children(n)),
            node::EMPHASIS => self.command("emph", |out| out.children(n)),
            node::UNDERLINE => self.command("underline", |out| out.children(n)),
            node::SUPERSCRIPT => self.command("textsuperscript", |out| out.children(n)),
            node::SUBSCRIPT => self.command("textsubscript", |out| out.children(n)),
            node::SMALL_CAPS => self.command("textsc", |out| out.children(n)),
            node::CODE => self.command("texttt", |out| {
                out.escaped(content);
                out.children(n);
            }),
            node::HEADING => {
                let level = n.props.get_int(prop::LEVEL).unwrap_or(1);
                if !(1..=5).contains(&level) {
                    self.warn(
                        WarningKind::Simplified("heading".to_string()),
                        format!(
                            "a level {level} heading was written as level {}",
                            level.clamp(1, 5)
                        ),
                    );
                }
                let name = match level {
                    ..=1 => "section",
                    2 => "subsection",
                    3 => "subsubsection",
                    4 => "paragraph",
                    _ => "subparagraph",
                };
                self.command(name, |out| out.children(n));
            }
            node::BLOCKQUOTE => self.environment("quote", |out| {
                out.text("\n");
                out.children(n);
                out.text("\n");
            }),
            node::CODE_BLOCK if !content.contains("\\end{verbatim}") => {
                self.environment("verbatim", |out| {
                    out.text("\n");
                    out.writer
                        .write_event(Event::VerbatimEnvBody(content.into()));
                    if !content.ends_with('\n') {
                        out.text("\n");
                    }
                });
            }
            node::LIST => {
                let ordered = n.props.get_bool(prop::ORDERED).unwrap_or(false);
                let name = if ordered { "enumerate" } else { "itemize" };
                self.environment(name, |out| {
                    out.text("\n");
                    for item in &n.children {
                        out.unwritten(item.kind.as_str(), &item.props, &[]);
                        out.control("item");
                        out.writer.write_event(Event::IgnoredSpace(" ".into()));
                        out.children(item);
                        out.text("\n");
                    }
                });
            }
            node::DEFINITION_LIST => self.environment("description", |out| {
                out.text("\n");
                for item in &n.children {
                    out.unwritten(item.kind.as_str(), &item.props, &[]);
                    if item.kind.as_str() == node::DEFINITION_TERM {
                        out.control("item");
                        // Braces keep a `]` in the term from ending it.
                        out.text("[");
                        out.group(|out| out.children(item));
                        out.text("] ");
                    } else {
                        out.children(item);
                        out.text("\n");
                    }
                }
                out.text("\n");
            }),
            node::TABLE => self.table(n),
            node::LINK => {
                self.packages.insert("hyperref");
                self.command("href", |out| {
                    out.url(n.props.get_str(prop::URL).unwrap_or_default());
                });
                self.group(|out| out.children(n));
            }
            node::IMAGE if n.props.contains(prop::URL) => {
                self.packages.insert("graphicx");
                self.command("includegraphics", |out| {
                    out.url(n.props.get_str(prop::URL).unwrap_or_default());
                });
            }
            node::LINE_BREAK => self.line_break(),
            node::SOFT_BREAK => self.text("\n"),
            node::HORIZONTAL_RULE => self.control("hrulefill"),
            MATH_INLINE | MATH_DISPLAY if is_latex_math(n) => {
                let source = n.props.get_str(MATH_SOURCE).unwrap_or_default().into();
                self.after_line_break = false;
                self.writer.write_event(if n.kind.as_str() == MATH_INLINE {
                    Event::MathInline(source)
                } else {
                    Event::MathDisplay(source)
                });
            }
            node::RAW_INLINE | node::RAW_BLOCK
                if matches!(n.props.get_str(prop::FORMAT), Some("latex" | "tex")) =>
            {
                self.source(content);
            }
            node::RAW_INLINE | node::RAW_BLOCK => {
                let format = n.props.get_str(prop::FORMAT).unwrap_or("unknown");
                self.warn(
                    WarningKind::FeatureLost(format!("raw {format}")),
                    format!("raw {format} content has no LaTeX form and was left out"),
                );
            }
            kind => {
                self.warn(
                    WarningKind::UnsupportedNode(kind.to_string()),
                    format!("'{kind}' has no LaTeX form here; only its text was written"),
                );
                self.escaped(content);
                self.children(n);
            }
        }
    }

    fn table(&mut self, n: &Node) {
        let mut rows = Vec::new();
        for part in &n.children {
            match part.kind.as_str() {
                node::TABLE_ROW => rows.push(part),
                node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT => {
                    self.unwritten(part.kind.as_str(), &part.props, &[]);
                    rows.extend(&part.children);
                }
                _ => {
                    self.children(part);
                    self.text("\n\n");
                }
            }
        }
        let has_spans = rows.iter().flat_map(|row| &row.children).any(|cell| {
            [prop::COLSPAN, prop::ROWSPAN]
                .iter()
                .any(|name| cell.props.get_int(name).is_some_and(|span| span > 1))
        });
        if has_spans {
            self.warn(
                WarningKind::Simplified("table".to_string()),
                "cells that span columns or rows were written as single cells".to_string(),
            );
        }
        let cells = || rows.iter().flat_map(|row| &row.children);
        if n.children
            .iter()
            .any(|part| part.kind.as_str() == node::TABLE_HEAD)
            || cells().any(|cell| cell.kind.as_str() == node::TABLE_HEADER)
        {
            self.warn(
                WarningKind::Simplified("table_header".to_string()),
                "header cells were written as ordinary cells".to_string(),
            );
        }
        for row in &rows {
            self.unwritten(row.kind.as_str(), &row.props, &[]);
        }
        for cell in cells() {
            let written = [prop::COLSPAN, prop::ROWSPAN];
            self.unwritten(cell.kind.as_str(), &cell.props, &written);
        }
        let columns = rows.iter().map(|row| row.children.len()).max().unwrap_or(0);
        let alignments = n.props.get_str(COLUMN_ALIGNMENTS).unwrap_or_default();
        let letters: String = alignments
            .split(',')
            .chain(std::iter::repeat(""))
            .take(columns)
            .map(|alignment| match alignment.trim() {
                "center" => 'c',
                "right" => 'r',
                _ => 'l',
            })
            .collect();
        self.environment("tabular", |out| {
            out.group(|out| out.plain(&letters));
            out.text("\n");
            for row in rows {
                for (i, cell) in row.children.iter().enumerate() {
                    if i > 0 {
                        out.text(" ");
                        out.after_line_break = false;
                        out.writer.write_event(Event::AlignTab);
                        out.text(" ");
                    }
                    out.children(cell);
                }
                out.text(" ");
                out.line_break();
            }
        });
    }
}

/// The properties that writing `n` uses or reports by itself.
fn written_props(n: &Node) -> &'static [&'static str] {
    match n.kind.as_str() {
        node::HEADING => &[prop::LEVEL],
        node::LIST if n.props.get_int(prop::START) == Some(1) => &[prop::ORDERED, prop::START],
        node::LIST => &[prop::ORDERED],
        node::TABLE => &[COLUMN_ALIGNMENTS],
        node::LINK | node::IMAGE => &[prop::URL],
        node::RAW_INLINE | node::RAW_BLOCK => &[prop::CONTENT, prop::FORMAT],
        MATH_INLINE | MATH_DISPLAY if is_latex_math(n) => &[MATH_SOURCE, MATH_FORMAT],
        node::PARAGRAPH | node::SPAN | node::DIV => &[],
        _ => &[prop::CONTENT],
    }
}

fn is_latex_math(n: &Node) -> bool {
    n.props.contains(MATH_SOURCE)
        && matches!(n.props.get_str(MATH_FORMAT), None | Some("latex" | "tex"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(doc: &Document) -> Vec<&str> {
        doc.content
            .children
            .iter()
            .map(|n| n.kind.as_str())
            .collect()
    }

    fn emit_string(doc: &Document) -> String {
        String::from_utf8(emit(doc).unwrap().value).unwrap()
    }

    #[test]
    fn paragraphs_hold_inline_constructs() {
        let doc = parse("a $x$ \\textbf{b}%c\n d\n\n\\section").unwrap().value;
        assert_eq!(kinds(&doc), [node::PARAGRAPH, node::RAW_BLOCK]);
        let inlines: Vec<_> = doc.content.children[0]
            .children
            .iter()
            .map(|n| n.kind.as_str())
            .collect();
        assert_eq!(
            inlines,
            [
                node::TEXT,
                MATH_INLINE,
                node::TEXT,
                node::RAW_INLINE,
                node::SPAN,
                node::RAW_INLINE,
                node::TEXT
            ]
        );
    }

    #[test]
    fn unresolved_commands_are_reported() {
        assert!(!parse("\\section{Intro}").unwrap().warnings.is_empty());
    }

    #[test]
    fn source_roundtrips() {
        for src in [
            "",
            "Hello world\n",
            "\n\n  a\n\n\n b \\begin{x}[1]\n\\item a_b\n\n\\end{x} c\n\n",
            "\\begin{verbatim}\n%\n\\end{verbatim}\n\n{\\small a\n\nb}{c",
            "\\newcommand{\\a}[1]{#1} \\a b #1 }\n%x\n%y",
            "$x^2$ [a] \\verb|b|~& \\\\ $$y$$",
        ] {
            assert_eq!(emit_string(&parse(src).unwrap().value), src);
        }
    }

    fn read_warnings(src: &str) -> String {
        let warnings = parse(src).unwrap().warnings;
        let messages: Vec<_> = warnings.into_iter().map(|w| w.message).collect();
        messages.join("\n")
    }

    #[test]
    fn deep_nesting_is_raw() {
        let nested = |n| format!("{}a{}", "{".repeat(n), "}".repeat(n));
        assert_eq!(
            emit_string(&parse(&nested(5000)).unwrap().value),
            nested(5000)
        );
        assert_eq!(read_warnings(&nested(MAX_DEPTH)), "");
        assert!(read_warnings(&nested(MAX_DEPTH + 1)).contains("nested more than"));
    }

    #[test]
    fn text_in_raw_nodes_is_reported() {
        let definition = "\\newcommand{\\hl}[1]{#1}";
        assert_eq!(read_warnings(definition), "");
        for (src, expected) in [
            ("\\newcommand{\\hl}[1]{#1}\\hl{a}", "'\\hl'"),
            (
                "\\newenvironment{e}[1]{#1}{}\\begin{e}{a}b\\end{e}",
                "environment 'e'",
            ),
            ("\\verb|a|", "'\\verb'"),
            ("a & b", "'&'"),
            ("a~b", "'~'"),
            ("\\begin{verbatim}a\\end{verbatim}", "verbatim"),
        ] {
            let messages = read_warnings(src);
            assert_eq!(messages.lines().count(), 1, "{src}: {messages}");
            assert!(messages.contains(expected), "{src}: {messages}");
        }
    }

    #[test]
    fn edits_win_over_the_source() {
        for src in ["a_b", "\\foo"] {
            let mut document = parse(src).unwrap().value;
            let block = &mut document.content.children[0];
            let target = if block.children.is_empty() {
                block
            } else {
                &mut block.children[0]
            };
            target.props.set(prop::CONTENT, "c");
            assert_eq!(emit_string(&document), "c", "{src}");
        }
        let mut document = parse("{a}").unwrap().value;
        document.content.children[0].children[0].kind = node::STRONG.into();
        assert_eq!(emit_string(&document), "\\textbf{a}");
    }

    #[test]
    fn space_before_a_block_is_not_in_the_text() {
        for text in ["ab", "a_b", "[a"] {
            let src = format!("{text} \\begin{{x}}\\end{{x}}");
            let document = parse(&src).unwrap().value;
            let first = &document.content.children[0].children[0];
            assert_eq!(first.props.get_str(prop::CONTENT), Some(text));
            assert_eq!(emit_string(&document), src);
        }
    }

    #[test]
    fn properties_without_a_latex_form_are_reported() {
        use rescribe_std::builder::doc;
        let mut document = doc(|d| {
            d.code_block_lang("x", "rust")
                .ordered_list_from(3, |l| l.item(|i| i.text("a")))
                .para(|i| i.link_titled("u", "t", |i| i.text("a")).image("u", "alt"))
                .table(|t| t.header(|r| r.cell(|c| c.text("a")).cell(|c| c.text("b"))))
        });
        document.metadata.set("author", "A");
        let result = emit(&document).unwrap();
        let messages: Vec<_> = result.warnings.iter().map(|w| w.message.as_str()).collect();
        for expected in [
            "the document property 'author'",
            "the code_block property 'language'",
            "the list property 'start'",
            "the link property 'title'",
            "the image property 'alt'",
            "header cells",
        ] {
            assert!(
                messages.iter().any(|m| m.starts_with(expected)),
                "{expected}: {messages:?}"
            );
        }
    }

    #[test]
    fn lossy_values_are_reported() {
        use rescribe_std::builder::doc;
        let mut document = doc(|d| {
            d.heading(5, |i| i.text("a"))
                .heading(6, |i| i.text("a"))
                .bullet_list(|l| l.item(|i| i.text("a")).item(|i| i.text("b")))
        });
        for item in &mut document.content.children[2].children {
            item.props.set("checked", false);
        }
        let warnings = emit(&document).unwrap().warnings;
        let messages: Vec<_> = warnings.iter().map(|w| w.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "a level 6 heading was written as level 5",
                "the list_item property 'checked' was left out 2 times"
            ]
        );
    }

    #[test]
    fn line_breaks_do_not_take_the_text_after_them() {
        use rescribe_std::builder::doc;
        let document = doc(|d| {
            d.para(|i| i.text("*a").br().text(" ").text("*b *c").br().text("[d"))
                .para(|i| i.br().strong(|i| i.text("*e")))
                .table(|t| {
                    t.row(|r| r.cell(|c| c.text("f")))
                        .row(|r| r.cell(|c| c.text("*g")).cell(|c| c.text("*h")))
                })
                .para(|i| i.text("*i"))
        });
        assert_eq!(
            emit_string(&document),
            "*a\\\\\n {*}b *c\\\\\n{[}d\n\n\\\\\n\\textbf{*e}\n\n\
             \\begin{tabular}{ll}\nf \\\\\n{*}g & *h \\\\\n\\end{tabular}\n\n*i"
        );
        let source = "a \\\\ *b";
        assert_eq!(emit_string(&parse(source).unwrap().value), source);
    }

    #[test]
    fn table_columns_keep_their_alignment() {
        use rescribe_std::builder::doc;
        let mut document =
            doc(|d| d.table(|t| t.row(|r| r.cell(|c| c.text("a")).cell(|c| c.text("b")))));
        let table = &mut document.content.children[0];
        table.props.set(COLUMN_ALIGNMENTS, "right,center");
        assert!(emit_string(&document).contains("\\begin{tabular}{rc}"));
        assert!(emit(&document).unwrap().warnings.is_empty());
    }

    #[test]
    fn foreign_documents() {
        use rescribe_std::builder::doc;
        let document = doc(|d| {
            d.heading(1, |i| i.text("50% off"))
                .para(|i| i.text("plain ").strong(|i| i.text("a_b")))
        });
        assert_eq!(
            emit_string(&document),
            "\\section{50\\% off}\n\nplain \\textbf{a\\_b}"
        );
    }

    #[test]
    fn full_document() {
        let full = |src: &str| {
            let doc = parse(src).unwrap().value;
            String::from_utf8(emit_full_document(&doc).unwrap().value).unwrap()
        };
        assert_eq!(
            full("hi"),
            "\\documentclass{article}\n\\begin{document}\nhi\n\\end{document}\n"
        );
        let complete = "\\documentclass{x}\n\\begin{document}hi\\end{document}";
        assert_eq!(full(complete), complete);
    }
}
