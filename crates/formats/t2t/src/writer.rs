//! Streaming writer: turns events into txt2tags text as they arrive.
//!
//! It buffers the current top-level block, or a few KiB of it, and keeps one entry of state for
//! each open block. Events that the parser produced give text that parses back to the same events.
//!
//! txt2tags has no escape character, so other event streams need help:
//!
//! - Text that would be read as a mark, an address or the start of another block is written as raw
//!   text (`""text""`).
//!   This is decided when the line is complete, because what follows the text matters too.
//! - Spaces at the edges of a mark's contents move out of the mark, and equal marks that touch are
//!   joined, because marks must touch their contents and are greedy.
//! - An empty paragraph or list item gets a zero-width space (U+200B), because a list mark without
//!   contents closes the list.
//! - A plain address that would end somewhere else is written in brackets.
//! - Tables, titles, quotes and lines inside a list item end the list, as do lists, titles, tables,
//!   code and a second paragraph inside a quote. Raw and tagged areas join the paragraph before
//!   them in a quote, and come before the quote if it starts with them.
//! - Comments inside a title, term, table cell or link label are not written.
//! - Text and code that the marks can't hold stays as it is. [`Writer::losses`] tells about these.
//! - Titles keep only the text of their contents.
//! - In an area, a line that equals the closing mark is indented by one space.
//! - An author or date without a title is not written: a blank first line means empty headers.

use std::borrow::Cow;
use std::io::{self, Write};

use crate::ast::{CellAlign, CommentKind};
use crate::events::Event;
use crate::inline::{
    fits_marks, is_address, is_image_path, is_link_target, is_macro, is_plain, is_plain_label,
    is_url_char, is_user_char, is_word_char, starts_with_macro,
};
use crate::parse::{ListKind, MAX_DEPTH, is_bar, is_block_line, is_fence, is_toc, text_ranges};

/// How often the text of a line is corrected before what is still wrong is reported.
const MAX_CHECKS: usize = 4;
const FLUSH_AT: usize = 8 * 1024;
const RAW: &str = "\"\"";
/// Stands for a construct that the parser hides from addresses.
const OPAQUE: &str = "\u{1}";
const MISREAD: &str = "text that is read as markup and contains `\"\"`";
const MACRO_TOUCHES: &str = "a macro that touches text or an underline mark";
const EMPTY: char = '\u{200b}';

#[derive(Clone, Copy, PartialEq)]
enum BlockKind {
    Paragraph,
    List,
    Quote,
    Comment,
    /// A raw or tagged area, which joins an open paragraph.
    Area,
    Other,
}

/// What was written last inside a list item or quote.
#[derive(Clone, Copy, PartialEq)]
enum Previous {
    /// Nothing after the item's mark.
    Nothing,
    Paragraph,
    List(ListKind),
    Quote,
    Other,
}

struct Container {
    is_quote: bool,
    previous: Previous,
}

#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// Text over several lines.
    Paragraph,
    /// A definition term.
    Term,
    Cell(CellAlign),
    Heading,
}

enum Link {
    /// Inside `[label address]`. The label starts at this position of `out`.
    Label { url: String, start: usize },
    /// The address is written; the contents repeat it.
    Bare,
    /// In a title: only the contents are written.
    TextOnly,
}

/// A plain address in `out`, for which what follows must still show that it ends there.
struct Address {
    start: usize,
    end: usize,
    /// Everything between `end` and this can be part of an address.
    checked: usize,
}

/// Text in `out` that is written without marks around it.
struct Chunk {
    start: usize,
    end: usize,
    in_label: bool,
    /// Raw text touches the start or the end.
    after_raw: bool,
    before_raw: bool,
}

struct Row {
    border: bool,
    /// Columns covered by the last cell, whose closing pipes are not written yet.
    open_cell: Option<usize>,
    last_is_empty: bool,
}

/// Writes txt2tags text to a sink.
pub struct Writer<W: Write> {
    sink: W,
    error: Option<io::Error>,
    out: String,
    /// Last character of the text that already left `out`.
    flushed: Option<char>,
    header_done: bool,

    containers: Vec<Container>,
    quotes: usize,
    /// Kind of each open list, and whether it has no item yet.
    lists: Vec<(ListKind, bool)>,
    heading_end: String,
    centered: bool,
    in_table: bool,
    row: Row,

    place: Place,
    in_paragraph: bool,
    /// The line has no text, and its indentation is not written either.
    at_line_start: bool,
    line_has_text: bool,
    paragraph_has_text: bool,
    /// The last line is a comment or area inside the paragraph.
    after_own_lines: bool,
    /// Text that is not written yet, because more can follow in the next event.
    text: String,
    /// Closing marks that are not written yet, in case the same marks open again. Innermost first.
    pending: Vec<&'static str>,
    /// Where the contents of the innermost pending mark start in `out`, if they are opaque.
    opaque_start: usize,
    /// Spaces that are not written yet, in case a mark or the line ends.
    gap: String,
    /// Open marks. Those from `written` on are not written yet, because they have no contents.
    active: Vec<&'static str>,
    written: usize,
    /// Start events of marks that were already open, by position in `MARKS`.
    repeated: [usize; 4],
    link: Option<Link>,
    nested_links: usize,
    address: Option<Address>,
    /// End of the macro that was written last on this line.
    macro_end: Option<usize>,
    /// Where a macro is followed by a `(` that nothing closes yet.
    open_format: Option<usize>,
    /// The line has `%%toc`, which must be alone.
    has_toc: bool,
    /// Where the line starts, if it starts with its contents and not with a list mark.
    line_start: Option<usize>,
    /// The text of the current line or table row.
    chunks: Vec<Chunk>,
    losses: Vec<&'static str>,
    cell_start: usize,
}

const MARKS: [&str; 4] = ["**", "//", "__", "--"];

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Self::with_capacity(sink, 0)
    }

    /// Create a writer whose buffer starts with `capacity` bytes.
    pub fn with_capacity(sink: W, capacity: usize) -> Self {
        Writer {
            sink,
            error: None,
            out: String::with_capacity(capacity),
            flushed: None,
            header_done: false,
            containers: Vec::new(),
            quotes: 0,
            lists: Vec::new(),
            heading_end: String::new(),
            centered: false,
            in_table: false,
            row: Row {
                border: false,
                open_cell: None,
                last_is_empty: false,
            },
            place: Place::Paragraph,
            in_paragraph: false,
            at_line_start: false,
            line_has_text: false,
            paragraph_has_text: false,
            after_own_lines: false,
            text: String::new(),
            pending: Vec::new(),
            opaque_start: 0,
            gap: String::new(),
            active: Vec::new(),
            written: 0,
            repeated: [0; 4],
            link: None,
            nested_links: 0,
            address: None,
            macro_end: None,
            open_format: None,
            has_toc: false,
            line_start: None,
            chunks: Vec::new(),
            losses: Vec::new(),
            cell_start: 0,
        }
    }

    /// The first error of the sink. Nothing is written after it.
    pub fn error(&self) -> Option<&io::Error> {
        self.error.as_ref()
    }

    /// What could not be written so that it reads back as it was, so far. Each kind comes once.
    pub fn losses(&self) -> &[&'static str] {
        &self.losses
    }

    fn lost(&mut self, what: &'static str) {
        if !self.losses.contains(&what) {
            self.losses.push(what);
        }
    }

    /// Write what is buffered and return the sink.
    pub fn finish(mut self) -> W {
        self.write_text();
        self.flush();
        self.sink
    }

    fn flush(&mut self) {
        if let Some(last) = self.out.chars().next_back() {
            self.flushed = Some(last);
        }
        if self.error.is_none()
            && let Err(error) = self.sink.write_all(self.out.as_bytes())
        {
            self.error = Some(error);
        }
        self.out.clear();
    }

    pub fn write_event(&mut self, event: Event<'_>) {
        if let Event::Text(text) = event {
            self.text.push_str(&text);
            return;
        }
        self.write_text();
        match event {
            Event::StartDocument | Event::EndDocument => {}
            Event::Header {
                title,
                author,
                date,
            } => self.header(title, author, date),

            Event::StartParagraph => {
                self.start_paragraph();
            }
            Event::EndParagraph => self.end_paragraph(),
            Event::StartHeading {
                level,
                numbered,
                label,
            } => self.start_heading(level, numbered, label.as_deref()),
            Event::EndHeading => {
                self.gap.clear();
                self.out.push(' ');
                let end = std::mem::take(&mut self.heading_end);
                self.out.push_str(&end);
                self.out.push('\n');
                self.place = Place::Paragraph;
                self.end_block(if self.in_item() {
                    Previous::Paragraph
                } else {
                    Previous::Other
                });
            }
            Event::CodeBlock { content, one_line } => self.area("```", &content, one_line),
            Event::RawBlock { content, one_line } => {
                self.nested_area("\"\"\"", RAW, &content, one_line);
            }
            Event::TaggedBlock { content, one_line } => {
                self.nested_area("'''", "''", &content, one_line);
            }
            Event::HorizontalRule { marks } => {
                self.start_block(BlockKind::Other);
                if self.in_quote() {
                    self.indent();
                }
                let marks = if is_bar(&marks) {
                    marks.trim()
                } else {
                    "--------------------"
                };
                self.out.push_str(marks);
                self.out.push('\n');
                self.end_block(Previous::Other);
            }
            Event::Comment { content, kind } => self.comment(&content, kind),

            Event::StartBlockquote => {
                self.start_block(BlockKind::Quote);
                self.quotes += 1;
                self.containers.push(Container {
                    is_quote: true,
                    previous: Previous::Other,
                });
            }
            Event::EndBlockquote => {
                self.containers.pop();
                self.quotes = self.quotes.saturating_sub(1);
                self.end_block(Previous::Quote);
            }

            Event::StartList { ordered: false } => self.start_list(ListKind::Bullet),
            Event::StartList { ordered: true } => self.start_list(ListKind::Numbered),
            Event::StartDefinitionList => self.start_list(ListKind::Definition),
            Event::EndList | Event::EndDefinitionList => self.end_list(),
            Event::StartListItem => {
                self.item_mark();
                self.containers.push(Container {
                    is_quote: false,
                    previous: Previous::Nothing,
                });
            }
            Event::EndListItem | Event::EndDefinitionDesc => {
                if let Some(item) = self.containers.pop()
                    && item.previous == Previous::Nothing
                {
                    self.out.push(EMPTY);
                    self.out.push('\n');
                }
                self.flush_if_full();
            }
            Event::StartDefinitionTerm => {
                let first = self.item_mark();
                self.start_line(Place::Term);
                self.at_line_start = false;
                self.paragraph_has_text = first;
            }
            Event::EndDefinitionTerm => {
                self.end_line();
                // Only the first item of a list can have an empty term.
                if !self.line_has_text && !self.paragraph_has_text {
                    self.out.push(EMPTY);
                }
                self.out.push('\n');
                self.place = Place::Paragraph;
            }
            Event::StartDefinitionDesc => self.containers.push(Container {
                is_quote: false,
                previous: Previous::Other,
            }),

            Event::StartTable { centered } => {
                self.start_block(BlockKind::Other);
                self.centered = centered;
                self.in_table = true;
            }
            Event::EndTable => {
                self.in_table = false;
                self.end_block(Previous::Other);
            }
            Event::StartTableRow { header, border } => {
                if self.centered {
                    self.out.push(' ');
                }
                self.out.push_str(if header { "||" } else { "|" });
                self.row = Row {
                    border,
                    open_cell: None,
                    last_is_empty: true,
                };
            }
            Event::EndTableRow => {
                let colspan = match self.row.open_cell {
                    Some(colspan) => colspan,
                    None => {
                        self.out.push(' ');
                        1
                    }
                };
                if self.row.border || self.row.last_is_empty || colspan > 1 {
                    self.close_cell(colspan);
                }
                self.check_text(true);
                self.check_open_format();
                self.out.push('\n');
                self.flush_if_full();
            }
            Event::StartTableCell { align, colspan } => {
                if let Some(colspan) = self.row.open_cell {
                    self.close_cell(colspan);
                }
                self.out.push_str(match align {
                    CellAlign::Left => " ",
                    CellAlign::Center | CellAlign::Right => "  ",
                });
                self.row.open_cell = Some(colspan.max(1));
                self.start_line(Place::Cell(align));
                self.at_line_start = false;
                self.cell_start = self.out.len();
            }
            Event::EndTableCell => self.end_cell(),

            Event::Text(_) => {}
            Event::StartBold => self.open_mark(0),
            Event::EndBold => self.close_mark(0),
            Event::StartItalic => self.open_mark(1),
            Event::EndItalic => self.close_mark(1),
            Event::StartUnderline => self.open_mark(2),
            Event::EndUnderline => self.close_mark(2),
            Event::StartStrikethrough => self.open_mark(3),
            Event::EndStrikethrough => self.close_mark(3),
            Event::Code(s) => self.opaque("``", &s),
            Event::Verbatim(s) => self.opaque(RAW, &s),
            Event::Tagged(s) => self.opaque("''", &s),
            Event::Macro(s) => self.macro_(&s),
            Event::StartLink { url, bare } => self.start_link(&url, bare),
            Event::EndLink => self.end_link(),
            Event::Image { src } => self.image(&src),
            Event::LineBreak | Event::SoftBreak => self.line_break(),
        }
    }

    fn write_text(&mut self) {
        if !self.text.is_empty() {
            let mut text = std::mem::take(&mut self.text);
            self.text(&text);
            text.clear();
            self.text = text;
        }
    }

    // ── Blocks ──────────────────────────────────────────────────────────────────

    fn header(&mut self, title: Option<String>, author: Option<String>, date: Option<String>) {
        if self.header_done {
            return;
        }
        self.header_done = true;
        let title = title.unwrap_or_default();
        if title.trim().is_empty() {
            self.out.push('\n');
            return;
        }
        for field in [title, author.unwrap_or_default(), date.unwrap_or_default()] {
            self.out.push_str(&single_line(field.trim()));
            self.out.push('\n');
        }
        self.out.push('\n');
    }

    fn in_quote(&self) -> bool {
        self.containers.last().is_some_and(|c| c.is_quote)
    }

    fn in_item(&self) -> bool {
        self.containers.last().is_some_and(|c| !c.is_quote)
    }

    /// Write the indentation of a line in the innermost container.
    fn indent(&mut self) {
        let (unit, count) = match self.containers.last() {
            None => return,
            Some(c) if c.is_quote => ("\t", self.quotes),
            Some(_) => ("  ", self.lists.len()),
        };
        for _ in 0..count {
            self.out.push_str(unit);
        }
    }

    /// Separate a new block from the previous one in the same container.
    fn start_block(&mut self, kind: BlockKind) {
        self.header(None, None, None);
        let Some(container) = self.containers.last() else {
            return;
        };
        match (container.previous, kind) {
            (Previous::Nothing, BlockKind::Paragraph) => {}
            (Previous::Nothing, BlockKind::Area) => {
                self.out.push(EMPTY);
                self.out.push_str("\n\n");
            }
            (Previous::Nothing, _) => {
                self.out.push(EMPTY);
                self.out.push('\n');
            }
            (Previous::Paragraph, BlockKind::Paragraph | BlockKind::Comment)
            | (Previous::Quote, BlockKind::Quote) => self.out.push('\n'),
            (Previous::List(list), _) => {
                // An item without contents closes the list.
                self.indent();
                self.out.push(list.mark());
                self.out.push('\n');
            }
            // In a quote a blank line would end the quote.
            (Previous::Paragraph, BlockKind::Area) if !container.is_quote => self.out.push('\n'),
            _ => {}
        }
    }

    fn end_block(&mut self, kind: Previous) {
        if let Some(container) = self.containers.last_mut() {
            container.previous = kind;
            self.flush_if_full();
        } else {
            self.out.push('\n');
            self.flush();
        }
    }

    fn flush_if_full(&mut self) {
        if self.out.len() >= FLUSH_AT {
            self.flush();
        }
    }

    fn start_list(&mut self, kind: ListKind) {
        self.start_block(BlockKind::List);
        self.lists.push((kind, true));
    }

    fn end_list(&mut self) {
        let kind = self.lists.pop().map_or(ListKind::Bullet, |l| l.0);
        if self.containers.is_empty() {
            // Two blank lines close all lists; `end_block` writes the second.
            self.out.push('\n');
        }
        self.end_block(Previous::List(kind));
    }

    /// Returns whether this is the first item.
    fn item_mark(&mut self) -> bool {
        for _ in 1..self.lists.len() {
            self.out.push_str("  ");
        }
        let (kind, first) = match self.lists.last_mut() {
            Some((kind, first)) => (*kind, std::mem::take(first)),
            None => (ListKind::Bullet, true),
        };
        self.out.push(kind.mark());
        self.out.push(' ');
        first
    }

    fn start_paragraph(&mut self) {
        let after_mark = self
            .containers
            .last()
            .is_some_and(|c| c.previous == Previous::Nothing);
        self.start_block(BlockKind::Paragraph);
        self.start_line(Place::Paragraph);
        self.at_line_start = !after_mark;
        self.in_paragraph = true;
        self.paragraph_has_text = false;
    }

    fn end_paragraph(&mut self) {
        self.end_line();
        self.in_paragraph = false;
        if self.line_has_text || self.after_own_lines {
            self.out.push('\n');
        } else if !self.paragraph_has_text {
            if self.containers.is_empty() {
                return;
            }
            if self.at_line_start {
                self.indent();
            }
            self.out.push(EMPTY);
            self.out.push('\n');
        }
        self.after_own_lines = false;
        self.end_block(Previous::Paragraph);
    }

    fn start_heading(&mut self, level: u8, numbered: bool, label: Option<&str>) {
        if self.in_item() {
            let after_mark = self
                .containers
                .last()
                .is_some_and(|c| c.previous == Previous::Nothing);
            self.start_block(BlockKind::Paragraph);
            if !after_mark {
                self.indent();
            }
        } else {
            self.start_block(BlockKind::Other);
        }
        let mark = if numbered { "+" } else { "=" };
        self.heading_end = mark.repeat(level.clamp(1, 5).into());
        self.out.push_str(&self.heading_end);
        self.out.push(' ');
        if let Some(label) = label {
            self.heading_end.push('[');
            self.heading_end
                .extend(label.chars().filter(|&c| is_word_char(c) || c == '-'));
            self.heading_end.push(']');
        }
        self.start_line(Place::Heading);
        self.at_line_start = false;
    }

    fn area(&mut self, mark: &str, content: &str, one_line: bool) {
        self.start_block(BlockKind::Other);
        self.area_text(mark, content, one_line);
        self.out.push('\n');
        self.end_block(Previous::Other);
    }

    /// A raw or tagged area: part of a paragraph, or a block of its own.
    fn nested_area(
        &mut self,
        mark: &str,
        inline_mark: &'static str,
        content: &str,
        one_line: bool,
    ) {
        if self.place != Place::Paragraph || self.link.is_some() {
            self.opaque(inline_mark, content);
        } else if self.in_paragraph {
            self.start_own_lines();
            self.area_text(mark, content, one_line);
        } else {
            self.start_block(BlockKind::Area);
            self.area_text(mark, content, one_line);
            self.out.push('\n');
            self.end_block(Previous::Other);
        }
    }

    fn area_text(&mut self, mark: &str, content: &str, one_line: bool) {
        let fits_line = !content.contains(['\n', '\r']) && !content.trim().is_empty();
        if fits_line && (one_line || is_fence(content, mark)) {
            self.out.push_str(mark);
            self.out.push(' ');
            self.out.push_str(content);
        } else {
            self.area_lines(mark, content);
        }
    }

    fn area_lines(&mut self, mark: &str, content: &str) {
        self.out.push_str(mark);
        self.out.push('\n');
        if !content.is_empty() {
            for line in unix_line_ends(content).split('\n') {
                if is_fence(line, mark) {
                    self.lost("an area with a line that is its closing mark");
                    self.out.push(' ');
                }
                self.out.push_str(line);
                self.out.push('\n');
            }
        }
        self.out.push_str(mark);
    }

    /// Inside a paragraph, begin something that has lines of its own.
    fn start_own_lines(&mut self) {
        self.end_line();
        if self.line_has_text || self.after_own_lines {
            self.out.push('\n');
        } else if !self.at_line_start {
            self.out.push(EMPTY);
            self.out.push('\n');
        }
        self.after_own_lines = true;
        self.line_has_text = false;
        self.paragraph_has_text = true;
    }

    fn comment(&mut self, content: &str, kind: CommentKind) {
        if self.place != Place::Paragraph || self.link.is_some() {
            return;
        }
        if self.in_paragraph {
            self.start_own_lines();
            self.comment_text(content, kind);
        } else if self.in_table {
            self.comment_text(content, kind);
            self.out.push('\n');
        } else {
            self.start_block(BlockKind::Comment);
            self.comment_text(content, kind);
            self.out.push('\n');
            if let Some(container) = self.containers.last_mut() {
                container.previous = Previous::Other;
            }
            self.flush_if_full();
        }
    }

    fn comment_text(&mut self, content: &str, kind: CommentKind) {
        if kind == CommentKind::Area || content.contains(['\n', '\r']) {
            if kind == CommentKind::Setting {
                self.area_lines("%%%", &format!("%!{content}"));
            } else {
                self.area_lines("%%%", content);
            }
            return;
        }
        let start = self.out.len();
        self.out.push('%');
        if kind == CommentKind::Setting {
            self.out.push('!');
        }
        self.out.push_str(content);
        let line = &self.out[start..];
        if kind == CommentKind::Line
            && (content.starts_with('!')
                || starts_with_macro(line)
                || is_toc(line)
                || is_fence(line, "%%%"))
        {
            self.out.insert(start + 1, ' ');
        }
    }

    fn close_cell(&mut self, colspan: usize) {
        self.out.push(' ');
        for _ in 0..colspan {
            self.out.push('|');
        }
    }

    fn end_cell(&mut self) {
        let is_text = self.pending.is_empty();
        self.end_line();
        // Pipes after a space would close the cell.
        let cell = &self.out[self.cell_start..];
        let pipes = cell.len() - cell.trim_end_matches('|').len();
        if is_text && pipes > 0 && cell[..cell.len() - pipes].ends_with(' ') {
            let at = self.out.len() - pipes;
            self.out.insert_str(at, RAW);
            self.out.push_str(RAW);
            if let Some(chunk) = self.chunks.last_mut() {
                chunk.end = chunk.end.min(at);
                chunk.before_raw = true;
            }
        }
        if self.place == Place::Cell(CellAlign::Center) {
            self.out.push(' ');
        }
        self.row.last_is_empty = !self.line_has_text;
        self.place = Place::Paragraph;
    }

    // ── Lines ───────────────────────────────────────────────────────────────────

    fn start_line(&mut self, place: Place) {
        self.place = place;
        self.at_line_start = true;
        self.line_has_text = false;
        self.after_own_lines = false;
        self.pending.clear();
        self.macro_end = None;
        self.has_toc = false;
        self.line_start = None;
        self.gap.clear();
        self.active.clear();
        self.written = 0;
        self.repeated = [0; 4];
        self.link = None;
        self.nested_links = 0;
        self.address = None;
    }

    /// Finish the text of the current line, closing the marks that are open.
    fn end_line(&mut self) {
        self.close_pending();
        for i in (0..self.written).rev() {
            self.push_mark(self.active[i]);
        }
        self.written = 0;
        self.gap.clear();
        self.settle_address("");
        if !matches!(self.place, Place::Cell(_)) {
            self.check_text(false);
            self.check_open_format();
        }
        self.check_macros();
        self.line_start = None;
    }

    fn close_pending(&mut self) {
        for i in 0..self.pending.len() {
            self.push_mark(self.pending[i]);
        }
        self.pending.clear();
    }

    fn push_mark(&mut self, mark: &str) {
        self.check_macro_end(mark);
        self.out.push_str(mark);
    }

    /// Report a macro that `next` makes longer or breaks.
    fn check_macro_end(&mut self, next: &str) {
        if self.macro_end == Some(self.out.len()) && continues_macro(next) {
            self.lost(MACRO_TOUCHES);
        }
    }

    /// A `)` anywhere later on the line makes the text in between the format of the macro.
    fn check_open_format(&mut self) {
        if let Some(at) = self.open_format.take()
            && self.out[at..].contains(')')
        {
            self.lost(MACRO_TOUCHES);
        }
    }

    fn check_macros(&mut self) {
        let Some(start) = self.line_start else {
            if std::mem::take(&mut self.has_toc) {
                self.lost("`%%toc` inside a line");
            }
            return;
        };
        let line = &self.out[start..];
        let is_alone = is_toc(line);
        // With something after it, `%%toc` starts a comment.
        if line.starts_with('%') && !is_alone && !starts_with_macro(line) {
            self.out.insert(start, ' ');
        }
        if std::mem::take(&mut self.has_toc) && !is_alone {
            self.lost("`%%toc` inside a line");
        }
    }

    /// Make sure that the text of the finished line is read as text and the line as part of a
    /// paragraph, now that everything is known.
    fn check_text(&mut self, is_row: bool) {
        let mut chunks = std::mem::take(&mut self.chunks);
        let Some(first) = chunks.first() else {
            return;
        };
        let start = match self.line_start {
            Some(start) => start,
            None => self.out[..first.start].rfind('\n').map_or(0, |at| at + 1),
        };
        for round in 0..=MAX_CHECKS {
            let wrong = self.misread_chunks(&chunks, start, is_row);
            if !wrong.contains(&true) {
                return;
            }
            if round == MAX_CHECKS {
                break;
            }
            chunks = self.quote_chunks(chunks, &wrong, start);
        }
        self.lost(MISREAD);
    }

    /// Which chunks must become raw text.
    fn misread_chunks(&self, chunks: &[Chunk], start: usize, is_row: bool) -> Vec<bool> {
        let line = &self.out[start..];
        let mut wrong = vec![false; chunks.len()];
        if chunks.iter().any(|c| is_risky(&self.out[c.start..c.end])) {
            let ranges = text_ranges(line, is_row);
            let mut ranges = ranges.iter().peekable();
            for (chunk, wrong) in chunks.iter().zip(&mut wrong) {
                let (from, to) = (chunk.start - start, chunk.end - start);
                while ranges.next_if(|(r, _)| r.end < to).is_some() {}
                let is_text = ranges.peek().is_some_and(|(r, link)| {
                    r.start <= from && to <= r.end && *link == chunk.in_label
                });
                *wrong = !is_text && is_risky(&self.out[chunk.start..chunk.end]);
            }
        }
        // Block marks are at the start of the line, and a line of `-`, `=` or `_` has no other text.
        if self.line_start.is_some()
            && !self.has_toc
            && let Some(first) = wrong.first_mut()
        {
            *first |= is_block_line(line, !self.lists.is_empty());
        }
        wrong
    }

    /// Turn the `wrong` chunks of the line at `line_start` into raw text. Returns the others.
    fn quote_chunks(
        &mut self,
        chunks: Vec<Chunk>,
        wrong: &[bool],
        line_start: usize,
    ) -> Vec<Chunk> {
        // Copied piece by piece: inserting in place would move the rest of the line each time.
        let mut line = String::new();
        let mut copied = line_start;
        let mut kept = Vec::new();
        for (mut chunk, &wrong) in chunks.into_iter().zip(wrong) {
            let text = &self.out[chunk.start..chunk.end];
            if !wrong {
                line.push_str(&self.out[copied..chunk.start]);
                let start = line_start + line.len();
                line.push_str(text);
                copied = chunk.end;
                chunk.end = start + text.len();
                chunk.start = start;
                kept.push(chunk);
                continue;
            }
            let joins_quote = (chunk.after_raw
                && text.starts_with('"')
                && self.out[..chunk.start - RAW.len()].ends_with('"'))
                || (chunk.before_raw
                    && text.ends_with('"')
                    && self.out[chunk.end + RAW.len()..].starts_with('"'));
            if joins_quote || !fits_marks(text, RAW) {
                self.lost(MISREAD);
                continue;
            }
            // Raw text that touches is joined, because the marks between would not be read.
            if chunk.after_raw {
                line.push_str(&self.out[copied..chunk.start - RAW.len()]);
            } else {
                line.push_str(&self.out[copied..chunk.start]);
                // Three quotes in the first column can open an area.
                if line.is_empty() && text.starts_with('"') {
                    line.push(' ');
                }
                line.push_str(RAW);
            }
            line.push_str(text);
            copied = chunk.end;
            if chunk.before_raw {
                copied += RAW.len();
            } else {
                line.push_str(RAW);
            }
        }
        line.push_str(&self.out[copied..]);
        self.out.truncate(line_start);
        self.out.push_str(&line);
        kept
    }

    /// Settle the plain address if the text after it already shows where it ends.
    fn check_address(&mut self) {
        let Some(address) = &mut self.address else {
            return;
        };
        let rest = &self.out.as_bytes()[address.checked..];
        if rest.iter().all(|&b| is_url_char(b)) {
            address.checked = self.out.len();
        } else {
            self.settle_address("");
        }
    }

    /// Put the plain address in brackets unless it ends where it should. `next` is what will
    /// follow the text so far.
    fn settle_address(&mut self, next: &str) {
        let Some(Address { start, end, .. }) = self.address.take() else {
            return;
        };
        let text = [&self.out[start..], next].concat();
        if !is_address(&text, end - start) {
            let target = link_target(&self.out[start..end]);
            self.out.insert_str(end, &format!(" {target}]"));
            self.out.insert(start, '[');
            let added = target.len() + 3;
            for chunk in self.chunks.iter_mut().rev() {
                if chunk.start < end {
                    break;
                }
                chunk.start += added;
                chunk.end += added;
            }
        }
    }

    fn line_break(&mut self) {
        if self.place != Place::Paragraph || self.link.is_some() {
            self.gap.push(' ');
            return;
        }
        if self.line_has_text || self.after_own_lines {
            self.end_line();
            self.out.push('\n');
            self.at_line_start = true;
            self.line_has_text = false;
            self.after_own_lines = false;
        }
    }

    /// Continue on a new line after a comment or area.
    fn resume(&mut self) {
        if self.after_own_lines {
            self.line_break();
        }
    }

    /// Write the indentation. `text` is what comes next.
    fn begin_line(&mut self, text: &str) {
        self.at_line_start = false;
        self.line_start = Some(self.out.len());
        self.indent();
        if self.in_quote() && self.quotes >= MAX_DEPTH && self.gap.starts_with('\t') {
            self.out.push_str(&self.gap);
        }
        // These are only recognized in the first column.
        if self.containers.is_empty()
            && ["%", "```", "\"\"\"", "'''"]
                .iter()
                .any(|mark| text.starts_with(mark))
        {
            self.out.push(' ');
        }
    }

    /// Write everything that is pending before `text`, which the caller writes next.
    fn before(&mut self, text: &str) {
        self.check_address();
        self.close_pending();
        if self.at_line_start {
            let mut start = self.active[self.written..].concat();
            start.push_str(text.get(..3).unwrap_or(text));
            self.begin_line(&start);
        } else {
            self.out.push_str(&self.gap);
        }
        self.gap.clear();
        for i in self.written..self.active.len() {
            self.push_mark(self.active[i]);
        }
        self.check_macro_end(text);
        self.written = self.active.len();
        self.line_has_text = true;
        self.paragraph_has_text = true;
    }

    // ── Inlines ─────────────────────────────────────────────────────────────────

    /// Whether marks have no meaning here.
    fn is_unmarked(&self) -> bool {
        self.place == Place::Heading || self.link.is_some()
    }

    fn open_mark(&mut self, index: usize) {
        if self.is_unmarked() {
            return;
        }
        let mark = MARKS[index];
        if self.active.contains(&mark) {
            self.repeated[index] += 1;
        } else if self.touches(mark) {
            self.pending.pop();
            self.active.push(mark);
            self.written += 1;
        } else {
            self.active.push(mark);
        }
    }

    fn close_mark(&mut self, index: usize) {
        if self.is_unmarked() {
            return;
        }
        if self.repeated[index] > 0 {
            self.repeated[index] -= 1;
            return;
        }
        if self.written == self.active.len()
            && let Some(mark) = self.active.pop()
        {
            self.written -= 1;
            self.pending.push(mark);
        } else {
            self.active.pop();
        }
    }

    /// Whether what comes next touches the closing `mark` of the same kind.
    fn touches(&self, mark: &str) -> bool {
        self.pending.last() == Some(&mark)
            && self.gap.is_empty()
            && self.written == self.active.len()
    }

    fn text(&mut self, text: &str) {
        if matches!(self.link, Some(Link::Bare)) {
            return;
        }
        self.resume();
        let text = single_line(text);
        let core = text.trim();
        if core.is_empty() {
            self.gap.push_str(&text);
            return;
        }
        let from = text.len() - text.trim_start().len();
        self.gap.push_str(&text[..from]);
        let after = &text[from + core.len()..];

        if self.place == Place::Heading {
            self.plain(core);
        } else if !self.reads_as_text(core, after) {
            if fits_marks(core, RAW) {
                self.between_marks(RAW, core);
            } else {
                self.chunk(core);
            }
        } else {
            self.chunk(core);
        }
        self.gap.push_str(after);
    }

    /// Write text without marks around it.
    fn chunk(&mut self, text: &str) {
        let after_raw = self.touches(RAW);
        self.before(text);
        let start = self.out.len();
        if self.macro_end == Some(start) && text.starts_with('(') {
            self.open_format.get_or_insert(start);
        }
        self.out.push_str(text);
        let end = self.out.len();
        let in_label = self.link.is_some();
        match self.chunks.last_mut() {
            Some(last) if last.end == start && last.in_label == in_label => last.end = end,
            _ => self.chunks.push(Chunk {
                start,
                end,
                in_label,
                after_raw,
                before_raw: false,
            }),
        }
    }

    fn plain(&mut self, text: &str) {
        self.before(text);
        self.out.push_str(text);
    }

    /// Whether `core` (followed by the spaces `after`) can be written as it is.
    fn reads_as_text(&self, core: &str, after: &str) -> bool {
        if matches!(self.link, Some(Link::Label { .. })) {
            return is_plain_label(core);
        }
        let touches_mark = self
            .pending
            .last()
            .is_some_and(|mark| core.starts_with(&mark[..1]) && self.touches(mark));
        let touches_macro = self.macro_end == Some(self.out.len())
            && self.gap.is_empty()
            && self.pending.is_empty()
            && self.written == self.active.len();
        let around = (
            self.follows_word(),
            after.is_empty() && self.active.last() == Some(&"__"),
        );
        if touches_mark
            || (touches_macro && continues_macro(core))
            || !is_plain(core, &self.active, around)
        {
            return false;
        }
        if let Place::Cell(align) = self.place {
            let after_space =
                !self.gap.is_empty() || (!self.line_has_text && align != CellAlign::Left);
            if closes_cell(core, after_space, !after.is_empty()) {
                return false;
            }
        }
        true
    }

    fn opaque(&mut self, mark: &'static str, content: &str) {
        if matches!(self.link, Some(Link::Bare)) {
            return;
        }
        self.resume();
        let content = single_line(content);
        if self.place == Place::Heading {
            self.text(&content);
            return;
        }
        let core = content.trim();
        if core.is_empty() {
            self.gap.push_str(&content);
            return;
        }
        if !fits_marks(core, mark) {
            if mark == "``" {
                self.lost("inline code that contains ` `` `");
            } else if mark == "''" {
                self.lost("inline tagged text that contains `''`");
            }
            self.text(&content);
            return;
        }
        let from = content.len() - content.trim_start().len();
        self.gap.push_str(&content[..from]);
        self.between_marks(mark, core);
        self.gap.push_str(&content[from + core.len()..]);
    }

    fn between_marks(&mut self, mark: &'static str, content: &str) {
        if self.touches(mark) {
            if !fits_joined(&self.out[self.opaque_start..], content, mark) {
                self.lost("inline code or raw text that contains its marks");
            }
            self.out.push_str(content);
            return;
        }
        let first = content.chars().next().map_or(0, char::len_utf8);
        self.before(&[mark, &content[..first]].concat());
        self.settle_address(OPAQUE);
        if mark == RAW
            && let Some(chunk) = self.chunks.last_mut()
            && chunk.end == self.out.len()
        {
            chunk.before_raw = true;
        }
        self.out.push_str(mark);
        self.opaque_start = self.out.len();
        self.out.push_str(content);
        self.pending.push(mark);
    }

    fn macro_(&mut self, name: &str) {
        let written = format!("%%{name}");
        if matches!(self.link, Some(Link::Bare)) {
            return;
        }
        self.resume();
        let is_toc = is_toc(&written);
        if self.place == Place::Heading
            || !(is_toc || is_macro(&written))
            || name.contains(['\n', '\r'])
        {
            self.text(&written);
            return;
        }
        self.before("");
        self.settle_address(OPAQUE);
        self.out.push_str(&written);
        self.has_toc |= is_toc;
        if !name.ends_with(')') {
            self.macro_end = Some(self.out.len());
        }
    }

    fn start_link(&mut self, url: &str, bare: bool) {
        self.resume();
        if self.link.is_some() {
            self.nested_links += 1;
        } else if self.place == Place::Heading {
            self.link = Some(Link::TextOnly);
        } else if bare && can_be_address(url) && !self.extends_address(url) {
            self.before(url);
            self.settle_address(url);
            let start = self.out.len();
            self.out.push_str(url);
            self.address = Some(Address {
                start,
                end: self.out.len(),
                checked: self.out.len(),
            });
            self.link = Some(Link::Bare);
        } else {
            self.plain("[");
            self.link = Some(Link::Label {
                url: link_target(url),
                start: self.out.len(),
            });
        }
    }

    /// The characters between `from` in `out` and the next one, last one first.
    fn written_chars(&self, from: usize) -> impl Iterator<Item = char> {
        let unwritten = self.active[self.written..].iter().rev();
        unwritten
            .flat_map(|mark| mark.chars().rev())
            .chain(self.gap.chars().rev())
            .chain(
                self.pending
                    .iter()
                    .rev()
                    .flat_map(|mark| mark.chars().rev()),
            )
            .chain(self.out[from..].chars().rev())
            .chain(self.flushed.filter(|_| from == 0))
    }

    /// Whether the character before the next one is part of a word.
    fn follows_word(&self) -> bool {
        self.written_chars(0).next().is_some_and(is_word_char)
    }

    /// Whether the plain address `url` would be read together with what is before it.
    fn extends_address(&self, url: &str) -> bool {
        let is_email = url.contains('@') && !url.contains("://");
        // The parser hides macros and earlier addresses before it looks for this one.
        let address_end = self.address.as_ref().map_or(0, |a| a.end);
        let from = address_end.max(self.macro_end.unwrap_or(0));
        self.follows_word()
            || (is_email
                && self
                    .written_chars(from)
                    .take_while(|c| u8::try_from(*c).is_ok_and(is_user_char))
                    .any(is_word_char))
    }

    fn end_link(&mut self) {
        if self.nested_links > 0 {
            self.nested_links -= 1;
            return;
        }
        if let Some(Link::Label { url, start }) = self.link.take() {
            self.close_pending();
            self.gap.clear();
            if self.out.len() == start {
                self.out.push(' ');
            }
            self.out.push(' ');
            self.out.push_str(&url);
            self.out.push(']');
        }
    }

    fn image(&mut self, path: &str) {
        self.resume();
        let encoded = percent_encode(path);
        let path = if is_image_path(path) {
            path
        } else {
            encoded.as_str()
        };
        let can_be_image = match &self.link {
            Some(Link::Label { start, .. }) => {
                self.out.len() == *start && self.gap.is_empty() && self.pending.is_empty()
            }
            Some(Link::Bare) => return,
            Some(Link::TextOnly) => false,
            None => self.place != Place::Heading,
        };
        if !can_be_image {
            self.text(path);
        } else if is_image_path(path) {
            self.plain("[");
            self.out.push_str(path);
            self.out.push(']');
        } else if self.link.is_some() {
            self.text(path);
        } else {
            // Not a file type that txt2tags takes for an image: link to it.
            let target = link_target(path);
            self.start_link(&target, false);
            self.text(&target);
            self.end_link();
        }
    }
}

// ── Helpers ─────────────────────────────────────────────────────────────────────

fn single_line(text: &str) -> Cow<'_, str> {
    if text.contains(['\n', '\r']) {
        Cow::Owned(text.replace(['\n', '\r'], " "))
    } else {
        Cow::Borrowed(text)
    }
}

fn unix_line_ends(text: &str) -> Cow<'_, str> {
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

/// Whether a macro without a format would go on with `next`.
fn continues_macro(next: &str) -> bool {
    next.starts_with(is_word_char) || (next.starts_with('(') && next.contains(')'))
}

/// Whether `content` can follow `written` between the same `mark`s. Each fits by itself, so only
/// the place where they meet matters.
fn fits_joined(written: &str, content: &str, mark: &str) -> bool {
    let marks = written
        .bytes()
        .rev()
        .take(3)
        .take_while(|&b| b == mark.as_bytes()[0])
        .count();
    let before = &written[..written.len() - marks];
    let end = &written[before.len()..];
    match before.chars().next_back() {
        Some(last) => fits_marks(&format!("x{last}{end}{content}"), mark),
        None => fits_marks(&format!("{end}{content}"), mark),
    }
}

/// Whether `text` has pipes between spaces, given whether spaces surround the text itself.
fn closes_cell(text: &str, after_space: bool, before_space: bool) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while let Some(p) = bytes[i..].iter().position(|&b| b == b'|') {
        let start = i + p;
        let end = start + bytes[start..].iter().take_while(|&&b| b == b'|').count();
        let space_before = match start.checked_sub(1) {
            Some(before) => bytes[before] == b' ',
            None => after_space,
        };
        let space_after = bytes.get(end).map_or(before_space, |&b| b == b' ');
        if space_before && space_after {
            return true;
        }
        i = end;
    }
    false
}

/// Whether what surrounds `text` can turn it into markup. All that marks, links, addresses and cells
/// need, at least one of which must come from the text.
fn is_risky(text: &str) -> bool {
    let bytes = text.as_bytes();
    let is_mark = |b: &u8| b"*/_-`\"'%".contains(b);
    let is_dot_address =
        |w: &[u8]| w.eq_ignore_ascii_case(b"www") || w.eq_ignore_ascii_case(b"ftp");
    bytes.first().is_some_and(is_mark)
        || bytes.last().is_some_and(is_mark)
        || bytes.iter().any(|b| b"[]|:@".contains(b))
        || bytes.windows(2).any(|w| w[0] == w[1] && is_mark(&w[0]))
        || bytes.windows(3).any(is_dot_address)
}

/// Whether `url` could be a plain address, depending on what follows.
fn can_be_address(url: &str) -> bool {
    !url.is_empty() && !url.contains(char::is_whitespace) && is_plain_label(url)
}

fn percent_encode(url: &str) -> String {
    let mut encoded = String::with_capacity(url.len());
    for b in url.bytes() {
        if b.is_ascii_alphanumeric() || b"%._/~:,=$@&+-?#;*".contains(&b) {
            encoded.push(b.into());
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    encoded
}

/// `url` in a form that `[label address]` accepts.
fn link_target(url: &str) -> String {
    if is_link_target(url) {
        return url.to_string();
    }
    let encoded = percent_encode(url);
    if is_link_target(&encoded) {
        return encoded;
    }
    let encoded = encoded
        .replace('?', "%3F")
        .replace('#', "%23")
        .replace(';', "%3B")
        .replace('*', "%2A");
    if encoded.is_empty() {
        "#".to_string()
    } else {
        encoded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_before_finish() {
        let mut w = Writer::new(Vec::new());
        w.write_event(Event::StartParagraph);
        w.write_event(Event::Text("Hello".into()));
        w.write_event(Event::EndParagraph);
        assert_eq!(w.sink, b"\nHello\n\n");
    }

    #[test]
    fn events_give_the_same_text_as_the_tree() {
        let input = "T\nA\nD\n\n%!target: html\n+ N +[n]\n\na **b //c//** ``d``\n% x\ne\n\n''' f\ng\n\"\"\"\nh\n\"\"\"\n\n- 1\n  - 2\n  -\n  after\n- 3\n\n\n|| a |  b |\n| c ||\n\n\t\tq\n\tr\n";
        let mut w = Writer::new(Vec::new());
        crate::events(input).for_each(|e| w.write_event(e));
        let written = String::from_utf8(w.finish()).unwrap();
        assert_eq!(written, crate::emit(&crate::parse_str(input)));
    }
}
