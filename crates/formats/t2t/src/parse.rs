//! Block parser, and the tree builder behind [`parse`].
//!
//! [`BlockParser`] takes one line at a time and needs no lookahead: every line says by itself what
//! it is, and what it closes follows from the blocks that are open. The three reader APIs differ
//! only in where lines come from and where the results go.

use std::borrow::Cow;
use std::ops::Range;

use crate::ast::*;
use crate::inline::{
    InlineParser, InlineSink, Leaf, Mark, Sink, has_macro, is_word_char, starts_with_macro,
};

/// Deepest nesting of quotes and of lists. txt2tags itself sets no limit, but has one for many
/// output formats. Extra TABs become text, and deeper list items join the deepest list.
pub(crate) const MAX_DEPTH: usize = 100;

/// Parse a txt2tags document. Never fails: anything unrecognized is text.
pub fn parse(input: &str) -> (T2tDoc, Vec<Diagnostic>) {
    parse_bytes(input.as_bytes())
}

/// Parse a txt2tags document, ignoring the diagnostics.
pub fn parse_str(input: &str) -> T2tDoc {
    parse(input).0
}

pub(crate) fn parse_bytes(input: &[u8]) -> (T2tDoc, Vec<Diagnostic>) {
    let mut parser = BlockParser::default();
    let mut builder = TreeBuilder {
        input,
        ..Default::default()
    };
    let mut pos = 0;
    while pos < input.len() {
        let (end, next) = next_line(input, pos);
        let line = String::from_utf8_lossy(&input[pos..end]);
        if let Cow::Owned(_) = line {
            builder.max_end = Some(end);
        }
        parser.line(&line, pos, end, &mut builder);
        builder.max_end = None;
        pos = next;
    }
    parser.finish(&mut builder);
    builder.doc.span = Span::new(0, input.len());
    (builder.doc, builder.diagnostics)
}

/// The end of the line that starts at `start`, without and with its line ending (`\n`, `\r\n` or
/// `\r`).
pub(crate) fn next_line(input: &[u8], start: usize) -> (usize, usize) {
    let end = input[start..]
        .iter()
        .position(|&b| b == b'\n' || b == b'\r')
        .map_or(input.len(), |p| start + p);
    let next = match &input[end..] {
        [b'\r', b'\n', ..] => end + 2,
        [_, ..] => end + 1,
        [] => end,
    };
    (end, next)
}

// ── Recognizing lines ───────────────────────────────────────────────────────────

fn indent(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b' ').count()
}

/// `mark` alone on a line, from the first column.
pub(crate) fn is_fence(line: &str, mark: &str) -> bool {
    line.strip_prefix(mark)
        .is_some_and(|rest| rest.trim_end().is_empty())
}

/// `-`, `=` and `_`, 20 or more, in any mix.
pub(crate) fn is_bar(line: &str) -> bool {
    let bar = line.trim();
    bar.len() >= 20 && bar.bytes().all(|b| matches!(b, b'-' | b'=' | b'_'))
}

pub(crate) fn is_toc(line: &str) -> bool {
    line.trim_start_matches(' ')
        .trim_end()
        .eq_ignore_ascii_case("%%toc")
}

/// Whether `text` can be the anchor name of a title.
pub(crate) fn is_label(text: &str) -> bool {
    text.chars().all(|c| is_word_char(c) || c == '-')
}

pub(crate) struct Title<'a> {
    pub level: u8,
    pub numbered: bool,
    pub label: Option<&'a str>,
    /// Byte range of the text in the line.
    pub text: (usize, usize),
}

pub(crate) fn title(line: &str) -> Option<Title<'_>> {
    let start = indent(line);
    let body = line[start..].trim_end();
    let mark = *body.as_bytes().first()?;
    if mark != b'=' && mark != b'+' {
        return None;
    }
    let (body, label) = match body.strip_suffix(']') {
        Some(rest) => {
            let (body, label) = rest.rsplit_once('[')?;
            if !is_label(label) {
                return None;
            }
            (body, Some(label))
        }
        None => (body, None),
    };
    let bytes = body.as_bytes();
    let level = bytes.iter().take_while(|&&b| b == mark).count();
    let closing = bytes.iter().rev().take_while(|&&b| b == mark).count();
    if level > 5 || level != closing || bytes.len() <= level * 2 {
        return None;
    }
    let text = &body[level..body.len() - level];
    let text_start = start + level + (text.len() - text.trim_start().len());
    Some(Title {
        level: level as u8,
        numbered: mark == b'+',
        label,
        text: (text_start, text_start + text.trim().len()),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListKind {
    Bullet,
    Numbered,
    Definition,
}

impl ListKind {
    pub(crate) fn mark(self) -> char {
        match self {
            ListKind::Bullet => '-',
            ListKind::Numbered => '+',
            ListKind::Definition => ':',
        }
    }
}

/// The indentation and kind of a list item line. The content starts two bytes after the
/// indentation.
pub(crate) fn list_item(line: &str) -> Option<(usize, ListKind)> {
    let indent = indent(line);
    let rest = &line[indent..];
    if rest.starts_with(": ") {
        return Some((indent, ListKind::Definition));
    }
    let (kind, content) = if let Some(content) = rest.strip_prefix("- ") {
        (ListKind::Bullet, content)
    } else {
        (ListKind::Numbered, rest.strip_prefix("+ ")?)
    };
    (!content.starts_with(' ') && !content.trim().is_empty()).then_some((indent, kind))
}

/// An item without content, which closes the list it belongs to.
fn list_close(line: &str) -> Option<(usize, ListKind)> {
    let kind = match line.trim_start_matches(' ').trim_end() {
        "-" => ListKind::Bullet,
        "+" => ListKind::Numbered,
        ":" => ListKind::Definition,
        _ => return None,
    };
    Some((indent(line), kind))
}

/// If this is a table row, where the first cell starts.
pub(crate) fn table_row(line: &str) -> Option<usize> {
    let pipe = indent(line);
    let bytes = &line.as_bytes()[pipe..];
    match bytes {
        [b'|', b' ', ..] => Some(pipe + 2),
        [b'|', b'|' | b'_' | b'/', b' ', ..] => Some(pipe + 3),
        _ => None,
    }
}

// ── Block parser ────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AreaKind {
    Comment,
    Code,
    Raw,
    Tagged,
}

impl AreaKind {
    fn mark(self) -> &'static str {
        match self {
            AreaKind::Comment => "%%%",
            AreaKind::Code => "```",
            AreaKind::Raw => "\"\"\"",
            AreaKind::Tagged => "'''",
        }
    }

    /// The kind of a line that opens an area, or has the text of one after the mark.
    fn of_line(line: &str) -> Option<AreaKind> {
        let kind = match line.as_bytes() {
            [b'%', b'%', b'%', ..] => AreaKind::Comment,
            [b'`', b'`', b'`', ..] => AreaKind::Code,
            [b'"', b'"', b'"', ..] => AreaKind::Raw,
            [b'\'', b'\'', b'\'', ..] => AreaKind::Tagged,
            _ => return None,
        };
        let is_one_line = kind != AreaKind::Comment && line[3..].starts_with(' ');
        (is_one_line || is_fence(line, kind.mark())).then_some(kind)
    }
}

/// Whether the body parser would take `line` for something other than text.
fn is_markup(line: &str) -> bool {
    title(line).is_some()
        || list_item(line).is_some()
        || table_row(line).is_some()
        || AreaKind::of_line(line).is_some()
        || is_bar(line)
        || line.starts_with('\t')
        || (line.starts_with('%') && !starts_with_macro(line))
}

/// Whether a line written for a paragraph is a block of its own, going by the whole line. Leaves out
/// the marks that only count in the first column.
pub(crate) fn is_block_line(line: &str, in_list: bool) -> bool {
    is_bar(line)
        || is_toc(line)
        || list_item(line).is_some()
        || table_row(line).is_some()
        || (!in_list && title(line).is_some())
}

/// Whether `line` is meant as a title, but its marks don't match.
fn is_unbalanced_title(line: &str) -> bool {
    if line.starts_with('=') {
        return true;
    }
    // A single `+` at the start is common in text, so the end must look like a title too.
    let body = line.trim_end();
    let body = match body.strip_suffix(']').and_then(|b| b.rsplit_once('[')) {
        Some((body, _)) => body,
        None => body,
    };
    body.starts_with('+') && body.ends_with('+') && body.bytes().any(|b| b != b'+')
}

/// Settings that change the contents of the document.
fn changes_contents(setting: &str) -> bool {
    let Some((name, _)) = setting.split_once(':') else {
        return false;
    };
    // The name can be followed by a target: `include(html)`.
    let name = name.split('(').next().unwrap_or(name).trim();
    ["include", "includeconf", "preproc", "postproc"]
        .iter()
        .any(|s| name.eq_ignore_ascii_case(s))
}

struct Fence {
    kind: AreaKind,
    start: usize,
    /// Where the lines so far are, or `None` before the first one.
    content: Option<Range<usize>>,
}

enum Header {
    /// Collecting the three header lines, without spaces at their ends.
    Lines(Vec<(String, Span)>),
    Done,
}

/// Quotes, lists and tables can't contain each other, so at most one of `quotes`, `lists` and
/// `table` is in use.
pub(crate) struct BlockParser {
    header: Header,
    fence: Option<Fence>,
    quotes: usize,
    /// Indentation and kind of each open list, outermost first. Each has an open item.
    lists: Vec<(usize, ListKind)>,
    table: bool,
    paragraph: bool,
    /// The last line was blank, not counting comments.
    after_blank: bool,
    /// End of the last line that belongs to the open blocks.
    end: usize,
    inline: InlineParser,
}

impl Default for BlockParser {
    fn default() -> Self {
        BlockParser {
            header: Header::Lines(Vec::new()),
            fence: None,
            quotes: 0,
            lists: Vec::new(),
            table: false,
            paragraph: false,
            after_blank: false,
            end: 0,
            inline: InlineParser::default(),
        }
    }
}

impl BlockParser {
    /// Parse the line at `start..end` of the input. `line` has no line ending.
    pub(crate) fn line<'a>(
        &mut self,
        line: &'a str,
        start: usize,
        end: usize,
        sink: &mut impl Sink<'a>,
    ) {
        if let Header::Lines(lines) = &mut self.header {
            if lines.is_empty() && line.trim().is_empty() {
                self.header = Header::Done;
                return;
            }
            lines.push((line.trim().to_string(), Span::new(start, end)));
            let is_full = lines.len() == 3;
            check_header_line(line, start, end, sink);
            if is_full {
                self.end_header(sink);
            }
            return;
        }

        if let Some(fence) = &mut self.fence {
            self.end = end;
            if is_fence(line, fence.kind.mark()) {
                self.end_fence(sink);
            } else {
                sink.area_line(line);
                let from = fence.content.as_ref().map_or(start, |c| c.start);
                fence.content = Some(from..end);
            }
            return;
        }

        if self.fence_start(line, start, end, sink) {
            return;
        }

        if line.trim().is_empty() {
            self.close_paragraph(sink);
            self.close_table(sink);
            self.close_quotes(0, sink);
            if self.after_blank {
                self.close_lists(0, sink);
            }
            self.after_blank = true;
            return;
        }

        if let Some(comment) = line.strip_prefix('%')
            && !starts_with_macro(line)
            && !is_toc(line)
        {
            let (content, kind) = match comment.strip_prefix('!') {
                Some(setting) => (setting, CommentKind::Setting),
                None => (comment, CommentKind::Line),
            };
            let span = Span::new(start, end);
            if kind == CommentKind::Setting && changes_contents(content) {
                sink.diagnostic(
                    "t2t::setting-not-applied",
                    "this setting changes the contents of the document, but is not carried out",
                    span,
                );
            }
            sink.comment(content, kind, span);
            self.end = end;
            return;
        }

        self.after_blank = false;
        self.content_line(line, start, end, sink);
        self.end = end;
    }

    /// Close everything at the end of the input.
    pub(crate) fn finish<'a>(&mut self, sink: &mut impl Sink<'a>) {
        self.end_header(sink);
        if let Some(fence) = &self.fence {
            sink.diagnostic(
                "t2t::unclosed-area",
                "the area has no closing mark; everything after its opening mark belongs to it",
                Span::new(fence.start, fence.start + fence.kind.mark().len()),
            );
        }
        self.end_fence(sink);
        self.close_all(sink);
    }

    fn end_header<'a>(&mut self, sink: &mut impl Sink<'a>) {
        let Header::Lines(lines) = std::mem::replace(&mut self.header, Header::Done) else {
            return;
        };
        let [Some(first), last] = [lines.first(), lines.last()] else {
            return;
        };
        let span = Span::new(first.1.start, last.unwrap_or(first).1.end);
        let field = |i: usize| {
            let (text, _) = lines.get(i)?;
            (!text.is_empty()).then_some(text.as_str())
        };
        sink.header([field(0), field(1), field(2)], span);
    }

    /// Handle ` ``` `, `"""`, `'''` and `%%%`, as an area or with the text on the same line.
    fn fence_start<'a>(
        &mut self,
        line: &'a str,
        start: usize,
        end: usize,
        sink: &mut impl Sink<'a>,
    ) -> bool {
        let Some(kind) = AreaKind::of_line(line) else {
            return false;
        };
        match kind {
            AreaKind::Comment => {}
            AreaKind::Code => {
                self.close_paragraph(sink);
                self.close_table(sink);
                self.close_quotes(0, sink);
                self.after_blank = false;
            }
            // Paragraphs, quotes and list items can contain these.
            AreaKind::Raw | AreaKind::Tagged => {
                self.close_table(sink);
                if self.paragraph {
                    sink.soft_break(Span::new(self.end, start));
                }
            }
        }
        if is_fence(line, kind.mark()) {
            self.fence = Some(Fence {
                kind,
                start,
                content: None,
            });
        } else {
            sink.one_line_area(kind, &line[4..], Span::new(start, end));
        }
        self.end = end;
        true
    }

    fn end_fence<'a>(&mut self, sink: &mut impl Sink<'a>) {
        if let Some(fence) = self.fence.take() {
            let content = fence.content.unwrap_or_default();
            sink.end_area(fence.kind, content, Span::new(fence.start, self.end));
        }
    }

    /// A line that is not blank, not a comment and not in a fence.
    fn content_line<'a>(
        &mut self,
        line: &'a str,
        start: usize,
        end: usize,
        sink: &mut impl Sink<'a>,
    ) {
        let tabs = line.bytes().take_while(|&b| b == b'\t').count();
        let first_cell = table_row(line);
        if tabs == 0 {
            self.close_quotes(0, sink);
        }
        if first_cell.is_none() {
            self.close_table(sink);
        }

        if is_bar(line) {
            self.close_paragraph(sink);
            self.close_lists(0, sink);
            self.set_quotes(tabs, start, sink);
            let at = start + (line.len() - line.trim_start().len());
            let marks = line.trim();
            let span = Span::new(at, at + marks.len());
            sink.rule(marks, span);
            return;
        }

        if self.lists.is_empty()
            && let Some(title) = title(line)
        {
            self.close_all(sink);
            sink.start_heading(title.level, title.numbered, title.label, start);
            let (from, to) = title.text;
            if from < to {
                sink.text(&line[from..to], Span::new(start + from, start + to));
            }
            sink.end_heading(end);
            return;
        }

        if tabs > 0 {
            self.close_lists(0, sink);
            if self.quotes != tabs.min(MAX_DEPTH) {
                self.close_paragraph(sink);
            }
            self.set_quotes(tabs, start, sink);
            if tabs > MAX_DEPTH {
                sink.diagnostic(
                    "t2t::nesting-limit",
                    "quote nested too deeply; the extra TABs are kept as text",
                    Span::new(start, end),
                );
            }
            self.text_line(line, tabs.min(MAX_DEPTH), start, sink);
            return;
        }

        if let Some(&(indent, kind)) = self.lists.last()
            && list_close(line) == Some((indent, kind))
        {
            self.end = end;
            self.close_lists(self.lists.len() - 1, sink);
            return;
        }

        if let Some((indent, kind)) = list_item(line) {
            self.item_line(line, indent, kind, start, end, sink);
            return;
        }

        if let Some(first_cell) = first_cell {
            self.close_paragraph(sink);
            self.close_lists(0, sink);
            if !self.table {
                self.table = true;
                sink.start_table(line.starts_with(' '), start);
            }
            self.row(line, first_cell, start, end, sink);
            return;
        }

        if is_toc(line) {
            self.close_paragraph(sink);
            let from = start + indent(line);
            let to = from + "%%toc".len();
            let name = &line[from + 2 - start..to - start];
            sink.start_paragraph(from);
            sink.leaf(Leaf::Macro, name, Span::new(from, to));
            sink.end_paragraph(to);
            return;
        }

        if !self.paragraph && self.lists.is_empty() && is_unbalanced_title(line) {
            sink.diagnostic(
                "t2t::unbalanced-title",
                "line starts like a title but its marks don't match; read as text",
                Span::new(start, end),
            );
        }
        self.text_line(line, 0, start, sink);
    }

    /// Add `line[from..]` to the open paragraph, or start one.
    fn text_line<'a>(
        &mut self,
        line: &'a str,
        from: usize,
        start: usize,
        sink: &mut impl Sink<'a>,
    ) {
        let text = &line[from..];
        // TABs beyond the quote limit are text.
        let from = if line.starts_with('\t') && text.starts_with('\t') {
            from
        } else {
            from + (text.len() - text.trim_start().len())
        };
        let to = line.trim_end().len();
        let at = start + from;
        if self.paragraph {
            sink.soft_break(Span::new(self.end, at));
        } else {
            self.paragraph = true;
            sink.start_paragraph(at);
        }
        self.inline.scan(line);
        self.inline.emit(line, from, to, start, sink);
    }

    fn item_line<'a>(
        &mut self,
        line: &'a str,
        indent: usize,
        kind: ListKind,
        start: usize,
        end: usize,
        sink: &mut impl Sink<'a>,
    ) {
        self.close_paragraph(sink);
        let deeper = |lists: &[(usize, ListKind)]| lists.last().is_some_and(|l| indent > l.0);
        let was_deeper = deeper(&self.lists);
        while self.lists.last().is_some_and(|l| indent < l.0) {
            self.close_lists(self.lists.len() - 1, sink);
        }
        let mut new_list = match self.lists.last() {
            None => true,
            Some(_) if was_deeper => true,
            // Going back to an indentation that no list has: use the list below it. The kinds are
            // compared even then, unlike in the reference implementation, which puts `+ c` into
            // the bullet list in `- a`, `  - b`, `+ c`.
            Some(&(_, open)) => kind != open,
        };
        if new_list && self.lists.len() >= MAX_DEPTH && deeper(&self.lists) {
            sink.diagnostic(
                "t2t::nesting-limit",
                "list nested too deeply; the item joins the list around it",
                Span::new(start, end),
            );
            new_list = false;
        }
        let at = start + indent;
        if new_list {
            if !deeper(&self.lists) {
                self.close_lists(self.lists.len().saturating_sub(1), sink);
            }
            self.lists.push((indent, kind));
            sink.start_list(kind, at);
        } else {
            self.close_item(sink);
        }

        let kind = self.lists.last().map_or(kind, |l| l.1);
        if kind == ListKind::Definition {
            sink.start_term(at);
            let content = &line[indent + 2..];
            let from = indent + 2 + (content.len() - content.trim_start().len());
            self.inline.scan(line);
            self.inline
                .emit(line, from, line.trim_end().len(), start, sink);
            sink.end_term(end);
            sink.start_item(kind, end);
        } else {
            sink.start_item(kind, at);
            self.text_line(line, indent + 2, start, sink);
        }
    }

    fn row<'a>(
        &mut self,
        line: &'a str,
        first_cell: usize,
        start: usize,
        end: usize,
        sink: &mut impl Sink<'a>,
    ) {
        let pipe = indent(line);
        if matches!(line.as_bytes()[pipe + 1], b'_' | b'/') {
            sink.diagnostic(
                "t2t::reserved-row-mark",
                "`|_` and `|/` have no meaning yet; read as a normal row",
                Span::new(start, end),
            );
        }
        self.inline.scan(line);
        let cells = split_cells(self.inline.masked(), line, first_cell);
        let is_header = line.as_bytes()[pipe + 1] == b'|';
        sink.start_row(is_header, cells.border, start + pipe);
        for (from, to, colspan) in cells.cells {
            let cell = &line[from..to];
            let trimmed = cell.trim();
            let align = match (cell.starts_with(' '), cell.ends_with(' ')) {
                _ if trimmed.is_empty() => CellAlign::Left,
                (true, true) => CellAlign::Center,
                (true, false) => CellAlign::Right,
                _ => CellAlign::Left,
            };
            // From the space before the cell to its closing pipes.
            let cell_end = (to + 1 + colspan).min(line.len());
            sink.start_cell(align, colspan, start + from - 1);
            let from = from + (cell.len() - cell.trim_start().len());
            self.inline
                .emit(line, from, from + trimmed.len(), start, sink);
            sink.end_cell(start + cell_end);
        }
        sink.end_row(end);
    }

    // ── Closing blocks ──────────────────────────────────────────────────────────

    fn close_paragraph<'a>(&mut self, sink: &mut impl Sink<'a>) {
        if std::mem::take(&mut self.paragraph) {
            sink.end_paragraph(self.end);
        }
    }

    fn close_table<'a>(&mut self, sink: &mut impl Sink<'a>) {
        if std::mem::take(&mut self.table) {
            sink.end_table(self.end);
        }
    }

    fn close_quotes<'a>(&mut self, depth: usize, sink: &mut impl Sink<'a>) {
        while self.quotes > depth {
            self.close_paragraph(sink);
            sink.end_quote(self.end);
            self.quotes -= 1;
        }
    }

    fn set_quotes<'a>(&mut self, tabs: usize, start: usize, sink: &mut impl Sink<'a>) {
        let depth = tabs.min(MAX_DEPTH);
        self.close_quotes(depth, sink);
        if self.quotes < depth {
            self.close_paragraph(sink);
        }
        while self.quotes < depth {
            sink.start_quote(start);
            self.quotes += 1;
        }
    }

    fn close_item<'a>(&mut self, sink: &mut impl Sink<'a>) {
        self.close_paragraph(sink);
        if let Some(&(_, kind)) = self.lists.last() {
            sink.end_item(kind, self.end);
        }
    }

    fn close_lists<'a>(&mut self, depth: usize, sink: &mut impl Sink<'a>) {
        while self.lists.len() > depth {
            self.close_item(sink);
            if let Some((_, kind)) = self.lists.pop() {
                sink.end_list(kind, self.end);
            }
        }
    }

    fn close_all<'a>(&mut self, sink: &mut impl Sink<'a>) {
        self.close_paragraph(sink);
        self.close_table(sink);
        self.close_quotes(0, sink);
        self.close_lists(0, sink);
    }
}

/// Warn about header lines that suggest that the document was meant to have no header.
fn check_header_line<'a>(line: &'a str, start: usize, end: usize, sink: &mut impl Sink<'a>) {
    let span = Span::new(start, end);
    if start == 0 && line.starts_with('\u{feff}') {
        sink.diagnostic(
            "t2t::byte-order-mark",
            "the byte order mark is read as text, so the first line is the title even if it \
             looks blank",
            span,
        );
    } else if is_markup(line) {
        sink.diagnostic(
            "t2t::markup-in-header",
            "the first three lines are the title, author and date, where marks have no meaning; \
             start the document with a blank line if it has no header",
            span,
        );
    } else if has_macro(line) {
        sink.diagnostic(
            "t2t::macro-in-header",
            "macros in the header are kept as text",
            span,
        );
    }
}

/// The lines at `range` of the input, joined with `\n`.
pub(crate) fn area_content(input: &[u8], range: Range<usize>) -> Cow<'_, str> {
    let content = String::from_utf8_lossy(&input[range]);
    if content.contains('\r') {
        Cow::Owned(content.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        content
    }
}

struct Cells {
    /// Start, end and number of columns of each cell, with the spaces that set its alignment.
    cells: Vec<(usize, usize, usize)>,
    border: bool,
}

/// Split a row at every space, pipes, space (or line end).
fn split_cells(masked: &[u8], line: &str, first_cell: usize) -> Cells {
    let mut cells = Vec::new();
    let mut from = first_cell;
    if !line[from..].is_empty() && line[from..].trim_end().bytes().all(|b| b == b'|') {
        // `| |`: a single empty cell whose spaces overlap.
        let colspan = line[from..].trim_end().len();
        return Cells {
            cells: vec![(from, from, colspan.max(1))],
            border: true,
        };
    }
    let mut i = from;
    while i < masked.len() {
        if masked[i] != b' ' {
            i += 1;
            continue;
        }
        let pipes = masked[i + 1..].iter().take_while(|&&b| b == b'|').count();
        let after = i + 1 + pipes;
        if pipes > 0 && masked.get(after).is_none_or(|&b| b == b' ') {
            cells.push((from, i, pipes));
            from = (after + 1).min(masked.len());
            i = from;
        } else {
            i = after;
        }
    }
    let border = !cells.is_empty() && line[from..].trim().is_empty();
    if cells.is_empty() && line[from..].trim().is_empty() {
        return Cells {
            cells: vec![(from, line.len(), 1)],
            border: true,
        };
    }
    if !border {
        cells.push((from, line.len(), 1));
    }
    Cells { cells, border }
}

// ── Where text is read as text ──────────────────────────────────────────────────

/// Collects the ranges of text, and whether each is inside a link.
#[derive(Default)]
struct TextRanges {
    ranges: Vec<(Range<usize>, bool)>,
    in_link: bool,
}

impl<'a> InlineSink<'a> for TextRanges {
    fn text(&mut self, _text: &'a str, span: Span) {
        self.ranges.push((span.start..span.end, self.in_link));
    }

    fn leaf(&mut self, _kind: Leaf, _content: &'a str, _span: Span) {}
    fn start_mark(&mut self, _mark: Mark, _at: usize) {}
    fn end_mark(&mut self, _mark: Mark, _at: usize) {}

    fn start_link(&mut self, _url: &'a str, _bare: bool, _at: usize) {
        self.in_link = true;
    }

    fn end_link(&mut self, _at: usize) {
        self.in_link = false;
    }
}

/// The parts of `line` that are read as text, in order, and whether each is inside a link. `line`
/// is a table row, or a line of a paragraph or term.
pub(crate) fn text_ranges(line: &str, is_row: bool) -> Vec<(Range<usize>, bool)> {
    let mut parser = InlineParser::default();
    let mut found = TextRanges::default();
    parser.scan(line);
    if !is_row {
        parser.emit(line, 0, line.len(), 0, &mut found);
    } else if let Some(first_cell) = table_row(line) {
        for (from, to, _) in split_cells(parser.masked(), line, first_cell).cells {
            let cell = &line[from..to];
            let start = from + (cell.len() - cell.trim_start().len());
            parser.emit(line, start, start + cell.trim().len(), 0, &mut found);
        }
    }
    found.ranges
}

// ── Tree builder ────────────────────────────────────────────────────────────────

enum Open {
    Paragraph(Vec<Inline>),
    Heading {
        level: u8,
        numbered: bool,
        label: Option<String>,
        inlines: Vec<Inline>,
    },
    Quote(Vec<Block>),
    List {
        ordered: bool,
        items: Vec<Vec<Block>>,
    },
    Item(Vec<Block>),
    DefinitionList(Vec<(Vec<Inline>, Vec<Block>)>),
    Term(Vec<Inline>),
    Table {
        rows: Vec<TableRow>,
        centered: bool,
    },
    Row {
        cells: Vec<TableCell>,
        is_header: bool,
        border: bool,
    },
    Cell {
        inlines: Vec<Inline>,
        align: CellAlign,
        colspan: usize,
    },
    Mark(Mark, Vec<Inline>),
    Link {
        url: String,
        bare: bool,
        children: Vec<Inline>,
    },
}

/// Builds the tree while the parser runs.
#[derive(Default)]
struct TreeBuilder<'i> {
    input: &'i [u8],
    doc: T2tDoc,
    open: Vec<(Open, usize)>,
    diagnostics: Vec<Diagnostic>,
    /// Set for lines in which invalid UTF-8 was replaced: replacement characters are longer than
    /// what they replace, so positions are approximate and must not leave the line.
    max_end: Option<usize>,
}

impl TreeBuilder<'_> {
    fn block(&mut self, block: Block) {
        match self.open.last_mut() {
            Some((Open::Quote(blocks) | Open::Item(blocks), _)) => blocks.push(block),
            _ => self.doc.blocks.push(block),
        }
    }

    fn inline(&mut self, inline: Inline) {
        if let Some((
            Open::Paragraph(inlines)
            | Open::Heading { inlines, .. }
            | Open::Term(inlines)
            | Open::Cell { inlines, .. }
            | Open::Mark(_, inlines)
            | Open::Link {
                children: inlines, ..
            },
            _,
        )) = self.open.last_mut()
        {
            inlines.push(inline);
        }
    }

    fn limit(&self, at: usize) -> usize {
        self.max_end.map_or(at, |max| at.min(max))
    }

    fn limit_span(&self, span: Span) -> Span {
        Span::new(self.limit(span.start), self.limit(span.end))
    }

    fn area(&mut self, kind: AreaKind, content: String, one_line: bool, span: Span) {
        let in_paragraph = matches!(self.open.last(), Some((Open::Paragraph(_), _)));
        match kind {
            AreaKind::Comment => self.add_comment(content, CommentKind::Area, span),
            AreaKind::Code => self.block(Block::CodeBlock {
                content,
                one_line,
                span,
            }),
            AreaKind::Raw if in_paragraph => self.inline(Inline::RawArea {
                content,
                one_line,
                span,
            }),
            AreaKind::Raw => self.block(Block::RawBlock {
                content,
                one_line,
                span,
            }),
            AreaKind::Tagged if in_paragraph => self.inline(Inline::TaggedArea {
                content,
                one_line,
                span,
            }),
            AreaKind::Tagged => self.block(Block::TaggedBlock {
                content,
                one_line,
                span,
            }),
        }
    }

    fn add_comment(&mut self, content: String, kind: CommentKind, span: Span) {
        match self.open.last_mut() {
            Some((Open::Paragraph(inlines), _)) => inlines.push(Inline::Comment {
                content,
                kind,
                span,
            }),
            Some((Open::Table { rows, .. }, _)) => {
                if let Some(row) = rows.last_mut() {
                    row.comments.push(TableComment {
                        content,
                        kind,
                        span,
                    });
                }
            }
            _ => self.block(Block::Comment {
                content,
                kind,
                span,
            }),
        }
    }

    fn open(&mut self, open: Open, at: usize) {
        self.open.push((open, self.limit(at)));
    }

    fn close(&mut self, end: usize) {
        let Some((open, start)) = self.open.pop() else {
            return;
        };
        let span = Span::new(start, self.limit(end));
        match open {
            Open::Paragraph(inlines) => self.block(Block::Paragraph { inlines, span }),
            Open::Heading {
                level,
                numbered,
                label,
                inlines,
            } => self.block(Block::Heading {
                level,
                numbered,
                label,
                inlines,
                span,
            }),
            Open::Quote(children) => self.block(Block::Blockquote { children, span }),
            Open::List { ordered, items } => self.block(Block::List {
                ordered,
                items,
                span,
            }),
            Open::Item(blocks) => match self.open.last_mut() {
                Some((Open::List { items, .. }, _)) => items.push(blocks),
                Some((Open::DefinitionList(items), _)) => {
                    if let Some(item) = items.last_mut() {
                        item.1 = blocks;
                    }
                }
                _ => {}
            },
            Open::DefinitionList(items) => self.block(Block::DefinitionList { items, span }),
            Open::Term(inlines) => {
                if let Some((Open::DefinitionList(items), _)) = self.open.last_mut() {
                    items.push((inlines, Vec::new()));
                }
            }
            Open::Table { rows, centered } => self.block(Block::Table {
                rows,
                centered,
                span,
            }),
            Open::Row {
                cells,
                is_header,
                border,
            } => {
                if let Some((Open::Table { rows, .. }, _)) = self.open.last_mut() {
                    rows.push(TableRow {
                        cells,
                        is_header,
                        border,
                        comments: Vec::new(),
                        span,
                    });
                }
            }
            Open::Cell {
                inlines,
                align,
                colspan,
            } => {
                if let Some((Open::Row { cells, .. }, _)) = self.open.last_mut() {
                    cells.push(TableCell {
                        inlines,
                        align,
                        colspan,
                        span,
                    });
                }
            }
            Open::Mark(mark, inlines) => self.inline(match mark {
                Mark::Bold => Inline::Bold(inlines, span),
                Mark::Italic => Inline::Italic(inlines, span),
                Mark::Underline => Inline::Underline(inlines, span),
                Mark::Strikethrough => Inline::Strikethrough(inlines, span),
            }),
            Open::Link {
                url,
                bare,
                children,
            } => self.inline(Inline::Link {
                url,
                children,
                bare,
                span,
            }),
        }
    }
}

impl<'a> Sink<'a> for TreeBuilder<'_> {
    fn header(&mut self, fields: [Option<&str>; 3], span: Span) {
        let [title, author, date] = fields.map(|field| field.map(str::to_string));
        self.doc.title = title;
        self.doc.author = author;
        self.doc.date = date;
        self.doc.header_span = Some(span);
    }

    fn start_paragraph(&mut self, at: usize) {
        self.open(Open::Paragraph(Vec::new()), at);
    }

    fn end_paragraph(&mut self, at: usize) {
        self.close(at);
    }

    fn start_heading(&mut self, level: u8, numbered: bool, label: Option<&'a str>, at: usize) {
        let heading = Open::Heading {
            level,
            numbered,
            label: label.map(str::to_string),
            inlines: Vec::new(),
        };
        self.open(heading, at);
    }

    fn end_heading(&mut self, at: usize) {
        self.close(at);
    }

    fn start_quote(&mut self, at: usize) {
        self.open(Open::Quote(Vec::new()), at);
    }

    fn end_quote(&mut self, at: usize) {
        self.close(at);
    }

    fn start_list(&mut self, kind: ListKind, at: usize) {
        let list = match kind {
            ListKind::Definition => Open::DefinitionList(Vec::new()),
            _ => Open::List {
                ordered: kind == ListKind::Numbered,
                items: Vec::new(),
            },
        };
        self.open(list, at);
    }

    fn end_list(&mut self, _kind: ListKind, at: usize) {
        self.close(at);
    }

    fn start_term(&mut self, at: usize) {
        self.open(Open::Term(Vec::new()), at);
    }

    fn end_term(&mut self, at: usize) {
        self.close(at);
    }

    fn start_item(&mut self, _kind: ListKind, at: usize) {
        self.open(Open::Item(Vec::new()), at);
    }

    fn end_item(&mut self, _kind: ListKind, at: usize) {
        self.close(at);
    }

    fn start_table(&mut self, centered: bool, at: usize) {
        let rows = Vec::new();
        self.open(Open::Table { rows, centered }, at);
    }

    fn end_table(&mut self, at: usize) {
        self.close(at);
    }

    fn start_row(&mut self, header: bool, border: bool, at: usize) {
        let row = Open::Row {
            cells: Vec::new(),
            is_header: header,
            border,
        };
        self.open(row, at);
    }

    fn end_row(&mut self, at: usize) {
        self.close(at);
    }

    fn start_cell(&mut self, align: CellAlign, colspan: usize, at: usize) {
        let cell = Open::Cell {
            inlines: Vec::new(),
            align,
            colspan,
        };
        self.open(cell, at);
    }

    fn end_cell(&mut self, at: usize) {
        self.close(at);
    }

    fn rule(&mut self, marks: &'a str, span: Span) {
        let span = self.limit_span(span);
        let marks = marks.to_string();
        self.block(Block::HorizontalRule { marks, span });
    }

    fn comment(&mut self, content: &'a str, kind: CommentKind, span: Span) {
        self.add_comment(content.to_string(), kind, span);
    }

    fn one_line_area(&mut self, kind: AreaKind, content: &'a str, span: Span) {
        self.area(kind, content.to_string(), true, span);
    }

    fn end_area(&mut self, kind: AreaKind, content: Range<usize>, span: Span) {
        let content = area_content(self.input, content).into_owned();
        self.area(kind, content, false, span);
    }

    fn soft_break(&mut self, span: Span) {
        let span = self.limit_span(span);
        self.inline(Inline::SoftBreak(span));
    }

    fn diagnostic(&mut self, code: &'static str, message: &'static str, span: Span) {
        let span = self.limit_span(span);
        self.diagnostics.push(
            Diagnostic::new(Severity::Warning, message)
                .with_span(span)
                .with_code(code),
        );
    }
}

impl<'a> InlineSink<'a> for TreeBuilder<'_> {
    fn text(&mut self, text: &'a str, span: Span) {
        let span = self.limit_span(span);
        self.inline(Inline::Text(text.to_string(), span));
    }

    fn leaf(&mut self, kind: Leaf, content: &'a str, span: Span) {
        let span = self.limit_span(span);
        let content = content.to_string();
        self.inline(match kind {
            Leaf::Code => Inline::Code(content, span),
            Leaf::Verbatim => Inline::Verbatim(content, span),
            Leaf::Tagged => Inline::Tagged(content, span),
            Leaf::Macro => Inline::Macro(content, span),
            Leaf::Image => Inline::Image { url: content, span },
        });
    }

    fn start_mark(&mut self, mark: Mark, at: usize) {
        self.open(Open::Mark(mark, Vec::new()), at);
    }

    fn end_mark(&mut self, _mark: Mark, at: usize) {
        self.close(at);
    }

    fn start_link(&mut self, url: &'a str, bare: bool, at: usize) {
        let link = Open::Link {
            url: url.to_string(),
            bare,
            children: Vec::new(),
        };
        self.open(link, at);
    }

    fn end_link(&mut self, at: usize) {
        self.close(at);
    }
}
