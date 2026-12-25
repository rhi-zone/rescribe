//! Streaming ZimWiki writer.
//!
//! Bytes go to the sink as events arrive; the only state is what the
//! position in the document requires.
//!
//! Zim has no escape syntax outside of table cells. Text that reads as markup
//! is written as it is and will be read as markup;
//! [`ZimwikiDoc::emit_checked`](crate::ZimwikiDoc::emit_checked) reports it.
//!
//! What can be written another way is:
//! - Markup that spans lines is closed at the end of a line and opened again on
//!   the next.
//! - Markup inside its own kind, a script inside a script, a link inside a
//!   link, and markup without content are left out, but not their content.
//! - `//` after a colon doesn't close italics, so final colons follow them.
//! - A `'''` block with a line that would close it becomes a `{{{code:` object,
//!   and the other way around.

use std::io::Write;

use crate::ast::{Align, Checkbox, Column, Marker};
use crate::block::closes_block;
use crate::events::Event;
use crate::inline::{Style, is_url_link};

/// Zim writes this many dashes and reads five or more.
const RULE: &str = "--------------------";

/// Output is handed to the sink in pieces of about this size, and after each
/// top-level block.
const FLUSH_SIZE: usize = 8 * 1024;

/// An open block.
enum Frame {
    Paragraph {
        indent: usize,
    },
    /// A paragraph on the line of its item's marker.
    ItemText,
    Heading {
        level: u8,
        /// Whether the opening signs are written. Zim has no empty headings.
        started: bool,
    },
    /// `level` is the indentation of the list's items.
    List {
        level: usize,
    },
    Item {
        level: usize,
        /// Whether the line with the marker still needs its newline.
        on_marker_line: bool,
    },
    Table {
        columns: Vec<Column>,
        rows: usize,
        /// Cells of the current row written so far.
        cells: usize,
    },
}

/// Inline markup that was started and not ended.
struct Open {
    /// `None` for a link.
    style: Option<Style>,
    url: String,
    autolink: bool,
    /// Whether it is left out because it is in markup that can't contain it.
    unwritten: bool,
    /// Whether its opening delimiter is written on this line. That waits for
    /// content.
    is_open: bool,
    has_content: bool,
}

/// Content at the end of open italics that must not be followed by their
/// closing `//`.
#[derive(Default)]
enum Held {
    #[default]
    Nothing,
    Colons(usize),
    /// A bare address that ends in a slash.
    Autolink(String),
}

/// Streaming ZimWiki writer.
///
/// Feed events with [`write_event`](Writer::write_event), then call
/// [`finish`](Writer::finish) to write what is still buffered and recover
/// the sink. Errors of the sink are ignored.
pub struct Writer<W: Write> {
    sink: W,
    out: String,
    stack: Vec<Frame>,
    in_cell: bool,
    open: Vec<Open>,
    held: Held,
    /// The number of elements in `open` up to the italics that `held` is in.
    held_in: usize,
    has_headers: bool,
    body_started: bool,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Self::with_capacity(sink, 0)
    }

    /// Like [`Writer::new`], but reserves `capacity` bytes for the output
    /// buffer up front.
    pub fn with_capacity(sink: W, capacity: usize) -> Self {
        Writer {
            sink,
            out: String::with_capacity(capacity),
            stack: Vec::new(),
            in_cell: false,
            open: Vec::new(),
            held: Held::Nothing,
            held_in: 0,
            has_headers: false,
            body_started: false,
        }
    }

    /// Write one event.
    pub fn write_event(&mut self, event: Event<'_>) {
        match event {
            Event::Header { name, value } => {
                self.has_headers = true;
                let value = value.replace('\n', "\n\t");
                self.push(&[&name, ": ", &value, "\n"]);
            }
            Event::StartParagraph { indent } => {
                if let Some(Frame::Item {
                    on_marker_line: true,
                    ..
                }) = self.stack.last()
                {
                    self.stack.push(Frame::ItemText);
                } else {
                    let indent = indent + self.start_block();
                    self.tabs(indent);
                    self.stack.push(Frame::Paragraph { indent });
                }
            }
            Event::EndParagraph => {
                if let Some(Frame::ItemText) = self.stack.pop() {
                    self.end_marker_line();
                } else {
                    self.out.push('\n');
                    self.end_block();
                }
            }
            Event::StartHeading { level } => self.stack.push(Frame::Heading {
                level,
                started: false,
            }),
            Event::EndHeading => {
                if let Some(Frame::Heading {
                    level,
                    started: true,
                }) = self.stack.pop()
                {
                    self.out.push(' ');
                    self.heading_marks(level);
                    self.out.push('\n');
                    self.end_block();
                }
            }
            Event::CodeBlock { indent, content } => self.fenced(indent, None, &content),
            Event::Object {
                indent,
                object_type,
                params,
                content,
            } => self.fenced(indent, Some((&object_type, &params)), &content),
            Event::HorizontalRule => {
                let is_first = !self.body_started;
                self.start_block();
                if is_first {
                    // Zim reads a rule on the first line as text.
                    self.out.push('\n');
                }
                self.push(&[RULE, "\n"]);
                self.end_block();
            }
            Event::StartList { indent, .. } => {
                let level = indent + self.start_block();
                self.stack.push(Frame::List { level });
            }
            Event::EndList => {
                self.stack.pop();
                self.end_block();
            }
            Event::StartListItem { marker } => {
                let level = match self.stack.last() {
                    Some(Frame::List { level }) => *level,
                    _ => 0,
                };
                self.tabs(level);
                match &marker {
                    Marker::Bullet => self.out.push_str("* "),
                    Marker::UnicodeBullet => self.out.push_str("• "),
                    Marker::Checkbox(state) => self.out.push_str(match state {
                        Checkbox::Unchecked => "[ ] ",
                        Checkbox::Checked => "[*] ",
                        Checkbox::XChecked => "[x] ",
                        Checkbox::Migrated => "[>] ",
                        Checkbox::Transmigrated => "[<] ",
                    }),
                    Marker::Number(number) => self.push(&[number, ". "]),
                }
                self.stack.push(Frame::Item {
                    level,
                    on_marker_line: true,
                });
            }
            Event::EndListItem => {
                self.end_marker_line();
                self.stack.pop();
            }
            Event::StartTable { columns } => {
                self.start_block();
                self.stack.push(Frame::Table {
                    columns,
                    rows: 0,
                    cells: 0,
                });
            }
            Event::EndTable => {
                if let Some(Frame::Table {
                    rows: 1, columns, ..
                }) = self.stack.pop()
                {
                    // Zim reads a header row alone as text.
                    self.out.push('|');
                    for _ in &columns {
                        self.out.push_str("  |");
                    }
                    self.out.push('\n');
                }
                self.end_block();
            }
            Event::StartTableRow => self.out.push('|'),
            Event::EndTableRow => self.end_row(),
            Event::StartTableCell => {
                self.out.push(' ');
                self.in_cell = true;
            }
            Event::EndTableCell => {
                self.in_cell = false;
                if let Some(Frame::Table {
                    columns,
                    rows,
                    cells,
                }) = self.stack.last_mut()
                {
                    if *rows == 0 && columns.get(*cells).is_some_and(|column| column.wrap) {
                        self.out.push_str(" <");
                    }
                    *cells += 1;
                }
                self.out.push_str(" |");
            }

            Event::Text(text) => self.text(&text),
            Event::LineBreak => self.line_break(),
            Event::StartBold => self.start_inline(Some(Style::Bold), "", false),
            Event::StartItalic => self.start_inline(Some(Style::Italic), "", false),
            Event::StartUnderline => self.start_inline(Some(Style::Underline), "", false),
            Event::StartStrikethrough => {
                self.start_inline(Some(Style::Strikethrough), "", false);
            }
            Event::StartSubscript => self.start_inline(Some(Style::Subscript), "", false),
            Event::StartSuperscript => self.start_inline(Some(Style::Superscript), "", false),
            Event::StartLink { url, autolink } => self.start_inline(None, &url, autolink),
            Event::EndBold
            | Event::EndItalic
            | Event::EndUnderline
            | Event::EndStrikethrough
            | Event::EndSubscript
            | Event::EndSuperscript
            | Event::EndLink => self.end_inline(),
            Event::InlineCode(text) => {
                for (i, line) in text.split('\n').enumerate() {
                    if i > 0 {
                        self.line_break();
                    }
                    if !line.is_empty() {
                        self.content();
                        self.put_all(&["''", line, "''"]);
                    }
                }
            }
            Event::InlineImage { url, options, alt } => {
                self.content();
                self.put_all(&["{{", &url]);
                if let Some(options) = options {
                    self.put_all(&["?", &options]);
                }
                if let Some(alt) = alt {
                    self.out.push_str(if self.in_cell { "\\|" } else { "|" });
                    self.put(&alt);
                }
                self.put("}}");
            }
            Event::Anchor { name } => {
                self.content();
                self.put_all(&["{{id: ", &name, "}}"]);
            }
            Event::Tag { name } => {
                self.content();
                self.put_all(&["@", &name]);
            }
        }
        if self.stack.is_empty() || self.out.len() >= FLUSH_SIZE {
            self.flush();
        }
    }

    /// Write out the buffer and return the sink.
    pub fn finish(mut self) -> W {
        self.flush();
        self.sink
    }

    fn flush(&mut self) {
        let _ = self.sink.write_all(self.out.as_bytes());
        self.out.clear();
    }

    fn push(&mut self, parts: &[&str]) {
        for part in parts {
            self.out.push_str(part);
        }
    }

    fn tabs(&mut self, count: usize) {
        self.out.extend(std::iter::repeat_n('\t', count));
    }

    fn heading_marks(&mut self, level: u8) {
        let count = 7 - usize::from(level.clamp(1, 5));
        self.out.extend(std::iter::repeat_n('=', count));
    }

    /// Writes the start of an open heading before its first content.
    fn start_heading(&mut self) {
        if let Some(&Frame::Heading {
            level,
            started: false,
        }) = self.stack.last()
        {
            self.stack.pop();
            self.start_block();
            self.heading_marks(level);
            self.out.push(' ');
            self.stack.push(Frame::Heading {
                level,
                started: true,
            });
        }
    }

    /// Ends the line with the marker of the enclosing item, if any, and
    /// returns the indentation of blocks inside that item.
    fn start_block(&mut self) -> usize {
        self.end_marker_line();
        if let Some(Frame::Item { level, .. }) = self.stack.last() {
            return level + 1;
        }
        if !self.body_started {
            self.body_started = true;
            if self.has_headers {
                self.out.push('\n');
            }
        }
        0
    }

    /// Separates top-level blocks. A blank line in an item would end its list.
    fn end_block(&mut self) {
        if self.stack.is_empty() {
            self.out.push('\n');
        }
    }

    fn end_marker_line(&mut self) {
        if let Some(Frame::Item { on_marker_line, .. }) = self.stack.last_mut()
            && std::mem::take(on_marker_line)
        {
            self.out.push('\n');
        }
    }

    /// Writes an object of a type and with parameters, or verbatim text.
    fn fenced(&mut self, indent: usize, object: Option<(&str, &str)>, content: &str) {
        let indent = indent + self.start_block();
        let closed_by = |is_object| {
            content
                .split('\n')
                .any(|line| closes_block(line, is_object))
        };
        let object = match object {
            None if indent == 0 && closed_by(false) && !closed_by(true) => Some(("code", "")),
            Some(("code", "")) if indent == 0 && closed_by(true) && !closed_by(false) => None,
            object => object,
        };
        self.tabs(indent);
        match object {
            Some((object_type, params)) => {
                let space = if params.is_empty() { "" } else { " " };
                self.push(&["{{{", object_type, ":", space, params, "\n"]);
            }
            None => self.out.push_str("'''\n"),
        }
        if content.bytes().all(|b| b == b'\n') {
            self.out.push_str(content);
        } else {
            for line in content.split('\n') {
                // A closing line must be indented like the opening one, and
                // unindented lines are read as they are.
                if !line.is_empty() && !closes_block(line, object.is_some()) {
                    self.tabs(indent);
                }
                self.push(&[line, "\n"]);
            }
        }
        self.tabs(indent);
        self.push(&[if object.is_some() { "}}}" } else { "'''" }, "\n"]);
        self.end_block();
    }

    fn end_row(&mut self) {
        let Some(Frame::Table {
            columns,
            rows,
            cells,
        }) = self.stack.last_mut()
        else {
            return;
        };
        if *cells == 0 {
            self.out.push_str("  |");
        }
        self.out.push('\n');
        if *rows == 0 {
            if columns.len() < (*cells).max(1) {
                columns.resize((*cells).max(1), Column::default());
            }
            self.out.push('|');
            for column in columns {
                self.out.push_str(match column.align {
                    Align::Normal => "-----|",
                    Align::Left => ":----|",
                    Align::Right => "----:|",
                    Align::Center => ":---:|",
                });
            }
            self.out.push('\n');
        }
        *rows += 1;
        *cells = 0;
    }

    fn start_inline(&mut self, style: Option<Style>, url: &str, autolink: bool) {
        let is_script = |style| matches!(style, Some(Style::Subscript | Style::Superscript));
        let nests = self.open.iter().any(|open| {
            !open.unwritten && (open.style == style || is_script(open.style) && is_script(style))
        });
        self.open.push(Open {
            style,
            url: url.to_string(),
            autolink,
            unwritten: nests,
            is_open: false,
            has_content: false,
        });
    }

    fn end_inline(&mut self) {
        if self.held_in == self.open.len() {
            self.release();
        }
        let Some(open) = self.open.pop() else {
            return;
        };
        if open.is_open {
            self.close(open.style);
        } else if open.style.is_none() && !open.has_content {
            if open.unwritten {
                self.text(&open.url);
                return;
            }
            self.content();
            if !open.autolink || !is_url_link(&open.url) {
                self.put_all(&["[[", &open.url, "]]"]);
            } else if open.url.ends_with('/')
                && let Some(depth) = self.italics()
            {
                self.held = Held::Autolink(open.url);
                self.held_in = depth;
            } else {
                self.put(&open.url);
            }
        }
    }

    /// The number of elements in `open` up to the innermost one that is
    /// written, if that is italics.
    fn italics(&self) -> Option<usize> {
        let innermost = self.open.iter().rposition(|open| !open.unwritten)?;
        (self.open[innermost].style == Some(Style::Italic)).then_some(innermost + 1)
    }

    /// Writes what must come before more content.
    fn content(&mut self) {
        self.start_heading();
        match std::mem::take(&mut self.held) {
            Held::Nothing => {}
            Held::Colons(count) => {
                self.open_first(self.held_in);
                self.colons(count);
            }
            Held::Autolink(url) => self.put(&url),
        }
        self.held_in = 0;
        self.open_first(self.open.len());
    }

    /// Opens the markup in the first `count` elements of `open`.
    fn open_first(&mut self, count: usize) {
        for i in 0..count {
            let open = &mut self.open[i];
            open.has_content = true;
            if open.unwritten || std::mem::replace(&mut open.is_open, true) {
                continue;
            }
            match open.style {
                Some(style) => self.out.push_str(delimiters(style).0),
                None => {
                    let url = std::mem::take(&mut open.url);
                    self.put_all(&["[[", &url]);
                    self.out.push_str(if self.in_cell { "\\|" } else { "|" });
                    self.open[i].url = url;
                }
            }
        }
    }

    /// Ends italics whose last content was held back, and writes that content.
    fn release(&mut self) {
        let held = std::mem::take(&mut self.held);
        let Some(italics) = std::mem::take(&mut self.held_in).checked_sub(1) else {
            return;
        };
        self.start_heading();
        self.open_first(italics);
        if let Held::Autolink(url) = &held {
            self.put_all(&["[[", url, "]]"]);
        }
        if std::mem::take(&mut self.open[italics].is_open) {
            self.close(Some(Style::Italic));
        }
        if let Held::Colons(count) = held {
            self.colons(count);
        }
    }

    fn colons(&mut self, count: usize) {
        self.out.extend(std::iter::repeat_n(':', count));
    }

    fn close(&mut self, style: Option<Style>) {
        self.out
            .push_str(style.map_or("]]", |style| delimiters(style).1));
    }

    fn text(&mut self, text: &str) {
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.line_break();
            }
            if !line.is_empty() {
                self.text_line(line);
            }
        }
    }

    fn text_line(&mut self, line: &str) {
        let Some(depth) = self.italics() else {
            self.content();
            return self.put(line);
        };
        let body = line.trim_end_matches(':');
        let mut colons = line.len() - body.len();
        match self.held {
            Held::Colons(before) if body.is_empty() => colons += before,
            Held::Nothing if body.is_empty() => {}
            _ => {
                self.content();
                self.put(body);
            }
        }
        if colons > 0 {
            self.held = Held::Colons(colons);
            self.held_in = depth;
        }
    }

    /// Markup can't span lines, so what is open is closed, and opened again
    /// before the next content.
    fn line_break(&mut self) {
        let indent = match self.stack.last() {
            Some(&Frame::Paragraph { indent }) => indent,
            _ if self.in_cell => 0,
            _ => return self.text_line(" "),
        };
        self.release();
        for i in (0..self.open.len()).rev() {
            if std::mem::take(&mut self.open[i].is_open) {
                self.close(self.open[i].style);
            }
        }
        if self.in_cell {
            self.out.push_str("\\n");
        } else {
            self.out.push('\n');
            self.tabs(indent);
        }
    }

    fn put_all(&mut self, parts: &[&str]) {
        for part in parts {
            self.put(part);
        }
    }

    /// Writes part of one line, with the escapes of table cells in these.
    fn put(&mut self, text: &str) {
        if !self.in_cell && !text.contains('\n') {
            return self.out.push_str(text);
        }
        for c in text.chars() {
            match c {
                '\n' if !self.in_cell => self.out.push(' '),
                '\n' => self.out.push_str("\\n"),
                '\t' if self.in_cell => self.out.push_str("\\t"),
                '\\' | '|' if self.in_cell => {
                    self.out.push('\\');
                    self.out.push(c);
                }
                _ => self.out.push(c),
            }
        }
    }
}

fn delimiters(style: Style) -> (&'static str, &'static str) {
    match style {
        Style::Bold => ("**", "**"),
        Style::Italic => ("//", "//"),
        Style::Underline => ("__", "__"),
        Style::Strikethrough => ("~~", "~~"),
        Style::Subscript => ("_{", "}"),
        Style::Superscript => ("^{", "}"),
    }
}
