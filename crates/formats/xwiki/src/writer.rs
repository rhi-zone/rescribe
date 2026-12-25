//! Streaming writer: events in, XWiki 2.1 source out.

use std::io::{self, Write};

use crate::ast::{Diagnostic, Severity};
use crate::events::Event;
use crate::lexer::{Freestanding, Scanner, Src, is_word, trim_macro_content, unescape_verbatim};
use crate::machine::Style;

/// Buffered output is handed to the sink once it exceeds this many bytes.
const FLUSH_AT: usize = 8 * 1024;

/// Labels nested deeper than this lose their link and keep their text: each
/// level doubles the escapes.
const MAX_LABELS: usize = 24;

/// What the text about to be written follows, where that changes what needs
/// escaping.
#[derive(Clone, Copy, PartialEq)]
enum After {
    Other,
    /// Start of a line; line-level markers are recognized.
    LineStart,
    /// `**` at the start of a line, which a space or more list markers would
    /// turn into a list item.
    StarsAtLineStart,
    /// `(% %)` at the start of a line. The offset in `out` is where it starts.
    ParamsAtLineStart(usize),
    /// Markers that swallow spaces: `=` and `)))`.
    SpaceEater,
    CellMarker,
    QuoteMarker,
}

#[derive(Clone, Copy, PartialEq)]
enum Within {
    Blocks,
    Heading,
    Table,
}

enum Frame {
    /// The document, a group, or the caption of an image.
    Container {
        kind: Container,
        /// No block was written in it yet.
        first: bool,
        /// Pending `EmptyLines`.
        empty_lines: usize,
        /// To restore at the end.
        within: Within,
        rows: Vec<u8>,
        quote_depth: usize,
    },
    Paragraph {
        mark: Option<Mark>,
    },
    Heading {
        level: usize,
        empty_at: u64,
    },
    List {
        row: u8,
        /// No item was written in it yet.
        first: bool,
    },
    Item {
        /// Whether something was written in it.
        started: bool,
    },
    Definitions {
        first: bool,
    },
    Quote,
    Table {
        first_row: bool,
    },
    Row {
        params: String,
        first_cell: bool,
        start: bool,
    },
    Cell,
    Label(Label),
    /// A link beyond `MAX_LABELS`.
    PlainLabel,
}

/// Where a block paragraph starts, to take it back if it stays empty.
struct Mark {
    /// Output length before the separator and after it.
    before: u64,
    start: u64,
    /// State before the separator.
    first: bool,
    newlines: usize,
}

enum Container {
    Document,
    Group,
    Caption(Label),
}

/// Bracketed link or image whose label is being written to `out`.
struct Label {
    outer: Vec<u8>,
    outer_state: State,
    /// Escaped `url||params`, with `image:` if it is one.
    target: String,
    /// To restore at the end: a label is parsed on its own.
    within: Within,
    styles: [usize; 7],
    formats: Vec<String>,
}

/// State of the current line.
#[derive(Clone)]
struct State {
    after: After,
    /// The last byte, if it is unescaped text that could join what follows.
    tail: Option<u8>,
    /// Range in `out` of a link or image without brackets that was written
    /// last. What follows must not extend it.
    freestanding: Option<(usize, usize)>,
    /// Closing markers held back after a freestanding construct: they would
    /// become part of it, and at the end of a block they are optional.
    held: Vec<u8>,
    /// Trailing line terminators.
    newlines: usize,
}

impl State {
    fn new(after: After) -> Self {
        State {
            after,
            tail: None,
            freestanding: None,
            held: Vec::new(),
            newlines: 0,
        }
    }
}

/// Writes XWiki source as events arrive.
///
/// Holds the output of links and captions until they end, as their text is
/// escaped as a whole; otherwise at most a few kilobytes.
pub struct Writer<W: Write> {
    sink: W,
    error: Option<io::Error>,
    out: Vec<u8>,
    /// Bytes no longer in `out`.
    flushed: u64,
    frames: Vec<Frame>,
    labels: usize,
    state: State,
    within: Within,
    /// List markers of the open items.
    rows: Vec<u8>,
    /// The marker of the innermost item is not written yet: if a list comes
    /// first in it, that one's marker opens both.
    item_pending: bool,
    quote_depth: usize,
    /// Nesting count per style. Only the outermost one has markers.
    styles: [usize; 7],
    formats: Vec<String>,
    /// Closer of a construct that the source left unclosed. It is only written
    /// if something follows.
    unclosed: Option<Vec<u8>>,
    diagnostics: Vec<Diagnostic>,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Self::with_capacity(sink, 0)
    }

    pub fn with_capacity(sink: W, capacity: usize) -> Self {
        Writer {
            sink,
            error: None,
            out: Vec::with_capacity(capacity),
            flushed: 0,
            frames: vec![Frame::Container {
                kind: Container::Document,
                first: true,
                empty_lines: 0,
                within: Within::Blocks,
                rows: Vec::new(),
                quote_depth: 0,
            }],
            labels: 0,
            state: State::new(After::LineStart),
            within: Within::Blocks,
            rows: Vec::new(),
            item_pending: false,
            quote_depth: 0,
            styles: [0; 7],
            formats: Vec::new(),
            unclosed: None,
            diagnostics: Vec::new(),
        }
    }

    /// Write one event. Errors of the sink are kept for [`Writer::take_error`],
    /// and nothing more is written after one.
    pub fn write_event(&mut self, event: Event<'_>) {
        if self.unclosed.is_some() && !is_end(&event) {
            let closer = self.unclosed.take().unwrap_or_default();
            self.raw(&closer);
        }
        if !matches!(
            event,
            Event::StartList { .. }
                | Event::StartListItem { .. }
                | Event::StartDefinitionList { .. }
                | Event::StartDefinitionItem { .. }
        ) {
            self.write_item_marker();
        }
        self.dispatch(event);
        let movable = !matches!(self.state.after, After::ParamsAtLineStart(_))
            && self.state.freestanding.is_none()
            && self.state.tail.is_none();
        if self.labels == 0 && movable && self.out.len() >= FLUSH_AT {
            self.flush();
        }
    }

    /// Finish the document and return the sink.
    pub fn finish(mut self) -> W {
        self.write_item_marker();
        while self.frames.len() > 1 {
            self.end();
        }
        self.end_container();
        self.flush();
        if self.error.is_none()
            && let Err(e) = self.sink.flush()
        {
            self.error = Some(e);
        }
        self.sink
    }

    /// The first error the sink returned, if any.
    pub fn take_error(&mut self) -> Option<io::Error> {
        self.error.take()
    }

    /// Take the reports of what XWiki has no way to express, and was therefore
    /// written differently. They have no span.
    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.diagnostics)
    }

    fn warn(&mut self, code: &'static str, message: &str) {
        let diagnostic = Diagnostic::new(Severity::Warning, message).with_code(code);
        self.diagnostics.push(diagnostic);
    }

    fn flush(&mut self) {
        if self.error.is_none()
            && let Err(e) = self.sink.write_all(&self.out)
        {
            self.error = Some(e);
        }
        self.flushed += self.out.len() as u64;
        self.out.clear();
    }

    fn written(&self) -> u64 {
        self.flushed + self.out.len() as u64
    }

    fn dispatch(&mut self, event: Event<'_>) {
        match event {
            Event::StartParagraph { params } => self.start_paragraph(&params),
            Event::StartHeading { level, params } => {
                self.start_block(&params);
                let level = level.clamp(1, 6) as usize;
                self.raw(&b"======"[..level]);
                self.raw(b" ");
                self.within = Within::Heading;
                self.state.after = After::SpaceEater;
                let empty_at = self.written();
                self.frames.push(Frame::Heading { level, empty_at });
            }
            Event::StartBlockquote { params } => {
                if self.quote_depth == 0 {
                    self.start_block(&params);
                }
                self.quote_depth += 1;
                self.frames.push(Frame::Quote);
            }
            Event::StartList { ordered, params } => {
                let row = if ordered { b'1' } else { b'*' };
                self.start_list(&params, Frame::List { row, first: true });
            }
            Event::StartListItem { params } => {
                let row = match self.frames.last() {
                    Some(Frame::List { row, .. }) => *row,
                    _ => b'*',
                };
                self.start_item(row, &params);
            }
            Event::StartDefinitionList { params } => {
                self.start_list(&params, Frame::Definitions { first: true });
            }
            Event::StartDefinitionItem { is_term, params } => {
                self.start_item(if is_term { b';' } else { b':' }, &params);
            }
            Event::StartTable { params } => {
                self.start_block(&params);
                self.within = Within::Table;
                self.frames.push(Frame::Table { first_row: true });
            }
            Event::StartTableRow { params } => {
                let first = match self.frames.last_mut() {
                    Some(Frame::Table { first_row }) => std::mem::take(first_row),
                    _ => false,
                };
                self.frames.push(Frame::Row {
                    params: format_params(&params),
                    first_cell: true,
                    start: first,
                });
            }
            Event::StartTableCell {
                is_header,
                bang,
                params,
            } => self.start_cell(is_header, bang, &params),
            Event::StartGroup { params } => self.start_group(&params),
            Event::EndParagraph
            | Event::EndHeading
            | Event::EndBlockquote
            | Event::EndList
            | Event::EndListItem
            | Event::EndDefinitionList
            | Event::EndDefinitionItem
            | Event::EndTable
            | Event::EndTableRow
            | Event::EndTableCell
            | Event::EndGroup
            | Event::EndLink
            | Event::EndCaptionedImage => {
                if self.frames.len() > 1 {
                    self.end();
                }
            }
            Event::CodeBlock {
                language,
                params,
                content,
                closed,
            } => {
                let mut source = String::new();
                let language = language.as_deref().map(|l| ("language", l));
                let params = params.iter().map(|(k, v)| (k.as_str(), v.as_str()));
                push_pairs(&mut source, language.into_iter().chain(params));
                self.start_block(&[]);
                self.macro_call("code", &source, Some(&content), closed, true);
            }
            Event::VerbatimBlock {
                params,
                content,
                closed,
            } => {
                self.start_block(&params);
                self.verbatim(&content, closed);
            }
            Event::HorizontalRule { params } => {
                self.start_block(&params);
                self.raw(b"----");
            }
            Event::MacroBlock {
                name,
                params,
                content,
                closed,
            } => {
                self.start_block(&[]);
                self.macro_call(&name, &params, content.as_deref(), closed, true);
            }
            Event::EmptyLines { count } => {
                if let Some(Frame::Container { empty_lines, .. }) = self.frames.last_mut() {
                    *empty_lines += count;
                }
            }
            Event::Text(text) => self.text(&text),
            Event::SoftBreak => self.soft_break(),
            Event::LineBreak => self.token(b"\\\\"),
            Event::StartBold => self.start_style(Style::Bold),
            Event::EndBold => self.end_style(Style::Bold),
            Event::StartItalic => self.start_style(Style::Italic),
            Event::EndItalic => self.end_style(Style::Italic),
            Event::StartUnderline => self.start_style(Style::Underline),
            Event::EndUnderline => self.end_style(Style::Underline),
            Event::StartStrikeout => self.start_style(Style::Strikeout),
            Event::EndStrikeout => self.end_style(Style::Strikeout),
            Event::StartSuperscript => self.start_style(Style::Superscript),
            Event::EndSuperscript => self.end_style(Style::Superscript),
            Event::StartSubscript => self.start_style(Style::Subscript),
            Event::EndSubscript => self.end_style(Style::Subscript),
            Event::StartMonospace => self.start_style(Style::Monospace),
            Event::EndMonospace => self.end_style(Style::Monospace),
            Event::StartFormat { params } => {
                let source = format!("(%{}%)", spaced_pairs(&params));
                self.inline_params(&source);
                self.formats.push(source);
            }
            Event::EndFormat => {
                self.formats.pop();
                let source = self.formats.last().cloned();
                self.closing(source.as_deref().unwrap_or("(%%)").as_bytes());
            }
            Event::Verbatim { content, closed } => self.verbatim(&content, closed),
            Event::MacroInline {
                name,
                params,
                content,
                closed,
            } => self.macro_call(&name, &params, content.as_deref(), closed, false),
            Event::StartLink {
                url,
                params,
                freestanding,
            } => self.start_link(&url, &params, freestanding),
            Event::InlineImage {
                url,
                alt,
                params,
                freestanding,
            } => {
                let source = format!("image:{url}");
                let plain = freestanding && alt.is_none() && params.is_empty();
                if !(plain && self.try_freestanding(&source)) {
                    let target = target(&source, alt.as_deref(), &params);
                    self.token(format!("[[{target}]]").as_bytes());
                }
            }
            Event::StartCaptionedImage { url, alt, params } => {
                let target = target(&format!("image:{url}"), alt.as_deref(), &params);
                let label = self.open_label(target, After::LineStart);
                self.push_container(Container::Caption(label));
            }
        }
    }

    // ── Primitives ──────────────────────────────────────────────────────────

    /// Append markup that can't interact with what precedes it.
    fn raw(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.settle(bytes);
        self.out.extend_from_slice(bytes);
        self.state.after = After::Other;
        self.state.tail = None;
        self.state.newlines = 0;
        self.check_freestanding();
    }

    /// Append an inline markup token, keeping the text before it apart from it.
    fn token(&mut self, bytes: &[u8]) {
        let joins = match self.state.tail {
            Some(b':') => bytes.starts_with(b"//"),
            Some(b'!') => bytes.starts_with(b"!"),
            Some(b' ') => false,
            Some(t) => bytes.first() == Some(&t),
            None => false,
        };
        if joins {
            self.escape_tail();
        }
        self.raw(bytes);
    }

    fn escape_tail(&mut self) {
        if self.state.tail.take().is_some() {
            let last = self.out.len() - 1;
            self.out.insert(last, b'~');
        }
    }

    /// Write the closers held back, now that something follows on the line.
    fn settle(&mut self, next: &[u8]) {
        if self.state.freestanding.is_some() && !next.starts_with(b"\n") {
            let held = std::mem::take(&mut self.state.held);
            self.out.extend_from_slice(&held);
        }
    }

    /// Put the last freestanding construct in brackets if what follows it would
    /// be taken as part of it.
    fn check_freestanding(&mut self) {
        let Some((start, end)) = self.state.freestanding.take() else {
            return;
        };
        if freestanding_len(&self.out[start..]) == Some(end - start) {
            return;
        }
        let is_name = [&b"image:"[..], b"attach:"]
            .iter()
            .any(|scheme| self.out[start..].starts_with(scheme));
        let unused = [Style::Superscript, Style::Subscript]
            .into_iter()
            .find(|&style| self.styles[style as usize] == 0);
        if let Some(style) = unused
            && !is_name
            && self.out.get(end) == Some(&b'~')
        {
            // The escape is a URI character. A format without content separates
            // the two and is otherwise void.
            self.out.splice(end..end, style.marker().repeat(2));
        } else {
            let url = String::from_utf8_lossy(&self.out[start..end]).into_owned();
            let bracketed = format!("[[{}]]", escape_target(&url));
            self.out.splice(start..end, bracketed.into_bytes());
        }
    }

    /// Write a closing marker.
    fn closing(&mut self, marker: &[u8]) {
        if self.unclosed.is_some() {
            return;
        }
        if self.state.freestanding.is_some() {
            self.state.held.extend_from_slice(marker);
        } else {
            self.token(marker);
        }
    }

    /// End the inline content of a block.
    fn end_line(&mut self) {
        self.state.freestanding = None;
        self.state.held.clear();
    }

    /// Bring the number of trailing line terminators up to `count`.
    fn newlines(&mut self, count: usize) {
        self.end_line();
        while self.state.newlines < count {
            self.out.push(b'\n');
            self.state.newlines += 1;
        }
        self.state.after = After::LineStart;
        self.state.tail = None;
    }

    // ── Blocks ──────────────────────────────────────────────────────────────

    /// Separate a block from the previous one and write its parameters.
    fn start_block(&mut self, params: &[(String, String)]) {
        self.end_line();
        if let Some(Frame::Container {
            kind,
            first,
            empty_lines,
            ..
        }) = self.frames.last_mut()
        {
            let empty = std::mem::take(empty_lines);
            let is_first = std::mem::take(first);
            let base = match kind {
                _ if empty > 0 || !is_first => 2,
                Container::Group => 1,
                _ => 0,
            };
            self.newlines(base + empty);
        } else if self.state.after != After::LineStart {
            self.newlines(1);
        }
        self.write_line_params(params);
    }

    fn write_line_params(&mut self, params: &[(String, String)]) {
        if !params.is_empty() {
            self.raw(format_params(params).as_bytes());
            self.newlines(1);
        }
    }

    fn start_paragraph(&mut self, params: &[(String, String)]) {
        let mut mark = None;
        if self.quote_depth > 0 {
            self.quote_marker();
        } else {
            match self.frames.last_mut() {
                Some(Frame::Container { first, .. }) => {
                    let first = *first;
                    let before = self.written();
                    let newlines = self.state.newlines;
                    self.start_block(params);
                    if params.is_empty() {
                        mark = Some(Mark {
                            before,
                            start: self.written(),
                            first,
                            newlines,
                        });
                    }
                }
                Some(Frame::Item { started }) => {
                    if std::mem::replace(started, true) && self.state.after == After::Other {
                        self.newlines(1);
                    }
                }
                _ => {}
            }
        }
        self.frames.push(Frame::Paragraph { mark });
    }

    fn quote_marker(&mut self) {
        if self.state.after != After::LineStart {
            self.newlines(1);
        }
        let marker = vec![b'>'; self.quote_depth];
        self.raw(&marker);
        self.state.after = After::QuoteMarker;
    }

    fn start_list(&mut self, params: &[(String, String)], frame: Frame) {
        if let Some(Frame::Item { started }) = self.frames.last_mut() {
            *started = true;
            if !(self.item_pending && params.is_empty()) {
                self.write_item_marker();
                self.newlines(1);
                self.write_line_params(params);
            }
        } else {
            self.start_block(params);
        }
        self.frames.push(frame);
    }

    fn start_item(&mut self, row: u8, params: &[(String, String)]) {
        let first = match self.frames.last_mut() {
            Some(Frame::List { first, .. } | Frame::Definitions { first }) => std::mem::take(first),
            _ => false,
        };
        if !(self.item_pending && params.is_empty()) {
            self.write_item_marker();
            if self.state.after != After::LineStart {
                self.newlines(1);
            }
            self.write_line_params(params);
        }
        self.rows.push(row);
        self.frames.push(Frame::Item { started: false });
        self.item_pending = true;
        // The marker of a list nested in a later item would continue the item
        // before it. Terms have no nested lists.
        if !first || row == b';' {
            self.write_item_marker();
        }
    }

    fn write_item_marker(&mut self) {
        if !std::mem::take(&mut self.item_pending) {
            return;
        }
        let mut marker = self.rows.clone();
        if let Some(last) = marker.iter().rposition(|&b| b == b'1') {
            // The dot follows the last bullet or number.
            let end = marker[last..]
                .iter()
                .position(|b| matches!(b, b':' | b';'))
                .map_or(marker.len(), |i| last + i);
            marker.insert(end, b'.');
        }
        marker.push(b' ');
        self.raw(&marker);
    }

    fn start_cell(&mut self, is_header: bool, bang: bool, params: &[(String, String)]) {
        self.end_line_in_cell();
        if let Some(Frame::Row {
            params: row,
            first_cell,
            start,
        }) = self.frames.last_mut()
            && std::mem::take(first_cell)
        {
            let row = std::mem::take(row);
            let first_row = *start;
            if !first_row {
                self.newlines(1);
            }
            self.raw(row.as_bytes());
        }
        self.token(match (is_header, bang) {
            (false, false) => b"|",
            (true, false) => b"|=",
            (false, true) => b"!!",
            (true, true) => b"!=",
        });
        self.raw(format_params(params).as_bytes());
        if params.is_empty() {
            self.state.after = After::CellMarker;
        }
        self.frames.push(Frame::Cell);
    }

    /// Formats end with the cell, so their closers can be left out; the next
    /// marker still must not join a freestanding construct.
    fn end_line_in_cell(&mut self) {
        self.state.held.clear();
    }

    fn push_container(&mut self, kind: Container) {
        self.frames.push(Frame::Container {
            kind,
            first: true,
            empty_lines: 0,
            within: std::mem::replace(&mut self.within, Within::Blocks),
            rows: std::mem::take(&mut self.rows),
            quote_depth: std::mem::take(&mut self.quote_depth),
        });
    }

    fn start_group(&mut self, params: &[(String, String)]) {
        let source = format_params(params);
        match self.frames.last_mut() {
            Some(Frame::Container { .. }) => self.start_block(&[]),
            Some(Frame::Item { started }) => {
                let started = std::mem::replace(started, true);
                if started && self.state.after != After::SpaceEater {
                    self.newlines(1);
                }
            }
            _ => match self.state.after {
                // Otherwise they would be taken as the parameters of the cell.
                After::CellMarker if !source.is_empty() => self.raw(b"(%%)"),
                After::CellMarker | After::SpaceEater | After::LineStart => {}
                _ => self.newlines(1),
            },
        }
        self.raw(source.as_bytes());
        self.raw(b"(((");
        self.push_container(Container::Group);
    }

    /// Close the innermost construct.
    fn end(&mut self) {
        if matches!(self.frames.last(), Some(Frame::Container { .. })) {
            return self.end_container();
        }
        match self.frames.pop() {
            None | Some(Frame::Container { .. }) => {}
            Some(Frame::Paragraph { mark }) => self.end_paragraph(mark),
            Some(Frame::Heading { level, empty_at }) => {
                self.within = Within::Blocks;
                self.end_line();
                if self.unclosed.is_some() {
                    return;
                }
                if self.written() != empty_at {
                    if matches!(self.state.tail, Some(b' ')) {
                        self.escape_tail();
                    }
                    self.raw(b" ");
                }
                self.raw(&b"======"[..level]);
            }
            Some(Frame::Item { .. }) => {
                self.end_line();
                self.rows.pop();
            }
            Some(Frame::Quote) => self.quote_depth -= 1,
            Some(Frame::Table { .. }) => {
                self.within = Within::Blocks;
                self.end_line();
            }
            Some(
                Frame::List { .. } | Frame::Definitions { .. } | Frame::Row { .. } | Frame::Cell,
            ) => {}
            Some(Frame::PlainLabel) => {}
            Some(Frame::Label(label)) => self.close_label(label),
        }
    }

    fn end_paragraph(&mut self, mark: Option<Mark>) {
        self.end_line_in_cell();
        if self.within == Within::Blocks {
            self.end_line();
        }
        if let Some(mark) = mark
            && self.written() == mark.start
            && mark.before >= self.flushed
        {
            self.out.truncate((mark.before - self.flushed) as usize);
            self.state.newlines = mark.newlines;
            if let Some(Frame::Container { first, .. }) = self.frames.last_mut() {
                *first = mark.first;
            }
        }
    }

    /// Close the innermost container.
    fn end_container(&mut self) {
        let Some(Frame::Container {
            kind,
            first,
            empty_lines,
            within,
            rows,
            quote_depth,
        }) = self.frames.pop()
        else {
            return;
        };
        self.end_line();
        self.within = within;
        self.rows = rows;
        self.quote_depth = quote_depth;
        if self.unclosed.is_none() {
            let count = match kind {
                _ if empty_lines > 0 => empty_lines + 1,
                Container::Document if first => 0,
                Container::Caption(_) => 0,
                _ => 1,
            };
            self.newlines(count);
            if let Container::Group = kind {
                self.raw(b")))");
                self.state.after = After::SpaceEater;
            }
        }
        if let Container::Caption(label) = kind {
            self.close_label(label);
        }
    }

    // ── Inline ──────────────────────────────────────────────────────────────

    fn start_style(&mut self, style: Style) {
        let nesting = &mut self.styles[style as usize];
        *nesting += 1;
        if *nesting == 1 {
            let after = self.state.after;
            self.token(style.marker());
            if style == Style::Bold && matches!(after, After::LineStart | After::StarsAtLineStart) {
                self.state.after = After::StarsAtLineStart;
            } else if after == After::QuoteMarker {
                self.state.after = After::Other;
            }
        }
    }

    fn end_style(&mut self, style: Style) {
        let nesting = &mut self.styles[style as usize];
        *nesting = nesting.saturating_sub(1);
        if *nesting == 0 {
            self.closing(style.marker());
        }
    }

    fn inline_params(&mut self, source: &str) {
        match self.state.after {
            // Otherwise they would be taken as the parameters of the cell.
            After::CellMarker => self.token(b"(%%)"),
            After::LineStart => {
                let at = self.out.len();
                self.token(source.as_bytes());
                self.state.after = After::ParamsAtLineStart(at);
                return;
            }
            _ => {}
        }
        self.token(source.as_bytes());
    }

    fn soft_break(&mut self) {
        if matches!(self.frames.last(), Some(Frame::Label(_))) {
            let held = std::mem::take(&mut self.state.held);
            self.out.extend_from_slice(&held);
            self.check_freestanding();
            self.out.push(b'\n');
            self.state.after = After::Other;
            self.state.tail = None;
            return;
        }
        if let After::ParamsAtLineStart(at) = self.state.after {
            // Alone on their line, they would apply to the block.
            self.out.splice(at..at, *b"(%%)");
        }
        if self.quote_depth > 0 {
            self.newlines(1);
            self.quote_marker();
            return;
        }
        if self.state.newlines > 0 {
            return;
        }
        let held = std::mem::take(&mut self.state.held);
        self.out.extend_from_slice(&held);
        self.check_freestanding();
        self.newlines(1);
    }

    fn text(&mut self, text: &str) {
        let mut lines = text.split('\n');
        if let Some(line) = lines.next() {
            self.line_text(line.strip_suffix('\r').unwrap_or(line));
        }
        for line in lines {
            self.soft_break();
            self.line_text(line.strip_suffix('\r').unwrap_or(line));
        }
    }

    fn line_text(&mut self, text: &str) {
        let b = text.as_bytes();
        if b.is_empty() {
            return;
        }
        if self.state.tail.is_some_and(|t| t == b[0] && t != b' ') {
            self.escape_tail();
        }
        let first = self.first_to_escape(b);
        let mut escaped = Vec::with_capacity(b.len() + 8);
        let mut last_escaped = false;
        for (i, &c) in b.iter().enumerate() {
            let previous = i.checked_sub(1).map(|j| b[j]);
            let next = b.get(i + 1).copied();
            let doubled = previous == Some(c) || next == Some(c);
            last_escaped = first == Some(i)
                || match c {
                    b'~' | b'\r' => c == b'~',
                    b'*' | b'/' | b'_' | b'-' | b'^' | b',' | b'#' | b'\\' | b'{' | b'[' | b')' => {
                        doubled
                    }
                    b'(' => doubled || next == Some(b'%'),
                    b'=' => self.within == Within::Heading,
                    b'|' => self.within == Within::Table,
                    b'!' => {
                        self.within == Within::Table
                            && (doubled || matches!(next, Some(b'=') | None))
                    }
                    b':' => [&b"image"[..], b"attach", b"mailto"]
                        .iter()
                        .any(|scheme| b[..i].ends_with(scheme)),
                    _ => false,
                };
            if last_escaped {
                escaped.push(b'~');
            }
            escaped.push(c);
        }
        let blank =
            self.state.after == After::LineStart && b.iter().all(|c| matches!(c, b' ' | b'\t'));
        self.raw(&escaped);
        if blank {
            self.state.after = After::LineStart;
        }
        self.state.tail = b
            .last()
            .copied()
            .filter(|_| !last_escaped)
            .and_then(|c| match c {
                b' ' | b'\t' => Some(b' '),
                b'*' | b'/' | b'_' | b'-' | b'^' | b',' | b'#' | b'\\' | b'{' | b'[' | b'('
                | b':' | b'!' => Some(c),
                _ => None,
            });
    }

    /// Index of the character that would form a marker with what precedes the
    /// text, or at the start of the line.
    fn first_to_escape(&self, b: &[u8]) -> Option<usize> {
        let spaces = b.iter().take_while(|c| matches!(c, b' ' | b'\t')).count();
        let rest = &b[spaces..];
        let cell = |rest: &[u8]| {
            rest.first() == Some(&b'|')
                || rest.first() == Some(&b'!') && matches!(rest.get(1), Some(b'!' | b'=') | None)
        };
        let hit = match self.state.after {
            After::Other => return None,
            After::SpaceEater => return (spaces > 0).then_some(0),
            After::CellMarker => return (b[0] == b'=').then_some(0),
            After::QuoteMarker => return (b[0] == b'>').then_some(0),
            After::StarsAtLineStart => return is_list_marker(b, true).then_some(0),
            After::ParamsAtLineStart(_) => cell(rest),
            After::LineStart => {
                matches!(rest.first(), Some(b'=' | b'>'))
                    || cell(rest)
                    || is_list_marker(rest, false)
            }
        };
        hit.then_some(spaces)
    }

    fn verbatim(&mut self, content: &str, closed: bool) {
        let source = verbatim_source(content, closed);
        if !verbatim_reads_back(&source, content, closed) {
            let message = "`{{{ }}}` can't hold this content; written another way";
            self.warn("xwiki::unwritable-content", message);
            self.literal(content);
            return;
        }
        self.token(source.as_bytes());
        if !closed {
            self.unclosed = Some(b"}}}".to_vec());
        }
    }

    fn macro_call(
        &mut self,
        name: &str,
        params: &str,
        content: Option<&str>,
        closed: bool,
        block: bool,
    ) {
        let source = macro_source(name, params, content, closed, block);
        if macro_reads_back(&source, name, params, content, closed) {
            self.token(source.as_bytes());
            if content.is_some() && !closed {
                self.unclosed = Some(format!("{{{{/{name}}}}}").into_bytes());
            }
            return;
        }
        let message = format!("`{{{{{name}}}}}` can't hold this content; written as plain text");
        self.warn("xwiki::unwritable-content", &message);
        match content {
            Some(content) if name == "code" => self.literal(content),
            _ => self.literal(&source),
        }
    }

    /// Write preformatted text in the first notation that can hold it.
    fn literal(&mut self, content: &str) {
        let source = verbatim_source(content, true);
        if verbatim_reads_back(&source, content, true) {
            return self.token(source.as_bytes());
        }
        let source = macro_source("code", "", Some(content), true, false);
        if macro_reads_back(&source, "code", "", Some(content), true) {
            return self.token(source.as_bytes());
        }
        self.start_style(Style::Monospace);
        let content = content.replace("\r\n", "\n");
        for (i, line) in content.split(['\n', '\r']).enumerate() {
            if i > 0 {
                self.token(b"\\\\");
            }
            self.line_text(line);
        }
        self.end_style(Style::Monospace);
    }

    fn start_link(&mut self, url: &str, params: &[(String, String)], freestanding: bool) {
        if freestanding && params.is_empty() && self.try_freestanding(url) {
            self.frames.push(Frame::PlainLabel);
            return;
        }
        if self.labels >= MAX_LABELS {
            self.warn(
                "xwiki::deep-link",
                "links nested too deeply; only the text is kept",
            );
            self.frames.push(Frame::PlainLabel);
            return;
        }
        let label = self.open_label(target(url, None, params), After::Other);
        self.frames.push(Frame::Label(label));
    }

    /// Write `source` without brackets if it would be recognized as such.
    fn try_freestanding(&mut self, source: &str) -> bool {
        self.settle(source.as_bytes());
        let mid_word = self.out.last().is_some_and(|&b| is_word(b));
        let whole = freestanding_len(source.as_bytes()) == Some(source.len());
        if mid_word || !whole {
            return false;
        }
        self.raw(source.as_bytes());
        self.state.freestanding = Some((self.out.len() - source.len(), self.out.len()));
        true
    }

    fn open_label(&mut self, target: String, after: After) -> Label {
        self.token(b"[[");
        self.labels += 1;
        Label {
            outer: std::mem::take(&mut self.out),
            outer_state: std::mem::replace(&mut self.state, State::new(after)),
            target,
            within: std::mem::replace(&mut self.within, Within::Blocks),
            styles: std::mem::take(&mut self.styles),
            formats: std::mem::take(&mut self.formats),
        }
    }

    fn close_label(&mut self, label: Label) {
        self.end_line();
        // The end of the label is the end of input for what is in it.
        self.unclosed = None;
        self.within = label.within;
        self.styles = label.styles;
        self.formats = label.formats;
        self.labels -= 1;
        let inner = std::mem::replace(&mut self.out, label.outer);
        self.state = label.outer_state;
        if !inner.is_empty() {
            self.out.extend(escape_label(&inner));
            self.out.extend(b">>");
        }
        self.out.extend(label.target.as_bytes());
        self.out.extend(b"]]");
    }
}

fn is_end(event: &Event<'_>) -> bool {
    matches!(
        event,
        Event::EndParagraph
            | Event::EndHeading
            | Event::EndBlockquote
            | Event::EndList
            | Event::EndListItem
            | Event::EndDefinitionList
            | Event::EndDefinitionItem
            | Event::EndTable
            | Event::EndTableRow
            | Event::EndTableCell
            | Event::EndGroup
            | Event::EndBold
            | Event::EndItalic
            | Event::EndUnderline
            | Event::EndStrikeout
            | Event::EndSuperscript
            | Event::EndSubscript
            | Event::EndMonospace
            | Event::EndFormat
            | Event::EndLink
            | Event::EndCaptionedImage
    )
}

fn verbatim_source(content: &str, closed: bool) -> String {
    let mut source = String::from("{{{");
    let mut rest = content;
    while let Some(at) = [rest.find("{{{"), rest.find("}}}")]
        .into_iter()
        .flatten()
        .min()
    {
        source.push_str(&rest[..at]);
        for brace in rest[at..at + 3].chars() {
            source.push('~');
            source.push(brace);
        }
        rest = &rest[at + 3..];
    }
    source.push_str(rest);
    if closed {
        source.push_str("}}}");
    }
    source
}

/// Whether `source` is one verbatim construct with this content. A `~` or brace
/// at the end of the content joins the closer.
fn verbatim_reads_back(source: &str, content: &str, closed: bool) -> bool {
    let s = Src::complete(source.as_bytes());
    let Ok(found) = Scanner::default().verbatim_content(s, 3) else {
        return false;
    };
    let (start, end) = found.range;
    found.closed == closed
        && found.end == source.len()
        && unescape_verbatim(s.text(start, end)) == content
}

/// The source of a macro, without the end tag if it is not closed.
fn macro_source(
    name: &str,
    params: &str,
    content: Option<&str>,
    closed: bool,
    block: bool,
) -> String {
    let mut source = format!("{{{{{name}");
    if !params.is_empty() {
        source.push(' ');
        source.push_str(params);
    }
    let Some(content) = content else {
        source.push_str("/}}");
        return source;
    };
    source.push_str("}}");
    if !closed {
        source.push_str(content);
        return source;
    }
    // The line terminators next to the tags are not part of the content.
    if !content.is_empty() && (block || content.starts_with(['\n', '\r'])) {
        source.push('\n');
    }
    source.push_str(content);
    if content.ends_with('\r') {
        source.push('\r');
    }
    if !content.is_empty() && (block || content.ends_with(['\n', '\r'])) {
        source.push('\n');
    }
    source.push_str("{{/");
    source.push_str(name);
    source.push_str("}}");
    source
}

/// Whether `source` is one macro with these parts. In content, `{{x ` starts a
/// tag that can extend over the end tag, and a final `~` escapes it.
fn macro_reads_back(
    source: &str,
    name: &str,
    params: &str,
    content: Option<&str>,
    closed: bool,
) -> bool {
    let s = Src::complete(source.as_bytes());
    let mut scanner = Scanner::default();
    let Ok(Some(start)) = scanner.macro_start(s, 0) else {
        return false;
    };
    if s.bytes(start.name.0, start.name.1) != name.as_bytes()
        || s.bytes(start.params.0, start.params.1) != params.as_bytes()
        || start.self_closing != content.is_none()
    {
        return false;
    }
    let Some(content) = content else {
        return start.end == source.len();
    };
    let Ok(found) = scanner.macro_content(s, name.as_bytes(), start.end) else {
        return false;
    };
    let (from, to) = if closed {
        trim_macro_content(s, found.range)
    } else {
        found.range
    };
    found.closed == closed && found.end == source.len() && s.bytes(from, to) == content.as_bytes()
}

/// Whether `{{name}}` can hold this content as a block.
#[cfg(feature = "rescribe")]
pub(crate) fn macro_can_hold(name: &str, params: &str, content: &str) -> bool {
    let source = macro_source(name, params, Some(content), true, true);
    macro_reads_back(&source, name, params, Some(content), true)
}

fn freestanding_len(source: &[u8]) -> Option<usize> {
    match Scanner::default().freestanding(Src::complete(source), 0) {
        Ok(Some(Freestanding::Link(end) | Freestanding::Image(end))) => Some(end),
        _ => None,
    }
}

/// Whether text starts with (the rest of) a list marker, up to its space or the
/// end of the text.
fn is_list_marker(b: &[u8], continues: bool) -> bool {
    let stars = b.iter().take_while(|c| matches!(c, b'*' | b'1')).count();
    let mut i = stars;
    if b.get(i) == Some(&b'.') && (continues || stars > 0) {
        i += 1;
    } else if b[..stars].contains(&b'1') {
        return false;
    }
    i += b[i..]
        .iter()
        .take_while(|c| matches!(c, b':' | b';'))
        .count();
    (continues || i > 0) && matches!(b.get(i), None | Some(b' ' | b'\t'))
}

/// `(% key="value" %)`, or nothing if there are no parameters.
fn format_params(params: &[(String, String)]) -> String {
    if params.is_empty() {
        return String::new();
    }
    format!("(%{}%)", spaced_pairs(params))
}

fn spaced_pairs(params: &[(String, String)]) -> String {
    if params.is_empty() {
        return String::new();
    }
    let mut source = String::from(" ");
    push_pairs(
        &mut source,
        params.iter().map(|(k, v)| (k.as_str(), v.as_str())),
    );
    source.push(' ');
    source
}

/// Parameters as source text, without delimiters.
#[cfg(feature = "rescribe")]
pub(crate) fn pairs_source(params: &[(String, String)]) -> String {
    spaced_pairs(params).trim().to_string()
}

/// Escaped so that they are valid in `(% %)`, `[[ ]]` and `{{ }}` alike.
fn push_pairs<'a>(out: &mut String, pairs: impl Iterator<Item = (&'a str, &'a str)>) {
    for (i, (key, value)) in pairs.enumerate() {
        if i > 0 {
            out.push(' ');
        }
        if key.is_empty() {
            out.push_str("\"\"");
        }
        for c in key.chars() {
            if c.is_ascii_whitespace()
                || matches!(c, '~' | '"' | '\'' | '=' | '%' | '[' | ']' | '}')
            {
                out.push('~');
            }
            out.push(c);
        }
        out.push_str("=\"");
        for c in value.chars() {
            if matches!(c, '~' | '"' | '%' | '[' | ']') {
                out.push('~');
            }
            out.push(c);
        }
        out.push('"');
    }
}

/// The part of a link or image after `>>`.
fn target(url: &str, alt: Option<&str>, params: &[(String, String)]) -> String {
    let mut out = escape_target(url);
    if alt.is_some() || !params.is_empty() {
        out.push_str("||");
        let alt = alt.map(|alt| ("alt", alt));
        let params = params.iter().map(|(k, v)| (k.as_str(), v.as_str()));
        push_pairs(&mut out, alt.into_iter().chain(params));
    }
    out
}

fn escape_target(url: &str) -> String {
    String::from_utf8_lossy(&escape_label(url.as_bytes())).into_owned()
}

/// Escape the delimiters of a `[[label>>url||params]]` part.
fn escape_label(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len() + 8);
    for (i, &c) in b.iter().enumerate() {
        let escape = match c {
            b'~' => true,
            b'[' | b']' | b'>' | b'|' => {
                (i == 0 && matches!(c, b'>' | b'|'))
                    || i > 0 && b[i - 1] == c
                    || b.get(i + 1).is_none_or(|&next| next == c)
            }
            _ => false,
        };
        if escape {
            out.push(b'~');
        }
        out.push(c);
    }
    out
}
