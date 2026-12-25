//! The parser: a state machine that takes one input line at a time.
//!
//! [`Machine`] holds what outlives a line: the open blocks, the font, and
//! whether the next line continues the paragraph. [`Run`] parses one line and
//! reports constructs to a [`Sink`], which is where the three reader APIs
//! differ: for [`parse`] it makes AST nodes, for `events()` it queues the events
//! of a line, and for `StreamingParser` it calls the handler.

use std::borrow::Cow;
use std::ops::Range;

use crate::ast::*;
use crate::escape::{self, Kind, Unterminated};
use crate::sink::{Display, Sink, StyleKind, Title};
use crate::tree::TreeBuilder;

/// `.RS` nested deeper than this is kept as [`Block::Raw`], so that code
/// recursing over the tree has a bounded depth.
const MAX_INSETS: usize = 100;

/// A drawn line as wide as the text, the usual horizontal rule.
pub(crate) const RULE: &str = "\\l'\\n(.lu'";

/// Parse a man page. Never fails: problems are reported as [`Diagnostic`]s and
/// the text they concern is kept.
pub fn parse(input: &str) -> (ManDoc, Vec<Diagnostic>) {
    parse_bytes(input.as_bytes())
}

/// Like [`parse`]. Lines that aren't UTF-8 are read as Latin-1, troff's
/// traditional input encoding.
pub fn parse_bytes(input: &[u8]) -> (ManDoc, Vec<Diagnostic>) {
    let mut machine = Machine::default();
    let mut lines = LineScanner::default();
    let mut tree = TreeBuilder::default();
    while let Some(range) = lines.next_line(input, true) {
        machine.feed_line(&input[range.clone()], range.start, &mut tree);
    }
    machine.finish(&mut tree);
    (tree.into_doc(input.len()), machine.diagnostics)
}

// ── Lines ─────────────────────────────────────────────────────────────────────

/// Finds logical lines: input lines joined where a newline is escaped.
#[derive(Default)]
pub(crate) struct LineScanner {
    /// Start of the logical line.
    start: usize,
    /// Start of the last input line in it.
    physical: usize,
    /// Everything before this has been searched for a newline.
    searched: usize,
}

impl LineScanner {
    /// The next logical line, without its newline. If `buf` ends within it,
    /// returns `None` unless this is the end of the input.
    pub(crate) fn next_line(&mut self, buf: &[u8], end: bool) -> Option<Range<usize>> {
        while let Some(n) = buf[self.searched..].iter().position(|&b| b == b'\n') {
            let newline = self.searched + n;
            let escaped = escapes_newline(&buf[self.physical..newline]);
            self.physical = newline + 1;
            self.searched = newline + 1;
            if !escaped {
                let line = self.start..newline;
                self.start = newline + 1;
                return Some(line);
            }
        }
        self.searched = buf.len();
        if end && self.start < buf.len() {
            let line = self.start..buf.len();
            self.start = buf.len();
            self.physical = buf.len();
            return Some(line);
        }
        None
    }

    /// Start of the first line not returned yet. Everything before it can go.
    pub(crate) fn consumed(&self) -> usize {
        self.start
    }

    /// Adjust to `n` bytes having been removed from the start of the buffer.
    pub(crate) fn shift(&mut self, n: usize) {
        self.start -= n;
        self.physical -= n;
        self.searched -= n;
    }
}

/// Whether an input line ends in `\` or contains `\#`, outside a `\"` comment.
fn escapes_newline(line: &[u8]) -> bool {
    let mut i = 0;
    while let Some(n) = line[i..].iter().position(|&b| b == b'\\') {
        match line.get(i + n + 1) {
            None | Some(b'#') => return true,
            Some(b'\r') if i + n + 2 == line.len() => return true,
            Some(b'"') => return false,
            Some(_) => i += n + 2,
        }
    }
    false
}

/// A line as text.
pub(crate) enum Decoded<'a> {
    Utf8(&'a str),
    /// The text, and for each character that got longer, the offsets after it in
    /// the text and in the input.
    Latin1(String, Vec<(usize, usize)>),
}

impl<'a> Decoded<'a> {
    pub(crate) fn new(line: &'a [u8]) -> Self {
        if let Ok(text) = std::str::from_utf8(line) {
            return Decoded::Utf8(text);
        }
        let mut text = String::with_capacity(line.len() + line.len() / 8);
        let mut map = Vec::new();
        for (i, &byte) in line.iter().enumerate() {
            text.push(char::from(byte));
            if !byte.is_ascii() {
                map.push((text.len(), i + 1));
            }
        }
        Decoded::Latin1(text, map)
    }
}

// ── State ─────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Default, PartialEq)]
struct Font {
    bold: bool,
    italic: bool,
    code: bool,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Style {
    /// 1 above the baseline, -1 below.
    shift: i8,
    font: Font,
}

impl StyleKind {
    /// Outermost first.
    const ALL: [Self; 4] = [Self::Superscript, Self::Subscript, Self::Bold, Self::Italic];
}

impl Style {
    fn has(self, kind: StyleKind) -> bool {
        match kind {
            StyleKind::Superscript => self.shift > 0,
            StyleKind::Subscript => self.shift < 0,
            StyleKind::Bold => self.font.bold,
            StyleKind::Italic => self.font.italic,
        }
    }
}

fn font(name: &str) -> Option<Font> {
    let (bold, italic, code) = match name {
        "R" | "1" => (false, false, false),
        "I" | "2" => (false, true, false),
        "B" | "3" => (true, false, false),
        "BI" | "4" => (true, true, false),
        "C" | "CR" | "CW" => (false, false, true),
        "CB" => (true, false, true),
        "CI" => (false, true, true),
        "CBI" => (true, true, true),
        _ => return None,
    };
    Some(Font { bold, italic, code })
}

/// A tag of `.IP` that makes the paragraph a list item.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Marker {
    Bullet,
    Number {
        parenthesized: bool,
        delimiter: u8,
        number: u32,
    },
}

impl Marker {
    pub(crate) fn new(tag: &str) -> Option<Self> {
        if matches!(
            tag,
            "\\(bu" | "\\[bu]" | "\u{2022}" | "*" | "-" | "\\-" | "+"
        ) {
            return Some(Marker::Bullet);
        }
        let parenthesized = tag.starts_with('(');
        let rest = &tag[usize::from(parenthesized)..];
        let delimiter = *rest.as_bytes().last()?;
        if !(delimiter == b')' || delimiter == b'.' && !parenthesized) {
            return None;
        }
        let digits = &rest[..rest.len() - 1];
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(Marker::Number {
            parenthesized,
            delimiter,
            number: digits.parse().ok()?,
        })
    }

    /// Whether this marker continues a list whose last marker is `previous`.
    pub(crate) fn follows(self, previous: Marker) -> bool {
        match previous {
            Marker::Bullet => self == Marker::Bullet,
            Marker::Number {
                parenthesized,
                delimiter,
                number,
            } => number.checked_add(1).is_some_and(|number| {
                self == Marker::Number {
                    parenthesized,
                    delimiter,
                    number,
                }
            }),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum FrameKind {
    Inset,
    List(Marker),
    ListItem,
    Definitions,
    Definition { has_blocks: bool },
}

struct Frame {
    kind: FrameKind,
    start: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum LeafKind {
    Heading,
    Paragraph,
    Indented,
    Term,
    Synopsis,
    Display(Display),
}

/// The open block that has inline content.
struct Leaf {
    kind: LeafKind,
    start: usize,
    empty: bool,
    /// Its last line ended in `\c`.
    joined: bool,
}

/// Lines aren't filled, so that text goes into a display.
struct NoFill {
    kind: Display,
    /// Where the macro is that started it, until there's a block in it.
    start: Option<usize>,
}

/// Lines collected verbatim up to a terminator.
struct Verbatim {
    source: String,
    start: usize,
    until: Until,
}

enum Until {
    /// A call of this macro.
    Macro(String),
    /// Number of `\{` not closed yet.
    Braces(usize),
}

/// A `.B`, `.I`, `.SM` or `.SB` that applies to the next line of text.
struct Trap {
    name: InlineMacro,
    span: Span,
    /// Nothing has come between it and the current line.
    adjacent: bool,
}

#[derive(Default)]
pub(crate) struct Machine {
    frames: Vec<Frame>,
    /// `.RS` calls beyond `MAX_INSETS`.
    excess_insets: usize,
    leaf: Option<Leaf>,
    style: Style,
    previous_font: Font,
    /// Styles that events have been sent for, and where they start. The rest of
    /// `style` is sent when there's something to apply it to.
    open: Vec<(StyleKind, usize)>,
    /// Where the escape that set the unsent part of `style` starts.
    style_start: Option<usize>,
    link: Option<usize>,
    /// The next line starts without a break: it's the first, or follows `.br` or `\c`.
    fresh: bool,
    /// Each at most once.
    traps: Vec<Trap>,
    no_fill: Option<NoFill>,
    /// The font to go back to at `.EE`.
    font_outside_example: Font,
    verbatim: Option<Verbatim>,
    has_header: bool,
    /// End of the last line that belongs to the open blocks.
    end: usize,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

impl Machine {
    /// Parse a logical line that starts at `offset` in the input, for a sink
    /// that doesn't keep what it borrows.
    pub(crate) fn feed_line(
        &mut self,
        line: &[u8],
        offset: usize,
        sink: &mut impl for<'l> Sink<'l>,
    ) {
        match Decoded::new(line) {
            Decoded::Utf8(text) => self.line(text, offset, &[], sink),
            Decoded::Latin1(text, map) => self.line(&text, offset, &map, sink),
        }
    }

    /// `map` is that of [`Decoded::Latin1`].
    pub(crate) fn line<'a>(
        &mut self,
        text: &'a str,
        offset: usize,
        map: &[(usize, usize)],
        sink: &mut impl Sink<'a>,
    ) {
        let text = text.trim_end_matches('\r');
        let mut run = Run::new(self, sink, text, offset, map);
        if !map.is_empty() {
            run.diagnose(
                0,
                text.len(),
                Severity::Info,
                "man:encoding",
                "not UTF-8, read as Latin-1",
            );
        }
        run.line();
    }

    pub(crate) fn finish<'a>(&mut self, sink: &mut impl Sink<'a>) {
        let offset = self.end;
        let mut run = Run::new(self, sink, "", offset, &[]);
        run.release_traps();
        if let Some(verbatim) = run.m.verbatim.take() {
            run.m.diagnostics.push(
                Diagnostic::new(Severity::Warning, "missing end of verbatim lines")
                    .with_span(Span::new(verbatim.start, offset))
                    .with_code("man:unterminated"),
            );
            run.raw(verbatim.source.into(), Span::new(verbatim.start, offset));
        }
        run.leave_no_fill();
        run.close_all();
    }
}

// ── One line ──────────────────────────────────────────────────────────────────

/// Text not sent yet, because more may follow that belongs to it.
struct Pending<'a> {
    text: Cow<'a, str>,
    code: bool,
    /// Offsets in the line. `text` is exactly that range if `verbatim`.
    from: usize,
    to: usize,
    verbatim: bool,
    /// Offset in the input, including the escape that selected the font.
    start: usize,
}

/// The offsets of a macro argument in the line, without the quotes.
#[derive(Clone, Copy)]
struct Arg {
    from: usize,
    to: usize,
    quoted: bool,
}

struct Run<'m, 'a, S> {
    m: &'m mut Machine,
    sink: &'m mut S,
    text: &'a str,
    offset: usize,
    map: &'m [(usize, usize)],
    pending: Option<Pending<'a>>,
    /// The line has to be separated from the one before.
    break_due: bool,
    has_content: bool,
    in_arg: bool,
    /// The line ends in `\c`.
    joined: bool,
    /// Offset in the input of the line, or of the font macros that apply to it.
    start: usize,
}

impl<'m, 'a, S: Sink<'a>> Run<'m, 'a, S> {
    fn new(
        m: &'m mut Machine,
        sink: &'m mut S,
        text: &'a str,
        offset: usize,
        map: &'m [(usize, usize)],
    ) -> Self {
        Run {
            m,
            sink,
            text,
            offset,
            map,
            pending: None,
            break_due: false,
            has_content: false,
            in_arg: false,
            joined: false,
            start: offset,
        }
    }

    fn line(&mut self) {
        if self.m.verbatim.is_some() {
            return self.verbatim_line();
        }
        if self.text.starts_with(['.', '\'']) {
            return self.control_line();
        }
        let blank = self.text.bytes().all(|b| matches!(b, b' ' | b'\t'));
        if blank && !(self.in_display() && !self.text.is_empty()) {
            self.blank_line();
        } else if let Some(comment) = self.text.strip_prefix("\\\"") {
            self.comment(comment, 0);
            self.touch();
        } else {
            self.text_line();
        }
    }

    // ── Primitives ────────────────────────────────────────────────────────────

    /// The offset in the input of an offset in the line.
    fn at(&self, local: usize) -> usize {
        let n = self.map.partition_point(|&(text, _)| text <= local);
        self.offset
            + match n.checked_sub(1) {
                Some(n) => self.map[n].1 + local - self.map[n].0,
                None => local,
            }
    }

    fn span(&self, from: usize, to: usize) -> Span {
        Span::new(self.at(from), self.at(to))
    }

    fn line_span(&self) -> Span {
        self.span(0, self.text.len())
    }

    fn diagnose(
        &mut self,
        from: usize,
        to: usize,
        severity: Severity,
        code: &'static str,
        message: impl Into<String>,
    ) {
        let span = self.span(from, to);
        self.m.diagnostics.push(
            Diagnostic::new(severity, message)
                .with_span(span)
                .with_code(code),
        );
    }

    fn warn(&mut self, code: &'static str, message: impl Into<String>) {
        self.diagnose(0, self.text.len(), Severity::Warning, code, message);
    }

    /// Make this line part of the open blocks.
    fn touch(&mut self) {
        self.m.end = self.at(self.text.len());
    }

    fn leaf_kind(&self) -> Option<LeafKind> {
        self.m.leaf.as_ref().map(|leaf| leaf.kind)
    }

    /// Whether text goes into a display, including one that isn't open yet.
    fn in_display(&self) -> bool {
        self.m.no_fill.is_some()
            && self.m.leaf.as_ref().is_none_or(|leaf| match leaf.kind {
                LeafKind::Display(_) => true,
                LeafKind::Paragraph | LeafKind::Indented => leaf.empty,
                _ => false,
            })
    }

    /// Whether there's a heading or tag open that has no text yet. Only text and
    /// certain macros end that.
    fn is_waiting(&self) -> bool {
        self.m.link.is_none()
            && self.m.leaf.as_ref().is_some_and(|leaf| {
                matches!(leaf.kind, LeafKind::Heading | LeafKind::Term) && !leaf.joined
            })
    }

    // ── Blocks ────────────────────────────────────────────────────────────────

    fn begin_block(&mut self) {
        if let Some(Frame {
            kind: FrameKind::Definition { has_blocks },
            ..
        }) = self.m.frames.last_mut()
        {
            *has_blocks = true;
        }
        self.pass_no_fill_start();
    }

    fn pass_no_fill_start(&mut self) {
        if let Some(no_fill) = &mut self.m.no_fill {
            no_fill.start = None;
        }
    }

    /// The caller reports the start to the sink.
    fn open_leaf(&mut self, kind: LeafKind, start: usize) {
        if kind == LeafKind::Term {
            self.pass_no_fill_start();
        } else {
            self.begin_block();
        }
        self.m.leaf = Some(Leaf {
            kind,
            start,
            empty: true,
            joined: false,
        });
        self.m.fresh = true;
        self.break_due = false;
    }

    fn close_leaf(&mut self) {
        let Some(leaf) = self.m.leaf.take() else {
            return;
        };
        let end = self.m.end;
        self.close_link(end);
        self.close_styles(end);
        self.m.style.shift = 0;
        self.m.style_start = None;
        let span = Span::new(leaf.start, end);
        match leaf.kind {
            LeafKind::Heading => self.sink.end_heading(span),
            LeafKind::Paragraph => self.sink.end_paragraph(span),
            LeafKind::Indented => self.sink.end_indented(span),
            LeafKind::Term => self.sink.end_term(span),
            LeafKind::Synopsis => self.sink.end_synopsis(span),
            LeafKind::Display(kind) => self.sink.end_display(kind, span),
        }
    }

    /// Open the display that the line belongs in, if there is one.
    fn open_display(&mut self) {
        if !self.in_display() || matches!(self.leaf_kind(), Some(LeafKind::Display(_))) {
            return;
        }
        self.close_leaf();
        let line = self.start;
        if let Some(no_fill) = &mut self.m.no_fill {
            let kind = no_fill.kind;
            let start = no_fill.start.take().unwrap_or(line);
            self.open_leaf(LeafKind::Display(kind), start);
            self.sink.start_display(kind);
        }
    }

    /// Lines are filled again.
    fn leave_no_fill(&mut self) {
        if self.m.no_fill.as_ref().is_some_and(|n| n.start.is_some()) {
            // It's empty.
            self.open_display();
        }
        if matches!(self.leaf_kind(), Some(LeafKind::Display(_))) {
            self.close_leaf();
        }
        self.m.no_fill = None;
    }

    /// The caller reports the start to the sink.
    fn push_frame(&mut self, kind: FrameKind) {
        if matches!(
            kind,
            FrameKind::Inset | FrameKind::List(_) | FrameKind::Definitions
        ) {
            self.begin_block();
        } else {
            self.pass_no_fill_start();
        }
        let start = self.at(0);
        self.m.frames.push(Frame { kind, start });
    }

    fn pop_frame(&mut self) {
        let Some(frame) = self.m.frames.pop() else {
            return;
        };
        let span = Span::new(frame.start, self.m.end);
        match frame.kind {
            FrameKind::Inset => self.sink.end_inset(span),
            FrameKind::List(_) => self.sink.end_list(span),
            FrameKind::ListItem => self.sink.end_list_item(span),
            FrameKind::Definitions => self.sink.end_definitions(span),
            FrameKind::Definition { .. } => self.sink.end_definition(span),
        }
    }

    fn top_frame(&self) -> Option<FrameKind> {
        self.m.frames.last().map(|frame| frame.kind)
    }

    /// Close the list items and lists of the current inset.
    fn close_lists(&mut self) {
        while self.top_frame().is_some_and(|k| k != FrameKind::Inset) {
            self.pop_frame();
        }
    }

    fn close_all(&mut self) {
        self.close_leaf();
        while !self.m.frames.is_empty() {
            self.pop_frame();
        }
        self.m.excess_insets = 0;
    }

    /// The font a macro leaves behind.
    fn reset_font(&mut self) {
        self.m.style = Style::default();
        self.m.previous_font = Font::default();
        self.m.style_start = None;
    }

    // ── Inline content ────────────────────────────────────────────────────────

    /// Open a paragraph if there's nothing to put content in, and separate the
    /// line from the one before.
    fn begin_content(&mut self) {
        self.has_content = true;
        self.open_display();
        if self.m.leaf.is_none() {
            self.open_leaf(LeafKind::Paragraph, self.start);
            self.sink.start_paragraph(ParagraphForm::Implicit, None);
        }
        if let Some(leaf) = &mut self.m.leaf {
            leaf.empty = false;
        }
        if std::mem::take(&mut self.break_due) {
            let span = Span::new(self.start.saturating_sub(1), self.start);
            if self.m.no_fill.is_some() && !matches!(self.leaf_kind(), Some(LeafKind::Display(_))) {
                self.sink.line_break(span);
            } else {
                self.sink.soft_break(span);
            }
        }
    }

    /// Prepare for content that the current style applies to.
    fn begin_styled(&mut self, from: usize) {
        self.begin_content();
        let start = self.m.style_start.take().unwrap_or_else(|| self.at(from));
        for kind in StyleKind::ALL {
            if self.m.style.has(kind) && !self.m.open.iter().any(|&(k, _)| k == kind) {
                self.sink.start_style(kind);
                self.m.open.push((kind, start));
            }
        }
    }

    fn push_text(&mut self, text: Cow<'a, str>, from: usize, to: usize, verbatim: bool) {
        if text.is_empty() {
            return;
        }
        if let Some(pending) = &mut self.pending {
            pending.verbatim &= verbatim && pending.to == from;
            pending.to = to;
            if pending.verbatim {
                pending.text = Cow::Borrowed(&self.text[pending.from..to]);
            } else {
                pending.text.to_mut().push_str(&text);
            }
            return;
        }
        let start = self.m.style_start.unwrap_or_else(|| self.at(from));
        self.begin_styled(from);
        self.pending = Some(Pending {
            text,
            code: self.m.style.font.code,
            from,
            to,
            verbatim,
            start,
        });
    }

    /// Send the pending text. `code_end` is where the font change ends that ends
    /// it, if any.
    fn flush(&mut self, code_end: Option<usize>) {
        if let Some(p) = self.pending.take() {
            if p.code {
                let end = code_end.unwrap_or_else(|| self.at(p.to));
                self.sink.code(p.text, Span::new(p.start, end));
            } else {
                let span = self.span(p.from, p.to);
                self.sink.text(p.text, span);
            }
        }
    }

    /// Close open styles down to the first `keep`.
    fn close_styles_to(&mut self, keep: usize, end: usize) {
        while self.m.open.len() > keep {
            if let Some((kind, start)) = self.m.open.pop() {
                self.sink.end_style(kind, Span::new(start, end));
            }
        }
    }

    /// Close all open styles without changing the current one.
    fn close_styles(&mut self, end: usize) {
        self.flush(None);
        self.close_styles_to(0, end);
    }

    /// Change the style with the escape or request at `from..to`.
    fn set_style(&mut self, style: Style, from: usize, to: usize) {
        if style == self.m.style {
            return;
        }
        let (from, to) = (self.at(from), self.at(to));
        // The escape belongs to what it ends if it doesn't begin anything.
        let end = if style == Style::default() { to } else { from };
        self.flush(Some(end));
        let keep = self
            .m
            .open
            .iter()
            .take_while(|&&(kind, _)| style.has(kind))
            .count();
        self.close_styles_to(keep, end);
        self.m.style = style;
        if style == Style::default() {
            self.m.style_start = None;
        } else if self.m.style_start.is_none() {
            self.m.style_start = Some(from);
        }
    }

    /// Returns false if there's no such font.
    fn set_font(&mut self, name: &str, from: usize, to: usize) -> bool {
        let new = match name {
            "" | "P" => self.m.previous_font,
            _ => match font(name) {
                Some(font) => font,
                None => return false,
            },
        };
        self.m.previous_font = self.m.style.font;
        let style = Style {
            font: new,
            ..self.m.style
        };
        self.set_style(style, from, to);
        true
    }

    fn inlines(&mut self, from: usize, to: usize, quoted: bool) {
        let line = self.text;
        let range = &line[..to];
        let mut unterminated = Unterminated::default();
        let mut i = from;
        while i < to {
            if !range[i..].starts_with('\\') {
                let end = range[i..].find('\\').map_or(to, |n| i + n);
                let text = &range[i..end];
                if quoted && text.contains("\"\"") {
                    self.push_text(text.replace("\"\"", "\"").into(), i, end, false);
                } else {
                    self.push_text(text.into(), i, end, true);
                }
                i = end;
                continue;
            }
            let Some((end, kind)) = escape::read(range, i, &mut unterminated) else {
                self.diagnose(
                    i,
                    to,
                    Severity::Warning,
                    "man:escape",
                    "incomplete escape sequence, printed as is",
                );
                if range[i + 1..].bytes().all(|b| b == b'E') {
                    // `\E` with nothing for it to be the escape character of.
                    break;
                }
                self.escape("\\e", "\\".into(), i, i + 1);
                i += 1;
                continue;
            };
            let source = &range[i..end];
            match kind {
                Kind::Print(text) => self.escape(source, text, i, end),
                Kind::Unknown(problem) => {
                    self.diagnose(
                        i,
                        end,
                        Severity::Warning,
                        "man:escape",
                        format!("{problem}: {source}"),
                    );
                    self.escape(source, "".into(), i, end);
                }
                Kind::Font(name) => {
                    if !self.set_font(name, i, end) {
                        self.diagnose(
                            i,
                            end,
                            Severity::Info,
                            "man:font",
                            format!("unknown font: {name}"),
                        );
                        self.escape(source, "".into(), i, end);
                    }
                }
                Kind::Up | Kind::Down => {
                    let shift = self.m.style.shift + if kind == Kind::Up { 1 } else { -1 };
                    if shift.abs() > 1 {
                        self.escape(source, "".into(), i, end);
                    } else {
                        let style = Style {
                            shift,
                            ..self.m.style
                        };
                        self.set_style(style, i, end);
                    }
                }
                // A heading is one input line, no matter how it ends.
                Kind::Join
                    if end == to && !self.in_arg && self.leaf_kind() != Some(LeafKind::Heading) =>
                {
                    self.join(i, end);
                }
                Kind::Join => self.escape(source, "".into(), i, end),
                Kind::Comment => {
                    self.trailing_comment(end);
                    return;
                }
            }
            i = end;
        }
    }

    fn escape(&mut self, source: &'a str, text: Cow<'a, str>, from: usize, to: usize) {
        if self.m.style.font.code {
            if !text.is_empty() {
                return self.push_text(text, from, to, false);
            }
            if !escape::has_effect(source) {
                return;
            }
        }
        self.flush(None);
        self.begin_styled(from);
        let span = self.span(from, to);
        let source = lf(source);
        self.sink.escape(source, text, span);
    }

    fn join(&mut self, from: usize, to: usize) {
        self.flush(None);
        self.begin_styled(from);
        let span = self.span(from, to);
        self.sink.line_join(span);
        self.joined = self.leaf_kind() != Some(LeafKind::Heading);
    }

    /// A comment that starts at `from` with the text after `\"`.
    fn trailing_comment(&mut self, from: usize) {
        self.flush(None);
        self.begin_styled(from - 2);
        let span = self.span(from - 2, self.text.len());
        let text = comment_text(&self.text[from..]);
        self.sink.inline_comment(text, false, span);
    }

    // ── Text lines ────────────────────────────────────────────────────────────

    fn begin_line(&mut self) {
        self.break_due = self.m.leaf.is_some() && !self.m.fresh;
        if self.in_display() {
            // Every line counts here, even if there's nothing on it.
            self.begin_content();
        }
    }

    fn end_line(&mut self) {
        self.flush(None);
        if self.has_content {
            self.m.fresh = self.joined;
        }
        if let Some(leaf) = &mut self.m.leaf {
            leaf.joined = self.joined;
        } else {
            self.m.style_start = None;
        }
        self.touch();
        if self.is_waiting() {
            self.close_leaf();
            self.reset_font();
        }
    }

    fn text_line(&mut self) {
        if matches!(self.text, RULE | "\\l'\\n[.l]u'")
            && self.m.link.is_none()
            && self.m.traps.is_empty()
            && self.m.no_fill.is_none()
            && matches!(
                self.leaf_kind(),
                None | Some(LeafKind::Paragraph | LeafKind::Indented)
            )
        {
            self.close_leaf();
            self.begin_block();
            self.touch();
            let span = self.line_span();
            return self.sink.rule(span);
        }
        let len = self.text.len();
        if let Some(trap) = self.m.traps.pop() {
            let end = comment_start(self.text).unwrap_or(len);
            let mut args = vec![Arg {
                from: 0,
                to: end,
                quoted: false,
            }];
            let joined = self.strip_join(&mut args);
            let comment = (end < len).then_some(end + 2);
            return self.macro_call(trap.name, &args, joined, comment, Some(&trap));
        }
        self.begin_line();
        self.inlines(0, len, false);
        self.end_line();
    }

    fn blank_line(&mut self) {
        self.pass_traps();
        if self.in_display() {
            self.begin_line();
            return self.end_line();
        }
        match self.leaf_kind() {
            None => {}
            Some(LeafKind::Term | LeafKind::Heading) => {
                if !self.is_waiting() {
                    self.close_leaf();
                    self.reset_font();
                }
            }
            Some(_) => {
                if self.m.leaf.as_ref().is_some_and(|leaf| !leaf.empty) {
                    self.close_leaf();
                }
            }
        }
    }

    // ── Control lines ─────────────────────────────────────────────────────────

    fn control_line(&mut self) {
        let line = self.text;
        // `'` instead of `.` keeps a request from breaking the output line.
        let no_break = line.starts_with('\'');
        let after = line[1..].trim_start_matches([' ', '\t']);
        let start = line.len() - after.len();
        if let Some(comment) = after.strip_prefix("\\\"") {
            self.pass_traps();
            if self.m.leaf.is_none() && !self.in_display() && no_break {
                self.begin_block();
                let span = self.line_span();
                let text = comment_text(comment);
                self.sink.comment(text, true, span);
            } else {
                self.comment(comment, 0);
            }
            return self.touch();
        }
        if after.is_empty() {
            // A lone control character does nothing. It's used to space out the source.
            return;
        }
        let end = after.find([' ', '\t']).unwrap_or(after.len());
        let end = start + comment_start(&after[..end]).unwrap_or(end);
        let name = &line[start..end];
        let (args, comment) = self.args(end);
        match name {
            "TH" | "SH" | "SS" | "PP" | "P" | "LP" | "HP" | "TP" | "TQ" | "IP" | "EX" | "EE"
            | "SY" | "YS" | "UR" | "UE" | "MT" | "ME" | "URL" | "TS" | "EQ" | "PS" => {
                self.release_traps();
            }
            _ if InlineMacro::from_name(name).is_none() => self.pass_traps(),
            _ => {}
        }
        if no_break && matches!(name, "nf" | "fi") {
            self.diagnose(
                0,
                line.len(),
                Severity::Info,
                "man:no-break",
                format!("'{name} read as .{name}"),
            );
        }
        match name {
            "TH" => self.title(&args, comment),
            "SH" => self.heading(1, &args, comment),
            "SS" => self.heading(2, &args, comment),
            "PP" => self.paragraph(ParagraphForm::Pp, &args, comment),
            "P" => self.paragraph(ParagraphForm::P, &args, comment),
            "LP" => self.paragraph(ParagraphForm::Lp, &args, comment),
            "HP" => self.paragraph(ParagraphForm::Hp, &args, comment),
            "TP" => self.tagged(TagForm::Tp, &args, comment),
            "TQ" => self.tagged(TagForm::Tq, &args, comment),
            "IP" => self.indented(&args, comment),
            "RS" => self.inset_start(&args, comment),
            "RE" => self.inset_end(&args, comment),
            "nf" => self.display_start(Display::Code, &args, comment),
            "EX" => self.display_start(Display::Example, &args, comment),
            "fi" => self.display_end(Display::Code, &args, comment),
            "EE" => self.display_end(Display::Example, &args, comment),
            "YS" => self.synopsis_end(&args, comment),
            "UR" => self.link_start(LinkForm::Ur, &args, comment),
            "MT" => self.link_start(LinkForm::Mt, &args, comment),
            "URL" => self.link_start(LinkForm::Url, &args, comment),
            "UE" | "ME" => self.link_end(&args, comment),
            "br" | "sp" if no_break => self.raw_line(),
            "br" => self.line_break(&args, comment),
            "sp" => self.vertical_space(&args, comment),
            "ft" => self.font_request(&args, comment),
            "de" | "de1" | "am" | "am1" | "dei" | "ami" | "dei1" | "ami1" => {
                self.begin_verbatim(args.get(1).copied(), ".");
            }
            "ig" => self.begin_verbatim(args.first().copied(), "."),
            "TS" | "EQ" | "PS" => {
                if matches!(
                    self.leaf_kind(),
                    Some(LeafKind::Paragraph | LeafKind::Indented)
                ) && self.m.link.is_none()
                    && name != "EQ"
                {
                    self.close_leaf();
                }
                self.begin_verbatim(
                    None,
                    match name {
                        "TS" => "TE",
                        "EQ" => "EN",
                        _ => "PE",
                    },
                );
            }
            "if" | "ie" | "el" | "while" => match open_braces(line, 0) {
                0 => self.raw_line(),
                depth => self.start_verbatim(Until::Braces(depth)),
            },
            _ => match InlineMacro::from_name(name) {
                Some(name) => self.inline_macro(name, args, comment),
                None => {
                    if !is_request(name) {
                        self.diagnose(
                            0,
                            line.len(),
                            Severity::Info,
                            "man:unknown-macro",
                            format!("unknown macro: .{name}"),
                        );
                    }
                    self.raw_line();
                }
            },
        }
    }

    /// Split the rest of the line into arguments. Also returns where the text of
    /// a comment at the end starts.
    fn args(&self, from: usize) -> (Vec<Arg>, Option<usize>) {
        let bytes = self.text.as_bytes();
        let mut args = Vec::new();
        let mut i = from;
        loop {
            while bytes.get(i).is_some_and(|&b| b == b' ') {
                i += 1;
            }
            let Some(&first) = bytes.get(i) else {
                return (args, None);
            };
            let quoted = first == b'"';
            i += usize::from(quoted);
            let start = i;
            let mut comment = None;
            while let Some(&b) = bytes.get(i) {
                match b {
                    b'\\' if bytes.get(i + 1) == Some(&b'"') => {
                        comment = Some(i + 2);
                        break;
                    }
                    b'\\' if i + 1 < bytes.len() => i += 2,
                    b'"' if quoted && bytes.get(i + 1) == Some(&b'"') => i += 2,
                    b'"' if quoted => break,
                    b' ' if !quoted => break,
                    _ => i += 1,
                }
            }
            if quoted || i > start {
                args.push(Arg {
                    from: start,
                    to: i,
                    quoted,
                });
            }
            if comment.is_some() {
                return (args, comment);
            }
            i += usize::from(quoted);
        }
    }

    fn arg_text(&self, arg: Arg) -> Cow<'a, str> {
        let text = &self.text[arg.from..arg.to];
        if arg.quoted && text.contains("\"\"") {
            text.replace("\"\"", "\"").into()
        } else {
            text.into()
        }
    }

    /// An argument to keep as it is, without the escaped newlines in it.
    fn arg(&self, args: &[Arg], n: usize) -> Option<Cow<'a, str>> {
        let text = self.arg_text(*args.get(n)?);
        if !text.contains('\\') {
            return Some(text);
        }
        let mut text = text.replace("\\\r\n", "").replace("\\\n", "");
        if escapes_newline(text.as_bytes()) {
            text.pop();
        }
        Some(text.into())
    }

    /// Remove a `\c` at the end of the last argument.
    fn strip_join(&self, args: &mut Vec<Arg>) -> bool {
        let Some(last) = args.last_mut() else {
            return false;
        };
        let Some(rest) = self.text[last.from..last.to].strip_suffix("\\c") else {
            return false;
        };
        if rest.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1 {
            return false;
        }
        last.to -= 2;
        if last.from == last.to && !last.quoted {
            args.pop();
        }
        true
    }

    /// Parse arguments as text, separated by single spaces.
    fn joined_args(&mut self, args: &[Arg]) {
        let mut previous: Option<Arg> = None;
        for &arg in args {
            if let Some(previous) = previous {
                let verbatim = arg.from == previous.to + 1;
                self.push_text(" ".into(), previous.to, arg.from, verbatim);
            }
            self.inlines(arg.from, arg.to, arg.quoted);
            previous = Some(arg);
        }
    }

    /// Keep arguments that the macro doesn't take, and a comment after it, as
    /// comments: that's what they amount to.
    fn leftover(&mut self, args: &[Arg], n: usize, comment: Option<usize>) {
        if let (Some(first), Some(last)) = (args.get(n), args.last()) {
            let from = first.from - usize::from(first.quoted);
            let to = (last.to + usize::from(last.quoted)).min(self.text.len());
            self.diagnose(
                from,
                to,
                Severity::Warning,
                "man:extra-arguments",
                "arguments ignored",
            );
            self.own_line_comment(
                self.text[from..to].into(),
                Span::new(self.at(from), self.at(to)),
            );
        }
        if let Some(from) = comment {
            let span = self.span(from - 2, self.text.len());
            self.own_line_comment(comment_text(&self.text[from..]), span);
        }
    }

    fn own_line_comment(&mut self, text: Cow<'a, str>, span: Span) {
        let text = if text.contains('\n') {
            text.replace('\n', " ").into()
        } else {
            text
        };
        self.open_display();
        if let Some(leaf) = &mut self.m.leaf {
            leaf.empty = false;
            self.sink.inline_comment(text, true, span);
        } else {
            self.begin_block();
            self.sink.comment(text, false, span);
        }
    }

    fn comment(&mut self, text: &'a str, from: usize) {
        let span = self.span(from, self.text.len());
        self.own_line_comment(comment_text(text), span);
    }

    // ── Verbatim lines ────────────────────────────────────────────────────────

    fn raw(&mut self, source: Cow<'a, str>, span: Span) {
        self.start = self.start.min(span.start);
        self.open_display();
        if let Some(leaf) = &mut self.m.leaf {
            leaf.empty = false;
            self.sink.raw_inline(source, span);
        } else {
            self.begin_block();
            self.sink.raw_block(source, span);
        }
    }

    fn raw_line(&mut self) {
        let span = self.line_span();
        self.raw(raw_source(self.text), span);
        self.touch();
    }

    /// End the font macros that wait for text, before something that resets the font.
    fn release_traps(&mut self) {
        for trap in std::mem::take(&mut self.m.traps) {
            self.m.diagnostics.push(
                Diagnostic::new(Severity::Warning, "font macro without text")
                    .with_span(trap.span)
                    .with_code("man:missing-argument"),
            );
            self.raw(format!(".{}", trap.name.name()).into(), trap.span);
            self.set_macro_font(Font::default());
        }
    }

    /// Something that prints nothing came after the font macros that wait for text.
    fn pass_traps(&mut self) {
        for trap in &mut self.m.traps {
            trap.adjacent = false;
        }
    }

    fn set_macro_font(&mut self, font: Font) {
        self.close_styles(self.m.end);
        self.m.previous_font = std::mem::replace(&mut self.m.style.font, font);
        self.m.style_start = None;
    }

    fn begin_verbatim(&mut self, end_macro: Option<Arg>, default: &str) {
        let end = end_macro.map_or_else(
            || default.to_string(),
            |arg| self.arg_text(arg).into_owned(),
        );
        self.start_verbatim(Until::Macro(end));
    }

    fn start_verbatim(&mut self, until: Until) {
        self.touch();
        self.m.verbatim = Some(Verbatim {
            source: raw_source(self.text).into_owned(),
            start: self.at(0),
            until,
        });
    }

    fn verbatim_line(&mut self) {
        self.touch();
        let Some(mut verbatim) = self.m.verbatim.take() else {
            return;
        };
        verbatim.source.push('\n');
        verbatim.source.push_str(&raw_source(self.text));
        let done = match &mut verbatim.until {
            Until::Macro(name) => calls(self.text, name),
            Until::Braces(depth) => {
                *depth = open_braces(self.text, *depth);
                *depth == 0
            }
        };
        if done {
            let span = Span::new(verbatim.start, self.m.end);
            self.raw(verbatim.source.into(), span);
        } else {
            self.m.verbatim = Some(verbatim);
        }
    }

    // ── Block macros ──────────────────────────────────────────────────────────

    fn title(&mut self, args: &[Arg], comment: Option<usize>) {
        self.leave_no_fill();
        self.close_all();
        self.reset_font();
        if std::mem::replace(&mut self.m.has_header, true) {
            self.warn("man:duplicate-title", "second .TH");
            return self.raw_line();
        }
        self.touch();
        let field = |n| self.arg(args, n).map(|s| Cow::Owned(escape::decode(&s)));
        let title = Title {
            fields: [
                Some(field(0).unwrap_or_default()),
                field(1),
                field(2),
                field(3),
                field(4),
            ],
            extra: (5..args.len()).filter_map(field).collect(),
        };
        if args.is_empty() {
            self.warn("man:missing-argument", ".TH without a title");
        } else if args.len() > 5 {
            self.warn("man:extra-arguments", ".TH takes five arguments");
        }
        let span = self.line_span();
        self.sink.title(title, span);
        self.leftover(&[], 0, comment);
    }

    fn heading(&mut self, level: u8, args: &[Arg], comment: Option<usize>) {
        self.leave_no_fill();
        self.close_all();
        self.reset_font();
        self.touch();
        let start = self.at(0);
        self.open_leaf(LeafKind::Heading, start);
        self.sink.start_heading(level);
        if args.is_empty() {
            return self.leftover(&[], 0, comment);
        }
        self.in_arg = true;
        self.joined_args(args);
        if let Some(from) = comment {
            self.trailing_comment(from);
        }
        self.end_line();
    }

    fn paragraph(&mut self, form: ParagraphForm, args: &[Arg], comment: Option<usize>) {
        self.close_leaf();
        self.close_lists();
        self.reset_font();
        self.touch();
        let hanging = form == ParagraphForm::Hp;
        let indent = self.arg(args, 0).filter(|_| hanging);
        let start = self.at(0);
        self.open_leaf(LeafKind::Paragraph, start);
        self.sink.start_paragraph(form, indent);
        self.leftover(args, usize::from(hanging), comment);
    }

    fn definition(&mut self, form: TagForm, indent: Option<Cow<'a, str>>) {
        match self.top_frame() {
            Some(FrameKind::Definition { .. }) => self.pop_frame(),
            Some(FrameKind::ListItem) => {
                self.pop_frame();
                self.pop_frame();
            }
            _ => {}
        }
        if self.top_frame() != Some(FrameKind::Definitions) {
            self.push_frame(FrameKind::Definitions);
            self.sink.start_definitions();
        }
        self.push_frame(FrameKind::Definition { has_blocks: false });
        self.sink.start_definition(form, indent);
    }

    fn tagged(&mut self, form: TagForm, args: &[Arg], comment: Option<usize>) {
        self.close_leaf();
        self.reset_font();
        let another_tag = form == TagForm::Tq
            && args.is_empty()
            && self.top_frame() == Some(FrameKind::Definition { has_blocks: false });
        if !another_tag {
            let indent = self.arg(args, 0);
            self.definition(form, indent);
        }
        self.touch();
        let start = self.at(0);
        self.open_leaf(LeafKind::Term, start);
        self.sink.start_term();
        self.leftover(args, 1, comment);
    }

    fn indented(&mut self, args: &[Arg], comment: Option<usize>) {
        self.close_leaf();
        self.reset_font();
        let indent = self.arg(args, 1);
        let start = self.at(0);
        let Some(tag) = args.first().filter(|tag| tag.from < tag.to) else {
            self.touch();
            self.open_leaf(LeafKind::Indented, start);
            self.sink.start_indented(indent);
            return self.leftover(args, 2, comment);
        };
        if let Some(marker) = Marker::new(&self.text[tag.from..tag.to]) {
            self.list_item(marker, *tag, indent);
            self.touch();
        } else {
            self.definition(TagForm::Ip, indent);
            let start = self.at(tag.from);
            self.open_leaf(LeafKind::Term, start);
            self.sink.start_term();
            self.in_arg = true;
            self.inlines(tag.from, tag.to, tag.quoted);
            self.flush(None);
            self.m.end = self.at(tag.to);
            self.close_leaf();
            self.reset_font();
            self.touch();
        }
        self.leftover(args, 2, comment);
    }

    fn list_item(&mut self, marker: Marker, tag: Arg, indent: Option<Cow<'a, str>>) {
        match self.top_frame() {
            Some(FrameKind::ListItem) => {
                self.pop_frame();
                if !matches!(self.top_frame(), Some(FrameKind::List(m)) if marker.follows(m)) {
                    self.pop_frame();
                }
            }
            Some(FrameKind::Definition { .. }) => {
                self.pop_frame();
                self.pop_frame();
            }
            _ => {}
        }
        if let Some(Frame {
            kind: FrameKind::List(last),
            ..
        }) = self.m.frames.last_mut()
        {
            *last = marker;
        } else {
            let ordered = marker != Marker::Bullet;
            self.push_frame(FrameKind::List(marker));
            self.sink.start_list(ordered);
        }
        let marker = self.arg_text(tag);
        self.push_frame(FrameKind::ListItem);
        self.sink.start_list_item(marker, indent);
    }

    fn inset_start(&mut self, args: &[Arg], comment: Option<usize>) {
        self.close_leaf();
        let is_inset = |f: &&Frame| f.kind == FrameKind::Inset;
        if self.m.excess_insets > 0 || self.m.frames.iter().filter(is_inset).count() >= MAX_INSETS {
            self.m.excess_insets += 1;
            self.warn("man:nesting", ".RS nested too deeply");
            return self.raw_line();
        }
        self.touch();
        let indent = self.arg(args, 0);
        self.push_frame(FrameKind::Inset);
        self.sink.start_inset(indent);
        self.leftover(args, 1, comment);
    }

    fn inset_end(&mut self, args: &[Arg], comment: Option<usize>) {
        self.close_leaf();
        if self.m.excess_insets > 0 {
            self.m.excess_insets -= 1;
            return self.raw_line();
        }
        let is_inset = |f: &&Frame| f.kind == FrameKind::Inset;
        let depth = self.m.frames.iter().filter(is_inset).count();
        if depth == 0 {
            self.warn("man:unbalanced", ".RE without .RS");
            return self.raw_line();
        }
        // The level outside any .RS is 1.
        let level = self
            .arg(args, 0)
            .and_then(|level| level.parse().ok())
            .map_or(depth, |level: usize| level.clamp(1, depth));
        for _ in level..=depth {
            self.close_lists();
            self.touch();
            self.pop_frame();
        }
        self.leftover(args, 1, comment);
    }

    fn display_start(&mut self, kind: Display, args: &[Arg], comment: Option<usize>) {
        if self.m.no_fill.is_some() {
            return self.raw_line();
        }
        let waiting = self.is_waiting();
        if !waiting {
            self.close_leaf();
        }
        self.touch();
        self.m.no_fill = Some(NoFill {
            kind,
            start: (!waiting).then(|| self.at(0)),
        });
        if kind == Display::Example {
            self.m.font_outside_example = self.m.style.font;
            self.set_macro_font(Font::default());
        }
        self.leftover(args, 0, comment);
    }

    fn display_end(&mut self, kind: Display, args: &[Arg], comment: Option<usize>) {
        if self.m.no_fill.as_ref().is_none_or(|n| n.kind != kind) {
            return self.raw_line();
        }
        self.touch();
        self.leave_no_fill();
        if kind == Display::Example {
            self.set_macro_font(self.m.font_outside_example);
        }
        self.leftover(args, 0, comment);
    }

    fn synopsis_end(&mut self, args: &[Arg], comment: Option<usize>) {
        if self.leaf_kind() != Some(LeafKind::Synopsis) {
            return self.raw_line();
        }
        self.touch();
        self.close_leaf();
        self.leftover(args, 0, comment);
    }

    fn vertical_space(&mut self, args: &[Arg], comment: Option<usize>) {
        if self.m.link.is_some()
            || self.in_display()
            || !matches!(
                self.leaf_kind(),
                None | Some(LeafKind::Paragraph | LeafKind::Indented)
            )
        {
            return self.raw_line();
        }
        self.close_leaf();
        self.begin_block();
        self.touch();
        let distance = self.arg(args, 0);
        let span = self.line_span();
        self.sink.vertical_space(distance, span);
        self.leftover(args, 1, comment);
    }

    // ── Inline macros ─────────────────────────────────────────────────────────

    fn inline_macro(&mut self, name: InlineMacro, mut args: Vec<Arg>, comment: Option<usize>) {
        if args.is_empty() && name.joins_args() {
            return self.set_trap(name, comment);
        }
        if name == InlineMacro::Sy {
            self.close_leaf();
            self.touch();
            let start = self.at(0);
            self.open_leaf(LeafKind::Synopsis, start);
            self.sink.start_synopsis();
        }
        let joined = name != InlineMacro::Sy && self.strip_join(&mut args);
        if args.is_empty() && !matches!(name, InlineMacro::Sy) && !name.joins_args() {
            self.warn("man:missing-argument", "macro without arguments");
            self.pass_traps();
            return self.raw_line();
        }
        let taken = args.len().min(name.max_args());
        self.macro_call(name, &args[..taken], joined, comment, None);
        self.leftover(&args, taken, None);
    }

    /// A font macro without arguments applies to the next line of text.
    fn set_trap(&mut self, name: InlineMacro, comment: Option<usize>) {
        self.close_styles(self.m.end);
        self.leftover(&[], 0, comment);
        if name != InlineMacro::Sm {
            let (bold, italic) = name.base(0);
            self.set_macro_font(Font {
                bold,
                italic,
                code: false,
            });
        }
        if comment.is_some() {
            self.pass_traps();
        }
        if let Some(n) = self.m.traps.iter().position(|trap| trap.name == name) {
            self.m.traps.remove(n);
            self.pass_traps();
            self.warn("man:repeated-macro", "font macro repeated before any text");
        }
        self.m.traps.push(Trap {
            name,
            span: self.line_span(),
            adjacent: true,
        });
        self.touch();
    }

    /// `trap` is the call if this line is the text it was waiting for. Others that
    /// are waiting apply as well, and contain this one.
    fn macro_call(
        &mut self,
        name: InlineMacro,
        args: &[Arg],
        joined: bool,
        comment: Option<usize>,
        trap: Option<&Trap>,
    ) {
        self.close_styles(self.m.end);
        self.m.style.shift = 0;
        self.m.style_start = None;
        let outer = std::mem::take(&mut self.m.traps);
        // From the innermost call to the outermost.
        let starts: Vec<usize> = trap
            .into_iter()
            .chain(outer.iter().rev())
            .map(|trap| {
                if trap.adjacent {
                    self.start = trap.span.start;
                }
                self.start
            })
            .collect();
        self.begin_line();
        self.begin_content();
        for trap in &outer {
            self.sink.start_macro(trap.name);
            self.sink.start_macro_arg();
        }
        self.sink.start_macro(name);
        self.in_arg = true;
        let font_before = self.m.style.font;
        let groups = if name.joins_args() { 1 } else { args.len() };
        for n in 0..groups {
            let group = if name.joins_args() {
                args
            } else {
                &args[n..=n]
            };
            if trap.is_none() && name != InlineMacro::Sm {
                let (bold, italic) = name.base(n);
                self.set_macro_font(Font {
                    bold,
                    italic,
                    code: false,
                });
            }
            self.sink.start_macro_arg();
            self.joined_args(group);
            let end = group.last().map_or(self.offset, |arg| self.at(arg.to));
            self.close_styles(end);
            self.m.style.shift = 0;
            self.sink.end_macro_arg();
        }
        self.set_macro_font(if name.keeps_font(groups) {
            font_before
        } else {
            Font::default()
        });
        self.in_arg = false;
        let end = args.last().map_or_else(
            || self.at(self.text.len()),
            |arg| self.at((arg.to + usize::from(arg.quoted)).min(self.text.len())),
        );
        let (own, outer) = starts.split_at(usize::from(trap.is_some()));
        let start = own.first().copied().unwrap_or(self.offset);
        self.sink.end_macro(Span::new(start, end));
        for &start in outer {
            self.sink.end_macro_arg();
            self.sink.end_macro(Span::new(start, end));
        }
        self.end_macro_line(joined, comment);
    }

    fn end_macro_line(&mut self, joined: bool, comment: Option<usize>) {
        if joined {
            let end = comment.map_or(self.text.len(), |c| c - 2);
            let end = self.text[..end].trim_end().len();
            self.join(end.saturating_sub(2), end);
        }
        match comment {
            // Nothing can follow \c on its line.
            Some(_) if joined => self.leftover(&[], 0, comment),
            Some(from) => self.trailing_comment(from),
            None => {}
        }
        self.end_line();
    }

    fn close_link(&mut self, end: usize) {
        self.close_styles(end);
        if let Some(start) = self.m.link.take() {
            self.sink.end_link(Span::new(start, end));
        }
    }

    fn link_start(&mut self, form: LinkForm, args: &[Arg], comment: Option<usize>) {
        let Some(url) = self.arg(args, 0) else {
            self.warn("man:missing-argument", "link without a target");
            return self.raw_line();
        };
        self.close_link(self.m.end);
        self.begin_line();
        self.begin_content();
        let url = if url.contains('\\') {
            escape::decode(&url).into()
        } else {
            url
        };
        self.sink.start_link(form, url);
        self.m.link = Some(self.at(0));
        if form == LinkForm::Url {
            let mut args = args.to_vec();
            let joined = args.len() > 1 && self.strip_join(&mut args);
            self.in_arg = true;
            if let Some(text) = args.get(1) {
                self.inlines(text.from, text.to, text.quoted);
                self.close_styles(self.at(text.to));
            }
            self.trailing(args.get(2).copied());
            self.in_arg = false;
            self.close_link(self.at(self.text.len()));
            self.end_macro_line(joined, comment);
            return self.leftover(&args, 3, None);
        }
        self.m.fresh = true;
        self.touch();
        if args.len() > 1 {
            self.warn("man:extra-arguments", "link text on the same line");
            self.in_arg = true;
            self.joined_args(&args[1..]);
            self.flush(None);
            self.in_arg = false;
            self.m.fresh = false;
        }
        self.leftover(&[], 0, comment);
    }

    fn trailing(&mut self, arg: Option<Arg>) {
        if let Some(arg) = arg.filter(|arg| arg.from < arg.to) {
            self.sink.start_trailing();
            self.inlines(arg.from, arg.to, arg.quoted);
            self.close_styles(self.at(arg.to));
            self.sink.end_trailing();
        }
    }

    fn link_end(&mut self, args: &[Arg], comment: Option<usize>) {
        if self.m.link.is_none() {
            self.warn("man:unbalanced", "end of a link that wasn't started");
            return self.raw_line();
        }
        self.close_styles(self.m.end);
        let mut args = args.to_vec();
        let joined = self.strip_join(&mut args);
        self.has_content = true;
        self.in_arg = true;
        self.trailing(args.first().copied());
        self.in_arg = false;
        self.close_link(self.at(self.text.len()));
        self.end_macro_line(joined, comment);
        self.leftover(&args, 1, None);
    }

    fn line_break(&mut self, args: &[Arg], comment: Option<usize>) {
        let one_line = matches!(self.leaf_kind(), Some(LeafKind::Term | LeafKind::Heading));
        let Some(leaf) = self
            .m
            .leaf
            .as_mut()
            .filter(|_| !one_line || self.m.link.is_some())
        else {
            return self.raw_line();
        };
        leaf.empty = false;
        self.m.fresh = true;
        let span = self.line_span();
        self.sink.line_break(span);
        self.touch();
        self.leftover(args, 0, comment);
    }

    fn font_request(&mut self, args: &[Arg], comment: Option<usize>) {
        let name = self.arg(args, 0).unwrap_or_default();
        if !self.set_font(&name, 0, self.text.len()) {
            return self.raw_line();
        }
        if self.m.leaf.is_none() {
            self.m.style_start = None;
        }
        self.touch();
        self.leftover(args, 1, comment);
    }
}

/// Whether a line calls a macro, as opposed to being skipped with one. Only the
/// control character `.` counts.
fn calls(line: &str, name: &str) -> bool {
    line.strip_prefix('.')
        .and_then(|rest| rest.trim_start_matches([' ', '\t']).strip_prefix(name))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t', '\\']))
}

/// The part of a line after `\"`, without the customary space.
fn comment_text(text: &str) -> Cow<'_, str> {
    text.strip_prefix(' ').unwrap_or(text).into()
}

/// The offset of a `\"`.
fn comment_start(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while let Some(n) = bytes[i.min(bytes.len())..].iter().position(|&b| b == b'\\') {
        if bytes.get(i + n + 1) == Some(&b'"') {
            return Some(i + n);
        }
        i += n + 2;
    }
    None
}

/// How many `\{` are open after `text`, if `depth` are open before it.
fn open_braces(text: &str, mut depth: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = 0;
    while let Some(n) = bytes[i.min(bytes.len())..].iter().position(|&b| b == b'\\') {
        match bytes.get(i + n + 1) {
            Some(b'{') => depth += 1,
            Some(b'}') => depth = depth.saturating_sub(1),
            Some(b'"') => break,
            _ => {}
        }
        i += n + 2;
    }
    depth
}

/// Normalize the line endings that escaped newlines leave inside a line.
fn lf(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") {
        text.replace("\r\n", "\n").into()
    } else {
        text.into()
    }
}

/// Lines to keep verbatim. If the input ends in a backslash, it's completed to
/// the escaped newline it is.
fn raw_source(text: &str) -> Cow<'_, str> {
    let last = text.rsplit('\n').next().unwrap_or(text);
    let mut source = lf(text);
    if escapes_newline(last.as_bytes()) {
        source.to_mut().push('\n');
    }
    source
}

/// Requests of groff 1.24 and macros of groff_man(7) that only affect the layout
/// or the interpreter, which makes keeping them verbatim all there is to do.
fn is_request(name: &str) -> bool {
    matches!(
        name,
        "AT" | "DT"
            | "PD"
            | "UC"
            | "ab"
            | "ad"
            | "af"
            | "aln"
            | "als"
            | "as"
            | "as1"
            | "asciify"
            | "backtrace"
            | "bd"
            | "blm"
            | "box"
            | "boxa"
            | "bp"
            | "break"
            | "brp"
            | "c2"
            | "cc"
            | "ce"
            | "cf"
            | "cflags"
            | "ch"
            | "char"
            | "chop"
            | "class"
            | "close"
            | "color"
            | "composite"
            | "continue"
            | "cp"
            | "cs"
            | "cu"
            | "da"
            | "defcolor"
            | "device"
            | "devicem"
            | "di"
            | "do"
            | "ds"
            | "ds1"
            | "dt"
            | "ec"
            | "ecr"
            | "ecs"
            | "em"
            | "eo"
            | "ev"
            | "evc"
            | "ex"
            | "fam"
            | "fc"
            | "fchar"
            | "fcolor"
            | "fl"
            | "fp"
            | "fschar"
            | "fspecial"
            | "ftr"
            | "fzoom"
            | "gcolor"
            | "hc"
            | "hcode"
            | "hla"
            | "hlm"
            | "hpf"
            | "hpfa"
            | "hpfcode"
            | "hw"
            | "hy"
            | "hydefault"
            | "hym"
            | "hys"
            | "in"
            | "it"
            | "itc"
            | "kern"
            | "lc"
            | "length"
            | "lf"
            | "lg"
            | "linetabs"
            | "ll"
            | "ls"
            | "lsm"
            | "lt"
            | "mc"
            | "mk"
            | "mso"
            | "msoquiet"
            | "na"
            | "ne"
            | "nh"
            | "nm"
            | "nn"
            | "nop"
            | "nr"
            | "nroff"
            | "ns"
            | "nx"
            | "open"
            | "opena"
            | "os"
            | "output"
            | "pc"
            | "pchar"
            | "pcolor"
            | "pcomposite"
            | "pev"
            | "pfp"
            | "pftr"
            | "phw"
            | "pi"
            | "pl"
            | "pline"
            | "pm"
            | "pn"
            | "pnr"
            | "po"
            | "ps"
            | "psbb"
            | "pso"
            | "pstream"
            | "pvs"
            | "pwh"
            | "rchar"
            | "rd"
            | "return"
            | "rfschar"
            | "rj"
            | "rm"
            | "rn"
            | "rnn"
            | "rr"
            | "rs"
            | "rt"
            | "schar"
            | "shc"
            | "shift"
            | "sizes"
            | "so"
            | "soquiet"
            | "special"
            | "spreadwarn"
            | "ss"
            | "stringdown"
            | "stringup"
            | "sty"
            | "substring"
            | "sv"
            | "sy"
            | "ta"
            | "tag"
            | "taga"
            | "tc"
            | "ti"
            | "tkf"
            | "tl"
            | "tm"
            | "tm1"
            | "tmc"
            | "tr"
            | "trf"
            | "trin"
            | "trnt"
            | "troff"
            | "uf"
            | "ul"
            | "unformat"
            | "vpt"
            | "vs"
            | "warn"
            | "warnscale"
            | "wh"
            | "write"
            | "writec"
            | "writem"
    )
}
