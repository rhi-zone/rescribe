//! Block-level state machine.
//!
//! It is fed one line at a time and queues tokens that hold source ranges.
//! What it retains between lines is the unfinished block:
//!
//! - A paragraph, list item text, run of bird tracks, example or table lasts
//!   until a line that can't continue it.
//! - Paragraphs nested in a list item are indented by four more columns than
//!   the list. Haddock only accepts them if every line up to the next blank
//!   line is indented that much, so indented lines after a list item are held
//!   back until that blank line.
//! - A `@` line opens a code block only if there is a closing `@`, so the lines
//!   after it are held back until that is found.

use std::collections::VecDeque;

use crate::ast::{Diagnostic, ListMarker, Severity, Span};
use crate::inline::Scanner;
use crate::source::{Src, indent_len, is_blank, is_space, trim_span};
use crate::table::{self, GridTable};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ListKind {
    Unordered,
    Ordered,
    Definition,
}

pub(crate) enum BlockTok {
    OpenList {
        kind: ListKind,
        start: usize,
    },
    CloseList {
        kind: ListKind,
        end: usize,
    },
    OpenItem {
        marker: ListMarker,
        start: usize,
    },
    OpenDefinition {
        term: Span,
        colon: bool,
        start: usize,
    },
    CloseItem {
        kind: ListKind,
        end: usize,
    },
    /// A code block if its text is a single `@...@`.
    Paragraph(Vec<Span>),
    /// Text on the line of a definition list label: always a paragraph.
    Description(Vec<Span>),
    Heading {
        level: u8,
        title: Span,
        span: Span,
    },
    Fenced {
        lines: Vec<Span>,
        span: Span,
    },
    BirdTracks {
        lines: Vec<Span>,
        span: Span,
    },
    Example {
        expression: Span,
        result: Vec<Span>,
        span: Span,
    },
    Property {
        content: Span,
        span: Span,
    },
    Since {
        version: Span,
        span: Span,
    },
    Table {
        table: GridTable,
        span: Span,
    },
}

#[derive(Clone, Copy)]
struct Line {
    raw: Span,
    /// Without the indentation of the enclosing list items.
    body: Span,
}

struct OpenList {
    kind: ListKind,
    /// Indentation of the paragraph that the list, or its latest item after a
    /// blank line, started in.
    indent: String,
    /// Whether the current item has nested paragraphs.
    nested: bool,
}

struct Level {
    /// Length of the indentation that is stripped, of `Machine::prefix`.
    prefix_len: usize,
    list: Option<OpenList>,
}

#[derive(Default)]
enum Leaf {
    #[default]
    None,
    Paragraph(Vec<Span>),
    ItemText(Vec<Span>),
    /// `[label]` alone on a line: a link if the next line is `(url)`, else the
    /// start of a definition.
    Label(Line),
    BirdTracks(Vec<Span>),
    Example {
        indent: String,
        expression: Span,
        result: Vec<Span>,
        start: usize,
    },
    Table {
        width: usize,
        lines: Vec<Span>,
    },
    /// The opening `@` line and what followed it.
    Fence(Vec<Line>),
}

pub(crate) struct Marker {
    kind: MarkerKind,
    len: usize,
}

pub(crate) enum MarkerKind {
    Item(ListMarker),
    /// Range of the term within the marker.
    Definition {
        term: (usize, usize),
        colon: bool,
    },
}

pub(crate) struct Machine {
    levels: Vec<Level>,
    /// Indentation of the deepest level.
    prefix: String,
    leaf: Leaf,
    /// Lines whose level isn't known yet.
    held: Vec<Span>,
    held_level: usize,
    held_prefix: String,
    /// Blank lines since the last other line.
    blanks: usize,
    first_blank_empty: bool,
    /// Whether an item after the blank lines continues the list without a new
    /// paragraph, and so without changing its indentation.
    list_continues: bool,
    /// `@` lines before this offset are known not to be closed.
    no_fence_before: usize,
    /// End of the last line that belongs to a block.
    last_end: usize,
    pub out: VecDeque<BlockTok>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Machine {
    pub fn new() -> Self {
        Machine {
            levels: vec![Level {
                prefix_len: 0,
                list: None,
            }],
            prefix: String::new(),
            leaf: Leaf::None,
            held: Vec::new(),
            held_level: 0,
            held_prefix: String::new(),
            blanks: 0,
            first_blank_empty: false,
            list_continues: false,
            no_fence_before: 0,
            last_end: 0,
            out: VecDeque::new(),
            diagnostics: Vec::new(),
        }
    }

    /// Start of the earliest line that is still needed.
    pub fn retained_from(&self) -> Option<usize> {
        let leaf = match &self.leaf {
            Leaf::None => None,
            Leaf::Paragraph(lines)
            | Leaf::ItemText(lines)
            | Leaf::BirdTracks(lines)
            | Leaf::Table { lines, .. } => lines.first().map(|line| line.start),
            Leaf::Label(line) => Some(line.raw.start),
            Leaf::Example { start, .. } => Some(*start),
            Leaf::Fence(lines) => lines.first().map(|line| line.raw.start),
        };
        leaf.or(self.held.first().map(|line| line.start))
    }

    /// Feed a line, without its line break.
    pub fn line(&mut self, src: Src, raw: Span) {
        let text = src.get(raw);
        if self.levels.len() == 1 && matches!(self.leaf, Leaf::Fence(_)) {
            self.feed(src, Line { raw, body: raw });
            return;
        }
        let blank = is_blank(text);
        if !self.held.is_empty() {
            if blank {
                self.release(src, true);
            } else {
                self.narrow(text);
                self.held.push(raw);
                if self.held_level == 0 {
                    self.release(src, false);
                }
                return;
            }
        }
        if blank {
            self.blank(src, raw);
            return;
        }
        if self.blanks > 0 {
            if self.hold(text) {
                self.held.push(raw);
                return;
            }
            if let Leaf::Fence(_) = self.leaf {
                self.abandon_fence(src);
                self.line(src, raw);
                return;
            }
            self.enter(0);
        }
        self.feed_raw(src, raw);
    }

    pub fn finish(&mut self, src: Src) {
        loop {
            self.release(src, true);
            if !matches!(self.leaf, Leaf::Fence(_)) {
                break;
            }
            self.abandon_fence(src);
        }
        self.finish_leaf(src);
        self.enter(0);
        self.close_list();
    }

    fn feed_raw(&mut self, src: Src, raw: Span) {
        let body = Span::new(raw.start + self.prefix.len(), raw.end);
        self.feed(src, Line { raw, body });
    }

    fn blank(&mut self, src: Src, raw: Span) {
        if let Leaf::Fence(lines) = &mut self.leaf {
            let body = Span::new(raw.end, raw.end);
            lines.push(Line { raw, body });
        } else {
            self.finish_leaf(src);
        }
        self.blanks += 1;
        if self.blanks == 1 {
            self.first_blank_empty = raw.start == raw.end;
            // White space in blank lines within nested paragraphs doesn't count.
            let text = if self.levels.len() == 1 {
                src.get(raw)
            } else {
                ""
            };
            self.list_continues = self
                .top()
                .list
                .as_ref()
                .is_some_and(|list| text.starts_with(&list.indent));
        }
    }

    fn top(&mut self) -> &mut Level {
        self.levels.last_mut().expect("the root level stays open")
    }

    // ── Nested paragraphs ─────────────────────────────────────────────────

    /// Decide whether the first line after a blank line may belong to a list
    /// item, in which case it has to be held.
    fn hold(&mut self, text: &str) -> bool {
        let depth = self.levels.len() - 1;
        // A second blank line ends all nesting.
        if self.blanks != 1 || (depth == 0 && !self.first_blank_empty) {
            return false;
        }
        let common = common_prefix(text, &self.prefix);
        let child = self.levels[depth]
            .list
            .as_ref()
            .filter(|_| common == self.prefix.len())
            .and_then(|list| text[common..].strip_prefix(list.indent.as_str()))
            .and_then(|rest| rest.strip_prefix(NESTING));
        if let Some(rest) = child {
            self.held_level = depth + 1;
            self.held_prefix = text[..text.len() - rest.len()].to_string();
        } else {
            self.held_level = self.level_for(common);
            self.held_prefix = text[..self.levels[self.held_level].prefix_len].to_string();
        }
        self.held_level > 0
    }

    /// The deepest open level whose indentation is at most `len` long.
    fn level_for(&self, len: usize) -> usize {
        self.levels.partition_point(|level| level.prefix_len <= len) - 1
    }

    /// Lower the level of the held lines to what another line allows.
    fn narrow(&mut self, text: &str) {
        let common = common_prefix(text, &self.held_prefix);
        if common < self.held_prefix.len() {
            self.held_level = self.level_for(common);
            self.held_prefix
                .truncate(self.levels[self.held_level].prefix_len);
        }
    }

    /// Feed the held lines. Unless `complete`, more lines of theirs may follow.
    fn release(&mut self, src: Src, complete: bool) {
        while !self.held.is_empty() {
            let held = std::mem::take(&mut self.held);
            let depth = self.levels.len() - 1;
            if self.held_level < depth && matches!(self.leaf, Leaf::Fence(_)) {
                // This changes the open levels, so the lines start over.
                self.abandon_fence(src);
                for raw in held {
                    self.line(src, raw);
                }
                if complete {
                    continue;
                }
                return;
            }
            if self.held_level > depth {
                if let Some(list) = &mut self.top().list {
                    list.nested = true;
                }
                self.prefix = std::mem::take(&mut self.held_prefix);
                self.levels.push(Level {
                    prefix_len: self.prefix.len(),
                    list: None,
                });
            } else {
                self.enter(self.held_level);
            }
            for raw in held {
                self.feed_raw(src, raw);
            }
        }
    }

    /// Close the levels deeper than `level`.
    fn enter(&mut self, level: usize) {
        while self.levels.len() - 1 > level {
            self.close_list();
            self.levels.pop();
            let len = self.top().prefix_len;
            self.prefix.truncate(len);
        }
    }

    // ── Lines at the current level ────────────────────────────────────────

    fn feed(&mut self, src: Src, line: Line) {
        let after_blank = std::mem::take(&mut self.blanks) > 0;
        let text = src.get(line.body);
        match std::mem::take(&mut self.leaf) {
            Leaf::None => self.start(src, line, after_blank),
            Leaf::Paragraph(mut lines) => {
                lines.push(line.body);
                self.leaf = Leaf::Paragraph(lines);
            }
            Leaf::ItemText(mut lines) => {
                let list = self.top().list.as_ref().expect("item text is in a list");
                if let Some(rest) = text.strip_prefix(list.indent.as_str())
                    && let Some(marker) = marker(list.kind, rest.trim_start_matches(is_space))
                {
                    self.leaf = Leaf::ItemText(lines);
                    self.finish_leaf(src);
                    self.open_item(src, line, marker, None);
                } else {
                    lines.push(line.body);
                    self.leaf = Leaf::ItemText(lines);
                }
            }
            Leaf::Label(first) => {
                if Scanner::new(0..text.len())
                    .url_target(text, 0, text.len())
                    .is_some()
                {
                    self.close_list();
                    self.leaf = Leaf::Paragraph(vec![first.body, line.body]);
                } else {
                    self.leaf = Leaf::Label(first);
                    self.resolve_label(src);
                    self.feed(src, line);
                }
            }
            Leaf::BirdTracks(mut lines) => {
                if text.trim_start_matches(is_space).starts_with('>') {
                    lines.push(line.body);
                    self.leaf = Leaf::BirdTracks(lines);
                } else {
                    self.leaf = Leaf::BirdTracks(lines);
                    self.finish_leaf(src);
                    self.start(src, line, false);
                }
            }
            Leaf::Example {
                indent,
                expression,
                mut result,
                start,
            } => {
                let next = text.trim_start_matches(is_space).starts_with(">>>");
                if !next {
                    let skip = if text.starts_with(&indent) {
                        indent.len()
                    } else {
                        0
                    };
                    result.push(Span::new(line.body.start + skip, line.body.end));
                }
                self.leaf = Leaf::Example {
                    indent,
                    expression,
                    result,
                    start,
                };
                if next {
                    self.finish_leaf(src);
                    self.start(src, line, false);
                }
            }
            Leaf::Table { width, mut lines } => {
                if table::is_table_line(text, width) {
                    lines.push(line.body);
                    self.leaf = Leaf::Table { width, lines };
                } else if let Some(lines) = self.finish_table(src, lines, width) {
                    self.leaf = Leaf::Paragraph(lines);
                    self.feed(src, line);
                } else {
                    self.start(src, line, false);
                }
            }
            Leaf::Fence(lines) => self.feed_fence(src, lines, line),
        }
        if !matches!(self.leaf, Leaf::Label(_) | Leaf::Fence(_)) {
            self.last_end = line.body.end;
        }
    }

    /// The first line after the opening `@` can't close the block, even if it
    /// starts with `@`.
    fn feed_fence(&mut self, src: Src, mut lines: Vec<Line>, line: Line) {
        let text = src.get(line.body);
        let indent = indent_len(text);
        if lines.len() == 1 || !text[indent..].starts_with('@') {
            lines.push(line);
            self.leaf = Leaf::Fence(lines);
            return;
        }
        let close = line.body.start + indent;
        let mut content: Vec<Span> = lines[1..].iter().map(|line| line.body).collect();
        // If the closing `@` is indented, all lines lose one space, provided
        // that they have it.
        if text.starts_with(' ')
            && content
                .iter()
                .all(|&line| line.start == line.end || src.get(line).starts_with(' '))
        {
            for line in &mut content {
                line.start = (line.start + 1).min(line.end);
            }
        }
        let open = trim_span(src, lines[0].body);
        self.out.push_back(BlockTok::Fenced {
            lines: content,
            span: Span::new(open.start, close + 1),
        });
        self.last_end = close + 1;
        // Text after the closing `@` starts another block.
        let rest = Span::new(close + 1, line.body.end);
        if !is_blank(src.get(rest)) {
            self.start(
                src,
                Line {
                    raw: line.raw,
                    body: rest,
                },
                false,
            );
        }
    }

    /// Feed the lines after an `@` that turned out not to be closed as if it
    /// were text.
    fn abandon_fence(&mut self, src: Src) {
        let Leaf::Fence(lines) = std::mem::take(&mut self.leaf) else {
            return;
        };
        let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
            return;
        };
        self.diagnostics.push(
            Diagnostic::new(Severity::Warning, "code block is not closed by `@`")
                .with_span(trim_span(src, first.body))
                .with_code("haddock::unclosed-code-block"),
        );
        self.no_fence_before = last.raw.end + 1;
        self.blanks = 0;
        // The first paragraph is known to be at this level.
        let paragraph = lines
            .iter()
            .position(|line| is_blank(src.get(line.raw)))
            .unwrap_or(lines.len());
        for line in &lines[..paragraph] {
            self.feed(src, *line);
        }
        for line in &lines[paragraph..] {
            self.line(src, line.raw);
        }
    }

    /// Start a block.
    fn start(&mut self, src: Src, line: Line, after_blank: bool) {
        let text = src.get(line.body);
        let indent = indent_len(text);
        let rest = &text[indent..];
        let at = line.body.start + indent;
        let span = trim_span(src, line.body);

        if after_blank
            && self.list_continues
            && let Some(list) = &self.top().list
            && !list.nested
            && let Some(marker) = marker(list.kind, rest)
        {
            self.open_item(src, line, marker, None);
            return;
        }
        for kind in [ListKind::Unordered, ListKind::Ordered] {
            if let Some(marker) = marker(kind, rest) {
                self.open_item(src, line, marker, Some(&text[..indent]));
                return;
            }
        }
        if rest.starts_with('[')
            && let Some(marker) = marker(ListKind::Definition, rest)
            && Scanner::new(0..rest.len())
                .link(rest, 0, rest.len(), true)
                .is_none()
        {
            self.leaf = Leaf::Label(line);
            let MarkerKind::Definition { colon, .. } = marker.kind else {
                return;
            };
            if colon || !is_blank(&rest[marker.len..]) {
                self.resolve_label(src);
            }
            return;
        }

        self.close_list();
        if let Some(expression) = rest.strip_prefix(">>>") {
            let expression = Span::new(line.body.end - expression.len(), line.body.end);
            self.leaf = Leaf::Example {
                indent: text[..indent].to_string(),
                expression: trim_span(src, expression),
                result: Vec::new(),
                start: at,
            };
        } else if let Some(width) = table::top_border(rest) {
            self.leaf = Leaf::Table {
                width,
                lines: vec![line.body],
            };
        } else if rest.starts_with('>') {
            self.leaf = Leaf::BirdTracks(vec![line.body]);
        } else if span.end - span.start == 1 && rest.starts_with('@') && at >= self.no_fence_before
        {
            self.leaf = Leaf::Fence(vec![line]);
        } else if let Some(version) = since(rest) {
            self.out.push_back(BlockTok::Since {
                version: Span::new(span.end - version.len(), span.end),
                span,
            });
        } else if let Some(content) = rest.strip_prefix("prop>").filter(|s| !s.is_empty()) {
            let content = Span::new(line.body.end - content.len(), line.body.end);
            self.out.push_back(BlockTok::Property {
                content: trim_span(src, content),
                span,
            });
        } else if let Some((level, title)) = heading(rest) {
            self.out.push_back(BlockTok::Heading {
                level,
                title: Span::new(line.body.end - title.len(), line.body.end),
                span: Span::new(at, line.body.end),
            });
        } else {
            self.leaf = Leaf::Paragraph(vec![line.body]);
        }
    }

    // ── Lists ─────────────────────────────────────────────────────────────

    /// Open a list item. `indent` is given if it starts a paragraph.
    fn open_item(&mut self, src: Src, line: Line, marker: Marker, indent: Option<&str>) {
        let kind = match &marker.kind {
            MarkerKind::Item(ListMarker::Asterisk | ListMarker::Dash) => ListKind::Unordered,
            MarkerKind::Item(_) => ListKind::Ordered,
            MarkerKind::Definition { .. } => ListKind::Definition,
        };
        let start = line.body.start + indent_len(src.get(line.body));
        let end = self.last_end;
        if self
            .top()
            .list
            .as_ref()
            .is_some_and(|list| list.kind != kind)
        {
            self.close_list();
        }
        if let Some(list) = &mut self.top().list {
            list.nested = false;
            if let Some(indent) = indent {
                list.indent = indent.to_string();
            }
            self.out.push_back(BlockTok::CloseItem { kind, end });
        } else {
            self.top().list = Some(OpenList {
                kind,
                indent: indent.unwrap_or_default().to_string(),
                nested: false,
            });
            self.out.push_back(BlockTok::OpenList { kind, start });
        }
        self.out.push_back(match marker.kind {
            MarkerKind::Item(marker) => BlockTok::OpenItem { marker, start },
            MarkerKind::Definition { term, colon } => BlockTok::OpenDefinition {
                term: Span::new(start + term.0, start + term.1),
                colon,
                start,
            },
        });
        self.last_end = start + marker.len;
        let rest = Span::new(start + marker.len, line.body.end);
        self.leaf = Leaf::ItemText(vec![rest]);
    }

    fn close_list(&mut self) {
        let end = self.last_end;
        if let Some(OpenList { kind, .. }) = self.top().list.take() {
            self.out.push_back(BlockTok::CloseItem { kind, end });
            self.out.push_back(BlockTok::CloseList { kind, end });
        }
    }

    /// Open a definition for a held `[label]` line.
    fn resolve_label(&mut self, src: Src) {
        let Leaf::Label(line) = self.leaf else {
            return;
        };
        self.leaf = Leaf::None;
        let text = src.get(line.body);
        let indent = indent_len(text);
        if let Some(marker) = marker(ListKind::Definition, &text[indent..]) {
            self.open_item(src, line, marker, Some(&text[..indent]));
        }
    }

    // ── Leaves ────────────────────────────────────────────────────────────

    fn finish_leaf(&mut self, src: Src) {
        self.resolve_label(src);
        match std::mem::take(&mut self.leaf) {
            Leaf::None | Leaf::Label(_) => {}
            Leaf::Paragraph(lines) => {
                let lines = passage(src, lines);
                self.out.push_back(BlockTok::Paragraph(lines));
            }
            Leaf::ItemText(lines) => {
                let lines = passage(src, lines);
                if lines.is_empty() {
                    return;
                }
                let definition = self
                    .top()
                    .list
                    .as_ref()
                    .is_some_and(|list| list.kind == ListKind::Definition);
                self.out.push_back(if definition {
                    BlockTok::Description(lines)
                } else {
                    BlockTok::Paragraph(lines)
                });
            }
            Leaf::BirdTracks(lines) => self.finish_bird_tracks(src, lines),
            Leaf::Example {
                expression,
                result,
                start,
                ..
            } => {
                let end = result.last().map_or(expression.end, |line| line.end);
                self.out.push_back(BlockTok::Example {
                    expression,
                    result,
                    span: Span::new(start, end),
                });
            }
            Leaf::Table { width, lines } => {
                if let Some(lines) = self.finish_table(src, lines, width) {
                    let lines = passage(src, lines);
                    self.out.push_back(BlockTok::Paragraph(lines));
                }
            }
            fence @ Leaf::Fence(_) => self.leaf = fence,
        }
    }

    /// One space after the `>` is dropped if all lines with content have it.
    fn finish_bird_tracks(&mut self, src: Src, mut lines: Vec<Span>) {
        let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
            return;
        };
        let span = Span::new(first.start + indent_len(src.get(*first)), last.end);
        for line in &mut lines {
            line.start += indent_len(src.get(*line)) + 1;
        }
        if lines
            .iter()
            .all(|&line| line.start == line.end || src.get(line).starts_with(' '))
        {
            for line in &mut lines {
                line.start = (line.start + 1).min(line.end);
            }
        }
        self.out.push_back(BlockTok::BirdTracks { lines, span });
    }

    /// Queue a table, or return the lines if they don't form one.
    fn finish_table(&mut self, src: Src, lines: Vec<Span>, width: usize) -> Option<Vec<Span>> {
        let first = trim_span(src, *lines.first()?);
        let last = trim_span(src, *lines.last()?);
        let span = Span::new(first.start, last.end);
        if let Some(table) = table::parse(src, &lines, width) {
            self.out.push_back(BlockTok::Table { table, span });
            return None;
        }
        self.diagnostics.push(
            Diagnostic::new(Severity::Warning, "malformed grid table is kept as text")
                .with_span(span)
                .with_code("haddock::malformed-table"),
        );
        Some(lines)
    }
}

/// Indentation of nested paragraphs relative to their list.
const NESTING: &str = "    ";

fn common_prefix(a: &str, b: &str) -> usize {
    let len = a.bytes().zip(b.bytes()).take_while(|(a, b)| a == b).count();
    // White space beyond ASCII may share leading bytes.
    (0..=len)
        .rev()
        .find(|&i| a.is_char_boundary(i))
        .unwrap_or(0)
}

/// Drop leading white space, including lines that have nothing else.
fn passage(src: Src, mut lines: Vec<Span>) -> Vec<Span> {
    let blank = lines
        .iter()
        .take_while(|line| is_blank(src.get(**line)))
        .count();
    lines.drain(..blank);
    if let Some(first) = lines.first_mut() {
        first.start += indent_len(src.get(*first));
    }
    lines
}

/// Parse a list marker at the start of `s`. No space is needed after it.
pub(crate) fn marker(kind: ListKind, s: &str) -> Option<Marker> {
    let digits = |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let item = |marker, len| {
        Some(Marker {
            kind: MarkerKind::Item(marker),
            len,
        })
    };
    match kind {
        ListKind::Unordered if s.starts_with('*') => item(ListMarker::Asterisk, 1),
        ListKind::Unordered if s.starts_with('-') => item(ListMarker::Dash, 1),
        ListKind::Unordered => None,
        ListKind::Ordered => {
            let (inner, closer) = match s.strip_prefix('(') {
                Some(inner) => (inner, ')'),
                None => (s, '.'),
            };
            let len = digits(inner);
            if len == 0 || !inner[len..].starts_with(closer) {
                return None;
            }
            let number = inner[..len].to_string();
            if closer == ')' {
                item(ListMarker::Paren(number), len + 2)
            } else {
                item(ListMarker::Dot(number), len + 1)
            }
        }
        ListKind::Definition => {
            let label = s.strip_prefix('[')?;
            let mut escaped = false;
            let close = label.find(|c: char| {
                let hit = !escaped && c == ']';
                escaped = !escaped && c == '\\';
                hit
            })?;
            if close == 0 {
                return None;
            }
            let end = close + 2;
            let colon = s[end..].starts_with(':');
            Some(Marker {
                kind: MarkerKind::Definition {
                    term: (1, 1 + close),
                    colon,
                },
                len: end + usize::from(colon),
            })
        }
    }
}

/// The version of an `@since` line, which must have nothing else on it.
fn since(s: &str) -> Option<&str> {
    let version = s.strip_prefix("@since ")?.trim_end_matches(is_space);
    is_version(version).then_some(version)
}

pub(crate) fn is_version(s: &str) -> bool {
    s.split('.')
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// Level and title. Any `=` beyond six belong to the title.
fn heading(s: &str) -> Option<(u8, &str)> {
    let level = s.bytes().take(6).take_while(|&b| b == b'=').count();
    let title = s[level..].trim_start_matches(is_space);
    (level > 0 && !title.is_empty()).then_some((level as u8, title))
}
