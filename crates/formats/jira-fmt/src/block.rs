//! Block-level state machine, advanced one source line at a time.
//!
//! Quotes, panels and code blocks can start and end anywhere in a line, also inside list items
//! and table cells, so a line is processed in segments: each block tag or cell delimiter ends
//! one, and what follows is examined afresh.

use crate::ast::{Diagnostic, ListMarker, Param, Severity, Span};
use crate::inline;
use crate::sink::{Construct, Sink};
use crate::syntax::{self, BLANK, Tag};

/// Limit on open containers. Deeper markup is kept as text with a diagnostic. It lets consumers
/// (including derived `Drop`, `Clone` and `Debug`) recurse over the tree safely, and bounds the
/// markers written for a nested list item.
pub(crate) const MAX_CONTAINERS: usize = 200;

/// The part of the decoded input that is in memory.
#[derive(Clone, Copy)]
pub(crate) struct Window<'s> {
    text: &'s str,
    base: usize,
}

impl<'s> Window<'s> {
    pub(crate) fn new(text: &'s str, base: usize) -> Self {
        Window { text, base }
    }

    fn slice(self, start: usize, end: usize) -> &'s str {
        &self.text[start - self.base..end - self.base]
    }
}

/// The end of the line at `pos`, without its terminator, and the start of the next line.
pub(crate) fn line_end(s: &str, pos: usize) -> (usize, usize) {
    match s[pos..].find('\n') {
        Some(i) => {
            let end = pos + i;
            (end - usize::from(s[pos..end].ends_with('\r')), end + 1)
        }
        None => (s.len(), s.len()),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Quote,
    Panel,
    List(ListMarker),
    Item,
    /// On top of the stack when its last row is complete.
    Table,
    Row,
    Cell,
}

struct Container {
    kind: Kind,
    /// The macro name of a quote or panel, as spelled in its opening tag.
    name: String,
    start: usize,
}

#[derive(Clone, Copy)]
enum LeafKind {
    Paragraph,
    Heading(u8),
    QuoteLine,
}

/// The text block being read.
struct Leaf {
    kind: LeafKind,
    start: usize,
    text_start: usize,
    end: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum VerbatimKind {
    Code,
    Noformat,
}

struct Verbatim {
    kind: VerbatimKind,
    /// The closing tag.
    closer: String,
    params: Vec<Param>,
    start: usize,
    text_start: usize,
}

/// An `{html}` tag that isn't closed on its line. Its body is part of the text around it.
struct Html {
    closer: String,
    /// Where the text began that has the tag in it and isn't in the leaf yet.
    from: usize,
    tag: Span,
}

#[derive(Default)]
pub(crate) struct Machine {
    stack: Vec<Container>,
    leaf: Option<Leaf>,
    verbatim: Option<Verbatim>,
    /// End of the last construct that was completed, which is where a list or a quote that ends
    /// without a closing tag ends.
    last_end: usize,
    html: Option<Html>,
    /// An `{html}` tag was not closed, so there are only lone ones from there on.
    no_html: bool,
}

/// Which block starts are recognized at the current position.
#[derive(Clone, Copy, PartialEq)]
enum At {
    LineStart,
    /// After an opening tag or a cell delimiter.
    ContainerStart,
    AfterMarker,
    /// After a closing tag, or in a heading or `bq.` line.
    Middle,
}

/// What ended a segment: continue at the position, or wait for the next line.
type Next = Option<(usize, At)>;

impl Machine {
    /// Position of the earliest text that is still needed, if any is.
    pub(crate) fn needed_from(&self) -> Option<usize> {
        self.verbatim
            .as_ref()
            .map(|v| v.start)
            .or(self.leaf.as_ref().map(|l| l.start))
            .or(self.html.as_ref().map(|h| h.from))
    }

    /// Process the line `start..end`, given without its terminator.
    pub(crate) fn line<'s>(
        &mut self,
        w: Window<'s>,
        start: usize,
        end: usize,
        sink: &mut impl Sink<'s>,
    ) {
        let next = if self.verbatim.is_some() {
            self.close_verbatim(w, start, end, sink)
        } else if let Some(html) = &self.html {
            let Some(len) = syntax::find_closer(w.slice(start, end), &html.closer) else {
                return;
            };
            let from = html.from;
            self.html = None;
            self.add_text(w, from, start + len);
            Some((start + len, At::Middle))
        } else if w.slice(start, end).trim_matches(BLANK).is_empty() {
            self.flush_leaf(w, sink);
            self.close_to(self.macro_floor(), sink);
            None
        } else {
            Some((start, At::LineStart))
        };
        self.segments(w, next, end, sink);
    }

    /// Process the rest of the line that ends at `end`.
    fn segments<'s>(
        &mut self,
        w: Window<'s>,
        mut next: Next,
        end: usize,
        sink: &mut impl Sink<'s>,
    ) {
        while let Some((pos, at)) = next {
            next = self.segment(w, pos, end, at, sink);
        }
        if let Some(Leaf {
            kind: LeafKind::Heading(_) | LeafKind::QuoteLine,
            ..
        }) = self.leaf
            && self.html.is_none()
        {
            self.flush_leaf(w, sink);
        }
    }

    pub(crate) fn finish<'s>(&mut self, w: Window<'s>, sink: &mut impl Sink<'s>) {
        let end = w.base + w.text.len();
        if let Some(html) = self.html.take() {
            sink.diagnostic(unclosed(html.tag.start, html.tag.end));
            self.no_html = true;
            let mut next = Some((html.from, At::Middle));
            let mut pos = html.from;
            while pos < end {
                let (line, after) = line_end(w.text, pos - w.base);
                let line = w.base + line;
                match next.take() {
                    None => self.line(w, pos, line, sink),
                    rest => self.segments(w, rest, line, sink),
                }
                pos = w.base + after;
            }
        }
        if let Some(v) = &self.verbatim {
            sink.diagnostic(unclosed(v.start, v.text_start));
            self.end_verbatim(w, end, end, sink);
        }
        self.flush_leaf(w, sink);
        self.close_to(0, sink);
    }

    // ── Containers ────────────────────────────────────────────────────────────

    /// Index just above the innermost quote or panel.
    fn macro_floor(&self) -> usize {
        self.stack
            .iter()
            .rposition(|c| matches!(c.kind, Kind::Quote | Kind::Panel))
            .map_or(0, |i| i + 1)
    }

    /// Index just above the innermost quote, panel or cell, which list markers can't see past.
    fn floor(&self) -> usize {
        self.stack
            .iter()
            .rposition(|c| matches!(c.kind, Kind::Quote | Kind::Panel | Kind::Cell))
            .map_or(0, |i| i + 1)
    }

    fn in_list(&self) -> bool {
        self.stack[self.floor()..]
            .iter()
            .any(|c| matches!(c.kind, Kind::List(_)))
    }

    fn in_cell(&self) -> bool {
        self.floor()
            .checked_sub(1)
            .is_some_and(|i| self.stack[i].kind == Kind::Cell)
    }

    fn top(&self) -> Option<Kind> {
        self.stack.last().map(|c| c.kind)
    }

    /// Push a container, whose start the caller reports.
    fn open(&mut self, kind: Kind, start: usize) {
        self.stack.push(Container {
            kind,
            name: String::new(),
            start,
        });
        self.last_end = self.last_end.max(start);
    }

    /// Close every container from index `n` up, at the end of the last completed construct.
    /// The leaf must have been flushed.
    fn close_to<'s>(&mut self, n: usize, sink: &mut impl Sink<'s>) {
        while self.stack.len() > n {
            if matches!(self.top(), Some(Kind::Quote | Kind::Panel))
                && let Some(c) = self.stack.last()
            {
                sink.diagnostic(unclosed(c.start, self.last_end));
            }
            self.pop(self.last_end, sink);
        }
    }

    fn pop<'s>(&mut self, end: usize, sink: &mut impl Sink<'s>) {
        let Some(c) = self.stack.pop() else { return };
        self.last_end = self.last_end.max(end);
        let construct = match c.kind {
            Kind::Quote => Construct::Quote,
            Kind::Panel => Construct::Panel,
            Kind::List(_) => Construct::List,
            Kind::Item => Construct::Item,
            Kind::Table => Construct::Table,
            Kind::Row => Construct::Row,
            Kind::Cell => Construct::Cell,
        };
        sink.end(construct, Span::new(c.start, self.last_end));
    }

    fn flush_leaf<'s>(&mut self, w: Window<'s>, sink: &mut impl Sink<'s>) {
        let Some(leaf) = self.leaf.take() else { return };
        self.last_end = leaf.end;
        let construct = match leaf.kind {
            LeafKind::Paragraph => {
                sink.start_paragraph(leaf.start);
                Construct::Paragraph
            }
            LeafKind::Heading(level) => {
                sink.start_heading(level, leaf.start);
                Construct::Heading
            }
            LeafKind::QuoteLine => {
                sink.start_quote_line(leaf.start);
                Construct::QuoteLine
            }
        };
        let text = w.slice(leaf.text_start, leaf.end);
        inline::parse(text, leaf.text_start, !self.no_html, sink);
        sink.end(construct, Span::new(leaf.start, leaf.end));
    }

    // ── Segments ──────────────────────────────────────────────────────────────

    fn segment<'s>(
        &mut self,
        w: Window<'s>,
        pos: usize,
        end: usize,
        at: At,
        sink: &mut impl Sink<'s>,
    ) -> Next {
        if at == At::Middle {
            return self.text(w, pos, end, sink);
        }
        let line = w.slice(pos, end);
        let trimmed = line.trim_start_matches(BLANK);
        let start = end - trimmed.len();

        let in_cell = self.in_cell();
        let in_list = self.in_list();

        if at == At::LineStart {
            let dashes = trimmed.bytes().take_while(|&b| b == b'-').count();
            let after = &trimmed[dashes..];
            let alone = after.trim_start_matches(BLANK).is_empty();
            if matches!(dashes, 4 | 5)
                && !in_cell
                && (alone || (after.starts_with(BLANK) && !in_list))
            {
                self.flush_leaf(w, sink);
                self.close_to(self.macro_floor(), sink);
                self.last_end = start + dashes;
                sink.rule(Span::new(start, self.last_end));
                return (!alone).then_some((self.last_end, At::Middle));
            }
            let row = is_row(trimmed);
            if row && let Some(table) = self.open_table() {
                self.flush_leaf(w, sink);
                self.close_to(table + 1, sink);
                return Some(self.open_row(trimmed, start, sink));
            }
            if self.top() == Some(Kind::Table) {
                self.close_to(self.stack.len() - 1, sink);
            }
        }
        if !in_cell && is_row(trimmed) && self.has_room(3, start, sink) {
            self.flush_leaf(w, sink);
            self.open(Kind::Table, start);
            sink.start_table(start);
            return Some(self.open_row(trimmed, start, sink));
        }

        if at != At::AfterMarker
            && let Some(markers) = list_markers(trimmed, in_list, in_cell)
        {
            let open = (self.stack.len() - self.floor()) / 2;
            let more = markers.len().saturating_sub(open) * 2;
            if self.has_room(more, start, sink) {
                self.flush_leaf(w, sink);
                self.open_item(markers, start, sink);
                return Some((start + markers.len(), At::AfterMarker));
            }
        }

        match trimmed.as_bytes() {
            [b'h', level @ b'1'..=b'6', b'.', ..] => {
                self.open_line(w, LeafKind::Heading(level - b'0'), start, end, sink)
            }
            [b'b', b'q', b'.', ..] => self.open_line(w, LeafKind::QuoteLine, start, end, sink),
            _ => self.text(w, pos, end, sink),
        }
    }

    /// Start a heading or `bq.` line, whose three-byte prefix is at `start`.
    fn open_line<'s>(
        &mut self,
        w: Window<'s>,
        kind: LeafKind,
        start: usize,
        end: usize,
        sink: &mut impl Sink<'s>,
    ) -> Next {
        self.flush_leaf(w, sink);
        let text_start = end - w.slice(start + 3, end).trim_start_matches(BLANK).len();
        self.leaf = Some(Leaf {
            kind,
            start,
            text_start,
            end: text_start,
        });
        Some((text_start, At::Middle))
    }

    fn has_room<'s>(&self, more: usize, at: usize, sink: &mut impl Sink<'s>) -> bool {
        let ok = self.stack.len() + more <= MAX_CONTAINERS;
        if !ok {
            sink.diagnostic(too_deep(at));
        }
        ok
    }

    /// The table that a row at the start of a line would continue.
    fn open_table(&self) -> Option<usize> {
        let floor = self.macro_floor();
        self.stack[floor..]
            .iter()
            .rposition(|c| c.kind == Kind::Table)
            .map(|i| floor + i)
    }

    fn open_row<'s>(
        &mut self,
        trimmed: &str,
        start: usize,
        sink: &mut impl Sink<'s>,
    ) -> (usize, At) {
        self.open(Kind::Row, start);
        sink.start_row(start);
        self.open_cell(trimmed, start, sink)
    }

    /// Open the cell whose delimiter `s` starts with.
    fn open_cell<'s>(&mut self, s: &str, start: usize, sink: &mut impl Sink<'s>) -> (usize, At) {
        let is_header = s.starts_with("||");
        self.open(Kind::Cell, start);
        sink.start_cell(is_header, start);
        let content = start + 1 + usize::from(is_header);
        self.last_end = content;
        (content, At::ContainerStart)
    }

    /// Open an item at the depth given by the number of markers. Like in Jira, only the last
    /// marker decides whether the item continues the list at that depth.
    fn open_item<'s>(&mut self, markers: &str, start: usize, sink: &mut impl Sink<'s>) {
        let floor = self.floor();
        let kinds = markers.bytes().map(|b| match b {
            b'*' => ListMarker::Asterisk,
            b'-' => ListMarker::Dash,
            _ => ListMarker::Hash,
        });
        let depth = markers.len();
        self.close_to(self.stack.len().min(floor + 2 * depth), sink);
        let list = floor + 2 * (depth - 1);
        if let Some(c) = self.stack.get(list) {
            let same = kinds.clone().last().map(Kind::List) == Some(c.kind);
            self.close_to(if same { list + 1 } else { list }, sink);
        }
        let open = (self.stack.len() - floor) / 2;
        for (i, marker) in kinds.enumerate().skip(open) {
            if self.stack.len() == floor + 2 * i {
                self.open(Kind::List(marker), start);
                sink.start_list(marker, start);
            }
            self.open(Kind::Item, start);
            sink.start_item(start);
        }
        self.last_end = start + depth;
    }

    /// Consume text up to the next block tag or cell delimiter.
    fn text<'s>(
        &mut self,
        w: Window<'s>,
        pos: usize,
        end: usize,
        sink: &mut impl Sink<'s>,
    ) -> Next {
        let s = w.slice(pos, end);
        let b = s.as_bytes();
        let in_cell = self.in_cell();
        let mut i = 0;
        let mut no_code_before = 0;
        let mut more_bangs = true;
        while i < b.len() {
            match b[i] {
                b'\\' => i += syntax::backslash_len(&s[i..]),
                b'{' if b.get(i + 1) == Some(&b'{') => {
                    let prev = s[..i].chars().next_back();
                    let start = syntax::code_start(&s[i..], prev).filter(|_| i >= no_code_before);
                    // A cell ends before monospaced text does.
                    let stop = in_cell.then_some(b'|');
                    i = match start.map(|n| syntax::code_end(s, i + n, stop)) {
                        Some(Ok((_, end))) => end,
                        Some(Err(at)) => {
                            no_code_before = at;
                            i + 2
                        }
                        None => i + 2,
                    };
                }
                b'{' => match syntax::tag_at(&s[i..]) {
                    Some(tag) => {
                        if syntax::is_html(tag.name) && !self.no_html {
                            let closer = tag.closer();
                            let Some(len) = syntax::find_closer(&s[i + tag.len..], &closer) else {
                                self.html = Some(Html {
                                    closer,
                                    from: pos,
                                    tag: Span::new(pos + i, pos + i + tag.len),
                                });
                                return None;
                            };
                            i += len;
                        } else if let Some(next) = self.block_tag(w, &tag, pos, pos + i, end, sink)
                        {
                            return next;
                        }
                        i += tag.len;
                    }
                    None => i += 1,
                },
                b'[' if in_cell => i += link_len(&s[i..], !self.no_html).unwrap_or(1),
                b'!' if in_cell && more_bangs => {
                    i += match syntax::image_at(&s[i..]) {
                        Ok((_, _, len)) => len,
                        Err(none_left) => {
                            more_bangs = !none_left;
                            1
                        }
                    }
                }
                b'|' if in_cell => return self.cell_end(w, pos, pos + i, end, sink),
                _ => i += 1,
            }
        }
        self.add_text(w, pos, end);
        None
    }

    fn add_text(&mut self, w: Window<'_>, start: usize, end: usize) {
        let s = w.slice(start, end);
        let trimmed = s.trim_end_matches(BLANK);
        let start = end - s.trim_start_matches(BLANK).len();
        let end = end - (s.len() - trimmed.len());
        if trimmed.is_empty() {
            return;
        }
        match &mut self.leaf {
            Some(leaf) => leaf.end = end,
            None => {
                self.leaf = Some(Leaf {
                    kind: LeafKind::Paragraph,
                    start,
                    text_start: start,
                    end,
                })
            }
        }
    }

    /// Handle the cell delimiter at `at`, after the text from `from`.
    fn cell_end<'s>(
        &mut self,
        w: Window<'s>,
        from: usize,
        at: usize,
        end: usize,
        sink: &mut impl Sink<'s>,
    ) -> Next {
        self.add_text(w, from, at);
        self.flush_leaf(w, sink);
        self.close_to(self.floor(), sink);
        self.pop(at, sink);
        let rest = w.slice(at, end);
        let len = 1 + usize::from(rest.starts_with("||"));
        if rest[len..].trim_start_matches(BLANK).is_empty() {
            self.pop(at + len, sink);
            return None;
        }
        Some(self.open_cell(rest, at, sink))
    }

    /// Handle a tag of a block macro at `at`, after the text from `from`. `None` if the tag is
    /// not one, or is nested too deeply.
    fn block_tag<'s>(
        &mut self,
        w: Window<'s>,
        tag: &Tag<'s>,
        from: usize,
        at: usize,
        end: usize,
        sink: &mut impl Sink<'s>,
    ) -> Option<Next> {
        let after = at + tag.len;
        let name = tag.name.to_ascii_lowercase();
        let verbatim = match name.as_str() {
            "code" => Some(VerbatimKind::Code),
            "noformat" => Some(VerbatimKind::Noformat),
            _ => None,
        };
        if let Some(kind) = verbatim {
            self.add_text(w, from, at);
            self.flush_leaf(w, sink);
            self.verbatim = Some(Verbatim {
                kind,
                closer: tag.closer(),
                params: syntax::parse_params(tag.params.unwrap_or_default()),
                start: at,
                text_start: after,
            });
            return Some(self.close_verbatim(w, after, end, sink));
        }
        let kind = match name.as_str() {
            "quote" => Kind::Quote,
            "panel" => Kind::Panel,
            _ => return None,
        };
        let floor = self.floor();
        let closes = tag.params.is_none()
            && floor
                .checked_sub(1)
                .is_some_and(|i| self.stack[i].kind == kind && self.stack[i].name == tag.name);
        if !closes && !self.has_room(1, at, sink) {
            return None;
        }
        self.add_text(w, from, at);
        self.flush_leaf(w, sink);
        if closes {
            self.close_to(floor, sink);
            self.pop(after, sink);
            return Some(Some((after, At::Middle)));
        }
        let mut params = syntax::parse_params(tag.params.unwrap_or_default());
        self.open(kind, at);
        if let Some(c) = self.stack.last_mut() {
            c.name = tag.name.to_string();
        }
        if kind == Kind::Quote {
            sink.start_quote(params, at);
        } else {
            let title = params
                .iter()
                .position(|p| p.name.as_deref() == Some("title"))
                .map(|i| params.remove(i).value);
            sink.start_panel(title, params, at);
        }
        self.last_end = after;
        Some(Some((after, At::ContainerStart)))
    }

    // ── Verbatim blocks ───────────────────────────────────────────────────────

    /// Look for the closing tag of the open verbatim block in `from..end`.
    fn close_verbatim<'s>(
        &mut self,
        w: Window<'s>,
        from: usize,
        end: usize,
        sink: &mut impl Sink<'s>,
    ) -> Next {
        let closer = &self.verbatim.as_ref()?.closer;
        let at = from + w.slice(from, end).find(closer.as_str())?;
        let after = at + closer.len();
        self.end_verbatim(w, at, after, sink);
        Some((after, At::Middle))
    }

    fn end_verbatim<'s>(
        &mut self,
        w: Window<'s>,
        text_end: usize,
        end: usize,
        sink: &mut impl Sink<'s>,
    ) {
        let Some(mut v) = self.verbatim.take() else {
            return;
        };
        self.last_end = end;
        let span = Span::new(v.start, end);
        let raw = w.slice(v.text_start, text_end);
        let text = raw
            .strip_prefix("\r\n")
            .or_else(|| raw.strip_prefix('\n'))
            .unwrap_or(raw);
        let text = text
            .strip_suffix("\r\n")
            .or_else(|| text.strip_suffix('\n'))
            .unwrap_or(text);
        if v.kind == VerbatimKind::Code {
            let language = v
                .params
                .iter()
                .position(|p| p.name.is_none())
                .map(|i| v.params.remove(i).value);
            sink.code_block(language, v.params, text, span);
        } else {
            sink.noformat(v.params, text, span);
        }
    }
}

fn unclosed(start: usize, end: usize) -> Diagnostic {
    Diagnostic::new(Severity::Warning, "macro has no closing tag")
        .with_span(Span::new(start, end))
        .with_code("jira::unclosed-macro")
}

pub(crate) fn too_deep(at: usize) -> Diagnostic {
    Diagnostic::new(Severity::Warning, "markup nested too deeply, kept as text")
        .with_span(Span::new(at, at))
        .with_code("jira::nesting-limit")
}

/// Whether a line without its indentation is a table row, not just stray delimiters.
fn is_row(trimmed: &str) -> bool {
    trimmed.starts_with('|') && !matches!(trimmed.trim_end_matches(BLANK), "|" | "||")
}

/// Most markers in front of a list item.
pub(crate) const MAX_MARKERS: usize = 20;

/// The markers of a list item at the start of `s`, which must be followed by space.
///
/// Outside a list only a single `-` is a marker; `--` and `---` are dashes there.
fn list_markers(s: &str, in_list: bool, in_cell: bool) -> Option<&str> {
    let n = s
        .bytes()
        .take_while(|b| matches!(b, b'*' | b'-' | b'#'))
        .count();
    let (markers, rest) = s.split_at(n);
    (matches!(n, 1..=MAX_MARKERS)
        && rest.starts_with(BLANK)
        && (in_list || n == 1 || !markers.contains('-'))
        && !(in_cell && rest.trim_start_matches(BLANK).starts_with('|')))
    .then_some(markers)
}

/// Length of the link with an alias at the start of `s`, whose `|` don't delimit cells. `html`
/// tells whether an `{html}` tag can start a macro with a body.
fn link_len(s: &str, html: bool) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = 1;
    let mut is_link = false;
    loop {
        match b.get(i)? {
            b'\\' => i += syntax::backslash_len(&s[i..]),
            b'[' => return None,
            b'{' if html
                && let Some(tag) = syntax::tag_at(&s[i..])
                && syntax::is_html(tag.name) =>
            {
                i += tag.len;
                i += syntax::find_closer(&s[i..], &tag.closer())?;
            }
            b']' => return is_link.then_some(i + 1),
            b'|' => {
                is_link |= syntax::is_target_prefix(&s[i + 1..]);
                i += 1;
            }
            _ => i += 1,
        }
    }
}

#[cfg(all(test, feature = "reader-ast"))]
mod tests {
    use crate::{Block, Inline, ListItem, parse_str};

    fn kinds(s: &str) -> String {
        fn kind(b: &Block) -> char {
            match b {
                Block::Paragraph { .. } => 'p',
                Block::Heading { .. } => 'h',
                Block::CodeBlock { .. } => 'c',
                Block::Noformat { .. } => 'n',
                Block::QuoteLine { .. } => 'q',
                Block::Blockquote { .. } => 'Q',
                Block::Panel { .. } => 'P',
                Block::List { .. } => 'l',
                Block::Table { .. } => 't',
                Block::HorizontalRule { .. } => '-',
            }
        }
        parse_str(s).0.blocks.iter().map(kind).collect()
    }

    #[test]
    fn line_starts() {
        for (s, expected) in [
            ("-- a", "p"),
            ("--- a", "p"),
            ("---- x", "-p"),
            ("-----", "-"),
            ("------", "p"),
            (" ----", "-"),
            ("*- a", "p"),
            ("- a", "l"),
            ("* a\n-- b", "l"),
            ("* a\n---- b", "l"),
            ("* a\n----", "l-"),
            ("bq.x", "q"),
            (" h1. x", "h"),
            (" bq. x", "q"),
            ("{CODE}a[0]{CODE}", "c"),
            ("{Quote}a{Quote}b", "Qp"),
            ("{PANEL}a{PANEL}b", "Pp"),
            ("{COLOR:red}a{COLOR}", "p"),
        ] {
            assert_eq!(kinds(s), expected, "{s:?}");
        }
    }

    #[test]
    fn html_can_go_on_for_several_lines() {
        for (s, expected) in [
            ("a {html}\n<b>\n\nh1. x\n{html} b\n\nc", "pp"),
            ("h1. a {html}\n\n{html} b\nc", "hp"),
            ("|a {html}\n|\n{html}|b|\nc", "tp"),
            ("The {html} macro is off.\n\nh1. Rest\n* {html:x}", "phl"),
            ("a {html}\n{quote}b{quote}\n\n{HTML}\n\nc{HTML}", "pQpp"),
        ] {
            assert_eq!(kinds(s), expected, "{s:?}");
        }
    }

    #[test]
    fn a_lone_html_tag_is_just_a_tag() {
        let (doc, diagnostics) = parse_str("The {html} macro is off.\n\nh1. Rest");
        assert_eq!(diagnostics.len(), 1);
        let [Block::Paragraph { inlines, .. }, Block::Heading { .. }] = doc.blocks.as_slice()
        else {
            panic!("{doc:?}");
        };
        let [
            Inline::Text(a, _),
            Inline::Macro(tag, _),
            Inline::Text(b, _),
        ] = inlines.as_slice()
        else {
            panic!("{inlines:?}");
        };
        assert_eq!([a, tag, b], ["The ", "{html}", " macro is off."]);
    }

    #[test]
    fn a_line_start_dash_is_a_dash() {
        let (doc, _) = parse_str("-- a");
        let [Block::Paragraph { inlines, .. }] = doc.blocks.as_slice() else {
            panic!("{doc:?}");
        };
        assert!(matches!(inlines[0], Inline::EnDash(_)));
    }

    #[test]
    fn a_closing_tag_is_spelled_like_the_opening_tag() {
        let (doc, _) = parse_str("{CODE}{code}{CODE}");
        assert!(
            matches!(&doc.blocks[..], [Block::CodeBlock { content, .. }] if content == "{code}")
        );
    }

    #[test]
    fn an_item_can_be_empty() {
        let (doc, _) = parse_str("* a\n* \n* b");
        let [Block::List { items, .. }] = doc.blocks.as_slice() else {
            panic!("{doc:?}");
        };
        assert!(matches!(&items[..], [_, ListItem { children, .. }, _] if children.is_empty()));
    }
}
