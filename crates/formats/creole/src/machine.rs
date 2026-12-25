//! The parser: a block-level state machine fed one line at a time.
//!
//! Nothing in Creole needs lookahead past the current line. Bold, italics and the
//! like run to the end of their block when unclosed, and links, images and inline
//! nowiki must close on the line they open on. So the state between lines is just
//! the open block and the open inline markers.
//!
//! `parse`, `events` and `StreamingParser` each give the machine their own
//! [`Sink`].

use std::borrow::Cow;

use crate::ast::{LinkSyntax, QuoteMarker, Severity, Span};
use crate::inline::{Closers, Stop};

/// Limit on each kind of nesting: list levels, indentation levels, and open
/// inline markers. Keeps consumers that recurse over the AST safe on
/// hostile input. Deeper list items join the deepest list; deeper quote and
/// inline markers stay text.
pub(crate) const MAX_NESTING: usize = 100;

/// Receives each construct as the machine recognizes it, in document order,
/// with starts and ends balanced. Positions are byte offsets into the
/// original input.
pub(crate) trait Sink<'a> {
    fn start_paragraph(&mut self, at: usize);
    fn end_paragraph(&mut self, at: usize);
    fn heading(&mut self, level: u8, text: Option<(&'a str, Span)>, span: Span);
    fn horizontal_rule(&mut self, span: Span);
    fn start_blockquote(&mut self, marker: QuoteMarker, at: usize);
    fn end_blockquote(&mut self, at: usize);
    fn start_list(&mut self, ordered: bool, at: usize);
    fn end_list(&mut self, at: usize);
    fn start_list_item(&mut self, at: usize);
    fn end_list_item(&mut self, at: usize);
    fn start_table(&mut self, at: usize);
    fn end_table(&mut self, at: usize);
    fn start_row(&mut self, at: usize);
    fn end_row(&mut self, at: usize);
    fn start_cell(&mut self, is_header: bool, at: usize);
    fn end_cell(&mut self, at: usize);
    fn start_definition_list(&mut self, at: usize);
    fn end_definition_list(&mut self, at: usize);
    fn start_term(&mut self, at: usize);
    fn end_term(&mut self, at: usize);
    fn start_desc(&mut self, same_line: bool, at: usize);
    fn end_desc(&mut self, at: usize);
    fn start_code_block(&mut self, at: usize);
    /// One line of the block, always ending in `\n`.
    fn code_block_line(&mut self, line: Cow<'a, str>);
    fn end_code_block(&mut self, at: usize);

    fn text(&mut self, text: Cow<'a, str>, span: Span);
    fn start_mark(&mut self, mark: Mark, at: usize);
    fn end_mark(&mut self, mark: Mark, at: usize);
    fn code(&mut self, content: &'a str, span: Span);
    fn start_link(&mut self, url: &'a str, syntax: LinkSyntax, at: usize);
    fn end_link(&mut self, at: usize);
    fn image(&mut self, url: &'a str, alt: Option<Cow<'a, str>>, span: Span);
    fn line_break(&mut self, span: Span);
    fn soft_break(&mut self, span: Span);
    fn placeholder(&mut self, content: &'a str, span: Span);
    fn plugin(&mut self, content: &'a str, span: Span);

    fn diagnostic(&mut self, _span: Span, _severity: Severity, _code: &'static str, _msg: &str) {}
}

/// One line of input.
pub(crate) struct Source<'a> {
    /// The line with its `\n`, if it has one.
    line: &'a str,
    /// The line without it.
    pub text: &'a str,
    base: usize,
    /// `(decoded, original)` offsets where the two change step; empty when
    /// the line was valid UTF-8.
    shifts: &'a [(usize, usize)],
}

impl<'a> Source<'a> {
    pub fn new(line: &'a str, base: usize) -> Self {
        Self::shifted(line, base, &[])
    }

    pub fn shifted(line: &'a str, base: usize, shifts: &'a [(usize, usize)]) -> Self {
        Source {
            line,
            text: line.strip_suffix('\n').unwrap_or(line),
            base,
            shifts,
        }
    }

    /// The line as content of a preformatted block.
    fn code_block_line(&self) -> Cow<'a, str> {
        let skip = usize::from(self.text.starts_with(' ') && is_spaced_closer(self.text));
        if self.line.ends_with('\n') && !self.text.ends_with('\r') {
            Cow::Borrowed(&self.line[skip..])
        } else {
            Cow::Owned(format!("{}\n", self.text[skip..].trim_end_matches('\r')))
        }
    }

    /// Offset in the original input of byte `i` of `text`.
    pub fn pos(&self, i: usize) -> usize {
        let after = self.shifts.partition_point(|&(decoded, _)| decoded <= i);
        match after.checked_sub(1).map(|k| self.shifts[k]) {
            Some((decoded, original)) => self.base + original + (i - decoded),
            None => self.base + i,
        }
    }

    pub fn span(&self, start: usize, end: usize) -> Span {
        Span::new(self.pos(start), self.pos(end))
    }
}

/// Decode with U+FFFD for invalid sequences, plus the table for
/// [`Source::shifted`].
pub(crate) fn decode_lossy(line: &[u8]) -> (String, Vec<(usize, usize)>) {
    let mut text = String::with_capacity(line.len());
    let mut shifts = Vec::new();
    let mut original = 0;
    for chunk in line.utf8_chunks() {
        shifts.push((text.len(), original));
        text.push_str(chunk.valid());
        original += chunk.valid().len();
        if !chunk.invalid().is_empty() {
            shifts.push((text.len(), original));
            text.push(char::REPLACEMENT_CHARACTER);
            original += chunk.invalid().len();
        }
    }
    shifts.push((text.len(), original));
    (text, shifts)
}

pub(crate) fn is_blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | 0x0b | 0x0c)
}

pub(crate) fn skip_blanks(bytes: &[u8], mut i: usize) -> usize {
    while bytes.get(i).is_some_and(|&b| is_blank(b)) {
        i += 1;
    }
    i
}

pub(crate) fn trim_end(s: &str) -> &str {
    s.trim_end_matches(|c: char| c.is_ascii() && is_blank(c as u8))
}

fn run(bytes: &[u8], from: usize) -> usize {
    let first = bytes[from];
    bytes[from..].iter().take_while(|&&b| b == first).count()
}

/// Whether `line` would end a preformatted block but for leading spaces. In a
/// block, such a line has one extra leading space that isn't content.
pub(crate) fn is_spaced_closer(line: &str) -> bool {
    trim_end(line).trim_start_matches(' ') == "}}}"
}

/// Inline markup delimited by the same doubled character on both sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    Bold,
    Italic,
    Monospace,
    Superscript,
    Subscript,
    Underline,
}

impl Mark {
    pub const ALL: [Mark; 6] = [
        Mark::Bold,
        Mark::Italic,
        Mark::Monospace,
        Mark::Superscript,
        Mark::Subscript,
        Mark::Underline,
    ];

    pub fn delimiter(self) -> &'static str {
        match self {
            Mark::Bold => "**",
            Mark::Italic => "//",
            Mark::Monospace => "##",
            Mark::Superscript => "^^",
            Mark::Subscript => ",,",
            Mark::Underline => "__",
        }
    }

    pub fn from_byte(b: u8) -> Option<Mark> {
        Mark::ALL
            .into_iter()
            .find(|mark| mark.delimiter().as_bytes()[0] == b)
    }
}

struct Level {
    ordered: bool,
    /// How many markers the source used, which can exceed the actual depth.
    count: usize,
}

#[derive(Default)]
enum State {
    #[default]
    None,
    Paragraph,
    Blockquote {
        marker: QuoteMarker,
        depth: usize,
    },
    List(Vec<Level>),
    Table,
    Term,
    Desc,
    Nowiki {
        start: usize,
    },
}

enum Line {
    Blank,
    NowikiOpen,
    Heading(usize),
    Rule,
    TableRow,
    Item { ordered: bool, count: usize },
    Term,
    Desc,
    Quote { marker: QuoteMarker, count: usize },
    Text,
}

#[derive(Default)]
pub(crate) struct Machine {
    state: State,
    /// The open block has inline content, so a further line needs a soft
    /// break. For list items and quotes this also means their paragraph is open.
    content: bool,
    pub(crate) marks: Vec<Mark>,
    /// Offset just past the last content seen; where blocks end.
    end: usize,
}

impl Machine {
    pub fn line<'a, S: Sink<'a>>(&mut self, src: &Source<'a>, sink: &mut S) {
        if !src.shifts.is_empty() {
            sink.diagnostic(
                src.span(0, src.text.len()),
                Severity::Warning,
                "creole::invalid-utf8",
                "invalid UTF-8 replaced with U+FFFD",
            );
        }
        let end = trim_end(src.text).len();
        let text = &src.text[..end];
        if matches!(self.state, State::Nowiki { .. }) {
            self.end = src.pos(end);
            if text == "}}}" {
                self.close_block(sink);
            } else {
                sink.code_block_line(src.code_block_line());
            }
            return;
        }

        let bytes = text.as_bytes();
        let indent = skip_blanks(bytes, 0);
        match self.classify(text, indent) {
            Line::Blank => {
                self.close_block(sink);
                return;
            }
            Line::NowikiOpen => {
                self.close_block(sink);
                sink.start_code_block(src.pos(0));
                self.state = State::Nowiki { start: src.pos(0) };
            }
            Line::Heading(level) => {
                self.close_block(sink);
                let from = skip_blanks(bytes, indent + level);
                let content = trim_end(text[from..].trim_end_matches('='));
                let content =
                    (!content.is_empty()).then(|| (content, src.span(from, from + content.len())));
                sink.heading(level as u8, content, src.span(indent, end));
            }
            Line::Rule => {
                self.close_block(sink);
                sink.horizontal_rule(src.span(indent, end));
            }
            Line::TableRow => {
                if !matches!(self.state, State::Table) {
                    self.close_block(sink);
                    sink.start_table(src.pos(indent));
                    self.state = State::Table;
                }
                self.table_row(src, indent, end, sink);
            }
            Line::Item { ordered, count } => {
                self.list_item(src, indent, ordered, count, sink);
                self.start_paragraph(src, indent + count, end, sink);
            }
            Line::Term => {
                if matches!(self.state, State::Term | State::Desc) {
                    self.close_definition(sink);
                } else {
                    self.close_block(sink);
                    sink.start_definition_list(src.pos(indent));
                }
                sink.start_term(src.pos(indent));
                self.state = State::Term;
                self.definition_content(src, indent + 1, end, sink);
            }
            Line::Desc => {
                self.close_definition(sink);
                sink.start_desc(false, src.pos(indent));
                self.state = State::Desc;
                self.definition_content(src, indent + 1, end, sink);
            }
            Line::Quote { marker, count } => {
                let count = if count > MAX_NESTING {
                    too_deep(src.span(indent, indent + count), sink);
                    MAX_NESTING
                } else {
                    count
                };
                self.quote_level(src.pos(indent), marker, count, sink);
                self.start_paragraph(src, indent + count, end, sink);
            }
            Line::Text => match self.state {
                State::Term | State::Desc => {
                    if self.content {
                        sink.soft_break(Span::new(self.end, src.pos(indent)));
                    }
                    self.definition_content(src, indent, end, sink);
                }
                State::Paragraph | State::Blockquote { .. } | State::List(_) if self.content => {
                    sink.soft_break(Span::new(self.end, src.pos(indent)));
                    self.inline(src, indent, end, Stop::End, &mut Closers::default(), sink);
                }
                State::Blockquote { .. } | State::List(_) => {
                    self.start_paragraph(src, indent, end, sink);
                }
                _ => {
                    self.close_block(sink);
                    self.state = State::Paragraph;
                    self.start_paragraph(src, indent, end, sink);
                }
            },
        }
        self.end = src.pos(end);
    }

    pub fn finish<'a, S: Sink<'a>>(&mut self, sink: &mut S) {
        if let State::Nowiki { start, .. } = self.state {
            sink.diagnostic(
                Span::new(start, start + 3),
                Severity::Warning,
                "creole::unclosed-nowiki",
                "preformatted block is never closed",
            );
        }
        self.close_block(sink);
    }

    fn classify(&self, text: &str, indent: usize) -> Line {
        let bytes = text.as_bytes();
        let Some(&first) = bytes.get(indent) else {
            return Line::Blank;
        };
        // Creole 1.0 allows leading whitespace everywhere but here.
        if text == "{{{" {
            return Line::NowikiOpen;
        }
        let count = run(bytes, indent);
        match first {
            b'=' if count <= 6 => Line::Heading(count),
            b'-' if &text[indent..] == "----" => Line::Rule,
            b'|' => Line::TableRow,
            // Several markers only make an item right below another one;
            // elsewhere `**` starts bold text.
            b'*' | b'#' if count == 1 || matches!(self.state, State::List(_)) => Line::Item {
                ordered: first == b'#',
                count,
            },
            b';' => Line::Term,
            b':' if matches!(self.state, State::Term | State::Desc) => Line::Desc,
            b':' if indent == 0 => Line::Quote {
                marker: QuoteMarker::Colon,
                count,
            },
            b'>' => Line::Quote {
                marker: QuoteMarker::Angle,
                count,
            },
            _ => Line::Text,
        }
    }

    /// Open a paragraph for the rest of the line, unless that is blank.
    fn start_paragraph<'a, S: Sink<'a>>(
        &mut self,
        src: &Source<'a>,
        from: usize,
        end: usize,
        sink: &mut S,
    ) {
        let from = skip_blanks(&src.text.as_bytes()[..end], from);
        if from < end {
            sink.start_paragraph(src.pos(from));
            self.content = true;
            self.inline(src, from, end, Stop::End, &mut Closers::default(), sink);
        }
    }

    fn table_row<'a, S: Sink<'a>>(
        &mut self,
        src: &Source<'a>,
        indent: usize,
        end: usize,
        sink: &mut S,
    ) {
        let bytes = &src.text.as_bytes()[..end];
        let mut closers = Closers::default();
        sink.start_row(src.pos(indent));
        let mut i = indent;
        loop {
            let is_header = bytes.get(i + 1) == Some(&b'=');
            sink.start_cell(is_header, src.pos(i));
            let from = skip_blanks(bytes, i + 1 + usize::from(is_header));
            i = self.inline(src, from, end, Stop::Pipe, &mut closers, sink);
            self.close_marks(src.pos(i), sink);
            sink.end_cell(src.pos(i));
            // The row's last pipe is optional and starts no cell.
            if i + 1 >= end {
                break;
            }
        }
        sink.end_row(src.pos(end));
    }

    fn list_item<'a, S: Sink<'a>>(
        &mut self,
        src: &Source<'a>,
        indent: usize,
        ordered: bool,
        count: usize,
        sink: &mut S,
    ) {
        let start = src.pos(indent);
        if matches!(self.state, State::List(_)) {
            self.close_paragraph(sink);
        } else {
            self.close_block(sink);
            self.state = State::List(Vec::new());
        }
        let end = self.end;
        let State::List(levels) = &mut self.state else {
            unreachable!()
        };

        while let Some(top) = levels.last()
            && top.count > count
        {
            // An item between two levels belongs to the deeper one, which
            // keeps the tree independent of skipped levels.
            if levels.len() == 1 || levels[levels.len() - 2].count < count {
                break;
            }
            levels.pop();
            sink.end_list_item(end);
            sink.end_list(end);
        }
        let deepest = levels.len() == MAX_NESTING;
        match levels.last_mut() {
            Some(top) if top.count >= count || deepest => {
                if top.count < count {
                    too_deep(src.span(indent, indent + count), sink);
                } else {
                    top.count = count;
                }
                sink.end_list_item(end);
                if top.ordered != ordered {
                    top.ordered = ordered;
                    sink.end_list(end);
                    sink.start_list(ordered, start);
                }
            }
            _ => {
                levels.push(Level { ordered, count });
                sink.start_list(ordered, start);
            }
        }
        sink.start_list_item(start);
    }

    fn quote_level<'a, S: Sink<'a>>(
        &mut self,
        start: usize,
        marker: QuoteMarker,
        count: usize,
        sink: &mut S,
    ) {
        let mut depth = match self.state {
            State::Blockquote { marker: m, depth } if m == marker => {
                self.close_paragraph(sink);
                depth
            }
            _ => {
                self.close_block(sink);
                0
            }
        };
        while depth > count {
            sink.end_blockquote(self.end);
            depth -= 1;
        }
        while depth < count {
            sink.start_blockquote(marker, start);
            depth += 1;
        }
        self.state = State::Blockquote { marker, depth };
    }

    /// Inline content of the open term or description. A colon ends a term
    /// and starts its description.
    fn definition_content<'a, S: Sink<'a>>(
        &mut self,
        src: &Source<'a>,
        from: usize,
        end: usize,
        sink: &mut S,
    ) {
        let bytes = &src.text.as_bytes()[..end];
        let mut closers = Closers::default();
        let mut from = skip_blanks(bytes, from);
        if matches!(self.state, State::Term) && from < end {
            self.content |= bytes[from] != b':';
            let colon = self.inline(src, from, end, Stop::Colon, &mut closers, sink);
            if colon == end {
                return;
            }
            sink.end_term(src.pos(colon));
            sink.start_desc(true, src.pos(colon));
            self.state = State::Desc;
            self.content = false;
            from = skip_blanks(bytes, colon + 1);
        }
        if from < end {
            self.content = true;
            self.inline(src, from, end, Stop::End, &mut closers, sink);
        }
    }

    pub(crate) fn close_marks<'a, S: Sink<'a>>(&mut self, end: usize, sink: &mut S) {
        while let Some(mark) = self.marks.pop() {
            sink.end_mark(mark, end);
            sink.diagnostic(
                Span::new(end, end),
                Severity::Info,
                "creole::implicit-close",
                "inline markup ended by the end of its block",
            );
        }
    }

    fn close_paragraph<'a, S: Sink<'a>>(&mut self, sink: &mut S) {
        if self.content {
            self.close_marks(self.end, sink);
            sink.end_paragraph(self.end);
            self.content = false;
        }
    }

    fn close_definition<'a, S: Sink<'a>>(&mut self, sink: &mut S) {
        self.close_marks(self.end, sink);
        self.content = false;
        match self.state {
            State::Term => sink.end_term(self.end),
            _ => sink.end_desc(self.end),
        }
    }

    fn close_block<'a, S: Sink<'a>>(&mut self, sink: &mut S) {
        if matches!(self.state, State::Term | State::Desc) {
            self.close_definition(sink);
            sink.end_definition_list(self.end);
        } else {
            self.close_paragraph(sink);
        }
        match std::mem::take(&mut self.state) {
            State::None | State::Paragraph | State::Term | State::Desc => {}
            State::Blockquote { depth, .. } => {
                for _ in 0..depth {
                    sink.end_blockquote(self.end);
                }
            }
            State::List(levels) => {
                for _ in levels {
                    sink.end_list_item(self.end);
                    sink.end_list(self.end);
                }
            }
            State::Table => sink.end_table(self.end),
            State::Nowiki { .. } => sink.end_code_block(self.end),
        }
    }
}

pub(crate) fn too_deep<'a, S: Sink<'a>>(span: Span, sink: &mut S) {
    sink.diagnostic(
        span,
        Severity::Warning,
        "creole::nesting-limit",
        "nested too deeply; extra levels ignored",
    );
}
