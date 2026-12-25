//! Streaming writer: prints VimWiki source as events arrive.
//!
//! State is the stack of open containers, each remembering only what kind of block it last held,
//! because that decides whether a separator line is needed before the next one.

use std::io::{self, Write};

use crate::ast::{CellKind, CodeDelimiter, ColumnAlign, CommentStyle, QuoteStyle};
use crate::events::Event;

/// Bytes gathered before writing to the sink while a top-level block is still open.
const FLUSH_THRESHOLD: usize = 4096;

#[derive(Clone, Copy, PartialEq)]
enum BlockKind {
    Paragraph,
    Quote,
    List {
        /// Column of the markers.
        column: usize,
    },
    Table,
    /// A comment or placeholder, which would join a paragraph or table directly above it.
    Note,
    Other,
}

#[derive(Clone, Copy)]
enum ContainerKind {
    Root,
    Quote(QuoteStyle),
    List {
        ordered: bool,
        column: usize,
        next_number: usize,
    },
    Item {
        /// Column of the item's marker.
        column: usize,
    },
}

struct Container {
    kind: ContainerKind,
    previous: Option<BlockKind>,
}

/// The comment being written.
#[derive(Clone, Copy)]
struct OpenComment {
    /// Every line gets its own `%%`, rather than one `%%+ … +%%` around all.
    per_line: bool,
    in_line: bool,
    first: bool,
}

/// What inline events are being written into; decides how a line break is rendered.
#[derive(Clone, Copy, PartialEq)]
enum Context {
    None,
    Paragraph,
    Heading {
        level: usize,
    },
    Table,
    Cell,
    /// A code or math block.
    Verbatim,
    Definitions,
}

/// Event-driven VimWiki writer over any [`Write`] sink.
///
/// Output reaches the sink whenever a top-level block ends, and in between once a few kilobytes
/// have gathered. After a write error nothing more is written; see [`Writer::error`].
pub struct Writer<W: Write> {
    sink: W,
    out: String,
    error: Option<io::Error>,
    containers: Vec<Container>,
    context: Context,
    arrow_depth: usize,
    /// Blanks after the quote prefix of each line of the current block.
    indent: usize,
    /// A line has begun and its prefix is not written yet.
    at_line_start: bool,
    /// The current item's marker is written and the rest of its line is empty.
    after_marker: bool,
    /// The current definition term is written and its line is still open.
    after_term: bool,
    comment: Option<OpenComment>,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            out: String::new(),
            error: None,
            containers: vec![Container {
                kind: ContainerKind::Root,
                previous: None,
            }],
            context: Context::None,
            arrow_depth: 0,
            indent: 0,
            at_line_start: true,
            after_marker: false,
            after_term: false,
            comment: None,
        }
    }

    /// The first error the sink returned, if any.
    pub fn error(&self) -> Option<&io::Error> {
        self.error.as_ref()
    }

    /// Write out everything and return the sink.
    pub fn finish(mut self) -> W {
        self.flush();
        self.sink
    }

    fn flush(&mut self) {
        if self.error.is_none() && !self.out.is_empty() {
            self.error = self.sink.write_all(self.out.as_bytes()).err();
        }
        self.out.clear();
    }

    pub fn write_event(&mut self, event: Event<'_>) {
        self.event(event);
        let between_blocks = self.containers.len() == 1 && self.context == Context::None;
        if between_blocks || self.out.len() >= FLUSH_THRESHOLD {
            self.flush();
        }
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::StartParagraph => {
                self.start_block(BlockKind::Paragraph);
                self.context = Context::Paragraph;
            }
            Event::StartHeading { level, centered } => {
                self.start_block(BlockKind::Other);
                if centered && self.indent == 0 {
                    self.indent = 1;
                }
                let level = level.clamp(1, 6);
                self.repeat("=", level);
                self.push(" ");
                self.context = Context::Heading { level };
            }
            Event::EndHeading => {
                if let Context::Heading { level } = self.context {
                    self.push(" ");
                    self.repeat("=", level);
                }
                self.end_leaf();
            }
            Event::EndParagraph => self.end_leaf(),

            Event::StartBlockquote { style } => {
                self.start_block(BlockKind::Quote);
                self.end_marker_line();
                if style == QuoteStyle::Arrow {
                    self.arrow_depth += 1;
                }
                self.open(ContainerKind::Quote(style));
            }
            Event::EndBlockquote => {
                if self.container().previous.is_none() {
                    self.quote_separator();
                }
                self.containers.pop();
                self.arrow_depth = self
                    .containers
                    .iter()
                    .filter(|c| matches!(c.kind, ContainerKind::Quote(QuoteStyle::Arrow)))
                    .count();
            }
            Event::StartList { ordered, indent } => {
                let column = match self.container().kind {
                    ContainerKind::Item { column } if indent <= column => column + 2,
                    _ => indent,
                };
                self.start_block(BlockKind::List { column });
                self.end_marker_line();
                self.open(ContainerKind::List {
                    ordered,
                    column,
                    next_number: 1,
                });
            }
            Event::EndList => self.close(),
            Event::StartListItem { marker, checkbox } => self.start_item(&marker, checkbox),
            Event::EndListItem => {
                self.end_marker_line();
                self.close();
            }

            Event::StartCodeBlock { attributes } => {
                self.start_block(BlockKind::Other);
                self.push("{{{");
                self.push(attributes.as_deref().unwrap_or_default());
                self.end_line();
                self.context = Context::Verbatim;
            }
            Event::StartMathBlock { environment } => {
                self.start_block(BlockKind::Other);
                self.push("{{$");
                if let Some(environment) = environment {
                    self.push("%");
                    self.push(&environment);
                    self.push("%");
                }
                self.end_line();
                self.context = Context::Verbatim;
            }
            Event::CodeLine(line) | Event::MathLine(line) => {
                self.quote_prefix();
                self.out.push_str(&line);
                self.end_line();
            }
            Event::EndCodeBlock => {
                self.push("}}}");
                self.end_leaf();
            }
            Event::EndMathBlock => {
                self.push("}}$");
                self.end_leaf();
            }

            Event::HorizontalRule => {
                self.start_block(BlockKind::Other);
                self.push("----");
                self.end_leaf();
            }
            Event::Placeholder { kind, value } => {
                let in_line = self.start_note();
                self.push("%");
                self.push(kind.name());
                if let Some(value) = value {
                    self.push(" ");
                    self.one_line(&value);
                }
                if !in_line {
                    self.end_line();
                }
            }
            Event::PlainHtml(html) => {
                self.start_block(BlockKind::Other);
                self.push("%plainhtml");
                self.one_line(&html);
                self.end_leaf();
            }
            Event::StartComment { style } => self.start_comment(style),
            Event::CommentLine(line) => self.comment_line(&line),
            Event::EndComment => self.end_comment(),

            Event::StartTable { centered } => {
                self.start_block(BlockKind::Table);
                self.end_marker_line();
                if centered && self.indent == 0 {
                    self.indent = 1;
                }
                self.context = Context::Table;
            }
            Event::EndTable => self.context = Context::None,
            Event::TableSeparator(columns) => {
                self.push("|");
                for column in columns {
                    self.push(match column {
                        ColumnAlign::Default => "---|",
                        ColumnAlign::Left => ":--|",
                        ColumnAlign::Center => ":--:|",
                        ColumnAlign::Right => "--:|",
                    });
                }
                self.end_line();
            }
            Event::StartTableRow => self.push("|"),
            Event::EndTableRow => self.end_line(),
            Event::StartTableCell { kind } => {
                self.push(match kind {
                    CellKind::Normal => " ",
                    CellKind::SpanLeft => " >",
                    CellKind::SpanUp => " \\/",
                });
                self.context = Context::Cell;
            }
            Event::EndTableCell => {
                self.push(" |");
                self.context = Context::Table;
            }

            Event::StartDefinitionList => {
                self.start_block(BlockKind::Other);
                self.end_marker_line();
                self.context = Context::Definitions;
            }
            Event::EndDefinitionList => {
                self.end_term_line();
                self.context = Context::None;
            }
            Event::StartDefinitionTerm => self.end_term_line(),
            Event::EndDefinitionTerm => {
                self.push("::");
                self.after_term = true;
            }
            Event::StartDefinitionDesc { on_term_line } => {
                if on_term_line && self.after_term {
                    self.after_term = false;
                } else {
                    self.end_term_line();
                    self.push("::");
                }
                self.push(" ");
            }
            Event::EndDefinitionDesc => self.end_line(),

            Event::Text(text) => self.text(&text),
            Event::SoftBreak => self.line_break(),
            Event::StartBold | Event::EndBold => self.push("*"),
            Event::StartItalic | Event::EndItalic => self.push("_"),
            Event::StartStrikethrough | Event::EndStrikethrough => self.push("~~"),
            Event::StartSuperscript | Event::EndSuperscript => self.push("^"),
            Event::StartSubscript | Event::EndSubscript => self.push(",,"),
            Event::InlineCode { code, delimiter } => {
                // Braces protect a `|` from ending the cell.
                let plain =
                    !code.contains('`') && !(self.context == Context::Cell && code.contains('|'));
                let (open, close) = match delimiter {
                    CodeDelimiter::Backtick if plain => ("`", "`"),
                    _ => ("{{{", "}}}"),
                };
                self.push(open);
                self.one_line(&code);
                self.push(close);
            }
            Event::InlineMath(math) => {
                self.push("$");
                self.one_line(&math);
                self.push("$");
            }
            Event::StartLink { url, described } => {
                self.push("[[");
                self.one_line(&url);
                if described {
                    self.push("|");
                }
            }
            Event::EndLink => self.push("]]"),
            Event::InlineImage { url, alt, style } => {
                self.push("{{");
                self.one_line(&url);
                if alt.is_some() || style.is_some() {
                    self.push("|");
                    self.one_line(alt.as_deref().unwrap_or_default());
                }
                if let Some(style) = style {
                    self.push("|");
                    self.one_line(&style);
                }
                self.push("}}");
            }
            Event::Url(url) => self.push(&url),
            Event::Tags(tags) => {
                self.push(":");
                self.push(&tags);
                self.push(":");
            }
            Event::InlineHtml(tag) => self.one_line(&tag),
            Event::Keyword(word) => self.push(&word),
        }
    }

    fn container(&self) -> &Container {
        // The root is never popped: `close` checks, and quotes pop only what they pushed.
        &self.containers[self.containers.len() - 1]
    }

    fn open(&mut self, kind: ContainerKind) {
        self.containers.push(Container {
            kind,
            previous: None,
        });
    }

    fn close(&mut self) {
        if self.containers.len() > 1 {
            self.containers.pop();
        }
    }

    /// Append to the current line, writing its prefix first if it is a new one.
    fn push(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        self.quote_prefix_and_indent();
        self.after_marker = false;
        self.out.push_str(s);
    }

    fn repeat(&mut self, s: &str, count: usize) {
        for _ in 0..count {
            self.push(s);
        }
    }

    fn quote_prefix(&mut self) {
        for _ in 0..self.arrow_depth {
            self.out.push_str("> ");
        }
    }

    fn quote_prefix_and_indent(&mut self) {
        if self.at_line_start {
            self.at_line_start = false;
            self.quote_prefix();
            self.out.extend(std::iter::repeat_n(' ', self.indent));
        }
    }

    fn end_line(&mut self) {
        self.out.push('\n');
        self.at_line_start = true;
        self.after_marker = false;
    }

    fn end_leaf(&mut self) {
        if !self.at_line_start {
            self.end_line();
        }
        self.context = Context::None;
    }

    fn end_marker_line(&mut self) {
        if self.after_marker {
            self.end_line();
        }
    }

    fn end_term_line(&mut self) {
        if self.after_term {
            self.after_term = false;
            self.end_line();
        }
    }

    /// `>` alone: ends the paragraph or the nested quote before it, but not this quote.
    fn quote_separator(&mut self) {
        for depth in 0..self.arrow_depth {
            self.out.push_str(if depth == 0 { ">" } else { " >" });
        }
        self.end_line();
    }

    /// Write the separator that keeps the next block apart from the previous one, and set the
    /// indentation of its lines. This mirrors where `BlockParser` attaches a block.
    fn start_block(&mut self, kind: BlockKind) {
        use BlockKind::{List, Note, Other, Paragraph, Quote, Table};
        let current = self.containers.len() - 1;
        let container = &mut self.containers[current];
        let previous = container.previous.replace(kind);
        match container.kind {
            ContainerKind::Root | ContainerKind::List { .. } => {
                if previous.is_some() {
                    self.end_line();
                }
                self.indent = 0;
            }
            ContainerKind::Quote(QuoteStyle::Arrow) => {
                self.indent = 0;
                let separate = match (previous, kind) {
                    (None, _) => kind == Note,
                    (Some(Note), _) => false,
                    (Some(Paragraph), Quote) | (Some(Quote), Paragraph) => false,
                    _ => true,
                };
                if separate {
                    self.quote_separator();
                }
            }
            ContainerKind::Quote(QuoteStyle::Indented) => {
                if previous.is_some() {
                    self.end_line();
                }
                self.indent = 4;
            }
            ContainerKind::Item { column } => {
                self.indent = match previous {
                    // Not deeper than the nested list's markers, or it would continue that list.
                    Some(List { column: nested }) => nested.min(column + 2),
                    _ => column + 2,
                };
                let blank = matches!(
                    (previous, kind),
                    (Some(Paragraph), Paragraph | Note)
                        | (Some(List { .. }), Table | Note | Other)
                        | (Some(Table), Table | Note)
                );
                if blank {
                    self.end_line();
                }
                if kind != Paragraph {
                    self.end_marker_line();
                }
                if kind == Table && !blank {
                    // Indentation would center the table.
                    self.indent = 0;
                }
            }
        }
    }

    fn start_item(&mut self, marker: &str, checkbox: Option<char>) {
        let current = self.containers.len() - 1;
        let (column, marker) = match &mut self.containers[current].kind {
            ContainerKind::List {
                ordered,
                column,
                next_number,
            } => {
                let number = *next_number;
                *next_number += 1;
                let marker = match marker {
                    "" if *ordered => format!("{number}."),
                    "" => "*".to_string(),
                    _ => marker.to_string(),
                };
                (*column, marker)
            }
            _ => (0, "*".to_string()),
        };
        self.indent = column;
        self.push(&marker);
        self.push(" ");
        if let Some(symbol) = checkbox {
            self.push("[");
            self.push(symbol.encode_utf8(&mut [0; 4]));
            self.push("] ");
        }
        self.after_marker = true;
        self.open(ContainerKind::Item { column });
    }

    /// Prepare for a comment or placeholder on a line of its own. Returns whether it stands among
    /// inlines, whose line breaks then end its line.
    fn start_note(&mut self) -> bool {
        match self.context {
            Context::None => {
                self.start_block(BlockKind::Note);
                if self.arrow_depth > 0 {
                    // After a quote's `>` this would be text.
                    self.at_line_start = false;
                }
                false
            }
            Context::Table | Context::Verbatim => false,
            Context::Paragraph => {
                self.at_line_start = false;
                true
            }
            _ => true,
        }
    }

    fn start_comment(&mut self, style: CommentStyle) {
        let shares_line = match self.context {
            Context::Paragraph => !self.at_line_start,
            Context::Heading { .. } | Context::Cell | Context::Definitions => true,
            _ => false,
        };
        let in_line = if style == CommentStyle::Inline && self.context == Context::Paragraph {
            true
        } else {
            self.start_note()
        };
        self.comment = Some(OpenComment {
            per_line: style == CommentStyle::Line && !shares_line,
            in_line,
            first: true,
        });
    }

    fn comment_line(&mut self, line: &str) {
        let Some(comment) = &mut self.comment else {
            return;
        };
        let OpenComment {
            per_line,
            in_line,
            first,
        } = *comment;
        comment.first = false;
        if per_line {
            if !first {
                self.out.push('\n');
            }
            self.push("%%");
            if line.starts_with('+') {
                // `%%+` would open the other kind of comment.
                self.push(" ");
            }
        } else if first {
            self.push("%%+");
        } else if self.context == Context::Paragraph || !in_line {
            self.out.push('\n');
        } else {
            self.push(" ");
        }
        self.out.push_str(line);
    }

    fn end_comment(&mut self) {
        if let Some(comment) = self.comment.take() {
            if !comment.per_line {
                self.push("+%%");
            }
            if !comment.in_line {
                self.end_line();
            }
        }
    }

    fn line_break(&mut self) {
        if self.context == Context::Paragraph {
            self.end_line();
        } else {
            self.push(" ");
        }
    }

    fn one_line(&mut self, s: &str) {
        for (i, line) in s.split('\n').enumerate() {
            if i > 0 {
                self.push(" ");
            }
            self.push(line);
        }
    }

    fn text(&mut self, text: &str) {
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.line_break();
            }
            if self.context == Context::Cell {
                self.cell_text(line);
                continue;
            }
            let rule = line.len() >= 4 && line.bytes().all(|b| b == b'-');
            if rule && self.at_line_start && self.indent == 0 && self.arrow_depth == 0 {
                self.push(" ");
            }
            self.push(line);
        }
    }

    /// A bare `|` would end the cell.
    fn cell_text(&mut self, text: &str) {
        let mut parts = text.split('|');
        self.push(parts.next().unwrap_or_default());
        for part in parts {
            if !self.out.ends_with('\\') {
                self.push("\\");
            }
            self.push("|");
            self.push(part);
        }
    }
}
