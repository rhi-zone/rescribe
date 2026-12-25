//! The first stage of the parser: splits the input into logical lines and
//! records the constructs that hide wikitext from later stages.
//!
//! Comments, extension tags, `<ref>` and `{{...}}` may span lines, so a line
//! inside one of them does not end a block. MediaWiki recognizes these before
//! anything else, and so does this stage. It consumes whole physical lines and
//! keeps its position between calls, so no byte is scanned again when more
//! input arrives.

use std::collections::VecDeque;

use crate::ast::{Diagnostic, Severity, Span};
use crate::lex::{BLOCK_TAGS, EXTENSION_TAGS, Src, is_space, known, tag_at};

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum MarkKind {
    /// An opener that turned out to have no closer: plain text.
    Dead,
    Comment,
    Extension(&'static str),
    Template,
    Ref,
    BlockOpen(&'static str),
    BlockClose(&'static str),
    Rule,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Mark {
    pub kind: MarkKind,
    pub start: usize,
    /// Content between the delimiters; `None` for a self-closing tag.
    pub inner: Option<(usize, usize)>,
    pub attrs: (usize, usize),
    pub end: usize,
}

impl Mark {
    /// Whether the mark hides its contents from line and cell splitting.
    pub fn is_opaque(&self) -> bool {
        matches!(
            self.kind,
            MarkKind::Comment | MarkKind::Extension(_) | MarkKind::Template | MarkKind::Ref
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Line {
    pub start: usize,
    pub end: usize,
}

enum Open {
    /// A run of `{`: `left` of them are still unmatched.
    Brace {
        mark: usize,
        start: usize,
        left: usize,
        last_close: usize,
    },
    Ref {
        mark: usize,
    },
}

/// Marks ordered by start. Consumed marks are dropped in batches so removing
/// them costs amortized constant time.
#[derive(Default)]
pub(crate) struct Marks {
    list: Vec<Mark>,
    head: usize,
}

impl Marks {
    pub fn within(&self, a: usize, b: usize) -> &[Mark] {
        let live = &self.list[self.head..];
        let from = live.partition_point(|m| m.start < a);
        let to = from + live[from..].partition_point(|m| m.start < b);
        &live[from..to]
    }
}

#[derive(Default)]
pub(crate) struct Scanner {
    pub pos: usize,
    pub line_start: usize,
    pub ready: VecDeque<Line>,
    pub marks: Marks,
    /// Index of the comment or extension tag whose closer is being looked for.
    search: Option<usize>,
    open: Vec<Open>,
    /// Newlines inside open constructs. They become line breaks if the
    /// construct is never closed.
    held: Vec<usize>,
    /// Extension tags known to have no closer in the rest of the input, so
    /// each name causes at most one scan to the end.
    unclosed: Vec<&'static str>,
}

impl Scanner {
    /// Forget marks before `pos`.
    pub fn release(&mut self, pos: usize) {
        if !self.open.is_empty() || self.search.is_some() {
            return;
        }
        let m = &mut self.marks;
        while m.head < m.list.len() && m.list[m.head].start < pos {
            m.head += 1;
        }
        if m.head * 2 > m.list.len() {
            m.list.drain(..m.head);
            m.head = 0;
        }
    }

    pub fn unresolved(&self, limit: usize) -> bool {
        self.search.is_some() || self.line_start < limit
    }

    /// Scan to the end of the current physical line. `limit` must be the end
    /// of the input or follow a newline.
    pub fn scan_line(&mut self, src: Src<'_>, limit: usize) {
        let newline = src.find(b'\n', self.pos, limit);
        let end = newline.unwrap_or(limit);
        let mut i = self.pos;
        while i < end {
            if let Some(m) = self.search {
                match find_closer(src, self.marks.list[m].kind, i, end) {
                    Some((inner_end, close_end)) => {
                        self.close_mark(m, inner_end, close_end);
                        self.search = None;
                        i = close_end;
                    }
                    None => break,
                }
                continue;
            }
            match src.at(i) {
                b'<' => i = self.angle(src, i, end),
                b'{' => {
                    let n = src.run(b'{', i, end);
                    if n >= 2 {
                        let mark = self.push(MarkKind::Dead, i, i + n);
                        self.open.push(Open::Brace {
                            mark,
                            start: i,
                            left: n,
                            last_close: 0,
                        });
                    }
                    i += n;
                }
                b'}' => {
                    let n = src.run(b'}', i, end);
                    self.close_braces(i, n);
                    i += n;
                }
                _ => i += 1,
            }
        }
        self.pos = newline.map_or(limit, |n| n + 1);
        if self.open.is_empty() && self.search.is_none() {
            let start = self.line_start;
            self.push_line(src, start, end);
            self.line_start = self.pos;
        } else if newline.is_some() {
            self.held.push(end);
        }
    }

    fn push_line(&mut self, src: Src<'_>, start: usize, end: usize) {
        let cr = end > start && src.at(end) == b'\n' && src.at(end - 1) == b'\r';
        self.ready.push_back(Line {
            start,
            end: end - usize::from(cr),
        });
    }

    fn push(&mut self, kind: MarkKind, start: usize, end: usize) -> usize {
        self.marks.list.push(Mark {
            kind,
            start,
            inner: None,
            attrs: (start, start),
            end,
        });
        self.marks.list.len() - 1
    }

    fn close_mark(&mut self, m: usize, inner_end: usize, end: usize) {
        let mark = &mut self.marks.list[m];
        // Until it closes, a mark's `end` is the end of its opening tag.
        mark.inner = Some((mark.end, inner_end));
        mark.end = end;
        self.settle();
    }

    /// Newlines held by constructs that have all closed are just content.
    fn settle(&mut self) {
        if self.open.is_empty() {
            self.held.clear();
        }
    }

    fn angle(&mut self, src: Src<'_>, i: usize, end: usize) -> usize {
        if src.starts_with(i, b"<!--") {
            self.search = Some(self.push(MarkKind::Comment, i, i + 4));
            return i + 4;
        }
        let Some(tag) = tag_at(src, i, end) else {
            return i + 1;
        };
        let name = src.bytes(tag.name.0, tag.name.1);
        if name.eq_ignore_ascii_case(b"ref") {
            let outer = self
                .open
                .iter()
                .rposition(|o| matches!(o, Open::Ref { .. }));
            if tag.closing {
                if let Some(k) = outer {
                    while self.open.len() > k + 1 {
                        self.abandon_top();
                    }
                    if let Some(Open::Ref { mark }) = self.open.pop() {
                        self.marks.list[mark].kind = MarkKind::Ref;
                        self.close_mark(mark, i, tag.end);
                    }
                }
            } else if tag.self_closing {
                let m = self.push(MarkKind::Ref, i, tag.end);
                self.marks.list[m].attrs = tag.attrs;
            } else if outer.is_none() && !self.unclosed.contains(&"ref") {
                let mark = self.push(MarkKind::Dead, i, tag.end);
                self.marks.list[mark].attrs = tag.attrs;
                self.open.push(Open::Ref { mark });
            }
            return tag.end;
        }
        if let Some(name) = known(EXTENSION_TAGS, name) {
            if !tag.closing && (tag.self_closing || !self.unclosed.contains(&name)) {
                let m = self.push(MarkKind::Extension(name), i, tag.end);
                self.marks.list[m].attrs = tag.attrs;
                if !tag.self_closing {
                    self.search = Some(m);
                }
            }
        } else if let Some(name) = known(BLOCK_TAGS, name) {
            let kind = if tag.closing {
                MarkKind::BlockClose(name)
            } else if tag.self_closing {
                MarkKind::Extension(name)
            } else {
                MarkKind::BlockOpen(name)
            };
            let m = self.push(kind, i, tag.end);
            self.marks.list[m].attrs = tag.attrs;
        } else if name.eq_ignore_ascii_case(b"hr") && !tag.closing {
            let m = self.push(MarkKind::Rule, i, tag.end);
            self.marks.list[m].attrs = tag.attrs;
        }
        tag.end
    }

    fn close_braces(&mut self, start: usize, mut n: usize) {
        let mut pos = start;
        while n >= 2
            && let Some(Open::Brace {
                mark,
                start,
                left,
                last_close,
            }) = self.open.last_mut()
        {
            // `{{{x}}}` is a parameter and `{{x}}` a transclusion; longer runs
            // nest, innermost first.
            let k = n.min(*left).min(3);
            *left -= k;
            n -= k;
            pos += k;
            *last_close = pos;
            if *left < 2 {
                let (mark, start) = (*mark, *start + *left);
                self.open.pop();
                self.make_template(mark, start, pos);
                self.settle();
            }
        }
    }

    fn make_template(&mut self, mark: usize, start: usize, end: usize) {
        // What the template contains is its own business.
        let inside = self.marks.list[mark + 1..].partition_point(|m| m.start < end);
        self.marks.list.drain(mark + 1..mark + 1 + inside);
        self.marks.list[mark] = Mark {
            kind: MarkKind::Template,
            start,
            inner: Some((start + 2, end - 2)),
            attrs: (start, start),
            end,
        };
    }

    /// Give up on the innermost open construct, keeping any template already
    /// completed by part of its brace run.
    fn abandon_top(&mut self) {
        if let Some(Open::Brace {
            mark,
            start,
            left,
            last_close,
        }) = self.open.pop()
            && last_close > 0
        {
            self.make_template(mark, start + left, last_close);
        }
    }

    /// Settle constructs still open at the end of the input.
    pub fn resolve_eof(&mut self, src: Src<'_>, limit: usize, mut report: impl FnMut(Diagnostic)) {
        if let Some(m) = self.search.take() {
            let mark = self.marks.list[m];
            let span = Span::new(mark.start, mark.end);
            if let MarkKind::Extension(name) = mark.kind {
                report(unclosed(span, format!("<{name}> has no closing tag")));
                self.unclosed.push(name);
                self.marks.list[m].kind = MarkKind::Dead;
                self.held.retain(|&p| p < mark.start);
                self.pos = mark.end;
                return;
            }
            // MediaWiki lets an unclosed comment run to the end of the page.
            report(unclosed(span, "comment is not closed".into()));
            // Whitespace at the end belongs to the page, not the comment.
            let end = src.trim(mark.end, limit).1;
            self.close_mark(m, end, end);
        }
        // Nothing below an open `<ref>` changed since it opened, so scanning can
        // restart right after the tag.
        let open_ref = self.open.iter().enumerate().find_map(|(k, o)| match o {
            Open::Ref { mark } => Some((k, *mark)),
            Open::Brace { .. } => None,
        });
        if let Some((k, m)) = open_ref {
            let mark = self.marks.list[m];
            report(unclosed(
                Span::new(mark.start, mark.end),
                "<ref> has no closing tag".into(),
            ));
            self.unclosed.push("ref");
            self.open.truncate(k);
            self.marks.list.truncate(m + 1);
            self.held.retain(|&p| p < mark.start);
            self.pos = mark.end;
            return;
        }
        while let Some(Open::Brace { start, .. }) = self.open.last() {
            let start = *start;
            report(unclosed(
                Span::new(start, start + 2),
                "{{ has no matching }}".into(),
            ));
            self.abandon_top();
        }
        let mut start = self.line_start;
        let mut covered = start;
        let mut next = self.marks.list.partition_point(|m| m.start < start);
        for nl in std::mem::take(&mut self.held) {
            while next < self.marks.list.len() && self.marks.list[next].start < nl {
                let m = &self.marks.list[next];
                if m.is_opaque() {
                    covered = covered.max(m.end);
                }
                next += 1;
            }
            if nl >= covered {
                self.push_line(src, start, nl);
                start = nl + 1;
            }
        }
        if start < limit {
            self.push_line(src, start, limit);
        }
        self.line_start = limit;
    }
}

fn unclosed(span: Span, message: String) -> Diagnostic {
    Diagnostic::new(Severity::Warning, message)
        .with_span(span)
        .with_code("mediawiki::unclosed")
}

/// Find the closer of a comment or extension tag in `[a, b)`, returning where
/// the content and the closer end.
fn find_closer(src: Src<'_>, kind: MarkKind, mut a: usize, b: usize) -> Option<(usize, usize)> {
    let MarkKind::Extension(name) = kind else {
        while let Some(p) = src.find(b'-', a, b) {
            if p + 3 <= b && src.starts_with(p, b"-->") {
                return Some((p, p + 3));
            }
            a = p + 1;
        }
        return None;
    };
    while let Some(p) = src.find(b'<', a, b) {
        let n = p + 2;
        let e = n + name.len();
        if src.at(p + 1) == b'/' && e < b && src.bytes(n, e).eq_ignore_ascii_case(name.as_bytes()) {
            let mut j = e;
            while j < b && is_space(src.at(j)) {
                j += 1;
            }
            if j < b && src.at(j) == b'>' {
                return Some((p, j + 1));
            }
        }
        a = p + 1;
    }
    None
}
