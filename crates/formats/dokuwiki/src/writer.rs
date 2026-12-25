//! Streaming DokuWiki writer.
//!
//! ```
//! use dokuwiki::{Event, Writer};
//!
//! let mut w = Writer::new(Vec::new());
//! w.write_event(Event::StartHeading { level: 1 });
//! w.write_event(Event::Text("Hello".into()));
//! w.write_event(Event::EndHeading);
//! assert_eq!(w.finish(), b"====== Hello ======\n");
//! ```

use std::io::{self, Write};

use crate::ast::{Align, LinkSyntax, Separator};
use crate::events::Event;
use crate::scan::{Atom, Mode, is_atom, is_blank, is_url_punct, joins};

/// Output is passed to the sink in pieces of about this size.
const FLUSH_AT: usize = 4096;

/// How much of the text before the current position is kept to see what it may join.
const TAIL: usize = 40;

/// Shows nothing, but separates what is around it. See also [`Writer::guard`].
const GUARD: &str = "%%%%";

struct Cell {
    is_header: bool,
    empty: bool,
    align: Option<Align>,
    colspan: usize,
}

struct Row {
    is_header: bool,
    closed_by: Option<Separator>,
    empty: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    /// `marked` is false inside a footnote in another quote, where DokuWiki has no quotes.
    Quote {
        marked: bool,
    },
    Paragraph,
    ListItem,
    Cell,
    Footnote,
    /// `written` is false for a format inside itself, which DokuWiki can't express.
    Format {
        mode: Mode,
        written: bool,
    },
}

/// What a footnote suspends.
struct Suspended {
    lists: Vec<bool>,
    row: Option<Row>,
    cell: Option<Cell>,
    first_block: bool,
}

struct Link {
    syntax: LinkSyntax,
    labeled: bool,
    /// Brackets at the end of the target, which can only stay as they are without a label.
    brackets: usize,
}

/// A line of a paragraph that may be read as a headline.
#[derive(Default)]
struct Line {
    len: usize,
    first: [u8; 2],
    last: [u8; 2],
    blank: bool,
}

/// Writes events as DokuWiki text. Memory use is bounded by the nesting depth and the largest
/// event.
///
/// Where the output would be read differently, an empty `%%%%` separates two constructs, or
/// another syntax is used:
///
/// - a link target or image source has `|`, `]]` and `}}` percent-encoded; in labels and titles
///   the brackets are spaced out
/// - code containing its closing tag is written with the other of `<code>` and `<file>`, and if
///   it contains both, indented, or as `''%%lines%%''` in list items and table cells
/// - code lines starting with `>` in a quote get a blank before them, which changes the code
/// - formats inside themselves are left out, footnotes inside footnotes are put in parentheses
///
/// Not checked: markup inside an [`Event::Text`] (see [`Inline::literal`](crate::Inline::literal)),
/// closing tags in raw content, `>` in code names, and events in places DokuWiki doesn't have them.
pub struct Writer<W: Write> {
    sink: W,
    out: String,
    error: Option<io::Error>,
    /// The output so far ends in a line end, or is empty.
    at_line_start: bool,
    /// The last byte written.
    last: u8,
    /// Nothing precedes the next block in its container.
    first_block: bool,
    /// In a footnote, the last thing was a block. DokuWiki may have taken the line end after it
    /// for a part of it, so another block needs a line end of its own.
    after_block: bool,
    /// The last block was code, whose line isn't finished.
    after_code: bool,
    /// A paragraph after code has begun, but not on which line.
    paragraph_after_code: bool,
    open: Vec<Open>,
    suspended: Vec<Suspended>,
    quote_depth: usize,
    /// Type of each open list.
    lists: Vec<bool>,
    row: Option<Row>,
    cell: Option<Cell>,
    heading: Option<u8>,
    link: Option<Link>,
    /// The parser drops blanks here, so one can be added to keep what follows from starting a
    /// block.
    at_content_line_start: bool,
    /// At the start of a list item or table cell, where blanks aren't content either.
    at_content_start: bool,
    /// The last thing written was this opening delimiter.
    after_opener: Option<Mode>,
    line: Option<Line>,
    /// The end of the output as far as it can join what follows: one byte, then an atom up to
    /// `token`, then text.
    tail: String,
    token: usize,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            out: String::new(),
            error: None,
            at_line_start: true,
            last: b'\n',
            first_block: true,
            after_block: false,
            after_code: false,
            paragraph_after_code: false,
            open: Vec::new(),
            suspended: Vec::new(),
            quote_depth: 0,
            lists: Vec::new(),
            row: None,
            cell: None,
            heading: None,
            link: None,
            at_content_line_start: false,
            at_content_start: false,
            after_opener: None,
            line: None,
            tail: " ".to_string(),
            token: 1,
        }
    }

    /// Write one event. After an I/O error nothing more is written; [`Self::try_finish`] returns
    /// the error.
    pub fn write_event(&mut self, event: Event<'_>) {
        self.event(event);
        if self.out.len() >= FLUSH_AT {
            self.flush();
        }
    }

    /// Write what is buffered and return the sink, ignoring I/O errors.
    pub fn finish(mut self) -> W {
        self.end();
        self.sink
    }

    /// Write what is buffered and return the sink, or the first I/O error.
    pub fn try_finish(mut self) -> io::Result<W> {
        self.end();
        match self.error {
            Some(error) => Err(error),
            None => Ok(self.sink),
        }
    }

    fn end(&mut self) {
        if self.after_code && !self.at_line_start {
            self.put("\n");
        }
        self.flush();
    }

    fn flush(&mut self) {
        if self.error.is_none() {
            self.error = self.sink.write_all(self.out.as_bytes()).err();
        }
        self.out.clear();
    }

    /// Append `s`, starting each line inside a blockquote with its prefix.
    fn put(&mut self, s: &str) {
        for line in s.split_inclusive('\n') {
            if self.at_line_start && self.quote_depth > 0 {
                self.out.extend(std::iter::repeat_n('>', self.quote_depth));
                if line != "\n" {
                    self.out.push(' ');
                    if line.starts_with('>') {
                        self.out.push(' ');
                    }
                }
            }
            self.out.push_str(line);
            self.at_line_start = line.ends_with('\n');
        }
        if let Some(&last) = s.as_bytes().last() {
            self.last = last;
        }
        if let Some(line) = &mut self.line {
            for &c in s.as_bytes() {
                if is_blank(c) {
                    line.blank = true;
                    continue;
                }
                if line.len < 2 {
                    line.first[line.len] = c;
                }
                line.last = [if line.blank { b' ' } else { line.last[1] }, c];
                line.blank = false;
                line.len += 1;
            }
            if s.contains('\n') || (line.len >= 2 && line.first != *b"==") {
                self.line = None;
            }
        }
    }

    // -- What is around ------------------------------------------------------

    /// The innermost container that is part of the output.
    fn top(&self) -> Option<Open> {
        self.open
            .iter()
            .rev()
            .find(|open| !matches!(open, Open::Format { written: false, .. }))
            .copied()
    }

    /// Whether the next block stands on its own, not among inline content.
    fn at_block_level(&self) -> bool {
        matches!(self.top(), None | Some(Open::Quote { .. }))
    }

    fn in_format(&self, mode: Mode) -> bool {
        self.open.contains(&Open::Format {
            mode,
            written: true,
        })
    }

    /// Whether `))` would end a footnote here. Lists, tables and quotes in it hide them.
    fn in_footnote_text(&self) -> bool {
        self.open
            .iter()
            .rev()
            .find(|open| !matches!(open, Open::Format { .. }))
            == Some(&Open::Footnote)
    }

    fn after_text(&self) -> bool {
        self.tail.len() > self.token
    }

    // -- Joining -------------------------------------------------------------

    fn previous(&self) -> char {
        if self.last.is_ascii() && !self.at_line_start {
            char::from(self.last)
        } else {
            ' '
        }
    }

    /// What was written can't be extended by what follows.
    fn settle(&mut self) {
        self.tail.clear();
        self.tail.push(self.previous());
        self.token = 1;
        self.after_opener = None;
    }

    fn guard(&mut self) {
        self.start_inline(GUARD);
        // `%` would join another one, or a URL.
        self.put(if self.last == b'%' || self.token > 1 {
            "<nowiki></nowiki>"
        } else {
            GUARD
        });
        self.settle();
    }

    /// Prepare for inline content starting with `s`.
    fn start_inline(&mut self, s: &str) {
        let mut at_line_start = std::mem::take(&mut self.at_content_line_start);
        if std::mem::take(&mut self.paragraph_after_code) {
            if s.starts_with("==") && self.quote_depth == 0 {
                // On a line of its own this may be a headline.
                self.put(" ");
                self.after_code = false;
                at_line_start = false;
            } else {
                self.begin_block();
            }
        }
        if at_line_start {
            self.line =
                (self.top() == Some(Open::Paragraph) && self.quote_depth == 0).then(Line::default);
            if s.starts_with(['>', '^', '|', '-']) {
                self.put(" ");
            }
        }
        self.at_content_start = false;
        self.after_block = false;
        if let Some(cell) = &mut self.cell {
            cell.empty = false;
        }
    }

    /// Write a construct that starts with `source`. `head` stands for all of it.
    fn token(&mut self, source: &str, head: &str) {
        self.start_inline(source);
        if joins(&self.tail, self.token, head, false) {
            self.guard();
        }
        self.put(source);
        self.settle();
    }

    /// Write a construct that is recognized by the characters around it.
    fn atom(&mut self, source: &str) {
        self.start_inline(source);
        if joins(&self.tail, self.token, source, true) {
            self.guard();
        }
        self.tail.clear();
        self.tail.push(self.previous());
        self.tail.push_str(source);
        self.token = self.tail.len();
        self.after_opener = None;
        self.put(source);
    }

    fn text(&mut self, s: &str) {
        let s = if self.at_content_line_start || self.at_content_start {
            s.trim_start_matches([' ', '\t'])
        } else {
            s
        };
        let Some(&first) = s.as_bytes().first() else {
            return;
        };
        let row_spanning = self.at_content_start
            && self.top() == Some(Open::Cell)
            && self.row.as_ref().is_some_and(|row| row.closed_by.is_some())
            && s.trim_end() == ":::";
        self.start_inline(s);

        let after_opener = self.after_opener.is_some_and(|mode| {
            is_blank(first) || (mode.is_symmetric() && first == mode.delimiters().0.as_bytes()[0])
        });
        let footnote = self.in_footnote_text();
        let doubled = self.after_text()
            && ((first == self.last
                && (b"*/_'%[{(\\~".contains(&first) || (footnote && first == b')')))
                || (self.last == b'<' && (first.is_ascii_alphabetic() || first == b'/')));
        let head = &s[..s.floor_char_boundary(TAIL)];
        if row_spanning || after_opener || doubled || joins(&self.tail, self.token, head, false) {
            self.guard();
        }

        let cell = self.top() == Some(Open::Cell);
        let mut rest = s;
        while let Some(at) = rest.bytes().enumerate().position(|(i, c)| match c {
            b'|' | b'^' => cell,
            b')' => footnote && rest[i + 1..].starts_with(')'),
            _ => false,
        }) {
            if rest.as_bytes()[at] == b')' {
                self.put_text(&rest[..=at]);
                self.guard();
            } else {
                self.put_text(&rest[..at]);
                self.nowiki(&rest[at..=at], false);
            }
            rest = &rest[at + 1..];
        }
        self.put_text(rest);
    }

    fn put_text(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        self.after_opener = None;
        self.put(s);
        if !s.bytes().all(is_url_punct) {
            self.token = 1;
        }
        self.tail.push_str(s);
        if self.token == 1 && self.tail.len() > 2 * TAIL {
            let at = self.tail.floor_char_boundary(self.tail.len() - TAIL);
            let before = self.tail[..at].chars().next_back().filter(char::is_ascii);
            let mut tail = before.unwrap_or(' ').to_string();
            tail.push_str(&self.tail[at..]);
            self.tail = tail;
        }
    }

    fn nowiki(&mut self, content: &str, tag: bool) {
        const CLOSE: &str = "</nowiki>";
        let percent = !content.contains("%%") && !content.ends_with('%');
        if percent && (!tag || content.contains(CLOSE)) {
            self.token("%%", GUARD);
            self.put(content);
            self.put("%%");
        } else {
            // Neither form holds its own closer, so it is split across two of them.
            let mut rest = content;
            loop {
                let end = rest.find(CLOSE).map_or(rest.len(), |at| at + 1);
                self.token("<nowiki>", "<nowiki></nowiki>");
                self.put(&rest[..end]);
                self.put(CLOSE);
                rest = &rest[end..];
                if rest.is_empty() {
                    break;
                }
            }
        }
        self.settle();
    }

    fn start_format(&mut self, mode: Mode) {
        let written = !self.in_format(mode);
        if written {
            let delimiter = mode.delimiters().0;
            // Assume a letter follows, which is most likely to extend what precedes.
            self.token(delimiter, &format!("{delimiter}a"));
            self.after_opener = Some(mode);
        }
        self.open.push(Open::Format { mode, written });
    }

    fn end_format(&mut self) {
        let Some(Open::Format { mode, written }) = self.open.pop() else {
            return;
        };
        if !written {
            return;
        }
        let delimiter = mode.delimiters().1;
        let symmetric = mode.is_symmetric();
        if (symmetric && self.after_opener.is_some())
            || self.at_line_start
            || is_blank(self.last)
            || (symmetric && self.after_text() && self.last == delimiter.as_bytes()[0])
            || joins(&self.tail, self.token, delimiter, false)
        {
            self.guard();
        }
        self.put(delimiter);
        self.settle();
    }

    fn soft_break(&mut self) {
        if self.heading.is_some() || self.link.is_some() {
            self.put(" ");
            return;
        }
        match self.top() {
            Some(Open::Paragraph | Open::Footnote | Open::Format { .. }) => {}
            // A line end would end the list item or table cell.
            _ => return self.text(" "),
        }
        if self.paragraph_after_code {
            return;
        }
        if self.at_content_line_start {
            // Another line end would end the paragraph.
            if std::mem::take(&mut self.after_block) {
                self.blank_line();
            }
            return;
        }
        if self.after_opener.is_some_and(|mode| mode.is_symmetric()) {
            self.guard();
        }
        self.end_line();
        self.put("\n");
        self.at_content_line_start = true;
        self.settle();
    }

    /// Keep the line of a paragraph from being a headline.
    fn end_line(&mut self) {
        if let Some(line) = self.line.take()
            && line.len >= 5
            && line.first == *b"=="
            && line.last == *b"=="
        {
            self.guard();
        }
    }

    // -- Blocks --------------------------------------------------------------

    /// Separate the next block from the previous one.
    fn begin_block(&mut self) {
        self.after_code = false;
        if !self.at_line_start {
            self.put("\n");
        }
        if self.top() == Some(Open::Footnote) {
            if std::mem::take(&mut self.after_block) {
                self.blank_line();
            }
        } else {
            if !self.first_block {
                self.put("\n");
            }
            self.first_block = false;
        }
        self.at_content_line_start = false;
        if let Some(cell) = &mut self.cell {
            cell.empty = false;
        }
    }

    fn end_block(&mut self) {
        if self.top() == Some(Open::Footnote) {
            self.after_block = true;
            self.at_content_line_start = true;
        }
        self.settle();
    }

    /// End a line in a footnote without text. An empty line would keep the formats around the
    /// footnote from closing.
    fn blank_line(&mut self) {
        let in_format = self
            .open
            .iter()
            .any(|open| matches!(open, Open::Format { written: true, .. }));
        if in_format {
            self.put(GUARD);
        }
        self.put("\n");
    }

    fn put_code(&mut self, open: &str, content: &str, close: &str) {
        let block = self.at_block_level();
        if block {
            self.begin_block();
            self.put(open);
        } else {
            self.token(open, "<code></code>");
        }
        self.put(content);
        self.put(close);
        self.settle();
        self.after_code = block;
    }

    fn code(
        &mut self,
        tag: &str,
        language: Option<&str>,
        filename: Option<&str>,
        options: Option<&str>,
        content: &str,
    ) {
        let other = if tag == "code" { "file" } else { "code" };
        let Some(tag) = [tag, other]
            .into_iter()
            .find(|tag| !content.contains(&format!("</{tag}>")))
        else {
            if self.at_block_level() || self.top() == Some(Open::Footnote) {
                self.preformatted(content);
            } else {
                for (i, line) in content.split('\n').enumerate() {
                    if i > 0 {
                        self.token("\\\\ ", "\\\\ ");
                    }
                    self.start_format(Mode::Code);
                    self.nowiki(line, false);
                    self.end_format();
                }
            }
            return;
        };
        let mut open = format!("<{tag}");
        if language.is_some() || filename.is_some() {
            open.push(' ');
            open.push_str(language.unwrap_or("-"));
        }
        for part in [filename, options].into_iter().flatten() {
            open.push(' ');
            open.push_str(part);
        }
        open.push_str(">\n");
        self.put_code(&open, content, &format!("\n</{tag}>"));
    }

    fn preformatted(&mut self, content: &str) {
        self.begin_block();
        if content.starts_with(['*', '-']) {
            // Only the first line of the block would be taken for a list item.
            self.put("  \n");
        }
        for line in content.split('\n') {
            self.put("  ");
            self.put(line);
            self.put("\n");
        }
        self.end_block();
    }

    fn end_cell(&mut self) {
        let Some(cell) = self.cell.take() else {
            return;
        };
        let blanks = if self.after_text() {
            self.tail.len() - self.tail.trim_end_matches([' ', '\t']).len()
        } else {
            0
        };
        // Two blanks before the separator align the cell.
        match cell.align {
            Some(Align::Left | Align::Center) => self.put("  "),
            Some(Align::Right) | None if cell.empty => {}
            Some(Align::Right) | None => {
                if blanks > 1 {
                    self.guard();
                }
                if blanks != 1 {
                    self.put(" ");
                }
            }
        }
        for _ in 1..cell.colspan {
            self.put(if cell.is_header { "^" } else { "|" });
        }
        self.settle();
    }

    // -- Links and images ----------------------------------------------------

    fn start_link(&mut self, url: &str, syntax: LinkSyntax) {
        let (syntax, brackets) = match syntax {
            LinkSyntax::Bare if is_atom(url, Atom::Bare) => {
                self.atom(url);
                (syntax, 0)
            }
            LinkSyntax::Email if is_atom(&format!("<{url}>"), Atom::Email) => {
                self.atom(&format!("<{url}>"));
                (syntax, 0)
            }
            _ => {
                let target = url.trim_end_matches(']');
                self.token("[[", "[[x]]");
                self.put(&target.replace('|', "%7C").replace("]]", "%5D%5D"));
                (LinkSyntax::Bracket, url.len() - target.len())
            }
        };
        self.link = Some(Link {
            syntax,
            labeled: false,
            brackets,
        });
    }

    fn link_label(&mut self, event: Event<'_>) {
        let Some(link) = &mut self.link else {
            return;
        };
        if link.syntax != LinkSyntax::Bracket {
            return;
        }
        if !std::mem::replace(&mut link.labeled, true) {
            let brackets = match link.brackets {
                1 => "]".to_string(),
                n => "%5D".repeat(n),
            };
            self.put(&brackets);
            self.put("|");
        }
        match event {
            Event::Text(s) => {
                if s.starts_with("{{") && s.ends_with("}}") {
                    self.put(" ");
                }
                let end = s.trim_end_matches(']').len();
                self.put(&s[..end].replace("]]", "] ]"));
                self.put(&s[end..]);
            }
            Event::InlineImage {
                url,
                params,
                alt,
                align,
            } => {
                let image = image_source(&url, params.as_deref(), alt.as_deref(), align);
                self.put(&image.replace("]]", "] ]"));
            }
            Event::SoftBreak => self.soft_break(),
            _ => {}
        }
    }

    fn end_link(&mut self) {
        let Some(link) = self.link.take() else {
            return;
        };
        if link.syntax != LinkSyntax::Bracket {
            return;
        }
        if !link.labeled {
            self.put(&"]".repeat(link.brackets));
        }
        self.put("]]");
        // Further brackets would become part of the link.
        self.tail = " [[x]]".to_string();
        self.token = self.tail.len();
    }

    fn event(&mut self, event: Event<'_>) {
        if self.link.is_some() && !matches!(event, Event::EndLink) {
            return self.link_label(event);
        }
        match event {
            Event::StartParagraph => {
                if self.after_code {
                    self.paragraph_after_code = true;
                } else {
                    self.begin_block();
                }
                self.open.push(Open::Paragraph);
                self.at_content_line_start = true;
                self.settle();
            }
            Event::EndParagraph => {
                self.end_line();
                self.open.pop();
                self.at_content_line_start = false;
                if !std::mem::take(&mut self.paragraph_after_code) && !self.at_line_start {
                    self.put("\n");
                }
                self.end_block();
            }
            Event::StartHeading { level } => {
                self.begin_block();
                self.heading = Some(level);
                self.put(heading_marks(level));
                self.put(" ");
            }
            Event::EndHeading => {
                let marks = heading_marks(self.heading.take().unwrap_or(1));
                self.put(" ");
                self.put(marks);
                self.put("\n");
                self.end_block();
            }
            Event::StartBlockquote => {
                self.begin_block();
                let marked = self.quote_depth == 0 || self.top() != Some(Open::Footnote);
                self.quote_depth += usize::from(marked);
                self.open.push(Open::Quote { marked });
                self.first_block = true;
            }
            Event::EndBlockquote => {
                if self.first_block || !self.at_line_start {
                    self.put("\n");
                }
                self.after_code = false;
                if let Some(Open::Quote { marked }) = self.open.pop() {
                    self.quote_depth -= usize::from(marked);
                }
                self.first_block = false;
                self.end_block();
            }
            Event::StartList { ordered } => {
                if self.lists.is_empty() {
                    self.begin_block();
                }
                self.lists.push(ordered);
            }
            Event::EndList => {
                self.lists.pop();
                if self.lists.is_empty() {
                    if !self.at_line_start {
                        self.put("\n");
                    }
                    self.end_block();
                }
            }
            Event::StartListItem => {
                if !self.at_line_start {
                    self.put("\n");
                }
                let indent = "  ".repeat(self.lists.len().max(1));
                let ordered = self.lists.last().copied().unwrap_or(false);
                self.put(&indent);
                self.put(if ordered { "- " } else { "* " });
                self.open.push(Open::ListItem);
                self.at_content_start = true;
                self.settle();
            }
            Event::EndListItem => {
                self.open.pop();
                self.at_content_start = false;
            }
            Event::CodeBlock {
                language,
                filename,
                options,
                content,
            } => self.code(
                "code",
                language.as_deref(),
                filename.as_deref(),
                options.as_deref(),
                &content,
            ),
            Event::FileBlock {
                language,
                filename,
                options,
                content,
            } => self.code(
                "file",
                language.as_deref(),
                filename.as_deref(),
                options.as_deref(),
                &content,
            ),
            Event::Preformatted { content } => {
                if self.at_block_level() || self.top() == Some(Open::Footnote) {
                    self.preformatted(&content);
                } else {
                    self.code("code", None, None, None, &content);
                }
            }
            Event::HorizontalRule => {
                self.begin_block();
                self.put("----\n");
                self.end_block();
            }
            Event::StartTable => self.begin_block(),
            Event::EndTable => self.end_block(),
            Event::StartTableRow {
                is_header,
                closed_by,
            } => {
                self.row = Some(Row {
                    is_header,
                    closed_by,
                    empty: true,
                });
            }
            Event::EndTableRow => {
                if let Some(row) = self.row.take() {
                    self.put(match (row.closed_by, row.is_header) {
                        (Some(Separator::Header), _) => "^",
                        (Some(Separator::Data), _) => "|",
                        (None, _) if !row.empty => "",
                        (None, true) => "^",
                        (None, false) => "|",
                    });
                }
                self.put("\n");
            }
            Event::StartTableCell {
                is_header,
                align,
                colspan,
                continues_above,
            } => {
                self.put(if is_header { "^" } else { "|" });
                self.put(match align {
                    Some(Align::Right | Align::Center) => "  ",
                    Some(Align::Left) | None => " ",
                });
                if continues_above {
                    self.put(":::");
                }
                if let Some(row) = &mut self.row {
                    row.empty = false;
                }
                self.cell = Some(Cell {
                    is_header,
                    empty: !continues_above,
                    align,
                    colspan,
                });
                self.open.push(Open::Cell);
                self.at_content_start = true;
                self.settle();
            }
            Event::EndTableCell => {
                self.open.pop();
                self.at_content_start = false;
                self.end_cell();
            }
            Event::RawBlock { format, content } => {
                let tag = format.to_ascii_uppercase();
                self.put_code(&format!("<{tag}>"), &content, &format!("</{tag}>"));
            }
            Event::Text(s) => {
                if self.heading.is_some() {
                    self.put(&s.replace('\n', " "));
                } else {
                    for (i, line) in s.split('\n').enumerate() {
                        if i > 0 {
                            self.soft_break();
                        }
                        self.text(line);
                    }
                }
            }
            Event::SoftBreak => self.soft_break(),
            Event::LineBreak => self.token("\\\\ ", "\\\\ "),
            Event::StartBold => self.start_format(Mode::Bold),
            Event::StartItalic => self.start_format(Mode::Italic),
            Event::StartUnderline => self.start_format(Mode::Underline),
            Event::StartStrikethrough => self.start_format(Mode::Strikethrough),
            Event::StartSuperscript => self.start_format(Mode::Superscript),
            Event::StartSubscript => self.start_format(Mode::Subscript),
            Event::StartCode => self.start_format(Mode::Code),
            Event::EndBold
            | Event::EndItalic
            | Event::EndUnderline
            | Event::EndStrikethrough
            | Event::EndSuperscript
            | Event::EndSubscript
            | Event::EndCode => self.end_format(),
            Event::StartFootnote => {
                if self.open.contains(&Open::Footnote) {
                    self.text(" (");
                    self.open.push(Open::Format {
                        mode: Mode::Footnote,
                        written: false,
                    });
                    return;
                }
                self.start_inline("((");
                if (self.after_text() && self.last == b'(')
                    || joins(&self.tail, self.token, "((", false)
                {
                    self.guard();
                }
                self.put("((");
                self.settle();
                self.open.push(Open::Footnote);
                self.suspended.push(Suspended {
                    lists: std::mem::take(&mut self.lists),
                    row: self.row.take(),
                    cell: self.cell.take(),
                    first_block: self.first_block,
                });
            }
            Event::EndFootnote => {
                if self.open.pop() != Some(Open::Footnote) {
                    return self.text(")");
                }
                if (self.after_text() && self.last == b')')
                    || joins(&self.tail, self.token, "))", false)
                {
                    self.guard();
                }
                self.put("))");
                self.at_content_line_start = false;
                self.after_block = false;
                self.settle();
                if let Some(suspended) = self.suspended.pop() {
                    self.lists = suspended.lists;
                    self.row = suspended.row;
                    self.cell = suspended.cell;
                    self.first_block = suspended.first_block;
                }
            }
            Event::Nowiki { content, tag } => self.nowiki(&content, tag),
            Event::StartLink { url, syntax } => self.start_link(&url, syntax),
            Event::EndLink => self.end_link(),
            Event::InlineImage {
                url,
                params,
                alt,
                align,
            } => {
                let image = image_source(&url, params.as_deref(), alt.as_deref(), align);
                self.token(&image, "{{x}}");
            }
            // `^_^` would separate cells.
            Event::Smiley(s) if s.starts_with('^') && self.top() == Some(Open::Cell) => {
                self.nowiki(&s, false);
            }
            Event::Entity(s) | Event::Smiley(s) => self.atom(&s),
            Event::Macro { name } => self.token(&format!("~~{name}~~"), "~~"),
            Event::Rss { source } => self.token(&format!("{{{{rss>{source}}}}}"), "{{x}}"),
            Event::RawInline { format, content } => {
                self.token(&format!("<{format}>"), "<html></html>");
                self.put(&content);
                self.put(&format!("</{format}>"));
                self.settle();
            }
        }
    }
}

fn heading_marks(level: u8) -> &'static str {
    &"======"[usize::from(level.clamp(1, 5)) - 1..]
}

fn image_source(
    url: &str,
    params: Option<&str>,
    alt: Option<&str>,
    align: Option<Align>,
) -> String {
    let mut out = "{{".to_string();
    if matches!(align, Some(Align::Right | Align::Center)) {
        out.push(' ');
    }
    out.push_str(&url.replace('|', "%7C").replace("}}", "%7D%7D"));
    // The last `?` starts the parameters, so a URL with a query needs one after it.
    if params.is_some() || url.contains('?') {
        out.push('?');
        out.push_str(params.unwrap_or(""));
    }
    if matches!(align, Some(Align::Left | Align::Center)) {
        out.push(' ');
    }
    if let Some(alt) = alt {
        out.push('|');
        out.push_str(&alt.replace("}}", "} }"));
    }
    // This would end the image one character early.
    if out.ends_with('}') {
        out.push(' ');
    }
    out.push_str("}}");
    out
}
