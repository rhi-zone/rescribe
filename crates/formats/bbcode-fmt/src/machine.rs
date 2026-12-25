//! The parser: a state machine over a [`Window`] of the input that reports
//! nodes to a [`Sink`].
//!
//! `parse()`, `events()` and the chunked parsers run the same [`Machine`] with
//! different sinks. Its state is the stack of open block tags, the list of
//! active formatting tags, and pending whitespace or text.
//!
//! Formatting tags are not nested inside block tags the way blocks are:
//! phpBB lets `[b]` run across paragraphs, quotes and list items, in and out.
//! They are kept in a list, and opened again in every paragraph they reach.

use std::borrow::Cow;

use crate::ast::{Span, Tag};
use crate::syntax::*;

/// Total argument bytes of formatting carried into the next paragraph. The
/// arguments are repeated in every paragraph, so without a limit the output
/// would be quadratic in the input.
const MAX_CARRIED_ARGS: usize = 1024;

/// How many formatting tags are carried into the next paragraph, for the same
/// reason.
const MAX_CARRIED: usize = 20;

/// Line ends that may separate two blocks. More are reported as blank lines.
const SEPARATOR: usize = 2;

/// A node with children.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Node {
    Paragraph,
    Block(BlockKind),
    Format(FormatKind),
}

pub(crate) trait Sink<'s> {
    /// `detail` is the level of a heading, or 1 for a header cell.
    fn open(&mut self, node: Node, detail: u8, tag: Tag, start: usize);
    /// `node` is the innermost open node.
    fn close(&mut self, node: Node, end: usize);
    fn text(&mut self, text: Cow<'s, str>, span: Span);
    fn line_break(&mut self, span: Span);
    fn blank_lines(&mut self, count: usize, span: Span);
    fn rule(&mut self, tag: Tag, has_end_tag: bool, span: Span);
    fn verbatim(&mut self, kind: VerbatimKind, tag: Tag, content: Cow<'s, str>, span: Span);
    /// `content` is `None` for an image with its URL in the tag.
    fn uri(&mut self, kind: UriKind, tag: Tag, content: Option<Cow<'s, str>>, span: Span);
    fn problem(&mut self, _problem: &'static Problem, _span: Span) {}
}

#[derive(PartialEq, Eq)]
pub(crate) enum Step {
    Progress,
    /// The next construct isn't complete in the window.
    NeedMore,
    Done,
}

struct ActiveFormat {
    kind: FormatKind,
    tag: Tag,
    /// The start tag.
    span: Span,
    /// How many identical start tags this stands for.
    count: usize,
    /// A node has been produced for it.
    seen: bool,
}

impl ActiveFormat {
    fn argument_len(&self) -> usize {
        let attributes = self.tag.attributes.iter();
        let attributes =
            attributes.map(|a| a.name.len() + a.value.as_ref().map_or(0, |v| v.text.len()));
        self.tag.value().map_or(0, str::len) + attributes.sum::<usize>()
    }
}

struct OpenBlock {
    kind: BlockKind,
    /// The start tag.
    span: Span,
}

/// Whitespace that is content only if other content follows it.
struct Space {
    span: Span,
    is_line_end: bool,
}

/// Line ends since the last block or paragraph.
#[derive(Default)]
struct Gap {
    count: usize,
    span: Span,
}

impl Gap {
    fn add(&mut self, count: usize, span: Span) {
        if self.count == 0 {
            self.span = span;
        }
        self.count += count;
        self.span.end = span.end;
    }
}

pub(crate) struct Machine {
    pos: usize,
    blocks: Vec<OpenBlock>,
    /// Ordered by start tag.
    formats: Vec<ActiveFormat>,
    /// `formats[..live]` are open nodes in the current paragraph or heading.
    live: usize,
    /// `formats[..merged]` hold no duplicates that could be merged.
    merged: usize,
    in_paragraph: bool,
    /// The current paragraph or heading has a child.
    has_content: bool,
    /// Nothing but whitespace and tags since the line or the block began.
    line_start: bool,
    /// Whitespace since the last content. Directly after content, it is one
    /// line end and then spaces only, except in a heading.
    pending: Vec<Space>,
    gap: Gap,
    text: Option<Span>,
    /// End of the last markup or text consumed.
    last_end: usize,
    /// Nodes opened from here on can't start before this.
    floor: usize,
    contents: ContentScanner,
    /// Position of an incomplete tag, and how far the window went then.
    wait: Option<(usize, usize)>,
    /// Position of an unclosed verbatim tag, and where to go on searching.
    verbatim_search: Option<(usize, usize)>,
    done: bool,
}

impl Machine {
    pub fn new() -> Self {
        Machine {
            pos: 0,
            blocks: Vec::new(),
            formats: Vec::new(),
            live: 0,
            merged: 0,
            in_paragraph: false,
            has_content: false,
            line_start: true,
            pending: Vec::new(),
            gap: Gap::default(),
            text: None,
            last_end: 0,
            floor: 0,
            contents: ContentScanner::default(),
            wait: None,
            verbatim_search: None,
            done: false,
        }
    }

    /// Input before this offset is no longer needed.
    pub fn keep_from(&self) -> usize {
        let text = self.text.map_or(self.pos, |text| text.start);
        self.pending
            .first()
            .map_or(text, |space| text.min(space.span.start))
    }

    /// Consume one token.
    pub fn step<'s>(&mut self, win: &Window<'s>, sink: &mut impl Sink<'s>) -> Step {
        let Some(byte) = win.get(self.pos) else {
            if !win.eof {
                return Step::NeedMore;
            }
            if !self.done {
                self.finish(win, sink);
                self.done = true;
            }
            return Step::Done;
        };
        match byte {
            b' ' | b'\t' if self.line_start => {
                let end = self.pos + 1;
                match self.pending.last_mut() {
                    Some(space) if !space.is_line_end && space.span.end == self.pos => {
                        space.span.end = end;
                    }
                    _ => self.pending.push(Space {
                        span: Span::new(self.pos, end),
                        is_line_end: false,
                    }),
                }
                self.pos = end;
                Step::Progress
            }
            b'\n' | b'\r' => self.line_end(win, byte, sink),
            b'[' => self.tag(win, sink),
            _ => {
                let rest = win.slice(self.pos, win.end());
                let len = rest
                    .iter()
                    .position(|b| matches!(b, b'[' | b'\n' | b'\r'))
                    .unwrap_or(rest.len());
                self.literal(win, self.pos + len, sink);
                Step::Progress
            }
        }
    }

    // ── Tokens ────────────────────────────────────────────────────────────

    /// Take the input up to `end` as text.
    fn literal<'s>(&mut self, win: &Window<'s>, end: usize, sink: &mut impl Sink<'s>) {
        match &mut self.text {
            Some(text) if text.end == self.pos => text.end = end,
            _ => {
                self.flush_text(win, sink);
                let indent = self
                    .pending
                    .pop_if(|space| !space.is_line_end && space.span.end == self.pos);
                let start = indent.map_or(self.pos, |space| space.span.start);
                self.begin_content(win, start, sink);
                self.text = Some(Span::new(start, end));
            }
        }
        self.last_end = end;
        self.pos = end;
    }

    fn flush_text<'s>(&mut self, win: &Window<'s>, sink: &mut impl Sink<'s>) {
        if let Some(span) = self.text.take() {
            sink.text(win.text(span.start, span.end), span);
        }
    }

    fn line_end<'s>(&mut self, win: &Window<'s>, byte: u8, sink: &mut impl Sink<'s>) -> Step {
        let mut end = self.pos + 1;
        if byte == b'\r' {
            match win.get(end) {
                None if !win.eof => return Step::NeedMore,
                Some(b'\n') => end += 1,
                _ => {}
            }
        }
        self.flush_text(win, sink);
        let span = Span::new(self.pos, end);
        let after_line_end = self.pending.last().map(|space| space.is_line_end);
        let in_heading = self.top() == Some(BlockKind::Heading);
        let is_content = match after_line_end {
            _ if in_heading => self.has_content || after_line_end.is_some(),
            Some(true) => {
                // A blank line. After content it ends the paragraph, and the
                // line end before it goes into the gap.
                self.end_paragraph(sink);
                false
            }
            Some(false) => {
                if self.has_content {
                    self.begin_content(win, self.pos, sink);
                }
                true
            }
            None => self.has_content,
        };
        if is_content {
            self.pending.push(Space {
                span,
                is_line_end: true,
            });
        } else {
            self.gap.add(1, span);
        }
        self.line_start = true;
        self.pos = end;
        Step::Progress
    }

    fn tag<'s>(&mut self, win: &Window<'s>, sink: &mut impl Sink<'s>) -> Step {
        let start = self.pos;
        // Whatever completes a tag has one of these in it.
        let completes = |b: &u8| matches!(b, b'[' | b']' | b'"' | b'\'' | b'\n' | b'\r');
        if let Some((at, seen)) = self.wait
            && at == start
            && !win.eof
            && win.end() < start + MAX_TAG_LEN
            && !win.slice(seen, win.end()).iter().any(completes)
        {
            return self.wait(win);
        }
        match scan_name(win, start) {
            Name::Incomplete => return self.wait(win),
            Name::Text(problem) => {
                if let Some(problem) = problem {
                    sink.problem(problem, Span::new(start, start + 1));
                }
                self.literal(win, start + 1, sink);
            }
            Name::Close { kind, end } => {
                let known = match kind {
                    TagKind::Format(kind) => self.close_format(win, kind, end, sink),
                    TagKind::Block(kind) => self.close_block(win, kind, end, sink),
                    _ => false,
                };
                if known {
                    self.pos = end;
                } else {
                    sink.problem(&STRAY_END_TAG, Span::new(start, end));
                    self.literal(win, end, sink);
                }
            }
            Name::Open(known, name_end) => {
                if let Some(problem) = misplaced(known.kind, &self.context()) {
                    sink.problem(problem, Span::new(start, name_end));
                    self.literal(win, start + 1, sink);
                    return Step::Progress;
                }
                match scan_opener(win, known, name_end) {
                    Ok(opener) => return self.open_tag(win, opener, sink),
                    Err(Stop::Incomplete) => return self.wait(win),
                    Err(Stop::Malformed) => {
                        sink.problem(&MALFORMED_TAG, Span::new(start, name_end));
                        self.literal(win, start + 1, sink);
                    }
                }
            }
        }
        Step::Progress
    }

    fn wait(&mut self, win: &Window<'_>) -> Step {
        self.wait = Some((self.pos, win.end()));
        Step::NeedMore
    }

    fn open_tag<'s>(&mut self, win: &Window<'s>, opener: Opener, sink: &mut impl Sink<'s>) -> Step {
        let start = self.pos;
        let Opener {
            kind,
            detail,
            tag,
            self_closing,
            mut end,
        } = opener;
        match kind {
            TagKind::Format(kind) => {
                self.flush_text(win, sink);
                self.formats.push(ActiveFormat {
                    kind,
                    tag,
                    span: Span::new(start, end),
                    count: 1,
                    seen: false,
                });
                self.last_end = end;
                self.pos = end;
                if self_closing {
                    self.close_format(win, kind, end, sink);
                }
            }
            TagKind::Block(kind) => {
                self.flush_text(win, sink);
                self.open_block(kind, detail, tag, end, sink);
                self.pos = end;
                if self_closing {
                    self.close_blocks(self.blocks.len() - 1, end, true, sink);
                }
            }
            TagKind::HorizontalRule => {
                // vBulletin writes `[hr][/hr]`.
                let mut has_end_tag = false;
                if !self_closing {
                    match win.has_closer(end, "hr") {
                        None => return self.wait(win),
                        Some(found) => has_end_tag = found,
                    }
                }
                if has_end_tag {
                    end += "[/hr]".len();
                }
                self.flush_text(win, sink);
                self.before_leaf(sink);
                sink.rule(tag, has_end_tag, Span::new(start, end));
                self.after_leaf(end);
            }
            TagKind::Verbatim(kind, name) => {
                return self.verbatim(win, kind, name, tag, (end, self_closing), sink);
            }
            TagKind::Uri(kind) => {
                let mut content = None;
                if kind == UriKind::Image && tag.image_source().is_some() {
                    if !self_closing {
                        match win.has_closer(end, "img") {
                            None => return self.wait(win),
                            Some(true) => end += "[/img]".len(),
                            Some(false) => {}
                        }
                    }
                } else {
                    match self.contents.scan(win, end, kind.name()) {
                        Content::Incomplete => return self.wait(win),
                        Content::Missing => {
                            sink.problem(&BAD_CONTENT, Span::new(start, end));
                            self.literal(win, start + 1, sink);
                            return Step::Progress;
                        }
                        Content::Found {
                            start: from,
                            stop,
                            end: close,
                        } => {
                            content = Some(win.text(from, stop));
                            end = close;
                        }
                    }
                }
                self.flush_text(win, sink);
                self.begin_content(win, start, sink);
                sink.uri(kind, tag, content, Span::new(start, end));
                self.last_end = end;
                self.pos = end;
            }
        }
        Step::Progress
    }

    /// `[code]` and its kin: everything up to the end tag, or up to the end
    /// of the input, is content.
    fn verbatim<'s>(
        &mut self,
        win: &Window<'s>,
        kind: VerbatimKind,
        name: &'static str,
        mut tag: Tag,
        (from, self_closing): (usize, bool),
        sink: &mut impl Sink<'s>,
    ) -> Step {
        let start = self.pos;
        let search_from = match self.verbatim_search {
            Some((at, resume)) if at == start => resume,
            _ => from,
        };
        let (stop, end) = if self_closing {
            (from, from)
        } else if let Some(at) = find_closer(win, search_from, name) {
            (at, at + name.len() + 3)
        } else if win.eof {
            sink.problem(&UNCLOSED, Span::new(start, from));
            (win.end(), win.end())
        } else {
            let resume = win.end().saturating_sub(name.len() + 2).max(from);
            self.verbatim_search = Some((start, resume));
            return self.wait(win);
        };
        self.flush_text(win, sink);
        let is_block = matches!(kind, VerbatimKind::Code | VerbatimKind::Pre);
        let span = Span::new(start, end);
        if is_block && self.top() != Some(BlockKind::Heading) {
            let (from, stop) = strip_line_ends(win, from, stop);
            self.before_leaf(sink);
            sink.verbatim(kind, tag, win.text(from, stop), span);
            self.after_leaf(end);
        } else {
            let kind = if is_block {
                tag.alias = Some(Cow::Borrowed(name));
                VerbatimKind::InlineCode
            } else {
                kind
            };
            self.begin_content(win, start, sink);
            sink.verbatim(kind, tag, win.text(from, stop), span);
            self.last_end = end;
            self.pos = end;
        }
        Step::Progress
    }

    fn finish<'s>(&mut self, win: &Window<'s>, sink: &mut impl Sink<'s>) {
        self.flush_text(win, sink);
        self.close_blocks(0, self.last_end, false, sink);
        let is_empty = |f: &ActiveFormat, floor| !f.seen && f.span.start >= floor;
        if self.formats.iter().any(|f| is_empty(f, self.floor)) {
            self.begin_content(win, self.last_end, sink);
        }
        for f in &self.formats {
            if !f.seen {
                sink.problem(&FORMAT_WITHOUT_TEXT, f.span);
            }
            sink.problem(&UNCLOSED, f.span);
        }
        self.end_paragraph(sink);
        self.report_gap(sink);
    }

    // ── Context ───────────────────────────────────────────────────────────

    fn top(&self) -> Option<BlockKind> {
        self.blocks.last().map(|block| block.kind)
    }

    fn context(&self) -> Context {
        let blocks = self.blocks.iter().filter(|b| b.kind.counts_toward_depth());
        Context {
            top: self.top(),
            depth: blocks.count() + self.formats.len(),
            in_link: self.formats.iter().any(|f| f.kind.is_link()),
        }
    }

    // ── Paragraphs and formatting ─────────────────────────────────────────

    /// Prepare for inline content at `at`: open a paragraph if needed, report
    /// pending whitespace, open pending formatting.
    fn begin_content<'s>(&mut self, win: &Window<'s>, at: usize, sink: &mut impl Sink<'s>) {
        if self.top() == Some(BlockKind::Heading) {
            self.report_gap(sink);
        } else if !self.in_paragraph {
            let first_tag = self.formats[self.live..]
                .iter()
                .find(|f| !f.seen && f.span.start >= self.floor)
                .map_or(at, |f| f.span.start);
            let first_space = self.pending.first().map_or(at, |space| space.span.start);
            let start = first_tag.min(first_space);
            self.open_implied(start, sink);
            self.report_gap(sink);
            sink.open(Node::Paragraph, 0, Tag::default(), start);
            self.in_paragraph = true;
        }
        for space in std::mem::take(&mut self.pending) {
            let span = space.span;
            let before = self.formats[self.live..]
                .iter()
                .take_while(|f| f.span.start < span.start)
                .count();
            self.open_formats(self.live + before, span.start, sink);
            self.report_space(win, &space, sink);
        }
        self.open_formats(self.formats.len(), at, sink);
        self.has_content = true;
        self.line_start = false;
    }

    /// Report whitespace that turned out to be content.
    fn report_space<'s>(&mut self, win: &Window<'s>, space: &Space, sink: &mut impl Sink<'s>) {
        let span = space.span;
        if space.is_line_end {
            sink.line_break(span);
        } else {
            sink.text(win.text(span.start, span.end), span);
        }
        self.last_end = span.end;
        self.floor = span.end;
    }

    /// Open nodes for `formats[live..upto]`. A node starts at its start tag
    /// where possible, and otherwise at the next node's start or at `at`.
    fn open_formats<'s>(&mut self, upto: usize, at: usize, sink: &mut impl Sink<'s>) {
        let mut next = self.live;
        for i in self.live..upto {
            next = next.max(i);
            while next < upto
                && (self.formats[next].seen || self.formats[next].span.start < self.floor)
            {
                next += 1;
            }
            let start = if next < upto {
                self.formats[next].span.start
            } else {
                at
            };
            let f = &self.formats[i];
            sink.open(Node::Format(f.kind), 0, f.tag.clone(), start);
        }
        for f in &mut self.formats[self.live..upto] {
            f.seen = true;
        }
        self.live = self.live.max(upto);
    }

    fn close_format<'s>(
        &mut self,
        win: &Window<'s>,
        kind: FormatKind,
        end: usize,
        sink: &mut impl Sink<'s>,
    ) -> bool {
        let Some(i) = self.formats.iter().rposition(|f| f.kind == kind) else {
            return false;
        };
        self.flush_text(win, sink);
        let is_empty = !self.formats[i].seen && self.formats[i].span.start >= self.floor;
        if is_empty || self.pending.iter().any(|space| !space.is_line_end) {
            self.begin_content(win, self.pos, sink);
        } else if !self.formats[i].seen {
            sink.problem(&FORMAT_WITHOUT_TEXT, self.formats[i].span);
        }
        if i + 1 < self.formats.len() && self.formats[i].count == 1 {
            sink.problem(&MISNESTED, Span::new(self.pos, end));
        }
        if i < self.live {
            for space in std::mem::take(&mut self.pending) {
                self.report_space(win, &space, sink);
            }
            for f in self.formats[i + 1..self.live].iter().rev() {
                sink.close(Node::Format(f.kind), self.last_end);
            }
            sink.close(Node::Format(kind), end);
            self.live = i;
            self.floor = end;
        }
        self.formats[i].count -= 1;
        if self.formats[i].count == 0 {
            self.formats.remove(i);
            if i < self.merged {
                self.merged -= 1;
            }
        }
        self.last_end = end;
        true
    }

    /// End the paragraph, or the content of a heading.
    fn end_paragraph<'s>(&mut self, sink: &mut impl Sink<'s>) {
        for f in self.formats[..self.live].iter().rev() {
            sink.close(Node::Format(f.kind), self.last_end);
        }
        self.live = 0;
        if self.in_paragraph {
            sink.close(Node::Paragraph, self.last_end);
            self.in_paragraph = false;
        }
        if self.has_content {
            self.floor = self.last_end;
            self.limit_carried_formats(sink);
        }
        for space in std::mem::take(&mut self.pending) {
            if space.is_line_end {
                self.gap.add(1, space.span);
            } else {
                sink.problem(&SPACE_DROPPED, space.span);
            }
        }
        self.has_content = false;
        self.line_start = true;
    }

    /// Report the blank lines before the next node, if there are more than
    /// the usual one.
    fn report_gap<'s>(&mut self, sink: &mut impl Sink<'s>) {
        let gap = std::mem::take(&mut self.gap);
        if gap.count > SEPARATOR {
            if self.top().is_none_or(BlockKind::holds_blocks) {
                sink.blank_lines(gap.count - SEPARATOR, gap.span);
            } else {
                sink.problem(&BLANK_LINES_DROPPED, gap.span);
            }
        }
    }

    /// Bound the work of opening the active formats again: fold identical
    /// ones into one, and drop those that are too many or too long.
    fn limit_carried_formats<'s>(&mut self, sink: &mut impl Sink<'s>) {
        while self.merged < self.formats.len() && self.formats[self.merged].seen {
            let f = &self.formats[self.merged];
            // With another value in between, as in red, blue, red, the
            // outer tag doesn't apply to the content.
            let outer = self.formats[..self.merged]
                .iter()
                .rposition(|outer| outer.kind == f.kind)
                .filter(|outer| self.formats[*outer].tag == f.tag);
            if let Some(outer) = outer {
                let duplicate = self.formats.remove(self.merged);
                self.formats[outer].count += duplicate.count;
            } else {
                self.merged += 1;
            }
        }
        let mut carried = 0;
        let mut i = 0;
        while i < self.merged {
            let len = self.formats[i].argument_len();
            if carried + len > MAX_CARRIED_ARGS || i == MAX_CARRIED {
                let dropped = self.formats.remove(i);
                self.merged -= 1;
                sink.problem(&FORMAT_NOT_CARRIED, dropped.span);
            } else {
                carried += len;
                i += 1;
            }
        }
    }

    // ── Blocks ────────────────────────────────────────────────────────────

    /// Open the list item, or table row and cell, that content at `at` needs.
    fn open_implied<'s>(&mut self, at: usize, sink: &mut impl Sink<'s>) {
        loop {
            let kind = match self.top() {
                Some(BlockKind::List) => BlockKind::Item,
                Some(BlockKind::Table) => BlockKind::Row,
                Some(BlockKind::Row) => BlockKind::Cell,
                _ => return,
            };
            self.imply(kind, Span::new(at, at + 1), sink);
        }
    }

    fn imply<'s>(&mut self, kind: BlockKind, span: Span, sink: &mut impl Sink<'s>) {
        sink.problem(&IMPLIED_PARENT, span);
        sink.open(Node::Block(kind), 0, Tag::default(), span.start);
        self.blocks.push(OpenBlock { kind, span });
    }

    fn open_block<'s>(
        &mut self,
        kind: BlockKind,
        detail: u8,
        tag: Tag,
        end: usize,
        sink: &mut impl Sink<'s>,
    ) {
        let span = Span::new(self.pos, end);
        self.end_paragraph(sink);
        match kind {
            BlockKind::Item => {
                if self.top() == Some(BlockKind::Item) {
                    self.close_blocks(self.blocks.len() - 1, self.last_end, false, sink);
                }
            }
            BlockKind::Row | BlockKind::Cell => {
                while let Some(top) = self.top()
                    && (top == BlockKind::Cell || (top == BlockKind::Row && kind == BlockKind::Row))
                {
                    self.close_blocks(self.blocks.len() - 1, self.last_end, false, sink);
                }
                if kind == BlockKind::Cell && self.top() == Some(BlockKind::Table) {
                    self.imply(BlockKind::Row, span, sink);
                }
            }
            _ => self.open_implied(span.start, sink),
        }
        self.report_gap(sink);
        sink.open(Node::Block(kind), detail, tag, span.start);
        self.blocks.push(OpenBlock { kind, span });
        self.last_end = end;
        self.floor = end;
    }

    /// Prepare for a block without children at the current position.
    fn before_leaf<'s>(&mut self, sink: &mut impl Sink<'s>) {
        self.end_paragraph(sink);
        self.open_implied(self.pos, sink);
        self.report_gap(sink);
    }

    fn after_leaf(&mut self, end: usize) {
        self.last_end = end;
        self.floor = end;
        self.pos = end;
    }

    fn close_block<'s>(
        &mut self,
        win: &Window<'s>,
        kind: BlockKind,
        end: usize,
        sink: &mut impl Sink<'s>,
    ) -> bool {
        let find = |blocks: &[OpenBlock]| blocks.iter().rposition(|open| open.kind == kind);
        let mut target = find(&self.blocks);
        // As text, the end tag would imply the very parent it closes.
        if target.is_none()
            && matches!(
                (self.top(), kind),
                (Some(BlockKind::List), BlockKind::Item)
                    | (Some(BlockKind::Table), BlockKind::Row | BlockKind::Cell)
                    | (Some(BlockKind::Row), BlockKind::Cell)
            )
        {
            self.open_implied(self.pos, sink);
            target = find(&self.blocks);
        }
        let Some(target) = target else {
            return false;
        };
        self.flush_text(win, sink);
        self.close_blocks(target, end, true, sink);
        true
    }

    /// Close block tags until `target` are left. The last one ends at `end`,
    /// where its end tag is if `has_end_tag`; the others are unclosed.
    fn close_blocks<'s>(
        &mut self,
        target: usize,
        end: usize,
        has_end_tag: bool,
        sink: &mut impl Sink<'s>,
    ) {
        while self.blocks.len() > target {
            self.end_paragraph(sink);
            self.report_gap(sink);
            let Some(block) = self.blocks.pop() else {
                return;
            };
            let is_last = self.blocks.len() == target;
            if block.kind.counts_toward_depth() && !(is_last && has_end_tag) {
                sink.problem(&UNCLOSED, block.span);
            }
            let at = if is_last { end } else { self.last_end };
            sink.close(Node::Block(block.kind), at);
            self.last_end = at;
            self.floor = at;
        }
    }
}

/// Remove the line end after the start tag and the one before the end tag.
fn strip_line_ends(win: &Window<'_>, start: usize, stop: usize) -> (usize, usize) {
    let content = win.slice(start, stop);
    let leading = match content {
        [b'\r', b'\n', ..] => 2,
        [b'\r' | b'\n', ..] => 1,
        _ => 0,
    };
    let trailing = match &content[leading..] {
        [.., b'\r', b'\n'] => 2,
        [.., b'\r' | b'\n'] => 1,
        _ => 0,
    };
    (start + leading, stop - trailing)
}

// ── Chunked input ─────────────────────────────────────────────────────────────

/// Runs a [`Machine`] over input that arrives in chunks, holding only the
/// part that isn't consumed yet.
#[cfg(feature = "reader-batch")]
pub(crate) struct Feeder {
    machine: Machine,
    buf: Vec<u8>,
    base: usize,
}

#[cfg(feature = "reader-batch")]
impl Feeder {
    pub fn new() -> Self {
        Feeder {
            machine: Machine::new(),
            buf: Vec::new(),
            base: 0,
        }
    }

    pub fn feed(&mut self, chunk: &[u8], sink: &mut impl for<'s> Sink<'s>) {
        self.buf.extend_from_slice(chunk);
        self.run(false, sink);
        let consumed = self.machine.keep_from() - self.base;
        self.buf.drain(..consumed);
        self.base += consumed;
    }

    /// Returns the length of the whole input.
    pub fn finish(mut self, sink: &mut impl for<'s> Sink<'s>) -> usize {
        self.run(true, sink);
        self.base + self.buf.len()
    }

    fn run(&mut self, eof: bool, sink: &mut impl for<'s> Sink<'s>) {
        let win = Window {
            bytes: &self.buf,
            base: self.base,
            eof,
        };
        while self.machine.step(&win, sink) == Step::Progress {}
    }
}
