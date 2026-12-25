//! Block parser: a state machine that consumes the input line by line.
//!
//! A step looks at one logical line. That is one line of input, extended over the next ones by
//! a trailing backslash or by a variable, comment, raw element or multi-line cell left open.
//! What is kept between steps is the open containers and the bounds of the one piece of text
//! still growing.

use std::collections::VecDeque;

use crate::ast::{CellAlign, CodeTag, Diagnostic, ListStyle, Severity, Span};
use crate::inline::{Context, MAX_DEPTH, parse_inline, tag_content, unclosed};
use crate::scan::{Atom, AtomKind, Close, Scan, Tag, find, find_close, parse_tag, scan_all};
use crate::sink::{
    CellFormat, HeadingFormat, Sink, Src, decode, is_blank, is_continued, is_space, trim, trim_text,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListKind {
    Items(ListStyle),
    Definitions,
}

enum Container {
    Quote {
        start: usize,
    },
    /// A list, whose last item is always open.
    List {
        kind: ListKind,
        level: usize,
        start: usize,
        item_start: usize,
    },
}

/// The construct at the current position that following lines may extend.
#[derive(Clone, Copy, Default)]
enum Leaf {
    #[default]
    None,
    Paragraph {
        start: usize,
        end: usize,
        at_line_start: bool,
    },
    Item {
        start: usize,
        end: usize,
    },
    Description {
        start: usize,
        end: usize,
    },
    Table {
        start: usize,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RawKind {
    Code(CodeTag),
    Literal,
    Comment,
}

impl RawKind {
    fn tag_name(self) -> &'static [u8] {
        match self {
            RawKind::Code(CodeTag::Verbatim) => b"verbatim",
            RawKind::Code(CodeTag::Pre) => b"pre",
            RawKind::Literal => b"literal",
            RawKind::Comment => b"",
        }
    }
}

/// An open block whose content ends only at its closing tag.
#[derive(Clone, Copy)]
struct Raw {
    kind: RawKind,
    start: usize,
    attrs: (usize, usize),
    content: usize,
    /// No closing tag begins before this offset.
    searched: usize,
}

struct Marker {
    kind: ListKind,
    number: Option<u32>,
    icon: Option<(usize, usize)>,
    /// Definition lists only.
    term: (usize, usize),
    legacy: bool,
    content: usize,
}

/// How far the end of a variable or multi-line cell may be from its start. TWiki has no limit;
/// this one bounds what the streaming readers hold on account of one that is never closed.
pub(crate) const MAX_JOINED: usize = 64 * 1024;

/// Finds the ends of logical lines.
#[derive(Default)]
struct Joiner {
    scan: Scan,
    /// Everything before this offset has been scanned.
    scanned: usize,
    /// No newline between `scanned` and this offset.
    no_newline: usize,
    /// Ends of the scanned lines not yet known to be, or not to be, the end of a logical line.
    ends: VecDeque<usize>,
    /// Constructs reaching over a line end, outermost only, in order.
    joins: VecDeque<(usize, usize)>,
    /// Whether the last scanned line was, or continued, a table row.
    row: bool,
}

impl Joiner {
    fn scan_line(&mut self, src: Src<'_>, end: usize) {
        let start = self.scanned;
        let line = src.slice(start, end);
        let continued = start > src.base
            && is_continued(src.slice(src.base, start), start - src.base - 1)
            && !self.ends.is_empty();
        let (text, _) = trim(line, 0, line.len());
        self.row = self.scan.in_cell() || (continued && self.row) || line.get(text) == Some(&b'|');
        self.scan.cells = self.row;
        self.scan.run(line, start);
        self.ends.push_back(end);
        self.scanned = end;
        self.no_newline = end;
        self.collect_joins(start);
    }

    fn collect_joins(&mut self, line_start: usize) {
        for atom in std::mem::take(&mut self.scan.atoms) {
            if atom.start < line_start {
                while self.joins.back().is_some_and(|&(s, _)| s > atom.start) {
                    self.joins.pop_back();
                }
                self.joins.push_back((atom.start, atom.end));
            }
        }
    }

    /// Move the line ends that are certain to end a logical line to `lines`. `last` tells that
    /// no input follows the scanned part.
    fn release(&mut self, src: Src<'_>, last: bool, lines: &mut VecDeque<usize>) {
        while let Some(&end) = self.ends.front() {
            if self.scan.open_since().is_some_and(|start| start < end) {
                return;
            }
            while self.joins.front().is_some_and(|&(_, e)| e <= end) {
                self.joins.pop_front();
            }
            let joined = self.joins.front().is_some_and(|&(start, _)| start < end);
            let line = src.slice(end.saturating_sub(3).max(src.base), end);
            let continued = line.ends_with(b"\n") && is_continued(line, line.len() - 1);
            if !joined && continued && self.ends.len() == 1 && !last {
                return;
            }
            self.ends.pop_front();
            let at_end = last && self.ends.is_empty();
            if at_end || !(joined || continued) {
                lines.push_back(end);
            }
        }
    }
}
#[derive(Default)]
pub(crate) struct Machine {
    pos: usize,
    /// `pos` follows a tag on the same line, rather than starting a line.
    mid_line: bool,
    joiner: Joiner,
    /// Ends of the logical lines already delimited from `pos` on.
    lines: VecDeque<usize>,
    containers: Vec<Container>,
    /// Number of containers around this machine's input, a multi-line table cell.
    depth: usize,
    /// Number of `Quote`s in `containers`.
    quotes: usize,
    /// The `</blockquote>`s in the logical line ending at the first field.
    quote_ends: (usize, VecDeque<(usize, usize)>),
    /// Number of open `<blockquote>`s that are kept as text for being nested too deeply.
    ignored_quotes: usize,
    leaf: Leaf,
    raw: Option<Raw>,
    /// End of the last construct consumed, where open containers end if nothing follows.
    last_end: usize,
    pub no_autolink: bool,
    invalid_utf8: bool,
    finished: bool,
}

fn newline_len(line: &[u8]) -> usize {
    match line {
        [.., b'\r', b'\n'] => 2,
        [.., b'\n'] => 1,
        _ => 0,
    }
}

/// The block-level tag opening at the start of `text`, if its content is raw.
fn raw_opener(text: &[u8]) -> Option<(RawKind, Tag<'_>)> {
    let tag = parse_tag(text, 0).filter(|t| !t.closing && !t.self_closing)?;
    let kind = if tag.is(b"verbatim") {
        RawKind::Code(CodeTag::Verbatim)
    } else if tag.is(b"pre") {
        RawKind::Code(CodeTag::Pre)
    } else if tag.is(b"literal") {
        RawKind::Literal
    } else {
        return None;
    };
    Some((kind, tag))
}

impl Machine {
    /// Consume some input from `src`, which must start at or before [`Machine::keep_from`].
    /// Returns false when nothing more can be done: at the end if `eof`, else until `src`
    /// extends further.
    pub fn step<'a, S: Sink<'a>>(&mut self, src: Src<'a>, eof: bool, sink: &mut S) -> bool {
        let before = self.pos;
        let progressed = self.advance(src, eof, sink);
        if !self.invalid_utf8
            && before < self.pos
            && std::str::from_utf8(src.slice(before, self.pos)).is_err()
        {
            self.invalid_utf8 = true;
            sink.diagnostic(Diagnostic {
                span: Span::new(before, self.pos),
                severity: Severity::Warning,
                message: "input is not valid UTF-8; invalid bytes were replaced".to_string(),
                code: "twiki::invalid-utf8",
            });
        }
        progressed
    }

    /// Input before this offset is no longer needed.
    pub fn keep_from(&self) -> usize {
        match (self.raw, self.leaf) {
            (Some(raw), _) => raw.attrs.0.min(raw.content),
            (
                None,
                Leaf::Paragraph { start, .. }
                | Leaf::Item { start, .. }
                | Leaf::Description { start, .. },
            ) => start.min(self.pos),
            _ => self.pos,
        }
    }

    fn advance<'a, S: Sink<'a>>(&mut self, src: Src<'a>, eof: bool, sink: &mut S) -> bool {
        if self.raw.is_some() {
            return self.raw_step(src, eof, sink);
        }
        if self.pos >= src.end() {
            if !eof || self.finished {
                return false;
            }
            self.finished = true;
            self.flush(src, sink);
            self.finish(sink);
            return true;
        }
        let Some(line_end) = self.logical_line(src, eof, sink) else {
            return false;
        };
        if self.mid_line && is_blank(src.slice(self.pos, line_end)) {
            self.pos = line_end;
            self.mid_line = false;
            return true;
        }
        self.line(src, line_end, sink);
        true
    }

    // ── Lines ────────────────────────────────────────────────────────────────────────────

    fn logical_line<'a, S: Sink<'a>>(
        &mut self,
        src: Src<'a>,
        eof: bool,
        sink: &mut S,
    ) -> Option<usize> {
        loop {
            while self.lines.front().is_some_and(|&end| end <= self.pos) {
                self.lines.pop_front();
            }
            if let Some(&end) = self.lines.front() {
                return Some(end);
            }
            let joiner = &mut self.joiner;
            if joiner.ends.is_empty() || joiner.scanned <= self.pos {
                *joiner = Joiner {
                    scanned: self.pos,
                    no_newline: joiner.no_newline.max(self.pos),
                    ..Joiner::default()
                };
            }
            let from = joiner.no_newline;
            let newline = src.slice(from, src.end()).iter().position(|&b| b == b'\n');
            let end = match newline {
                Some(n) => from + n + 1,
                None if eof => src.end(),
                None => {
                    joiner.no_newline = src.end();
                    return None;
                }
            };
            if joiner.scanned < end {
                let line = src.slice(joiner.scanned, end);
                if joiner.ends.is_empty() && self.stands_alone(line) {
                    self.lines.push_back(end);
                    return Some(end);
                }
                self.joiner.scan_line(src, end);
            }
            let joiner = &mut self.joiner;
            let last = eof && joiner.scanned == src.end();
            if last {
                let line_start = joiner.scanned;
                joiner.scan.finish(src.end());
                joiner.collect_joins(line_start);
            }
            let limit = if last {
                usize::MAX
            } else {
                joiner.scanned.saturating_sub(MAX_JOINED)
            };
            while let Some((start, is_cell)) = joiner.scan.abandon_before(limit) {
                let (what, code) = if is_cell {
                    ("cell", "twiki::unclosed-cell")
                } else {
                    ("variable", "twiki::unclosed-variable")
                };
                sink.diagnostic(Diagnostic {
                    span: Span::new(start, joiner.scanned),
                    severity: Severity::Warning,
                    message: format!("multi-line {what} has no end within 64 KiB; kept as text"),
                    code,
                });
            }
            joiner.release(src, last, &mut self.lines);
        }
    }

    /// Whether `line` needs no search for the end of its logical line: it is blank, or starts
    /// a block whose content is read up to its end tag instead.
    fn stands_alone(&self, line: &[u8]) -> bool {
        let (start, _) = trim(line, 0, line.len());
        let text = &line[start..];
        text.is_empty()
            || raw_opener(text).is_some()
            || (!self.text_open() && text.starts_with(b"<!--") && find(text, 4, b"-->").is_none())
    }
    fn line<'a, S: Sink<'a>>(&mut self, src: Src<'a>, line_end: usize, sink: &mut S) {
        let start = self.pos;
        let line = src.slice(start, line_end);
        let text_end = line_end - newline_len(line);
        let line_start = !self.mid_line;
        let (first, trimmed_end) = trim_text(line, 0, text_end - start);
        let (first, trimmed_end) = (start + first, start + trimmed_end);

        if first >= trimmed_end {
            self.flush(src, sink);
            self.close_lists(sink);
            self.pos = line_end;
            self.mid_line = false;
            return;
        }

        // A closing tag ends the quote wherever it is, so the line stops there.
        let mut text_end = text_end;
        let mut trimmed_end = trimmed_end;
        let mut next = line_end;
        if self.quotes > 0
            && let Some((tag_start, tag_end)) = self.quote_end(src, first, line_end)
        {
            if self.ignored_quotes > 0 {
                self.ignored_quotes -= 1;
            } else if tag_start == 0 {
                self.flush(src, sink);
                self.close_lists(sink);
                self.last_end = first + tag_end;
                self.close_quote(sink);
                self.pos = first + tag_end;
                self.mid_line = true;
                return;
            } else {
                next = first + tag_start;
                text_end = next;
                trimmed_end = first + trim_text(src.slice(first, next), 0, tag_start).1;
            }
        }

        let indent = if line_start {
            indentation(src.slice(start, first))
        } else {
            Indent::default()
        };
        let in_list = indent.units > 0 && self.list_open();
        let text = src.slice(first, trimmed_end);
        self.pos = next;
        self.mid_line = next != line_end;

        if text[0] == b'<' {
            if let Some((kind, tag)) = raw_opener(text) {
                self.begin_block(src, in_list, sink);
                let name_end = first + 1 + tag.name.len();
                let content = first + tag.end;
                self.raw = Some(Raw {
                    kind,
                    start: first,
                    attrs: (name_end, name_end + tag.attrs.len()),
                    content,
                    searched: content,
                });
                self.pos = content;
                return;
            }
            if let Some(tag) =
                parse_tag(text, 0).filter(|t| t.is(b"blockquote") && !t.closing && !t.self_closing)
            {
                if self.depth + self.containers.len() < MAX_DEPTH {
                    self.begin_block(src, in_list, sink);
                    self.containers.push(Container::Quote { start: first });
                    self.quotes += 1;
                    let attrs = decode(tag.attrs);
                    self.pos = first + tag.end;
                    self.mid_line = true;
                    self.last_end = self.pos;
                    sink.start_quote(attrs);
                    return;
                }
                self.ignored_quotes += 1;
                too_deep(sink, first, first + tag.end);
            }
            if let Some((level, content)) = html_heading(text) {
                self.begin_block(src, in_list, sink);
                let format = HeadingFormat {
                    level,
                    no_toc: false,
                    html: true,
                };
                let content = (first + content.0, first + content.1);
                self.heading(src, format, content, Span::new(first, trimmed_end), sink);
                return;
            }
            if parse_tag(text, 0).is_some_and(|t| {
                t.is(b"hr") && !t.closing && t.attrs.is_empty() && t.end == text.len()
            }) {
                self.begin_block(src, in_list, sink);
                self.last_end = trimmed_end;
                sink.rule(true, Span::new(first, trimmed_end));
                return;
            }
            if text.starts_with(b"<!--") && !self.text_open() {
                match find(text, 4, b"-->") {
                    None => {
                        self.begin_block(src, in_list, sink);
                        let content = first + 4;
                        self.raw = Some(Raw {
                            kind: RawKind::Comment,
                            start: first,
                            attrs: (content, content),
                            content,
                            searched: content,
                        });
                        self.pos = content;
                        return;
                    }
                    Some(close) if close + 3 == text.len() => {
                        self.begin_block(src, in_list, sink);
                        let content = decode(&text[4..close]);
                        self.last_end = trimmed_end;
                        sink.comment(content, Span::new(first, trimmed_end));
                        return;
                    }
                    Some(_) => {}
                }
            }
        }

        if line_start && first == start && text.starts_with(b"---") {
            self.begin_block(src, false, sink);
            self.dashes(src, first, trimmed_end, sink);
            return;
        }

        if text[0] == b'|' && text.len() >= 2 && text[text.len() - 1] == b'|' {
            self.table_row(src, first, trimmed_end, in_list, sink);
            return;
        }

        if indent.units > 0
            && indent.exact
            && let Some(marker) = parse_marker(src, first, text_end)
        {
            self.list_item(src, indent.units, marker, first, text_end, sink);
            return;
        }

        if text[0] == b'%' && !self.text_open() && is_lone_variable(text) {
            self.begin_block(src, in_list, sink);
            let content = decode(text);
            self.last_end = trimmed_end;
            sink.raw_block(content, Span::new(first, trimmed_end));
            return;
        }

        if !in_list && self.list_open() {
            self.flush(src, sink);
            self.close_lists(sink);
        }
        match &mut self.leaf {
            Leaf::Paragraph { end, .. }
            | Leaf::Item { end, .. }
            | Leaf::Description { end, .. } => {
                *end = trimmed_end;
                self.last_end = trimmed_end;
            }
            Leaf::None | Leaf::Table { .. } => {
                self.flush(src, sink);
                self.begin_paragraph(first, trimmed_end, line_start && first == start);
            }
        }
    }

    /// The next `</blockquote>` in the line that isn't inside something else, relative to
    /// `start`.
    fn quote_end(&mut self, src: Src<'_>, start: usize, line_end: usize) -> Option<(usize, usize)> {
        if self.quote_ends.0 != line_end {
            let text = src.slice(start, line_end);
            let mut ends = VecDeque::new();
            let mut covered = start;
            for atom in scan_all(text, start, text[0] == b'|') {
                if atom.start < covered {
                    continue;
                }
                covered = atom.end;
                if atom.kind == AtomKind::Tag
                    && parse_tag(text, atom.start - start)
                        .is_some_and(|t| t.closing && t.is(b"blockquote"))
                {
                    ends.push_back((atom.start, atom.end));
                }
            }
            self.quote_ends = (line_end, ends);
        }
        let ends = &mut self.quote_ends.1;
        while ends
            .front()
            .is_some_and(|&(tag_start, _)| tag_start < start)
        {
            ends.pop_front();
        }
        let &(tag_start, tag_end) = ends.front()?;
        Some((tag_start - start, tag_end - start))
    }

    // ── Blocks ───────────────────────────────────────────────────────────────────────────

    fn begin_paragraph(&mut self, start: usize, end: usize, at_line_start: bool) {
        self.leaf = Leaf::Paragraph {
            start,
            end,
            at_line_start,
        };
        self.last_end = end;
    }

    /// Whether text is growing that this line could continue.
    fn text_open(&self) -> bool {
        matches!(
            self.leaf,
            Leaf::Paragraph { .. } | Leaf::Item { .. } | Leaf::Description { .. }
        )
    }

    /// Whether a list is open in the innermost quote.
    fn list_open(&self) -> bool {
        matches!(self.containers.last(), Some(Container::List { .. }))
    }

    fn begin_block<'a, S: Sink<'a>>(&mut self, src: Src<'a>, in_list: bool, sink: &mut S) {
        self.flush(src, sink);
        if !in_list {
            self.close_lists(sink);
        }
    }

    /// Report the text that was growing, or end the table.
    fn flush<'a, S: Sink<'a>>(&mut self, src: Src<'a>, sink: &mut S) {
        let no_autolink = &mut self.no_autolink;
        match std::mem::take(&mut self.leaf) {
            Leaf::None => {}
            Leaf::Paragraph {
                start,
                end,
                at_line_start,
            } => {
                let span = Span::new(start, end);
                sink.start_paragraph();
                let context = Context {
                    anchors: true,
                    at_line_start,
                    ..Context::PLAIN
                };
                parse_inline(src.slice(start, end), start, context, no_autolink, sink);
                sink.end_paragraph(span);
            }
            Leaf::Item { start, end } => {
                parse_inline(
                    src.slice(start, end),
                    start,
                    Context::PLAIN,
                    no_autolink,
                    sink,
                );
            }
            Leaf::Description { start, end } => {
                sink.start_description();
                parse_inline(
                    src.slice(start, end),
                    start,
                    Context::PLAIN,
                    no_autolink,
                    sink,
                );
                sink.end_description();
            }
            Leaf::Table { start } => {
                sink.end_table(Span::new(start, self.last_end));
            }
        }
    }

    fn end_item<'a, S: Sink<'a>>(&self, kind: ListKind, item_start: usize, sink: &mut S) {
        let span = Span::new(item_start, self.last_end);
        match kind {
            ListKind::Items(_) => sink.end_list_item(span),
            ListKind::Definitions => sink.end_definition_item(span),
        }
    }

    fn close_list<'a, S: Sink<'a>>(&mut self, sink: &mut S) {
        if let Some(&Container::List {
            kind,
            start,
            item_start,
            ..
        }) = self.containers.last()
        {
            self.containers.pop();
            self.end_item(kind, item_start, sink);
            let span = Span::new(start, self.last_end);
            match kind {
                ListKind::Items(style) => sink.end_list(style, span),
                ListKind::Definitions => sink.end_definition_list(span),
            }
        }
    }

    /// Close the lists in the innermost quote.
    fn close_lists<'a, S: Sink<'a>>(&mut self, sink: &mut S) {
        while self.list_open() {
            self.close_list(sink);
        }
    }

    fn close_quote<'a, S: Sink<'a>>(&mut self, sink: &mut S) {
        self.close_lists(sink);
        if let Some(Container::Quote { start }) = self.containers.pop() {
            self.quotes -= 1;
            sink.end_quote(Span::new(start, self.last_end));
        }
    }

    fn finish<'a, S: Sink<'a>>(&mut self, sink: &mut S) {
        while let Some(container) = self.containers.last() {
            if let Container::Quote { start } = *container {
                sink.diagnostic(unclosed("blockquote", start, self.last_end));
                self.close_quote(sink);
            } else {
                self.close_list(sink);
            }
        }
    }

    fn raw_step<'a, S: Sink<'a>>(&mut self, src: Src<'a>, eof: bool, sink: &mut S) -> bool {
        let Some(raw) = &mut self.raw else {
            return false;
        };
        let rest = src.slice(raw.searched, src.end());
        let close = match raw.kind {
            RawKind::Comment => match find(rest, 0, b"-->") {
                Some(p) => Close::Found(p, p + 3),
                None => Close::NotBefore(rest.len().saturating_sub(2)),
            },
            kind => find_close(rest, 0, kind.tag_name()),
        };
        let (content_end, end) = match close {
            Close::Found(start, end) => (raw.searched + start, raw.searched + end),
            Close::NotBefore(offset) if !eof => {
                raw.searched += offset;
                return false;
            }
            Close::NotBefore(_) => {
                let name = match raw.kind {
                    RawKind::Code(CodeTag::Verbatim) => "verbatim",
                    RawKind::Code(CodeTag::Pre) => "pre",
                    RawKind::Literal => "literal",
                    RawKind::Comment => "!--",
                };
                sink.diagnostic(unclosed(name, raw.start, src.end()));
                (src.end(), src.end())
            }
        };
        let raw = *raw;
        self.raw = None;
        let content = src.slice(raw.content, content_end);
        let attrs = decode(src.slice(raw.attrs.0, raw.attrs.1));
        let span = Span::new(raw.start, end);
        match raw.kind {
            RawKind::Comment => sink.comment(decode(content), span),
            RawKind::Literal => sink.literal(decode(tag_content(content)), attrs, span),
            RawKind::Code(tag) => sink.code_block(decode(tag_content(content)), tag, attrs, span),
        }
        self.last_end = end;
        self.pos = end;
        self.mid_line = true;
        true
    }

    /// A line starting with three or more dashes: a heading, or a rule and what follows it.
    fn dashes<'a, S: Sink<'a>>(&mut self, src: Src<'a>, start: usize, end: usize, sink: &mut S) {
        let text = src.slice(start, end);
        let count = |from: usize, b: u8| text[from..].iter().take_while(|&&c| c == b).count();
        let dashes = count(0, b'-');
        let pluses = count(dashes, b'+');
        if pluses == 0 {
            self.last_end = start + dashes;
            sink.rule(false, Span::new(start, start + dashes));
            let (rest, _) = trim(text, dashes, text.len());
            if rest < text.len() {
                self.begin_paragraph(start + rest, end, false);
            }
            return;
        }
        let mut content = dashes + pluses;
        let (marker, _) = trim(text, content, text.len());
        let no_toc = text[marker..].starts_with(b"!!");
        if no_toc {
            content = marker + count(marker, b'!');
        }
        let span = Span::new(start, end);
        if pluses > 6 {
            sink.diagnostic(Diagnostic {
                span,
                severity: Severity::Warning,
                message: format!("heading level {pluses} reduced to 6"),
                code: "twiki::heading-level",
            });
        }
        let format = HeadingFormat {
            level: pluses.min(6) as u8,
            no_toc,
            html: false,
        };
        self.heading(src, format, (start + content, end), span, sink);
    }

    fn heading<'a, S: Sink<'a>>(
        &mut self,
        src: Src<'a>,
        format: HeadingFormat,
        (start, end): (usize, usize),
        span: Span,
        sink: &mut S,
    ) {
        sink.start_heading(format);
        let context = Context {
            heading: true,
            ..Context::PLAIN
        };
        let text = src.slice(start, end);
        parse_inline(text, start, context, &mut self.no_autolink, sink);
        sink.end_heading(format, span);
        self.last_end = span.end;
    }

    /// A multi-line cell; `content` includes `>>` and `<<`.
    fn block_cell<'a, S: Sink<'a>>(
        &mut self,
        src: Src<'a>,
        content: Span,
        bars: usize,
        sink: &mut S,
    ) {
        let format = CellFormat {
            is_header: false,
            align: CellAlign::Default,
            colspan: bars as u32,
            continues_above: false,
        };
        sink.start_cell(format);
        let (start, end) = (content.start + 2, content.end - 2);
        let mut machine = Machine {
            pos: start,
            last_end: start,
            depth: self.depth + self.containers.len() + 1,
            no_autolink: self.no_autolink,
            // The machine for the whole input reports this.
            invalid_utf8: true,
            ..Machine::default()
        };
        let src = Src {
            buf: src.slice(start, end),
            base: start,
        };
        while machine.step(src, true, sink) {}
        self.no_autolink = machine.no_autolink;
        sink.end_cell(format, Span::new(content.start, content.end + bars));
    }

    fn table_row<'a, S: Sink<'a>>(
        &mut self,
        src: Src<'a>,
        start: usize,
        end: usize,
        in_list: bool,
        sink: &mut S,
    ) {
        let continues = matches!(self.leaf, Leaf::Table { .. }) && in_list == self.list_open();
        if !continues {
            self.begin_block(src, in_list, sink);
            self.leaf = Leaf::Table { start };
            sink.start_table();
        }
        sink.start_row();

        let text = src.slice(start, end);
        let atoms = scan_all(text, 0, true);
        let mut atoms = atoms.iter().peekable();
        let mut cell_start = 1;
        // End of the `<<` of a multi-line cell.
        let mut blocks_end = None;
        let mut i = 1;
        while i < text.len() {
            while atoms.next_if(|a| a.start < i).is_some() {}
            if let Some(atom) = atoms.next_if(|a| a.start == i) {
                if atom.kind == AtomKind::Cell && i == cell_start {
                    blocks_end = Some(atom.end);
                }
                i = atom.end;
                continue;
            }
            if text[i] != b'|' {
                i += 1;
                continue;
            }
            // Bars right next to each other widen the cell they end.
            let mut next = i + 1;
            while next < text.len() && text[next] == b'|' {
                next += 1;
            }
            let content = Span::new(start + cell_start, start + i);
            if blocks_end.take() == Some(i) && self.depth + self.containers.len() < MAX_DEPTH {
                self.block_cell(src, content, next - i, sink);
            } else {
                self.table_cell(src, content, next - i, sink);
            }
            cell_start = next;
            i = next;
        }
        sink.end_row(Span::new(start, end));
        self.last_end = end;
    }

    fn table_cell<'a, S: Sink<'a>>(
        &mut self,
        src: Src<'a>,
        content: Span,
        bars: usize,
        sink: &mut S,
    ) {
        let span = Span::new(content.start, content.end + bars);
        let base = content.start;
        let text = src.slice(content.start, content.end);
        let (start, end) = trim_text(text, 0, text.len());
        let content = &text[start..end];
        let align = match (start, text.len() - end) {
            _ if content.is_empty() => CellAlign::Default,
            (left, right) if left >= 2 && left > right => CellAlign::Right,
            (left, _) if left >= 2 => CellAlign::Center,
            _ => CellAlign::Default,
        };
        let is_header = content.len() >= 2 && content[0] == b'*' && content.ends_with(b"*");
        let continues_above = content == b"^";
        let format = CellFormat {
            is_header,
            align: if continues_above {
                CellAlign::Default
            } else {
                align
            },
            colspan: bars as u32,
            continues_above,
        };
        sink.start_cell(format);
        if !continues_above {
            let inset = usize::from(is_header);
            let (start, end) = (base + start + inset, base + end - inset);
            parse_inline(
                src.slice(start, end),
                start,
                Context::PLAIN,
                &mut self.no_autolink,
                sink,
            );
        }
        sink.end_cell(format, span);
    }

    fn list_item<'a, S: Sink<'a>>(
        &mut self,
        src: Src<'a>,
        line_level: usize,
        marker: Marker,
        start: usize,
        text_end: usize,
        sink: &mut S,
    ) {
        self.flush(src, sink);
        loop {
            let parent_level = match self.containers.len().checked_sub(2) {
                Some(i) => match self.containers[i] {
                    Container::List { level, .. } => level,
                    Container::Quote { .. } => 0,
                },
                None => 0,
            };
            match self.containers.last_mut() {
                Some(Container::List { level, .. }) if *level > line_level => {
                    if parent_level < line_level {
                        // Between the two levels: a sibling, less deeply indented.
                        *level = line_level;
                        break;
                    }
                    self.close_list(sink);
                }
                _ => break,
            }
        }
        let mut list_start = start;
        let mut new_list = true;
        let full = self.depth + self.containers.len() >= MAX_DEPTH;
        if let Some(&Container::List {
            kind,
            level,
            start: open_start,
            item_start,
        }) = self.containers.last()
            && (level == line_level || full)
        {
            if level != line_level {
                too_deep(sink, start, text_end);
            }
            if kind == marker.kind {
                self.end_item(kind, item_start, sink);
                list_start = open_start;
                new_list = false;
                self.containers.pop();
            } else {
                self.close_list(sink);
            }
        }
        self.containers.push(Container::List {
            kind: marker.kind,
            level: line_level,
            start: list_start,
            item_start: start,
        });

        if new_list {
            match marker.kind {
                ListKind::Items(style) => sink.start_list(style),
                ListKind::Definitions => sink.start_definition_list(),
            }
        }
        let text = src.slice(marker.content, text_end);
        let (from, to) = trim_text(text, 0, text.len());
        let (from, to) = (marker.content + from, marker.content + to);
        match marker.kind {
            ListKind::Items(_) => {
                let icon = marker.icon.map(|(a, b)| decode(src.slice(a, b)));
                sink.start_list_item(marker.number, icon);
                self.leaf = Leaf::Item {
                    start: from,
                    end: to,
                };
            }
            ListKind::Definitions => {
                sink.start_definition_item(marker.legacy);
                let term = Span::new(marker.term.0, marker.term.1);
                sink.start_term();
                parse_inline(
                    src.slice(term.start, term.end),
                    term.start,
                    Context::PLAIN,
                    &mut self.no_autolink,
                    sink,
                );
                sink.end_term();
                self.leaf = Leaf::Description {
                    start: from,
                    end: to,
                };
            }
        }
        self.last_end = to;
    }
}

fn too_deep<'a, S: Sink<'a>>(sink: &mut S, start: usize, end: usize) {
    sink.diagnostic(Diagnostic {
        span: Span::new(start, end),
        severity: Severity::Warning,
        message: format!("nested more than {MAX_DEPTH} levels deep"),
        code: "twiki::nesting-depth",
    });
}

/// The level and content of a heading written as an HTML element that is all of `text`.
fn html_heading(text: &[u8]) -> Option<(u8, (usize, usize))> {
    let tag = parse_tag(text, 0).filter(|t| !t.closing && !t.self_closing)?;
    let level = match tag.name {
        [b'h' | b'H', level @ b'1'..=b'6'] if tag.attrs.is_empty() => level - b'0',
        _ => return None,
    };
    match find_close(text, tag.end, tag.name) {
        Close::Found(start, end) if end == text.len() => Some((level, (tag.end, start))),
        _ => None,
    }
}

#[derive(Default)]
struct Indent {
    /// Tabs, or groups of three spaces.
    units: usize,
    /// No stray spaces after the last unit.
    exact: bool,
}

fn indentation(space: &[u8]) -> Indent {
    let mut units = 0;
    let mut i = 0;
    loop {
        if space[i..].starts_with(b"\t") {
            i += 1;
        } else if space[i..].starts_with(b"   ") {
            i += 3;
        } else {
            break;
        }
        units += 1;
    }
    Indent {
        units,
        exact: i == space.len(),
    }
}

/// Whether `text` is one variable, other than those that stand for a character or line break.
fn is_lone_variable(text: &[u8]) -> bool {
    text.ends_with(b"%")
        && !matches!(text, b"%BR%" | b"%VBAR%" | b"%CARET%")
        && scan_all(text, 0, false).iter().any(
            |&Atom {
                 kind, start, end, ..
             }| { kind == AtomKind::Macro && start == 0 && end == text.len() },
        )
}

/// Parse the list marker at `start`. `end` is the end of the line, trailing spaces included.
fn parse_marker(src: Src<'_>, start: usize, end: usize) -> Option<Marker> {
    let text = src.slice(start, end);
    let is_space_at = |i: usize| text.get(i).is_some_and(|&b| is_space(b));
    let marker = Marker {
        kind: ListKind::Definitions,
        number: None,
        icon: None,
        term: (0, 0),
        legacy: false,
        content: start,
    };
    if text[0] == b'*' && is_space_at(1) {
        let (from, _) = trim(text, 1, text.len());
        let icon = text[from..].strip_prefix(b"icon:").and_then(|name| {
            let len = name
                .iter()
                .position(|&b| !(b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
                .unwrap_or(name.len());
            let (name_start, name_end) = (from + 5, from + 5 + len);
            (len > 0 && (name_end == text.len() || is_space_at(name_end)))
                .then_some((start + name_start, start + name_end))
        });
        return Some(Marker {
            kind: ListKind::Items(ListStyle::Bullet),
            content: icon.map_or(start + 1, |(_, icon_end)| icon_end),
            icon,
            ..marker
        });
    }
    let digits = text.iter().take_while(|b| b.is_ascii_digit()).count();
    let style = match text[0] {
        _ if (1..=9).contains(&digits) => Some(ListStyle::Decimal),
        b'A' => Some(ListStyle::UpperAlpha),
        b'a' => Some(ListStyle::LowerAlpha),
        b'I' => Some(ListStyle::UpperRoman),
        b'i' => Some(ListStyle::LowerRoman),
        _ => None,
    };
    let dot = digits.max(1);
    if let Some(style) = style
        && text.get(dot) == Some(&b'.')
        && is_space_at(dot + 1)
    {
        let number = text[..digits]
            .iter()
            .fold(0u32, |n, d| n * 10 + u32::from(d - b'0'));
        return Some(Marker {
            kind: ListKind::Items(style),
            number: (digits > 0 && number != 1).then_some(number),
            content: start + dot + 1,
            ..marker
        });
    }
    let legacy = text[0] != b'$';
    // Variables and tags may contain colons of their own.
    let atoms = if legacy {
        Vec::new()
    } else {
        scan_all(text, 0, false)
    };
    let mut atoms = atoms.iter().peekable();
    let mut colon = 0;
    loop {
        while atoms.next_if(|a| a.start < colon).is_some() {}
        if let Some(atom) = atoms.next_if(|a| a.start == colon) {
            colon = atom.end;
            continue;
        }
        match *text.get(colon)? {
            b':' if colon > 0 && is_space_at(colon + 1) => break,
            // The deprecated form allows no spaces in the term, nor here variables or tags.
            b if legacy && (is_space(b) || matches!(b, b'{' | b'<')) => return None,
            _ => colon += 1,
        }
    }
    let (term_start, term_end) = trim(text, usize::from(!legacy), colon);
    if term_start == term_end {
        return None;
    }
    Some(Marker {
        term: (start + term_start, start + term_end),
        legacy,
        content: start + colon + 1,
        ..marker
    })
}
