//! Block parser: a state machine over logical lines.
//!
//! [`Parser`] holds the open containers and the open leaf block, and reports
//! events to a [`Sink`] as each leaf completes. All three reader APIs drive
//! this one machine; they differ in where the input lives and what the sink
//! does.

use std::borrow::Cow;

use crate::ast::{Diagnostic, HtmlTag, MAX_DEPTH, Severity, Span};
use crate::inline;
use crate::lex::{Src, attribute, decode, take_attr};
use crate::scan::{Line, Mark, MarkKind, Scanner};
use crate::sink::{Container, Sink};

#[derive(Clone, Copy, PartialEq)]
enum LeafKind {
    Paragraph,
    Preformatted,
    Caption,
}

#[derive(Clone, Copy)]
struct Leaf {
    kind: LeafKind,
    start: usize,
    end: usize,
    /// The two bytes before `start`, nearest first, 0 where MediaWiki trims
    /// the text before it looks at apostrophes.
    before: [u8; 2],
}

#[derive(Clone, Copy, PartialEq)]
enum Frame {
    Html(&'static str),
    /// `*`, `#`, or `:` for a definition list.
    List(u8),
    /// `*`, `#`, `;` or `:`.
    Item(u8),
    Table,
    Row,
    Cell,
}

#[derive(Default)]
pub(crate) struct Parser {
    scan: Scanner,
    frames: Vec<Frame>,
    leaf: Option<Leaf>,
    /// End of the last content seen, where implicitly closed containers end.
    last_end: usize,
    /// Comments between the rows of a table, where no node can hold them.
    /// They follow the table.
    deferred: Vec<(String, Span)>,
    /// Where the text of the last table cell starts.
    cell_text: usize,
    /// Whether a non-blank line has been seen.
    started: bool,
    done: bool,
}

/// Offsets in `[i, end)` outside opaque constructs.
struct Visible<'m> {
    marks: &'m [Mark],
    i: usize,
    end: usize,
}

impl Iterator for Visible<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        while let Some((m, rest)) = self.marks.split_first()
            && m.start <= self.i
        {
            if m.start == self.i && m.is_opaque() {
                self.i = m.end;
            }
            self.marks = rest;
        }
        let i = self.i;
        self.i += 1;
        (i < self.end).then_some(i)
    }
}

impl Parser {
    /// Advance by one physical or logical line. Returns false if that needs
    /// more input, or if the document is finished.
    ///
    /// `limit` is the end of the input that may be read: the end of the
    /// document if `eof`, else just after a newline.
    pub fn step<'a, S: Sink<'a>>(
        &mut self,
        src: Src<'a>,
        limit: usize,
        eof: bool,
        sink: &mut S,
    ) -> bool {
        if let Some(line) = self.scan.ready.pop_front() {
            self.line(src, line, sink);
            self.scan.release(self.needed_from());
            true
        } else if self.scan.pos < limit {
            self.scan.scan_line(src, limit);
            true
        } else if !eof || self.done {
            false
        } else if self.scan.unresolved(limit) {
            self.scan.resolve_eof(src, limit, |d| sink.diagnostic(d));
            true
        } else {
            self.close_leaf(src, sink);
            self.pop_to(0, sink);
            self.flush_deferred(sink);
            self.done = true;
            true
        }
    }

    /// Input before this offset will not be read again.
    pub fn needed_from(&self) -> usize {
        let line = self.scan.ready.front().map(|l| l.start);
        let leaf = self.leaf.map(|l| l.start);
        [line, leaf]
            .into_iter()
            .flatten()
            .fold(self.scan.line_start, usize::min)
    }

    fn visible(&self, a: usize, end: usize) -> Visible<'_> {
        Visible {
            marks: self.scan.marks.within(a, end),
            i: a,
            end,
        }
    }

    // ── Lines ───────────────────────────────────────────────────────────────

    fn line<'a, S: Sink<'a>>(&mut self, src: Src<'a>, line: Line, sink: &mut S) {
        let Line { start, end } = line;
        let text = src.skip_space(start, end);
        if text == end {
            self.blank(src, start, end, sink);
            return;
        }
        if !std::mem::replace(&mut self.started, true) && self.redirect(src, text, end, sink) {
            return;
        }
        if self.comment_line(src, start, end, sink) {
            return;
        }
        if let Some(t) = self.frames.iter().rposition(|f| matches!(f, Frame::Table))
            && matches!(src.at(text), b'|' | b'!')
        {
            self.table_line(src, t, text, end, sink);
            return;
        }
        if let Some(leaf) = &mut self.leaf
            && leaf.kind == LeafKind::Caption
        {
            leaf.end = src.trim(text, end).1;
            return;
        }
        if matches!(self.frames.last(), Some(Frame::Table | Frame::Row)) {
            sink.diagnostic(
                Diagnostic::new(Severity::Warning, "table content outside any cell")
                    .with_span(Span::new(text, end))
                    .with_code("mediawiki::stray-table-content"),
            );
            self.open_row(text, sink);
            self.frames.push(Frame::Cell);
            sink.start_table_cell(false, false, "".into(), Span::new(text, text));
        }
        if src.starts_with(text, b"{|") && self.has_room(3) {
            self.close_leaf(src, sink);
            self.close_lists(sink);
            self.open_table(src, text, end, sink);
            return;
        }
        match src.at(start) {
            b'=' if self.heading(src, start, end, sink) => {}
            b'-' if src.starts_with(start, b"----") => {
                self.close_leaf(src, sink);
                self.close_lists(sink);
                let rule = start + src.run(b'-', start, end);
                sink.horizontal_rule(None, Span::new(start, rule));
                self.last_end = rule;
                self.content(src, rule, end, sink);
            }
            b'*' | b'#' | b':' | b';' => self.list_line(src, start, end, sink),
            b' ' if self.next_block_mark(src, start, end).is_none()
                && !self.frames.contains(&Frame::Html("blockquote")) =>
            {
                match &mut self.leaf {
                    Some(leaf) if leaf.kind == LeafKind::Preformatted => leaf.end = end,
                    _ => {
                        self.close_leaf(src, sink);
                        self.close_lists(sink);
                        self.leaf = Some(Leaf {
                            kind: LeafKind::Preformatted,
                            start: start + 1,
                            end,
                            before: [b' ', 0],
                        });
                    }
                }
            }
            _ => {
                if matches!(self.frames.last(), Some(Frame::Item(_))) {
                    self.close_leaf(src, sink);
                    self.close_lists(sink);
                }
                self.content(src, text, end, sink);
            }
        }
    }

    fn blank<'a, S: Sink<'a>>(&mut self, src: Src<'a>, start: usize, end: usize, sink: &mut S) {
        match &mut self.leaf {
            Some(leaf) if leaf.kind == LeafKind::Caption => return,
            // An empty line ends preformatted text; one holding a space is
            // part of it.
            Some(leaf) if leaf.kind == LeafKind::Preformatted && src.at(start) == b' ' => {
                leaf.end = end;
                return;
            }
            _ => {}
        }
        self.close_leaf(src, sink);
        self.close_lists(sink);
    }

    /// A line holding only comments interrupts nothing.
    fn comment_line<'a, S: Sink<'a>>(
        &mut self,
        src: Src<'a>,
        start: usize,
        end: usize,
        sink: &mut S,
    ) -> bool {
        let comments = self.only_comments(src, start, end);
        if comments.is_empty() {
            return false;
        }
        if let Some(leaf) = &mut self.leaf {
            leaf.end = src.trim(start, end).1;
        } else if matches!(self.frames.last(), Some(Frame::Table | Frame::Row)) {
            for m in &comments {
                let span = Span::new(m.start, m.end);
                sink.diagnostic(
                    Diagnostic::new(
                        Severity::Info,
                        "a comment between table rows is moved after the table",
                    )
                    .with_span(span)
                    .with_code("mediawiki::moved-comment"),
                );
                let content = m.inner.map(|r| src.text(r)).unwrap_or_default();
                self.deferred.push((content.into_owned(), span));
            }
        } else {
            for m in &comments {
                self.comment(src, m, sink);
            }
        }
        true
    }

    /// The comments in `[start, end)`, or none if it holds anything else.
    fn only_comments(&self, src: Src<'_>, start: usize, end: usize) -> Vec<Mark> {
        let mut comments = Vec::new();
        let mut a = src.skip_space(start, end);
        for m in self.scan.marks.within(start, end) {
            if m.kind != MarkKind::Comment || m.start != a {
                break;
            }
            comments.push(*m);
            a = src.skip_space(m.end, end);
        }
        if a < end {
            comments.clear();
        }
        comments
    }

    fn comment<'a, S: Sink<'a>>(&mut self, src: Src<'a>, m: &Mark, sink: &mut S) {
        let content = m.inner.map(|r| src.text(r)).unwrap_or_default();
        sink.block_comment(content, Span::new(m.start, m.end));
        self.last_end = self.last_end.max(m.end);
    }

    fn flush_deferred<'a, S: Sink<'a>>(&mut self, sink: &mut S) {
        for (content, span) in self.deferred.drain(..) {
            sink.block_comment(Cow::Owned(content), span);
        }
    }

    /// `#REDIRECT [[target]]` on the first line.
    fn redirect<'a, S: Sink<'a>>(
        &mut self,
        src: Src<'a>,
        start: usize,
        end: usize,
        sink: &mut S,
    ) -> bool {
        let word = start + 9;
        if word > end || !src.bytes(start, word).eq_ignore_ascii_case(b"#redirect") {
            return false;
        }
        let mut a = src.skip_space(word, end);
        if src.at(a) == b':' {
            a = src.skip_space(a + 1, end);
        }
        if !src.starts_with(a, b"[[") {
            return false;
        }
        let Some(close) = src.find(b']', a, end).filter(|&p| src.at(p + 1) == b']') else {
            return false;
        };
        let target = src.text(src.trim(a + 2, close));
        sink.redirect(target, Span::new(start, close + 2));
        self.last_end = close + 2;
        self.content(src, close + 2, end, sink);
        true
    }

    /// The level is the length of the shorter `=` run; the surplus of the
    /// longer one belongs to the text.
    fn heading<'a, S: Sink<'a>>(
        &mut self,
        src: Src<'a>,
        start: usize,
        end: usize,
        sink: &mut S,
    ) -> bool {
        let mut comments = Vec::new();
        let mut end = src.trim(start, end).1;
        while let Some(m) = self.scan.marks.within(start, end).last()
            && m.kind == MarkKind::Comment
            && m.end == end
        {
            comments.push(*m);
            end = src.trim(start, m.start).1;
        }
        let open = src.run(b'=', start, end);
        let level = if start + open == end {
            open.saturating_sub(1) / 2
        } else {
            let mut close = 0;
            while src.at(end - 1 - close) == b'=' {
                close += 1;
            }
            open.min(close)
        }
        .min(6);
        if level == 0 {
            return false;
        }
        self.close_leaf(src, sink);
        self.close_lists(sink);
        let inner = (start + level, end - level);
        sink.start_heading(level as u8, Span::new(start, inner.0));
        self.inlines(src, src.trim(inner.0, inner.1), [0; 2], false, sink);
        sink.end(Container::Heading, Span::new(inner.1, end));
        self.last_end = end;
        for m in comments.iter().rev() {
            self.comment(src, m, sink);
        }
        true
    }

    // ── Content that may hold block-level tags ──────────────────────────────

    /// Parse `[a, end)`, which does not start a line, as paragraph text
    /// interrupted by block-level tags.
    fn content<'a, S: Sink<'a>>(&mut self, src: Src<'a>, mut a: usize, end: usize, sink: &mut S) {
        while let Some(m) = self.next_block_mark(src, a, end) {
            self.paragraph(src, a, m.start, sink);
            self.close_leaf(src, sink);
            self.block_mark(src, &m, sink);
            a = m.end;
        }
        self.paragraph(src, a, end, sink);
    }

    fn paragraph<'a, S: Sink<'a>>(&mut self, src: Src<'a>, a: usize, b: usize, sink: &mut S) {
        let (start, end) = src.trim(a, b);
        if start == end {
            return;
        }
        match &mut self.leaf {
            Some(leaf) if leaf.kind == LeafKind::Paragraph => leaf.end = end,
            _ => {
                self.close_leaf(src, sink);
                let comments = self.only_comments(src, start, end);
                if !comments.is_empty() {
                    for m in &comments {
                        self.comment(src, m, sink);
                    }
                    return;
                }
                let before = if a == self.cell_text {
                    [0; 2]
                } else {
                    before(src, start)
                };
                self.leaf = Some(Leaf {
                    kind: LeafKind::Paragraph,
                    start,
                    end,
                    before,
                });
            }
        }
    }

    fn next_block_mark(&self, src: Src<'_>, a: usize, end: usize) -> Option<Mark> {
        let mut covered = a;
        for m in self.scan.marks.within(a, end) {
            if m.start < covered {
                continue;
            }
            let applies = match m.kind {
                MarkKind::Rule => true,
                MarkKind::BlockOpen(_) => self.has_room(1),
                MarkKind::BlockClose(name) => self.open_html(name).is_some(),
                MarkKind::Extension("pre") => m.inner.is_some(),
                MarkKind::Extension("syntaxhighlight" | "source") => {
                    m.inner.is_some() && attribute(&src.text(m.attrs), "inline").is_none()
                }
                _ => false,
            };
            if applies {
                return Some(*m);
            }
            if m.is_opaque() {
                covered = m.end;
            }
        }
        None
    }

    fn block_mark<'a, S: Sink<'a>>(&mut self, src: Src<'a>, m: &Mark, sink: &mut S) {
        let span = Span::new(m.start, m.end);
        let attrs = src.text(m.attrs);
        match m.kind {
            MarkKind::BlockOpen(name) => {
                self.close_implied(name, sink);
                self.frames.push(Frame::Html(name));
                if name == "blockquote" {
                    sink.start_blockquote(attrs, span);
                } else {
                    let name = Cow::Borrowed(name);
                    sink.start_html_block(HtmlTag { name, attrs }, span);
                }
            }
            MarkKind::BlockClose(name) => {
                if let Some(k) = self.open_html(name) {
                    self.pop_to(k + 1, sink);
                    self.frames.pop();
                    sink.end(html_container(name), span);
                }
            }
            MarkKind::Rule => {
                let name = Cow::Borrowed("hr");
                sink.horizontal_rule(Some(HtmlTag { name, attrs }), span);
            }
            MarkKind::Extension(name) => {
                let content = strip_newlines(src, m.inner.unwrap_or((m.end, m.end)));
                let content = src.text(content);
                if name == "pre" {
                    sink.pre_block(attrs, decode(content), span);
                } else {
                    let (language, attrs) = take_attr(attrs, "lang");
                    sink.code_block(name, language, attrs, content, span);
                }
            }
            _ => {}
        }
        self.last_end = m.end;
    }

    /// The innermost open `name` element, not looking outside the current
    /// table cell.
    fn open_html(&self, name: &str) -> Option<usize> {
        self.frames
            .iter()
            .enumerate()
            .rev()
            .take_while(|(_, f)| !matches!(f, Frame::Cell | Frame::Row | Frame::Table))
            .find(|(_, f)| matches!(f, Frame::Html(n) if *n == name))
            .map(|(k, _)| k)
    }

    /// HTML lets `<li>` end the previous `<li>`, and so on.
    fn close_implied<'a, S: Sink<'a>>(&mut self, name: &str, sink: &mut S) {
        let closes: &[&str] = match name {
            "li" => &["li"],
            "dt" | "dd" => &["dt", "dd"],
            "p" => &["p"],
            "td" | "th" => &["td", "th"],
            "tr" => &["td", "th", "tr"],
            _ => return,
        };
        loop {
            let base = self.list_base();
            match base.checked_sub(1).map(|k| self.frames[k]) {
                Some(Frame::Html(open)) if closes.contains(&open) => self.pop_to(base - 1, sink),
                _ => return,
            }
        }
    }

    // ── Lists ───────────────────────────────────────────────────────────────

    /// Index of the outermost list frame not separated from the top of the
    /// stack by another container.
    fn list_base(&self) -> usize {
        self.frames
            .iter()
            .rposition(|f| !matches!(f, Frame::List(_) | Frame::Item(_)))
            .map_or(0, |k| k + 1)
    }

    fn close_lists<'a, S: Sink<'a>>(&mut self, sink: &mut S) {
        self.pop_to(self.list_base(), sink);
    }

    fn list_line<'a, S: Sink<'a>>(&mut self, src: Src<'a>, start: usize, end: usize, sink: &mut S) {
        let base = self.list_base();
        let room = MAX_DEPTH.saturating_sub(base) / 2;
        let mut n = 0;
        while n < room && start + n < end && matches!(src.at(start + n), b'*' | b'#' | b':' | b';')
        {
            n += 1;
        }
        self.close_leaf(src, sink);
        if n == 0 {
            self.content(src, start, end, sink);
            return;
        }
        // `;` and `:` continue the same definition list.
        let list = |k: usize| match src.at(start + k) {
            b';' => b':',
            c => c,
        };
        let common = (0..n)
            .take_while(|&k| self.frames.get(base + 2 * k) == Some(&Frame::List(list(k))))
            .count();
        let at = |k: usize| Span::new(start + k, start + k + 1);
        if common == n {
            self.pop_to(base + 2 * n - 1, sink);
            self.open_item(src.at(start + n - 1), false, at(n - 1), sink);
        } else {
            self.pop_to(base + 2 * common, sink);
            for k in common..n {
                let c = list(k);
                self.frames.push(Frame::List(c));
                match c {
                    b':' => sink.start_definition_list(at(k)),
                    c => sink.start_list(c == b'#', at(k)),
                }
                self.open_item(src.at(start + k), false, at(k), sink);
            }
        }
        self.last_end = start + n;
        let item = self.frames.len() - 1;
        let text = src.skip_space(start + n, end);
        if src.at(start + n - 1) == b';'
            && let Some(colon) = self.find_colon(src, text, end)
        {
            self.content(src, text, colon, sink);
            self.close_leaf(src, sink);
            self.pop_to(item, sink);
            self.open_item(b':', true, Span::new(colon, colon + 1), sink);
            self.last_end = colon + 1;
            self.content(src, colon + 1, end, sink);
        } else if src.starts_with(text, b"{|")
            && src.run(b':', start, start + n) == n
            && self.has_room(3)
        {
            self.open_table(src, text, end, sink);
        } else {
            self.content(src, text, end, sink);
        }
    }

    fn open_item<'a, S: Sink<'a>>(&mut self, c: u8, same_line: bool, span: Span, sink: &mut S) {
        self.frames.push(Frame::Item(c));
        match c {
            b';' => sink.start_definition_term(span),
            b':' => sink.start_definition_desc(same_line, span),
            _ => sink.start_list_item(span),
        }
    }

    /// The `:` in `; term : description`.
    fn find_colon(&self, src: Src<'_>, a: usize, end: usize) -> Option<usize> {
        src.find(b':', a, end)?;
        let marks = self.scan.marks.within(a, end);
        inline::find_colon(src, marks, (a, end), before(src, a))
    }

    // ── Tables ──────────────────────────────────────────────────────────────

    fn open_table<'a, S: Sink<'a>>(&mut self, src: Src<'a>, a: usize, end: usize, sink: &mut S) {
        self.frames.push(Frame::Table);
        let attrs = src.text(src.trim(a + 2, end));
        sink.start_table(attrs, Span::new(a, end));
        self.last_end = end;
    }

    /// A line starting with `|` or `!` inside the table at `frames[t]`.
    fn table_line<'a, S: Sink<'a>>(
        &mut self,
        src: Src<'a>,
        t: usize,
        a: usize,
        end: usize,
        sink: &mut S,
    ) {
        self.close_leaf(src, sink);
        let second = if src.at(a) == b'|' { src.at(a + 1) } else { 0 };
        match second {
            b'}' => {
                self.pop_to(t + 1, sink);
                self.frames.pop();
                sink.end(Container::Table, Span::new(a, a + 2));
                self.last_end = a + 2;
                self.flush_deferred(sink);
                self.content(src, a + 2, end, sink);
            }
            b'-' => {
                self.pop_to(t + 1, sink);
                self.frames.push(Frame::Row);
                let dashes = src.run(b'-', a + 1, end);
                let attrs = src.text(src.trim(a + 1 + dashes, end));
                sink.start_table_row(true, attrs, Span::new(a, end));
                self.last_end = end;
            }
            b'+' => {
                self.pop_to(t + 1, sink);
                self.captions(src, a, end, sink);
            }
            _ => {
                if self.frames.get(t + 1) == Some(&Frame::Row) {
                    self.pop_to(t + 2, sink);
                } else {
                    self.open_row(a, sink);
                }
                self.cells(src, t + 2, a, end, sink);
            }
        }
    }

    /// Open a row that has no `|-`, unless one is open.
    fn open_row<'a, S: Sink<'a>>(&mut self, at: usize, sink: &mut S) {
        if self.frames.last() == Some(&Frame::Table) {
            self.frames.push(Frame::Row);
            sink.start_table_row(false, "".into(), Span::new(at, at));
        }
    }

    /// `|+ caption`. MediaWiki splits it at `||` as it does cells.
    fn captions<'a, S: Sink<'a>>(&mut self, src: Src<'a>, a: usize, end: usize, sink: &mut S) {
        let (mut open, mut from) = (a, a + 2);
        loop {
            let next = self.visible(from, end).find(|&i| src.starts_with(i, b"||"));
            let to = next.unwrap_or(end);
            let (attrs, text) = self.cell_attrs(src, from, to);
            sink.start_table_caption(src.text(attrs), Span::new(open, text));
            let (start, stop) = src.trim(text, to);
            self.leaf = Some(Leaf {
                kind: LeafKind::Caption,
                start,
                end: stop,
                before: [0; 2],
            });
            self.last_end = to;
            let Some(next) = next else { return };
            self.close_leaf(src, sink);
            (open, from) = (next, next + 2);
        }
    }

    fn cells<'a, S: Sink<'a>>(
        &mut self,
        src: Src<'a>,
        depth: usize,
        a: usize,
        end: usize,
        sink: &mut S,
    ) {
        let is_header = src.at(a) == b'!';
        // Where the current cell's delimiter and what follows it start.
        let (mut open, mut from) = (a, a + 1);
        loop {
            let next = self
                .visible(from, end)
                .find(|&i| src.starts_with(i, b"||") || (is_header && src.starts_with(i, b"!!")));
            let to = next.unwrap_or(end);
            let (attrs, text) = self.cell_attrs(src, from, to);
            self.frames.push(Frame::Cell);
            sink.start_table_cell(is_header, open != a, src.text(attrs), Span::new(open, text));
            self.last_end = to;
            self.cell_text = text;
            self.content(src, text, to, sink);
            let Some(next) = next else { return };
            self.close_leaf(src, sink);
            self.pop_to(depth, sink);
            (open, from) = (next, next + 2);
        }
    }

    /// Split `attrs | text`. A link before the `|` means it is not a
    /// separator.
    fn cell_attrs(&self, src: Src<'_>, a: usize, end: usize) -> ((usize, usize), usize) {
        for i in self.visible(a, end) {
            if src.starts_with(i, b"[[") {
                break;
            }
            if src.at(i) == b'|' {
                return (src.trim(a, i), i + 1);
            }
        }
        ((a, a), a)
    }

    // ── Stack ───────────────────────────────────────────────────────────────

    fn has_room(&self, n: usize) -> bool {
        self.frames.len() + n <= MAX_DEPTH
    }

    fn inlines<'a, S: Sink<'a>>(
        &self,
        src: Src<'a>,
        range: (usize, usize),
        before: [u8; 2],
        pre: bool,
        sink: &mut S,
    ) {
        let marks = self.scan.marks.within(range.0, range.1);
        inline::parse(src, marks, range, before, pre, sink);
    }

    fn close_leaf<'a, S: Sink<'a>>(&mut self, src: Src<'a>, sink: &mut S) {
        let Some(Leaf {
            kind,
            start,
            end,
            before,
        }) = self.leaf.take()
        else {
            return;
        };
        let container = match kind {
            LeafKind::Paragraph => {
                sink.start_paragraph(Span::new(start, start));
                Container::Paragraph
            }
            // The space that starts preformatted text is its delimiter.
            LeafKind::Preformatted => {
                sink.start_preformatted(Span::new(start - 1, start));
                Container::Preformatted
            }
            LeafKind::Caption => Container::TableCaption,
        };
        self.inlines(
            src,
            (start, end),
            before,
            kind == LeafKind::Preformatted,
            sink,
        );
        sink.end(container, Span::new(end, end));
        self.last_end = self.last_end.max(end);
    }

    /// Close containers without a closing delimiter until `n` remain.
    fn pop_to<'a, S: Sink<'a>>(&mut self, n: usize, sink: &mut S) {
        let at = Span::new(self.last_end, self.last_end);
        while self.frames.len() > n
            && let Some(frame) = self.frames.pop()
        {
            let container = match frame {
                Frame::Html(name) => {
                    if !matches!(name, "li" | "dt" | "dd" | "p" | "tr" | "td" | "th") {
                        sink.diagnostic(unclosed(at, format!("<{name}> has no closing tag")));
                    }
                    html_container(name)
                }
                Frame::List(b':') => Container::DefinitionList,
                Frame::List(_) => Container::List,
                Frame::Item(b';') => Container::DefinitionTerm,
                Frame::Item(b':') => Container::DefinitionDesc,
                Frame::Item(_) => Container::ListItem,
                Frame::Table => {
                    sink.diagnostic(unclosed(at, "table has no closing |}".into()));
                    Container::Table
                }
                Frame::Row => Container::TableRow,
                Frame::Cell => Container::TableCell,
            };
            sink.end(container, at);
        }
    }
}

fn unclosed(span: Span, message: String) -> Diagnostic {
    Diagnostic::new(Severity::Warning, message)
        .with_span(span)
        .with_code("mediawiki::unclosed")
}

fn html_container(name: &str) -> Container {
    if name == "blockquote" {
        Container::Blockquote
    } else {
        Container::HtmlBlock
    }
}

/// The two bytes before `at`, nearest first.
fn before(src: Src<'_>, at: usize) -> [u8; 2] {
    let byte = |n| at.checked_sub(n).map_or(0, |i| src.at(i));
    [byte(1), byte(2)]
}

/// One newline after the opening tag and one before the closing tag are
/// layout.
fn strip_newlines(src: Src<'_>, (mut a, mut b): (usize, usize)) -> (usize, usize) {
    if a < b && src.at(a) == b'\n' {
        a += 1;
    } else if a + 1 < b && src.starts_with(a, b"\r\n") {
        a += 2;
    }
    if a < b && src.at(b - 1) == b'\n' {
        b -= 1;
        if a < b && src.at(b - 1) == b'\r' {
            b -= 1;
        }
    }
    (a, b)
}
