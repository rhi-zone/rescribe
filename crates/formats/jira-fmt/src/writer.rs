//! Streaming writer: events to Jira markup.
//!
//! Text is escaped only where it would otherwise be read as markup, and phrases use the braced
//! delimiters (`{*}`) only where plain ones wouldn't be recognized. Both can depend on the
//! character after them, so the last delimiter or special character is held back until the next
//! output. Nothing else is buffered except to batch writes to the sink.
//!
//! Characters that a backslash can't escape are written as character references: `h1&#46; x` is
//! the text `h1. x`.
//!
//! Text that isn't interrupted by other events has to be one [`Event::Text`]: whether `- x` has
//! to be escaped can't be seen from a `-` whose event ends there.
//!
//! ```
//! use jira_fmt::{Event, Writer};
//!
//! let mut w = Writer::new(Vec::<u8>::new());
//! w.write_event(Event::StartHeading { level: 1 });
//! w.write_event(Event::Text("Hello".into()));
//! w.write_event(Event::EndHeading);
//! assert_eq!(w.finish(), b"h1. Hello\n");
//! ```

use std::io::{self, Write};

use crate::ast::{LinkForm, ListMarker};
use crate::block::MAX_MARKERS;
use crate::entities;
use crate::events::Event;
use crate::inline::{PHRASES, Phrase};
use crate::syntax::{self, is_alnum, is_space};

const FLUSH_AT: usize = 8 * 1024;

pub struct Writer<W: Write> {
    sink: W,
    error: Option<io::Error>,
    out: String,
    /// The last character written, if any.
    last: Option<char>,
    /// Nothing but list markers or a cell delimiter precedes on this line.
    line_start: bool,
    held: Option<Held>,
    /// Position in `out` after the last `\\`, up to the next whitespace. It would not be a
    /// line break if another backslash followed in this stretch.
    break_end: Option<usize>,
    /// What was written last is part of a bare URL, which the next characters may continue.
    in_url: bool,
    stack: Vec<Frame>,
    open_phrases: [usize; PHRASES],
    open_links: usize,
    open_cells: usize,
    /// Depth of links whose label is implied by their target.
    skipping: usize,
}

/// Output whose form depends on the character after it.
enum Held {
    Char(char),
    Open(Phrase),
    Close(Phrase),
    CloseCode,
}

enum Frame {
    /// A quote or panel.
    Macro {
        tag: &'static str,
        empty: bool,
    },
    List {
        marker: ListMarker,
        /// Whether it has had an item.
        started: bool,
    },
    Item {
        /// Whether the marker has been written.
        started: bool,
        first: bool,
    },
    /// Whether a row has been written.
    Table(bool),
    /// Whether the last cell was a header.
    Row(Option<bool>),
    Cell {
        empty: bool,
    },
    /// A heading or `bq.` line, which can't contain a line end.
    Line,
    Paragraph,
    Link {
        end: String,
    },
}

fn plain(phrase: Phrase) -> &'static str {
    match phrase {
        Phrase::Bold => "*",
        Phrase::Italic => "_",
        Phrase::Underline => "+",
        Phrase::Strikethrough => "-",
        Phrase::Superscript => "^",
        Phrase::Subscript => "~",
        Phrase::Citation => "??",
    }
}

fn braced(phrase: Phrase) -> &'static str {
    match phrase {
        Phrase::Bold => "{*}",
        Phrase::Italic => "{_}",
        Phrase::Underline => "{+}",
        Phrase::Strikethrough => "{-}",
        Phrase::Superscript => "{^}",
        Phrase::Subscript => "{~}",
        Phrase::Citation => "{??}",
    }
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            error: None,
            out: String::new(),
            last: None,
            line_start: true,
            held: None,
            break_end: None,
            in_url: false,
            stack: Vec::new(),
            open_phrases: [0; PHRASES],
            open_links: 0,
            open_cells: 0,
            skipping: 0,
        }
    }

    /// Write one event. The output reaches the sink at the latest when a top-level block ends.
    ///
    /// Events must nest as [`Event`] describes; a stray `End*` event is ignored.
    pub fn write_event(&mut self, event: Event<'_>) {
        if self.skipping > 0 {
            match event {
                Event::StartLink { .. } => self.skipping += 1,
                Event::EndLink => self.skipping -= 1,
                _ => {}
            }
            return;
        }
        self.event(event);
        if self.stack.is_empty() || (self.out.len() >= FLUSH_AT && self.break_end.is_none()) {
            self.flush();
        }
    }

    /// The first error from the sink. Nothing is written after it.
    pub fn error(&self) -> Option<&io::Error> {
        self.error.as_ref()
    }

    /// Complete the output and return the sink.
    pub fn finish(mut self) -> W {
        self.release('\n');
        if self.last.is_some() {
            self.raw("\n");
        }
        self.flush();
        self.sink
    }

    fn flush(&mut self) {
        if self.error.is_none()
            && let Err(e) = self.sink.write_all(self.out.as_bytes())
        {
            self.error = Some(e);
        }
        self.out.clear();
        self.break_end = None;
    }

    // ── Output ────────────────────────────────────────────────────────────────

    fn raw(&mut self, s: &str) {
        if let Some(c) = s.chars().next_back() {
            if let Some(at) = self.break_end
                && let Some(stop) = s.find(|c: char| c == '\\' || c.is_whitespace())
            {
                if s[stop..].starts_with('\\') {
                    self.out.insert(at, ' ');
                }
                self.break_end = None;
            }
            self.in_url &= s.chars().all(syntax::is_url_char);
            self.out.push_str(s);
            self.last = Some(c);
            self.line_start = c == '\n';
        }
    }

    fn put(&mut self, s: &str) {
        if let Some(c) = s.chars().next() {
            self.release(c);
            self.raw(s);
        }
    }

    /// Write what was held back, now that `next` is known to follow.
    fn release(&mut self, next: char) {
        match self.held.take() {
            None => {}
            Some(Held::Char(c)) => self.special(c, c.encode_utf8(&mut [0; 4]), Some(next)),
            Some(Held::Open(p)) => {
                let plain_works = !is_alnum(self.last) && !next.is_whitespace() && !self.in_url;
                self.delimiter(p, plain_works);
            }
            Some(Held::Close(p)) => {
                let plain_works = !is_space(self.last) && !next.is_alphanumeric();
                self.delimiter(p, plain_works);
            }
            Some(Held::CloseCode) => {
                let plain_works = !is_space(self.last) && !next.is_alphanumeric();
                self.raw(if plain_works { "}}" } else { "{}}}" });
            }
        }
    }

    fn delimiter(&mut self, phrase: Phrase, plain_works: bool) {
        self.raw(if plain_works {
            plain(phrase)
        } else {
            braced(phrase)
        });
    }

    fn hold(&mut self, held: Held) {
        let first = match &held {
            Held::Char(c) => Some(*c),
            Held::Open(p) | Held::Close(p) => plain(*p).chars().next(),
            Held::CloseCode => Some('}'),
        };
        if let Some(c) = first {
            self.release(c);
        }
        self.held = Some(held);
    }

    // ── Text ──────────────────────────────────────────────────────────────────

    fn text(&mut self, s: &str) {
        let Some(first) = s.chars().next() else {
            return;
        };
        self.release(first);
        let opening = if self.open_links > 0 {
            Vec::new()
        } else {
            link_openers(s)
        };
        // Position of a character that must be escaped because of what it is part of.
        let mut escape = self.line_start.then(|| block_start(s)).flatten();
        let mut i = 0;
        while let Some(c) = s[i..].chars().next() {
            let from = &s[i..];
            if c == '\\' {
                i += self.backslashes(from);
                continue;
            }
            let next = from[c.len_utf8()..].chars().next();
            if matches!(c, 'h' | 'f' | 'i' | 'n' | 'm')
                && self.open_links == 0
                && !is_alnum(self.last)
                && syntax::could_be_url(from)
            {
                escape = from.find(':').map(|n| i + n);
            } else if matches!(c, ':' | ';')
                && let Some(len) = syntax::emoticon_at(from)
            {
                let last = i + len - 1;
                escape = Some(if s[last..].starts_with(['(', ')']) {
                    last
                } else {
                    i
                });
            }
            if escape == Some(i) || (c == '[' && opening.binary_search(&i).is_ok()) {
                self.escape(c);
            } else if c == '\n' || c == '\r' {
                self.push(' ');
            } else if !c.is_ascii_punctuation() {
                self.push(c);
            } else if next.is_none() {
                self.held = Some(Held::Char(c));
            } else {
                self.special(c, from, next);
            }
            i += c.len_utf8();
        }
    }

    fn push(&mut self, c: char) {
        self.raw(c.encode_utf8(&mut [0; 4]));
    }

    /// Whether the output ends in a literal backslash, after which there are no escapes.
    fn after_backslash(&self) -> bool {
        self.last == Some('\\') && self.break_end != Some(self.out.len())
    }

    fn escape(&mut self, c: char) {
        if u8::try_from(c).is_ok_and(syntax::is_escapable) && !self.after_backslash() {
            self.push('\\');
            self.push(c);
        } else {
            self.reference(c);
        }
    }

    fn reference(&mut self, c: char) {
        let mut s = String::new();
        syntax::push_ref(&mut s, c);
        self.raw(&s);
    }

    /// Write the run of literal backslashes that `s` starts with, and return its length.
    fn backslashes(&mut self, s: &str) -> usize {
        let after = s.trim_start_matches('\\');
        let n = s.len() - after.len();
        let is_plain = |c: Option<char>| {
            c.is_some_and(|c| c != '\\' && !u8::try_from(c).is_ok_and(syntax::is_escapable))
        };
        let literal = !self.after_backslash()
            && match n {
                1 => is_plain(after.chars().next()),
                // Not a line break if the next backslash is written as one, too.
                2 => after
                    .find(|c: char| c == '\\' || c.is_whitespace())
                    .and_then(|i| after[i..].strip_prefix('\\'))
                    .is_some_and(|rest| is_plain(rest.chars().next())),
                _ => !after.is_empty(),
            };
        if literal {
            self.raw(&s[..n]);
        } else if after.is_empty() {
            (1..n).for_each(|_| self.reference('\\'));
            self.held = Some(Held::Char('\\'));
        } else {
            (0..n).for_each(|_| self.reference('\\'));
        }
        n
    }

    /// Write a punctuation character of literal text, escaped if it would be markup before
    /// `next`. `from` is the text from it on, as far as known.
    fn special(&mut self, c: char, from: &str, next: Option<char>) {
        let is_open = |p: Phrase| self.open_phrases[p as usize] > 0;
        let is_last = from.len() == 1;
        let escape = match c {
            '\\' => {
                if self.after_backslash()
                    || next.is_some_and(|n| {
                        n == '\\' || u8::try_from(n).is_ok_and(syntax::is_escapable)
                    })
                {
                    self.reference(c);
                } else {
                    self.push(c);
                }
                return;
            }
            '{' => match next {
                Some('{' | '?') => true,
                Some(n) if n.is_ascii_alphabetic() => is_last || syntax::could_be_tag(from),
                Some(n) => Phrase::from_char(n).is_some(),
                None => false,
            },
            '[' | ']' => self.open_links > 0,
            '|' => self.open_links > 0 || self.open_cells > 0 || self.line_start,
            '!' => !is_space(next),
            '?' => next == Some('?'),
            '(' => {
                syntax::emoticon_at(from).is_some()
                    || (is_last && matches!(next, Some('*' | '+' | '-' | '!' | '?' | '/')))
            }
            ':' | ';' => is_last && matches!(next, Some('(' | ')' | '-' | 'P' | 'p' | 'D')),
            '&' => entities::entity_at(from).is_some(),
            _ => Phrase::from_char(c).is_some_and(|p| {
                let opens = !is_alnum(self.last) && !is_space(next);
                let closes = !is_space(self.last) && !is_alnum(next);
                opens || (closes && is_open(p)) || self.in_url
            }),
        };
        if escape {
            self.escape(c);
        } else {
            self.push(c);
        }
    }

    // ── Blocks ────────────────────────────────────────────────────────────────

    /// Separate a new block from what precedes it.
    fn begin_block(&mut self) {
        match self.stack.last_mut() {
            None => {
                if self.last.is_some() {
                    self.put("\n\n");
                }
            }
            Some(Frame::Macro { empty, .. }) => {
                let separator = if *empty { "\n" } else { "\n\n" };
                *empty = false;
                self.put(separator);
            }
            Some(Frame::Item { started, .. }) => {
                if *started {
                    self.put("\n");
                } else {
                    *started = true;
                    self.markers();
                }
            }
            Some(Frame::Cell { empty }) => {
                if !std::mem::replace(empty, false) {
                    self.put("\n");
                }
            }
            Some(_) => {}
        }
        self.line_start = true;
    }

    fn at_line_start(&self) -> bool {
        self.line_start && self.held.is_none()
    }

    fn markers(&mut self) {
        if !self.at_line_start() {
            self.put("\n");
        }
        let floor = self.container_floor();
        let mut markers: String = self.stack[floor..]
            .iter()
            .filter_map(|f| match f {
                Frame::List { marker, .. } => Some(marker.as_char()),
                _ => None,
            })
            .collect();
        markers.push(' ');
        // Items that are nested more deeply than can be written join the deepest list.
        self.put(&markers[markers.len().saturating_sub(MAX_MARKERS + 1)..]);
    }

    fn start_macro(&mut self, tag: &'static str, params: String) {
        // Directly inside its own kind, a tag without parameters would be a closing tag.
        let nested = self
            .stack
            .iter()
            .rfind(|f| matches!(f, Frame::Macro { .. } | Frame::Cell { .. }))
            .is_some_and(|f| matches!(f, Frame::Macro { tag: t, .. } if *t == tag));
        self.begin_block();
        if params.is_empty() && !nested {
            self.put(&format!("{{{tag}}}"));
        } else {
            self.put(&format!("{{{tag}:{params}}}"));
        }
        self.stack.push(Frame::Macro { tag, empty: true });
    }

    fn verbatim(&mut self, name: &str, params: String, content: &str) {
        let tag = syntax::verbatim_tag(name, content).unwrap_or_else(|| name.to_string());
        self.begin_block();
        let colon = if params.is_empty() { "" } else { ":" };
        self.put(&format!("{{{tag}{colon}{params}}}\n"));
        if !content.is_empty() {
            self.raw(content);
            self.raw("\n");
        }
        self.raw(&format!("{{{tag}}}"));
    }

    /// Start a list, whose items separate themselves.
    fn start_list(&mut self, marker: ListMarker) {
        let floor = self.container_floor();
        let has_dash = marker == ListMarker::Dash
            || self.stack[floor..].iter().any(|f| {
                matches!(
                    f,
                    Frame::List {
                        marker: ListMarker::Dash,
                        ..
                    }
                )
            });
        match self.stack.last_mut() {
            Some(Frame::Item { started, first }) => {
                // The markers of the list's first item can stand for this item, too, unless it
                // would continue the item before, or a `-` would not be a marker yet.
                let needs_line = !*started && (!*first || has_dash);
                *started = true;
                if needs_line {
                    self.markers();
                }
            }
            _ => self.begin_block(),
        }
        self.stack.push(Frame::List {
            marker,
            started: false,
        });
    }

    /// Index just above the innermost quote, panel or cell.
    fn container_floor(&self) -> usize {
        self.stack
            .iter()
            .rposition(|f| matches!(f, Frame::Macro { .. } | Frame::Cell { .. }))
            .map_or(0, |i| i + 1)
    }

    fn code(&mut self, content: &str) {
        let Some(first) = content.chars().next() else {
            return;
        };
        self.release('{');
        let delimiters: &[char] = if self.open_links > 0 {
            &['[', ']', '|']
        } else if self.open_cells > 0 {
            &['|']
        } else {
            &[]
        };
        let plain_works = !is_alnum(self.last) && !first.is_whitespace();
        self.raw(if plain_works { "{{" } else { "{{{}" });
        self.raw(&syntax::escape_code(content, delimiters));
        self.held = Some(Held::CloseCode);
    }

    // ── Events ────────────────────────────────────────────────────────────────

    fn start_phrase(&mut self, phrase: Phrase) {
        self.hold(Held::Open(phrase));
        self.open_phrases[phrase as usize] += 1;
    }

    fn end_phrase(&mut self, phrase: Phrase) {
        if self.open_phrases[phrase as usize] == 0 {
            return;
        }
        if matches!(self.held, Some(Held::Open(p)) if p == phrase) {
            // An empty phrase can't be written, and shows nothing.
            self.held = None;
        } else {
            self.hold(Held::Close(phrase));
        }
        self.open_phrases[phrase as usize] -= 1;
    }

    fn line_break(&mut self, newline: bool) {
        // A phrase, link, heading or `bq.` ends with its line, and an empty line ends the block.
        let fits = !self.at_line_start()
            && self.open_phrases.iter().all(|&n| n == 0)
            && !matches!(self.stack.last(), Some(Frame::Line | Frame::Link { .. }));
        if newline && fits {
            self.put("\n");
        } else {
            self.put(r"\\");
            self.break_end = Some(self.out.len());
        }
    }

    fn start_link(&mut self, url: &str, title: Option<&str>, form: LinkForm) {
        let closes = |c| Phrase::from_char(c).is_some_and(|p| self.open_phrases[p as usize] > 0);
        let is_autolink =
            self.open_links == 0 && syntax::autolink_at(url, closes) == Some(url.len());
        let target = syntax::escape_value(url);
        let title = title
            .map(|t| format!("|{}", syntax::escape_value(t)))
            .unwrap_or_default();
        match form {
            LinkForm::Alias => {
                self.put("[");
                self.open_links += 1;
                self.stack.push(Frame::Link {
                    end: format!("|{target}{title}]"),
                });
            }
            LinkForm::Auto
                if title.is_empty()
                    && is_autolink
                    && !matches!(self.held, None if is_alnum(self.last)) =>
            {
                self.put(url);
                self.in_url = true;
                self.skipping = 1;
            }
            LinkForm::Auto | LinkForm::Bare => {
                let bar = if title.is_empty() { "" } else { "|" };
                self.put(&format!("[{bar}{target}{title}]"));
                self.skipping = 1;
            }
        }
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::StartParagraph => {
                self.begin_block();
                self.stack.push(Frame::Paragraph);
            }
            Event::StartHeading { level } => {
                self.begin_block();
                self.put(&format!("h{}. ", level.clamp(1, 6)));
                self.stack.push(Frame::Line);
            }
            Event::StartQuoteLine => {
                self.begin_block();
                self.put("bq. ");
                self.stack.push(Frame::Line);
            }
            Event::EndParagraph | Event::EndHeading | Event::EndQuoteLine => {
                if matches!(self.stack.last(), Some(Frame::Paragraph | Frame::Line)) {
                    self.stack.pop();
                }
            }
            Event::StartBlockquote { params } => {
                self.start_macro("quote", syntax::format_params(&params));
            }
            Event::StartPanel { title, params } => {
                let mut list = Vec::new();
                if let Some(title) = title {
                    list.push(format!("title={}", syntax::escape_value(&title)));
                }
                if !params.is_empty() {
                    list.push(syntax::format_params(&params));
                }
                self.start_macro("panel", list.join("|"));
            }
            Event::EndBlockquote | Event::EndPanel => {
                if let Some(&Frame::Macro { tag, .. }) = self.stack.last() {
                    self.stack.pop();
                    self.put(&format!("\n{{{tag}}}"));
                }
            }
            Event::StartList { marker } => self.start_list(marker),
            Event::EndList => {
                self.stack.pop_if(|f| matches!(f, Frame::List { .. }));
            }
            Event::StartListItem => {
                let first = match self.stack.last_mut() {
                    Some(Frame::List { started, .. }) => !std::mem::replace(started, true),
                    _ => true,
                };
                self.stack.push(Frame::Item {
                    started: false,
                    first,
                });
            }
            Event::EndListItem => {
                if let Some(&Frame::Item { started, .. }) = self.stack.last() {
                    // In a cell, a marker with nothing after it is text.
                    let in_cell = self
                        .container_floor()
                        .checked_sub(1)
                        .is_some_and(|i| matches!(self.stack[i], Frame::Cell { .. }));
                    if !started && !in_cell {
                        self.markers();
                    }
                    self.stack.pop();
                }
            }
            Event::CodeBlock {
                language,
                params,
                content,
            } => {
                let mut list = Vec::new();
                if let Some(language) = language.filter(|l| !l.is_empty()) {
                    list.push(syntax::escape_value(&language));
                }
                if !params.is_empty() {
                    list.push(syntax::format_params(&params));
                }
                self.verbatim("code", list.join("|"), &content);
            }
            Event::Noformat { params, content } => {
                self.verbatim("noformat", syntax::format_params(&params), &content);
            }
            Event::HorizontalRule => {
                self.begin_block();
                self.put("----");
            }
            Event::StartTable => {
                self.begin_block();
                self.stack.push(Frame::Table(false));
            }
            Event::EndTable => {
                if matches!(self.stack.last(), Some(Frame::Table(_))) {
                    self.stack.pop();
                }
            }
            Event::StartTableRow => {
                if let Some(Frame::Table(started)) = self.stack.last_mut()
                    && std::mem::replace(started, true)
                {
                    self.put("\n");
                }
                self.stack.push(Frame::Row(None));
            }
            Event::EndTableRow => {
                if let Some(&Frame::Row(header)) = self.stack.last() {
                    self.stack.pop();
                    if let Some(is_header) = header {
                        self.put(if is_header { "||" } else { "|" });
                    }
                }
            }
            Event::StartTableCell { is_header } => {
                if let Some(Frame::Row(header)) = self.stack.last_mut() {
                    *header = Some(is_header);
                }
                self.put(if is_header { "||" } else { "|" });
                self.line_start = true;
                self.open_cells += 1;
                self.stack.push(Frame::Cell { empty: true });
            }
            Event::EndTableCell => {
                if let Some(&Frame::Cell { empty }) = self.stack.last() {
                    // What is held back has to be escaped as part of the cell.
                    self.release('|');
                    self.stack.pop();
                    self.open_cells -= 1;
                    if empty {
                        self.put(" ");
                    }
                }
            }

            Event::Text(s) => self.text(&s),
            Event::StartBold => self.start_phrase(Phrase::Bold),
            Event::EndBold => self.end_phrase(Phrase::Bold),
            Event::StartItalic => self.start_phrase(Phrase::Italic),
            Event::EndItalic => self.end_phrase(Phrase::Italic),
            Event::StartUnderline => self.start_phrase(Phrase::Underline),
            Event::EndUnderline => self.end_phrase(Phrase::Underline),
            Event::StartStrikethrough => self.start_phrase(Phrase::Strikethrough),
            Event::EndStrikethrough => self.end_phrase(Phrase::Strikethrough),
            Event::StartSuperscript => self.start_phrase(Phrase::Superscript),
            Event::EndSuperscript => self.end_phrase(Phrase::Superscript),
            Event::StartSubscript => self.start_phrase(Phrase::Subscript),
            Event::EndSubscript => self.end_phrase(Phrase::Subscript),
            Event::StartCitation => self.start_phrase(Phrase::Citation),
            Event::EndCitation => self.end_phrase(Phrase::Citation),
            Event::InlineCode(s) => self.code(&s),
            Event::StartLink { url, title, form } => {
                self.start_link(&url, title.as_deref(), form);
            }
            Event::EndLink => {
                if let Some(Frame::Link { end }) =
                    self.stack.pop_if(|f| matches!(f, Frame::Link { .. }))
                {
                    self.put(&end);
                    self.open_links -= 1;
                }
            }
            Event::StartColorSpan { color } => {
                self.put(&format!("{{color:{}}}", syntax::escape_value(&color)));
            }
            Event::EndColorSpan => self.put("{color}"),
            Event::InlineImage { url, attributes } => {
                let list = syntax::format_image_attributes(&attributes);
                let bar = if list.is_empty() { "" } else { "|" };
                self.put(&format!("!{}{bar}{list}!", syntax::escape_value(&url)));
            }
            Event::Mention(name) => self.put(&format!("[~{}]", syntax::escape_value(&name))),
            Event::Anchor(name) => {
                self.put(&format!("{{anchor:{}}}", syntax::escape_value(&name)));
            }
            Event::LineBreak => self.line_break(false),
            Event::Newline => self.line_break(true),
            Event::EnDash => self.put("--"),
            Event::EmDash => self.put("---"),
            Event::Emoticon(s) | Event::Entity(s) | Event::Macro(s) => {
                self.put(&s);
            }
        }
    }
}

/// The byte to escape if text at the start of a line would be read as the start of a block.
fn block_start(s: &str) -> Option<usize> {
    let trimmed = s.trim_start_matches(syntax::BLANK);
    let indent = s.len() - trimmed.len();
    let b = trimmed.as_bytes();
    let markers = b
        .iter()
        .take_while(|c| matches!(c, b'*' | b'-' | b'#'))
        .count();
    if markers > 0 && b.get(markers).is_some_and(|c| matches!(c, b' ' | b'\t')) {
        return Some(indent);
    }
    match b {
        [b'h', b'1'..=b'6', b'.', ..] | [b'b', b'q', b'.', ..] => Some(indent + 2),
        _ => None,
    }
}

/// Positions of the `[` in `s` that could start a link: those with a possible target before
/// their `]`, and those whose `]` isn't in `s`.
fn link_openers(s: &str) -> Vec<usize> {
    let mut open = Vec::new();
    let mut out = Vec::new();
    let mut last_target = None;
    for (i, c) in s.match_indices(['[', '|', ']']) {
        if c == "]" {
            if let Some(start) = open.pop()
                && last_target >= Some(start)
            {
                out.push(start);
            }
            continue;
        }
        if syntax::is_target_prefix(&s[i + 1..]) {
            last_target = Some(i);
        }
        if c == "[" {
            open.push(i);
        }
    }
    out.append(&mut open);
    out.sort_unstable();
    out
}

#[cfg(all(test, feature = "reader-ast", feature = "writer-builder"))]
mod tests {
    use crate::{Block, Inline, JiraDoc, Span, parse_str};
    use rescribe_format_api::{Emit, Parse};

    fn text_survives(s: &str) {
        let doc = JiraDoc {
            blocks: vec![Block::Paragraph {
                inlines: vec![Inline::Text(s.into(), Span::NONE)],
                span: Span::NONE,
            }],
            span: Span::NONE,
        };
        let out = String::from_utf8(doc.emit()).unwrap();
        let (back, _) = parse_str(&out);
        assert_eq!(back.strip_spans(), doc, "written as {out:?}");
    }

    #[test]
    fn literal_text_is_escaped() {
        for s in [
            "*a* _b_ -c- +d+ ^e^ ~f~ ??g?? {{h}}",
            r#"C:\.git \$HOME \" \/ \\server\share \\a\*b \\\*c \\\\ x\"#,
            "[a|http://b] [0] [a [b|#c] d] !c! {color:red}d{color} {code}",
            "http://a.b and mailto:c",
            "* a",
            "h1. a",
            "bq. a",
            "|a|",
            "a -- b --- c",
            "&copy; & &#92;",
            r"C:\dir\*x \\ \",
            ":) (x) ;)",
            "a-b c_d e! f? ---- g",
        ] {
            text_survives(s);
        }
    }

    #[test]
    fn plain_punctuation_is_not_escaped() {
        let (doc, _) = parse_str("Well-known, isn't it? Yes: 3 * 4 (or so) & more!");
        let out = String::from_utf8(doc.emit()).unwrap();
        assert_eq!(out, "Well-known, isn't it? Yes: 3 * 4 (or so) & more!\n");
    }

    /// Characters that `\` doesn't escape would show the backslash in Jira.
    #[test]
    fn only_escapable_characters_are_escaped() {
        for (text, source) in [
            ("h1. x", "h1&#46; x\n"),
            ("bq. x", "bq&#46; x\n"),
            (":) ;) :P", ":\\) ;\\) &#58;P\n"),
            ("&copy;", "&#38;copy;\n"),
            ("http://a.b", "http&#58;//a.b\n"),
            (r"C:\.git", "C:\\.git\n"),
            ("a[0] {b c}", "a[0] {b c}\n"),
        ] {
            let mut w = crate::Writer::new(Vec::new());
            w.write_event(crate::Event::Text(text.into()));
            assert_eq!(String::from_utf8(w.finish()).unwrap(), source);
        }
    }

    #[test]
    fn source_is_kept() {
        for s in [
            "[https://a.b|https://a.b|smart-link]\n",
            "{color:red}a\n\nb{color}\n",
            "{html}a[0] *b*{html} c\n",
            "{html}\na\n\n| *b\n{html}\n",
            "{chart:type=pie} a|b {chart} {toc}\n",
            "\\\\server\\share C:\\.git \\$HOME\n",
            "a\\\\ b\\c\n",
            "* a\n* \n* b\n",
            "* a\n* \n** b\n",
            "|h1. a|bq. b|\n",
            "{{*args* _x_ [a]}}\n",
            "-- a\n--- b\n",
            "----\n\nx\n",
        ] {
            let out = String::from_utf8(parse_str(s).0.emit()).unwrap();
            assert_eq!(out, s);
        }
    }

    #[test]
    fn a_bar_at_the_end_of_a_cell_is_escaped() {
        for text in ["ab|", "||", "|a|", "a|\\", "{", "[a|"] {
            let cell = |text: &str| crate::TableCell {
                is_header: false,
                children: vec![Block::Paragraph {
                    inlines: vec![Inline::Text(text.into(), Span::NONE)],
                    span: Span::NONE,
                }],
                span: Span::NONE,
            };
            let doc = JiraDoc {
                blocks: vec![Block::Table {
                    rows: vec![crate::TableRow {
                        cells: vec![cell(text), cell("zz")],
                        span: Span::NONE,
                    }],
                    span: Span::NONE,
                }],
                span: Span::NONE,
            };
            let out = String::from_utf8(doc.emit()).unwrap();
            assert_eq!(parse_str(&out).0.strip_spans(), doc, "written as {out:?}");
        }
    }

    #[test]
    fn code_with_its_own_closing_tag_survives() {
        let doc = JiraDoc {
            blocks: vec![Block::CodeBlock {
                content: "{code}\n{Code}".into(),
                language: None,
                params: Vec::new(),
                span: Span::NONE,
            }],
            span: Span::NONE,
        };
        assert_eq!(JiraDoc::parse(&doc.emit()).0.strip_spans(), doc);
    }

    #[test]
    fn a_line_break_stays_one_before_a_backslash() {
        let inlines = vec![
            Inline::Text("a".into(), Span::NONE),
            Inline::LineBreak(Span::NONE),
            Inline::LineBreak(Span::NONE),
            Inline::Text("*b*\\c".into(), Span::NONE),
            Inline::LineBreak(Span::NONE),
            Inline::Text("d".into(), Span::NONE),
        ];
        let doc = JiraDoc {
            blocks: vec![Block::Paragraph {
                inlines,
                span: Span::NONE,
            }],
            span: Span::NONE,
        };
        let out = String::from_utf8(doc.emit()).unwrap();
        assert_eq!(parse_str(&out).0.strip_spans(), doc, "written as {out:?}");
    }
}
