//! Block parser: a state machine that takes one line at a time.
//!
//! The state is the stack of open containers and the open leaf block, as in
//! CommonMark's "parsing strategy" appendix. A line first continues the open
//! containers it can, then opens new ones, and what remains of it goes to the
//! leaf. What it finds goes to a [`Sink`].

use crate::MAX_NESTING;
use crate::ast::{
    Attribute, AttributeStyle, BlockForm, CodeFence, Diagnostic, QuizItemKind, Severity, Span,
};
use crate::content::{Content, Line};
use crate::inline::{self, Options};
use crate::scan::{self, Curly, HtmlEnd, Quiz};
use crate::settings::settings_entries;
use crate::sink::Sink;

/// Splits input held in memory into lines ended by LF, CR LF or CR.
#[derive(Default)]
pub(crate) struct LineSplitter {
    at: usize,
}

impl LineSplitter {
    pub fn next<'a>(&mut self, input: &'a [u8]) -> Option<(&'a [u8], usize)> {
        let start = self.at;
        let rest = input.get(start..).filter(|rest| !rest.is_empty())?;
        let len = line_len(rest).unwrap_or(rest.len());
        self.at = start + len + 1;
        if rest[len..].starts_with(b"\r\n") {
            self.at += 1;
        }
        Some((&rest[..len], start))
    }
}

/// Where the first line of `bytes` ends, if it does.
pub(crate) fn line_len(bytes: &[u8]) -> Option<usize> {
    bytes.iter().position(|&b| b == b'\n' || b == b'\r')
}

/// A position in a line. Tabs count as spaces up to the next multiple of four
/// columns, and can be consumed in part.
#[derive(Clone, Copy, Default)]
struct Cursor {
    pos: usize,
    column: usize,
    /// Columns left of a tab before `pos`.
    partial: usize,
}

impl Cursor {
    /// Columns of whitespace ahead.
    fn indent(self, text: &str) -> usize {
        let mut column = self.column;
        for b in text[self.pos..].bytes() {
            match b {
                b' ' => column += 1,
                b'\t' => column += 4 - column % 4,
                _ => break,
            }
        }
        self.partial + column - self.column
    }

    fn is_blank(self, text: &str) -> bool {
        text.as_bytes()[self.pos..]
            .iter()
            .all(|b| matches!(b, b' ' | b'\t'))
    }

    /// Consume up to `columns` columns of whitespace.
    fn skip_columns(&mut self, text: &str, mut columns: usize) {
        while columns > 0 {
            if self.partial > 0 {
                let step = columns.min(self.partial);
                self.partial -= step;
                columns -= step;
                continue;
            }
            match text.as_bytes().get(self.pos) {
                Some(b' ') => {
                    self.column += 1;
                    columns -= 1;
                }
                Some(b'\t') => {
                    let width = 4 - self.column % 4;
                    self.column += width;
                    self.partial = width;
                }
                _ => return,
            }
            self.pos += 1;
        }
    }

    fn skip_whitespace(&mut self, text: &str) {
        self.skip_columns(text, usize::MAX);
    }

    /// Consume `len` bytes that are not whitespace.
    fn skip_marker(&mut self, len: usize) {
        self.pos += len;
        self.column += len;
    }

    /// Append the rest of the line to `out`, with a split tab as spaces.
    fn push_rest(self, text: &str, out: &mut String) {
        out.extend(std::iter::repeat_n(' ', self.partial));
        out.push_str(&text[self.pos..]);
    }
}

enum Container {
    Blockquote(BlockForm),
    Special {
        /// Set for `A>` and the like.
        letter: Option<u8>,
        name: &'static str,
    },
    List {
        ordered: bool,
        marker: u8,
    },
    /// Continued by lines indented by this many columns.
    Item(usize),
    DefinitionList,
    Definition(usize),
    Footnote,
    /// Lines starting with `%`.
    Hint,
    /// Lines starting with `!`, after a question that takes a written answer.
    WrittenAnswer,
}

struct Open {
    container: Container,
    start: usize,
    has_children: bool,
}

/// A paragraph, or what continues like one. Its text is in
/// [`BlockParser::content`].
enum Text {
    /// Holds [`BlockParser::blank_from`] as of the paragraph's first line. The
    /// next line decides whether this is a paragraph or a definition list's
    /// term or a table's header, so only then does it become a child of
    /// something.
    Paragraph(usize),
    Quiz(QuizItemKind),
    Answer(String),
}

enum Leaf {
    None,
    Text {
        start: usize,
        kind: Text,
    },
    Fenced {
        start: usize,
        ch: u8,
        len: usize,
        indent: usize,
        language: Option<String>,
        meta: Option<String>,
        code: String,
        lines: usize,
    },
    Indented {
        start: usize,
        code: String,
    },
    Html {
        start: usize,
        end: HtmlEnd,
        html: String,
    },
    Table {
        start: usize,
        columns: usize,
    },
    Settings {
        start: usize,
        content: String,
        lines: usize,
    },
    /// Waits for the next line to show whether it is attached to a block.
    Attributes {
        attributes: Vec<Attribute>,
        span: Span,
    },
}

enum Start {
    /// The line has text.
    None,
    /// The whole line is consumed.
    Leaf,
    Container,
}

/// Where a block would start.
#[derive(Clone, Copy)]
struct Place {
    /// Containers that continue.
    keep: usize,
    /// The line could continue a paragraph.
    in_text: bool,
    /// That paragraph is directly in the innermost container.
    interrupts: bool,
}

/// `blank_from` when the previous line was not blank.
const NOT_BLANK: usize = usize::MAX;

pub(crate) struct BlockParser {
    stack: Vec<Open>,
    leaf: Leaf,
    content: Content,
    /// If the previous line was blank, the outermost container it was blank
    /// in: `>` is blank in the quote, not in what contains the quote.
    blank_from: usize,
    /// End of the last line that was not blank.
    end: usize,
    /// Nothing but settings so far.
    prologue: bool,
    options: Options,
    /// The last question takes a written answer.
    written: bool,
}

impl Default for BlockParser {
    fn default() -> Self {
        BlockParser {
            stack: Vec::new(),
            leaf: Leaf::None,
            content: Content::default(),
            blank_from: NOT_BLANK,
            end: 0,
            prologue: true,
            options: Options::default(),
            written: false,
        }
    }
}

fn warn(sink: &mut impl Sink, code: &'static str, message: impl Into<String>, span: Span) {
    sink.diagnostic(Diagnostic {
        span,
        severity: Severity::Warning,
        message: message.into(),
        code,
    });
}

impl BlockParser {
    /// Parse the next line.
    pub fn line(&mut self, line: &Line<'_>, sink: &mut impl Sink) {
        if line.is_lossy() {
            let span = Span::new(line.start, line.end);
            warn(sink, "markua::invalid-utf8", "invalid UTF-8 replaced", span);
        }
        let mut cursor = Cursor::default();
        if line.start == 0 && line.text.starts_with('\u{FEFF}') {
            cursor.pos = '\u{FEFF}'.len_utf8();
        }
        let blank = cursor.is_blank(&line.text);
        self.advance(line, cursor, sink);
        if !blank {
            self.end = line.end;
        }
    }

    /// Close everything at the end of the input.
    pub fn finish(&mut self, sink: &mut impl Sink) {
        self.close_to(0, sink);
    }

    fn advance(&mut self, line: &Line<'_>, mut cursor: Cursor, sink: &mut impl Sink) {
        let text = &*line.text;
        let (matched, blank_from) = self.match_containers(text, &mut cursor);
        let all = matched == self.stack.len();
        if all && self.continue_literal(line, cursor, sink) {
            self.blank_from = NOT_BLANK;
            return;
        }

        // Containers to keep. New ones are pushed after closing the others.
        let mut keep = matched;
        let mut opened = false;
        while !cursor.is_blank(text) {
            let in_text = !opened && matches!(self.leaf, Leaf::Text { .. });
            if cursor.indent(text) >= 4 {
                if in_text {
                    break;
                }
                self.indented_line(line, cursor, keep, opened, sink);
                self.blank_from = NOT_BLANK;
                return;
            }
            let mut at = cursor;
            let place = Place {
                keep,
                in_text,
                interrupts: in_text && all,
            };
            match self.block_start(line, &mut at, place, sink) {
                Start::None => break,
                Start::Leaf => {
                    self.blank_from = NOT_BLANK;
                    return;
                }
                Start::Container => {
                    cursor = at;
                    keep = self.stack.len();
                    opened = true;
                }
            }
        }

        if cursor.is_blank(text) {
            if !opened {
                self.blank_line(text, cursor, keep, sink);
                self.blank_from = blank_from;
                return;
            }
        } else {
            cursor.skip_whitespace(text);
            self.text_line(line, cursor.pos, keep, opened, sink);
        }
        self.blank_from = NOT_BLANK;
    }

    /// Consume the markers and indentation of the open containers. Returns how
    /// many continue, and the outermost one the rest of the line is directly
    /// in.
    fn match_containers(&self, text: &str, cursor: &mut Cursor) -> (usize, usize) {
        let mut outermost = 0;
        for (i, open) in self.stack.iter().enumerate() {
            let indent = cursor.indent(text);
            let mut at = *cursor;
            at.skip_whitespace(text);
            let rest = &text.as_bytes()[at.pos..];
            let blank = rest.is_empty();
            let marker = match open.container {
                Container::Blockquote(BlockForm::Prefix) if rest.first() == Some(&b'>') => 1,
                Container::Special {
                    letter: Some(letter),
                    ..
                } if scan::special_prefix(rest) == Some(letter) => 2,
                Container::Hint if scan::is_marked(rest, b'%') => 1,
                Container::WrittenAnswer if scan::is_marked(rest, b'!') => 1,
                Container::Blockquote(BlockForm::Prefix)
                | Container::Special {
                    letter: Some(_), ..
                }
                | Container::Hint
                | Container::WrittenAnswer => return (i, outermost),
                Container::Item(width) | Container::Definition(width) if indent >= width => {
                    cursor.skip_columns(text, width);
                    continue;
                }
                Container::Footnote if indent >= 4 => {
                    cursor.skip_columns(text, 4);
                    continue;
                }
                Container::Item(_) | Container::Definition(_) | Container::Footnote => {
                    if blank && open.has_children {
                        *cursor = at;
                        continue;
                    }
                    return (i, outermost);
                }
                Container::List { .. }
                | Container::DefinitionList
                | Container::Blockquote(BlockForm::Braces)
                | Container::Special { letter: None, .. } => continue,
            };
            if indent >= 4 {
                return (i, outermost);
            }
            at.skip_marker(marker);
            at.skip_columns(text, 1);
            *cursor = at;
            outermost = i;
        }
        (self.stack.len(), outermost)
    }

    /// Give the line to an open leaf that takes lines literally. `false` if
    /// there is none, or it does not continue.
    fn continue_literal(&mut self, line: &Line<'_>, cursor: Cursor, sink: &mut impl Sink) -> bool {
        let text = &*line.text;
        let trimmed = text[cursor.pos..].trim_matches([' ', '\t']);
        let closes_braces = matches!(self.leaf, Leaf::Html { .. })
            && cursor.indent(text) < 4
            && self.closed_by(trimmed).is_some();
        match &mut self.leaf {
            Leaf::Fenced {
                ch,
                len,
                indent,
                code,
                lines,
                ..
            } => {
                let close = scan::run(trimmed.as_bytes(), *ch);
                if cursor.indent(text) < 4 && close >= *len && close == trimmed.len() {
                    self.end = line.end;
                    self.close_leaf(true, false, sink);
                    return true;
                }
                let mut cursor = cursor;
                cursor.skip_columns(text, *indent);
                if *lines > 0 {
                    code.push('\n');
                }
                *lines += 1;
                cursor.push_rest(text, code);
                true
            }
            Leaf::Html { end, html, .. } => {
                if closes_braces || (*end == HtmlEnd::BlankLine && trimmed.is_empty()) {
                    return false;
                }
                html.push('\n');
                cursor.push_rest(text, html);
                if end.is_met(text) {
                    self.end = line.end;
                    self.close_leaf(true, false, sink);
                }
                true
            }
            Leaf::Settings { content, lines, .. } => {
                if text.trim_end() == "}" {
                    self.end = line.end;
                    self.close_leaf(true, false, sink);
                    return true;
                }
                if *lines > 0 {
                    content.push('\n');
                }
                *lines += 1;
                content.push_str(text);
                true
            }
            _ => false,
        }
    }

    // ── Block starts ─────────────────────────────────────────────────────────

    /// Try to start a block at `cursor`, which can have up to three columns of
    /// whitespace ahead. For containers, moves it past the marker.
    fn block_start(
        &mut self,
        line: &Line<'_>,
        cursor: &mut Cursor,
        place: Place,
        sink: &mut impl Sink,
    ) -> Start {
        let Place {
            keep,
            in_text,
            interrupts,
        } = place;
        let text = &*line.text;
        let base = *cursor;
        let indent = base.indent(text);
        cursor.skip_whitespace(text);
        let pos = cursor.pos;
        let trimmed = text[pos..].trim_end_matches([' ', '\t']);
        let b = trimmed.as_bytes();
        let start = line.src(pos);
        let span = Span::new(start, line.src(pos + trimmed.len()));

        if b[0] == b'>' {
            let form = BlockForm::Prefix;
            if !self.open(keep, Container::Blockquote(form), span, sink, |sink, at| {
                sink.start_blockquote(form, Vec::new(), at);
            }) {
                return Start::None;
            }
            cursor.skip_marker(1);
            cursor.skip_columns(text, 1);
            return Start::Container;
        }
        if let Some(letter) = scan::special_prefix(b)
            && let Some(name) = scan::special_block(letter)
        {
            let block = Container::Special {
                letter: Some(letter),
                name,
            };
            if !self.open(keep, block, span, sink, |sink, at| {
                sink.start_special_block(name, BlockForm::Prefix, Vec::new(), at);
            }) {
                return Start::None;
            }
            cursor.skip_marker(2);
            cursor.skip_columns(text, 1);
            return Start::Container;
        }
        if let Some(level) = scan::atx(b) {
            self.begin(keep, sink);
            let from = level + trimmed[level..].len()
                - trimmed[level..].trim_start_matches([' ', '\t']).len();
            let inner = &trimmed[from..];
            let unclosed = inner.trim_end_matches('#');
            let inner = if unclosed.is_empty() || unclosed.ends_with([' ', '\t']) {
                unclosed.trim_end_matches([' ', '\t'])
            } else {
                inner
            };
            self.content.clear();
            self.content
                .push_line(line, pos + from, pos + from + inner.len());
            self.heading(level as u8, false, 0, span, sink);
            return Start::Leaf;
        }
        if let Some(len) = scan::fence(b) {
            self.begin(keep, sink);
            let info = trimmed[len..].trim_start_matches([' ', '\t']);
            let (language, meta) = info.split_once([' ', '\t']).unwrap_or((info, ""));
            let value = |s: &str| (!s.is_empty()).then(|| scan::unescape(s));
            self.leaf = Leaf::Fenced {
                start,
                ch: b[0],
                len,
                indent,
                language: value(language),
                meta: value(meta.trim_start_matches([' ', '\t'])),
                code: String::new(),
                lines: 0,
            };
            return Start::Leaf;
        }
        if let Some(end) = scan::html_block(trimmed, in_text) {
            self.begin(keep, sink);
            let mut html = String::new();
            base.push_rest(text, &mut html);
            self.leaf = Leaf::Html { start, end, html };
            if end.is_met(trimmed) {
                self.end = line.end;
                self.close_leaf(true, false, sink);
            }
            return Start::Leaf;
        }
        if interrupts
            && matches!(
                self.leaf,
                Leaf::Text {
                    kind: Text::Paragraph(_),
                    ..
                }
            )
        {
            if let Some(level) = scan::setext(b) {
                return self.setext(level, span.end, sink);
            }
            if let Some(start) = self.table_start(line, trimmed, sink) {
                return start;
            }
            if self.definition(line, cursor, place, indent, sink) {
                return Start::Container;
            }
        } else if keep > 0
            && matches!(self.stack[keep - 1].container, Container::DefinitionList)
            && self.definition(line, cursor, place, indent, sink)
        {
            return Start::Container;
        }
        if scan::thematic_break(b) {
            self.begin(keep, sink);
            sink.horizontal_rule(b[0] as char, span);
            return Start::Leaf;
        }
        if trimmed == "^" {
            let attributes = vec![Attribute {
                key: "class".to_string(),
                value: "continued-para".to_string(),
                style: AttributeStyle::Caret,
            }];
            self.attributes(keep, attributes, span, sink);
            return Start::Leaf;
        }
        if b[0] == b'{' {
            if self.prologue && !in_text && self.stack.is_empty() && indent == 0 && trimmed == "{" {
                self.close_leaf(false, false, sink);
                self.leaf = Leaf::Settings {
                    start,
                    content: String::new(),
                    lines: 0,
                };
                return Start::Leaf;
            }
            if b.ends_with(b"}")
                && let Some(started) = self.curly(line, cursor, keep, trimmed, span, sink)
            {
                return started;
            }
        }
        if let Some((label, endnote, len)) = scan::footnote_definition(trimmed) {
            if !self.open(keep, Container::Footnote, span, sink, |sink, at| {
                sink.start_footnote_definition(label, endnote, at);
            }) {
                return Start::None;
            }
            cursor.skip_marker(len);
            cursor.skip_whitespace(text);
            return Start::Container;
        }
        if let Some((kind, len)) = scan::quiz(b)
            && self.in_quiz(keep)
        {
            let opened = match kind {
                Quiz::Hint => Some(self.open(keep, Container::Hint, span, sink, |sink, at| {
                    sink.start_quiz_hint(at);
                })),
                Quiz::Answer if len == 1 && self.written => {
                    Some(
                        self.open(keep, Container::WrittenAnswer, span, sink, |sink, at| {
                            sink.start_written_answer(at);
                        }),
                    )
                }
                _ => None,
            };
            if let Some(opened) = opened {
                if !opened {
                    return Start::None;
                }
                cursor.skip_marker(1);
                cursor.skip_columns(text, 1);
                return Start::Container;
            }
            if matches!(kind, Quiz::Question) {
                self.written = matches!(
                    &self.leaf,
                    Leaf::Attributes { attributes, .. } if scan::takes_written_answer(attributes)
                );
            }
            self.begin(keep, sink);
            let number = || trimmed[1..len].to_string();
            let kind = match kind {
                Quiz::Question => Text::Quiz(QuizItemKind::Question(number())),
                Quiz::Answer | Quiz::Hint => Text::Answer(number()),
                Quiz::Choice(letter) => Text::Quiz(QuizItemKind::Choice(letter)),
            };
            self.leaf = Leaf::Text { start, kind };
            self.content.clear();
            let from = pos + scan::skip_ws(trimmed, len);
            self.content.push_line(line, from, text.len().max(from));
            return Start::Leaf;
        }
        if let Some(marker) = scan::list_marker(b) {
            let empty = marker.len == b.len();
            if !(interrupts && (empty || marker.number.is_some_and(|n| n != 1)))
                && self.list_item(keep, &marker, span, sink)
            {
                let width = indent + skip_padding(text, cursor, marker.len);
                self.set_width(Container::Item(width));
                return Start::Container;
            }
        }
        Start::None
    }

    fn set_width(&mut self, container: Container) {
        if let Some(top) = self.stack.last_mut() {
            top.container = container;
        }
    }

    /// Whether `more` containers on top of `keep` exceed the nesting limit, so
    /// that their markers stay text.
    fn too_deep(&self, keep: usize, more: usize, span: Span, sink: &mut impl Sink) -> bool {
        let deep = keep + more > MAX_NESTING;
        if deep {
            warn(
                sink,
                "markua::nesting-limit",
                format!("blocks nest more than {MAX_NESTING} deep; the marker is kept as text"),
                span,
            );
        }
        deep
    }

    /// Whether the lines of questions and answers mean something in the first
    /// `keep` containers. In a hint or a long answer they are text.
    fn in_quiz(&self, keep: usize) -> bool {
        self.stack[..keep]
            .iter()
            .rev()
            .find_map(|open| match open.container {
                Container::Special { letter: None, name } => match name {
                    "quiz" | "exercise" => Some(true),
                    "answer" => Some(false),
                    _ => None,
                },
                Container::Hint | Container::WrittenAnswer => Some(false),
                _ => None,
            })
            .unwrap_or(false)
    }

    /// Open a container in the first `keep` ones, and have `start` tell the
    /// sink, given the offset. `false` if it would be too deep.
    fn open<S: Sink>(
        &mut self,
        keep: usize,
        container: Container,
        span: Span,
        sink: &mut S,
        start: impl FnOnce(&mut S, usize),
    ) -> bool {
        if self.too_deep(keep, 1, span, sink) {
            return false;
        }
        self.begin(keep, sink);
        start(sink, span.start);
        self.push_container(container, span.start);
        true
    }

    fn push_container(&mut self, container: Container, start: usize) {
        self.stack.push(Open {
            container,
            start,
            has_children: false,
        });
    }

    fn list_item(
        &mut self,
        keep: usize,
        marker: &scan::ListMarker,
        span: Span,
        sink: &mut impl Sink,
    ) -> bool {
        let ordered = marker.number.is_some();
        let continues = |open: Option<&Open>| {
            matches!(
                open,
                Some(Open {
                    container: Container::List { ordered: o, marker: m },
                    ..
                }) if *o == ordered && *m == marker.marker
            )
        };
        let more = 2 - usize::from(keep > 0 && continues(self.stack.get(keep - 1)));
        if self.too_deep(keep, more, span, sink) {
            return false;
        }
        self.close_for_child(keep, sink);
        if continues(self.stack.last()) {
            self.child(self.blank_from, sink);
        } else {
            self.leave_lists(sink);
            self.child(self.blank_from, sink);
            sink.start_list(ordered, marker.marker as char, span.start);
            self.push_container(
                Container::List {
                    ordered,
                    marker: marker.marker,
                },
                span.start,
            );
            self.child(NOT_BLANK, sink);
        }
        sink.start_list_item(marker.number, span.start);
        self.push_container(Container::Item(0), span.start);
        true
    }

    /// `: ` after a term, or after another definition of it.
    fn definition(
        &mut self,
        line: &Line<'_>,
        cursor: &mut Cursor,
        place: Place,
        indent: usize,
        sink: &mut impl Sink,
    ) -> bool {
        let text = &*line.text;
        let rest = &text.as_bytes()[cursor.pos..];
        if rest[0] != b':' || !rest.get(1).is_none_or(|b| matches!(b, b' ' | b'\t')) {
            return false;
        }
        let start = line.src(cursor.pos);
        let span = Span::new(start, line.end);
        if self.too_deep(place.keep, 2, span, sink) {
            return false;
        }
        if place.interrupts {
            let from = self.content.text.rfind('\n').map_or(0, |at| at + 1);
            let blank_from = self.split_paragraph(from, sink);
            let to = from + scan::trim_end(&self.content.text[from..]).len();
            let term = self.content.span(from, to);
            if !matches!(
                self.stack.last(),
                Some(Open {
                    container: Container::DefinitionList,
                    ..
                })
            ) {
                self.child(blank_from, sink);
                sink.start_definition_list(term.start);
                self.push_container(Container::DefinitionList, term.start);
            }
            sink.start_definition_term(term);
            inline::parse(&self.content, from, to, self.options, sink);
            sink.end_definition_term(term);
        } else {
            self.close_for_child(place.keep, sink);
        }
        let width = indent + skip_padding(text, cursor, 1);
        sink.start_definition(start);
        self.push_container(Container::Definition(width), start);
        true
    }

    fn setext(&mut self, level: u8, end: usize, sink: &mut impl Sink) -> Start {
        let Leaf::Text {
            kind: Text::Paragraph(blank_from),
            ..
        } = std::mem::replace(&mut self.leaf, Leaf::None)
        else {
            return Start::None;
        };
        self.leave_lists(sink);
        let len = self.content.text.len();
        let (from, blank_from) = self.link_definitions(blank_from, len, sink);
        if from == self.content.text.len() {
            return Start::None;
        }
        self.child(blank_from, sink);
        let span = Span::new(self.content.span(from, from + 1).start, end);
        self.heading(level, true, from, span, sink);
        Start::Leaf
    }

    fn heading(&self, level: u8, setext: bool, from: usize, span: Span, sink: &mut impl Sink) {
        let to = from + scan::trim_end(&self.content.text[from..]).len();
        sink.start_heading(level, setext, span);
        inline::parse(&self.content, from, to, self.options, sink);
        sink.end_heading(span);
    }

    /// A table starts if this is a delimiter row that fits the paragraph's
    /// last line.
    fn table_start(
        &mut self,
        line: &Line<'_>,
        trimmed: &str,
        sink: &mut impl Sink,
    ) -> Option<Start> {
        let alignments = scan::delimiter_row(trimmed)?;
        let from = self.content.text.rfind('\n').map_or(0, |at| at + 1);
        let header = &self.content.text[from..];
        let columns = alignments.len();
        if !(trimmed.contains('|') || header.contains('|'))
            || scan::table_cells(header).len() != columns
        {
            return None;
        }
        let blank_from = self.split_paragraph(from, sink);
        self.leave_lists(sink);
        self.child(blank_from, sink);
        let start = self.content.span(from, from + 1).start;
        sink.start_table(alignments, start);
        self.row(from, columns, true, sink);
        self.leaf = Leaf::Table { start, columns };
        self.end = line.end;
        Some(Start::Leaf)
    }

    /// Push the row in the content from `from` on.
    fn row(&self, from: usize, columns: usize, header: bool, sink: &mut impl Sink) {
        let to = from + scan::trim_end(&self.content.text[from..]).len();
        let row = &self.content.text[from..to];
        let span = self.content.span(from, to);
        let cells = scan::table_cells(row);
        if cells.len() > columns {
            warn(
                sink,
                "markua::excess-cells",
                "row has more cells than the header; Markua ignores the excess",
                span,
            );
        }
        sink.start_table_row(header, span);
        for (a, z) in cells {
            let cell = &row[a..z];
            let text = scan::trim(cell);
            // An empty cell's span covers the pipe before it.
            let outer = a.saturating_sub(1);
            let start = from + a + (cell.len() - cell.trim_start_matches([' ', '\t']).len());
            let end = start + text.len();
            let span = match text {
                "" => self.content.span(from + outer, from + z.max(outer + 1)),
                _ => self.content.span(start, end),
            };
            sink.start_table_cell(span);
            if text.contains("\\|") {
                let mut unescaped = Content::default();
                let mut at = start;
                while let Some(offset) = self.content.text[at..end].find("\\|") {
                    unescaped.push_from(&self.content, at, at + offset);
                    unescaped.push_from(&self.content, at + offset + 1, at + offset + 2);
                    at += offset + 2;
                }
                unescaped.push_from(&self.content, at, end);
                inline::parse(&unescaped, 0, unescaped.text.len(), self.options, sink);
            } else if !text.is_empty() {
                inline::parse(&self.content, start, end, self.options, sink);
            }
            sink.end_table_cell(span);
        }
        sink.end_table_row(span);
    }

    fn attributes(
        &mut self,
        keep: usize,
        attributes: Vec<Attribute>,
        span: Span,
        sink: &mut impl Sink,
    ) {
        for (i, attribute) in attributes.iter().enumerate() {
            if attribute
                .key
                .bytes()
                .any(|b| !(b.is_ascii_lowercase() || b == b'-' || b == b'_'))
            {
                warn(
                    sink,
                    "markua::attribute-key",
                    format!("attribute key `{}` is not lowercase", attribute.key),
                    span,
                );
            }
            if attributes[..i].iter().any(|a| a.key == attribute.key) {
                warn(
                    sink,
                    "markua::duplicate-attribute",
                    format!("only the first `{}` counts", attribute.key),
                    span,
                );
            }
        }
        let prologue = self.prologue;
        self.begin(keep, sink);
        self.prologue = prologue;
        self.leaf = Leaf::Attributes { attributes, span };
    }

    /// A line in curly braces. `None` if it opens a block too deep.
    fn curly(
        &mut self,
        line: &Line<'_>,
        cursor: &mut Cursor,
        keep: usize,
        trimmed: &str,
        span: Span,
        sink: &mut impl Sink,
    ) -> Option<Start> {
        match scan::curly(trimmed) {
            None => {
                warn(
                    sink,
                    "markua::malformed-braces",
                    "neither an attribute list nor a directive",
                    span,
                );
                self.begin(keep, sink);
                sink.malformed_braces(trimmed, span);
            }
            Some(Curly::Attributes(attributes)) => self.attributes(keep, attributes, span, sink),
            Some(Curly::Open(name, attributes)) => {
                let form = BlockForm::Braces;
                let opened = if name == "blockquote" {
                    self.open(keep, Container::Blockquote(form), span, sink, |sink, at| {
                        sink.start_blockquote(form, attributes, at);
                    })
                } else {
                    let block = Container::Special { letter: None, name };
                    self.open(keep, block, span, sink, |sink, at| {
                        sink.start_special_block(name, form, attributes, at);
                    })
                };
                if !opened {
                    return None;
                }
                // Nothing follows on the line, so it ends like an empty item.
                cursor.skip_marker(line.text.len() - cursor.pos);
                return Some(Start::Container);
            }
            Some(Curly::Close(name)) => {
                if let Some(index) = self.innermost(name, keep) {
                    self.close_to(index + 1, sink);
                    self.end = line.end;
                    self.close_container(true, sink);
                } else {
                    warn(
                        sink,
                        "markua::unmatched-close",
                        format!("there is no {{{name}}} block to close"),
                        span,
                    );
                    self.begin(keep, sink);
                    sink.directive(&format!("/{name}"), "", span);
                }
            }
            Some(Curly::Directive(keyword, argument)) => {
                if !scan::is_known_directive(keyword) {
                    warn(
                        sink,
                        "markua::unknown-directive",
                        format!("unknown directive `{keyword}`"),
                        span,
                    );
                }
                self.begin(keep, sink);
                if keyword == "pagebreak" && argument.is_empty() {
                    sink.page_break(span);
                } else {
                    sink.directive(keyword, argument, span);
                }
            }
        }
        Some(Start::Leaf)
    }

    /// The innermost `{name}` block among the first `keep` containers.
    fn innermost(&self, name: &str, keep: usize) -> Option<usize> {
        self.stack[..keep]
            .iter()
            .rposition(|open| match open.container {
                Container::Blockquote(BlockForm::Braces) => name == "blockquote",
                Container::Special {
                    letter: None,
                    name: n,
                } => n == name,
                _ => false,
            })
    }

    /// The open block that a `{/name}` line closes.
    fn closed_by(&self, line: &str) -> Option<usize> {
        if !line.starts_with("{/") {
            return None;
        }
        match scan::curly(line) {
            Some(Curly::Close(name)) => self.innermost(name, self.stack.len()),
            _ => None,
        }
    }

    // ── Lines of leaves ──────────────────────────────────────────────────────

    fn indented_line(
        &mut self,
        line: &Line<'_>,
        mut cursor: Cursor,
        keep: usize,
        opened: bool,
        sink: &mut impl Sink,
    ) {
        cursor.skip_columns(&line.text, 4);
        if !opened
            && self.stack.len() == keep
            && let Leaf::Indented { code, .. } = &mut self.leaf
        {
            code.push('\n');
            cursor.push_rest(&line.text, code);
            return;
        }
        self.begin(keep, sink);
        let mut code = String::new();
        cursor.push_rest(&line.text, &mut code);
        self.leaf = Leaf::Indented {
            start: line.src(cursor.pos),
            code,
        };
    }

    fn blank_line(&mut self, text: &str, mut cursor: Cursor, keep: usize, sink: &mut impl Sink) {
        if self.stack.len() > keep {
            self.close_to(keep, sink);
        } else if let Leaf::Indented { code, .. } = &mut self.leaf {
            cursor.skip_columns(text, 4);
            code.push('\n');
            cursor.push_rest(text, code);
        } else {
            self.close_leaf(false, false, sink);
        }
    }

    fn text_line(
        &mut self,
        line: &Line<'_>,
        pos: usize,
        keep: usize,
        opened: bool,
        sink: &mut impl Sink,
    ) {
        let len = line.text.len();
        if !opened {
            if let Leaf::Text { .. } = self.leaf {
                if !self.content.text.is_empty() {
                    self.content.push_newline(self.end);
                }
                self.content.push_line(line, pos, len);
                return;
            }
            if self.stack.len() == keep
                && let Leaf::Table { columns, .. } = self.leaf
            {
                self.content.clear();
                self.content.push_line(line, pos, len);
                self.row(0, columns, false, sink);
                return;
            }
        }
        self.close_for_child(keep, sink);
        while matches!(
            self.stack.last(),
            Some(Open {
                container: Container::List { .. },
                ..
            })
        ) {
            self.close_container(false, sink);
        }
        let mut blank_from = self.blank_from;
        if let Some(top) = self.stack.last_mut() {
            if !(top.has_children || matches!(top.container, Container::DefinitionList)) {
                blank_from = NOT_BLANK;
            }
            top.has_children = true;
        }
        self.prologue = false;
        self.leaf = Leaf::Text {
            start: line.src(pos),
            kind: Text::Paragraph(blank_from),
        };
        self.content.clear();
        self.content.push_line(line, pos, len);
    }

    // ── Closing ──────────────────────────────────────────────────────────────

    /// Close what has to be closed before a child is added to the first `keep`
    /// containers.
    fn close_for_child(&mut self, keep: usize, sink: &mut impl Sink) {
        if self.stack.len() > keep {
            self.close_to(keep, sink);
        } else {
            self.close_leaf(false, true, sink);
        }
    }

    /// Prepare for a new block in the first `keep` containers.
    fn begin(&mut self, keep: usize, sink: &mut impl Sink) {
        self.close_for_child(keep, sink);
        self.leave_lists(sink);
        self.child(self.blank_from, sink);
    }

    /// Lists only contain items and definitions, so any other block ends them.
    fn leave_lists(&mut self, sink: &mut impl Sink) {
        while matches!(
            self.stack.last(),
            Some(Open {
                container: Container::List { .. } | Container::DefinitionList,
                ..
            })
        ) {
            self.close_container(false, sink);
        }
    }

    /// Register a child of the innermost container.
    fn child(&mut self, blank_from: usize, sink: &mut impl Sink) {
        self.prologue = false;
        let index = self.stack.len().wrapping_sub(1);
        if let Some(top) = self.stack.last_mut() {
            if top.has_children
                && blank_from != NOT_BLANK
                && index >= blank_from
                && matches!(top.container, Container::Item(_) | Container::List { .. })
            {
                sink.blank_line();
            }
            top.has_children = true;
        }
    }

    fn close_to(&mut self, keep: usize, sink: &mut impl Sink) {
        self.close_leaf(false, false, sink);
        while self.stack.len() > keep {
            self.close_container(false, sink);
        }
    }

    /// Close the innermost container. `explicit` if by its closing line.
    fn close_container(&mut self, explicit: bool, sink: &mut impl Sink) {
        let Some(open) = self.stack.pop() else {
            return;
        };
        let span = Span::new(open.start, self.end.max(open.start));
        let braces = match open.container {
            Container::Blockquote(BlockForm::Braces) => Some("blockquote"),
            Container::Special { letter: None, name } => Some(name),
            _ => None,
        };
        if let Some(name) = braces
            && !explicit
        {
            warn(
                sink,
                "markua::unclosed-block",
                format!("{{{name}}} has no {{/{name}}}"),
                span,
            );
        }
        match open.container {
            Container::Blockquote(_) => sink.end_blockquote(span),
            Container::Special { .. } => sink.end_special_block(span),
            Container::List { .. } => sink.end_list(span),
            Container::Item(_) => sink.end_list_item(span),
            Container::DefinitionList => sink.end_definition_list(span),
            Container::Definition(_) => sink.end_definition(span),
            Container::Footnote => sink.end_footnote_definition(span),
            Container::Hint => sink.end_quiz_hint(span),
            Container::WrittenAnswer => sink.end_written_answer(span),
        }
    }

    /// Close the open leaf. `explicit` if by its closing delimiter;
    /// `followed` if the next block comes right after it.
    fn close_leaf(&mut self, explicit: bool, followed: bool, sink: &mut impl Sink) {
        let end = self.end;
        let span = |start: usize| Span::new(start, end.max(start));
        match std::mem::replace(&mut self.leaf, Leaf::None) {
            Leaf::None => {}
            Leaf::Text { start, kind } => match kind {
                Text::Paragraph(blank_from) => {
                    let to = self.content.text.len();
                    self.paragraph(blank_from, to, sink);
                }
                Text::Quiz(kind) => {
                    let to = scan::trim_end(&self.content.text).len();
                    sink.start_quiz_item(kind, span(start));
                    inline::parse(&self.content, 0, to, self.options, sink);
                    sink.end_quiz_item(span(start));
                }
                Text::Answer(points) => {
                    let content = scan::trim_end(&self.content.text);
                    sink.quiz_answer(points, content, span(start));
                }
            },
            Leaf::Fenced {
                start,
                ch,
                language,
                meta,
                code,
                ..
            } => {
                if !explicit {
                    warn(
                        sink,
                        "markua::unclosed-fence",
                        "code block is not closed",
                        span(start),
                    );
                }
                let fence = match ch {
                    b'~' => CodeFence::Tilde,
                    _ => CodeFence::Backtick,
                };
                sink.code_block(language, meta, fence, &code, span(start));
            }
            Leaf::Indented { start, code } => {
                let code = trim_blank_lines(&code);
                sink.code_block(None, None, CodeFence::Indented, code, span(start));
            }
            Leaf::Html { start, html, .. } => {
                sink.html_block(trim_blank_lines(&html), span(start));
            }
            Leaf::Table { start, .. } => sink.end_table(span(start)),
            Leaf::Settings { start, content, .. } => {
                if !explicit {
                    warn(
                        sink,
                        "markua::unclosed-settings",
                        "document settings are not closed",
                        span(start),
                    );
                }
                self.options.set_all(&settings_entries(&content));
                sink.settings(content, span(start));
            }
            Leaf::Attributes { attributes, span } => {
                if !followed {
                    if self.prologue && self.stack.is_empty() {
                        // Of duplicate keys, the first counts.
                        for Attribute { key, value, .. } in attributes.iter().rev() {
                            self.options.set(key, value);
                        }
                    } else {
                        warn(
                            sink,
                            "markua::detached-attributes",
                            "attribute list applies to nothing",
                            span,
                        );
                    }
                }
                sink.block_attributes(attributes, followed, span);
            }
        }
    }

    /// Take the open paragraph. If its last line, from `from`, is not all of
    /// it, the rest becomes a paragraph. Returns `blank_from` for that line.
    fn split_paragraph(&mut self, from: usize, sink: &mut impl Sink) -> usize {
        let blank_from = match std::mem::replace(&mut self.leaf, Leaf::None) {
            Leaf::Text {
                kind: Text::Paragraph(blank_from),
                ..
            } => blank_from,
            _ => NOT_BLANK,
        };
        if from == 0 {
            return blank_from;
        }
        self.paragraph(blank_from, from, sink);
        NOT_BLANK
    }

    /// Push the content up to `to` as link definitions and a paragraph.
    fn paragraph(&mut self, blank_from: usize, to: usize, sink: &mut impl Sink) {
        self.leave_lists(sink);
        let (from, blank_from) = self.link_definitions(blank_from, to, sink);
        if from >= to {
            return;
        }
        let to = from + scan::trim_end(&self.content.text[from..to]).len();
        self.child(blank_from, sink);
        let span = self.content.span(from, to);
        sink.start_paragraph(span);
        inline::parse(&self.content, from, to, self.options, sink);
        sink.end_paragraph(span);
    }

    /// Push the link definitions the content up to `to` starts with. Returns where they
    /// end, and `blank_from` for what follows.
    fn link_definitions(
        &mut self,
        mut blank_from: usize,
        to: usize,
        sink: &mut impl Sink,
    ) -> (usize, usize) {
        let mut from = 0;
        while let Some(definition) = scan::link_definition(&self.content.text[from..to]) {
            self.child(blank_from, sink);
            blank_from = NOT_BLANK;
            sink.link_definition(
                definition.label,
                definition.url,
                definition.title,
                self.content.span(from, from + definition.end),
            );
            from += definition.next;
        }
        (from, blank_from)
    }
}

/// Trailing blank lines are not part of a block.
fn trim_blank_lines(text: &str) -> &str {
    let mut len = text.len();
    while let Some(at) = text[..len].rfind('\n')
        && text[at..len].bytes().all(scan::is_ws)
    {
        len = at;
    }
    &text[..len]
}

/// Move past a marker of `len` columns and the whitespace after it. Returns
/// the width of both, by which the following lines have to be indented.
fn skip_padding(text: &str, cursor: &mut Cursor, len: usize) -> usize {
    cursor.skip_marker(len);
    let space = cursor.indent(text);
    if cursor.is_blank(text) {
        cursor.skip_whitespace(text);
        return len + 1;
    }
    // Five or more columns are one and an indented code block.
    let padding = if space >= 5 { 1 } else { space };
    cursor.skip_columns(text, padding);
    len + padding
}
