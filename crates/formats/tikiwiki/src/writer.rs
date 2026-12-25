//! Streaming writer: turns events into markup as they arrive.
//!
//! Output goes to the sink at the end of every block, list item and table
//! row, so what is held is at most one of these.
//!
//! Text is escaped so that it reads back as the same text. Whether a
//! character needs escaping can depend on the one after it, so the last
//! character of a text event is held until the next event.
//!
//! Some things have no form that reads back the same, and are written as what
//! comes closest: a code block with an unbalanced plugin tag in it as `~pp~`,
//! and formatting within formatting of the same kind once.

use std::io::Write;

use crate::ast::{Fold, HeadingNumbering, MAX_DEPTH, Params, RowDelimiter};
use crate::events::Event;
use crate::scan::{is_balanced, is_blank};
use crate::sink::Delimiter;
use crate::syntax::{self, NOTHING, VERBATIM};

/// Writes TikiWiki markup for a stream of [`Event`]s.
///
/// Errors of the sink are ignored; wrap it to observe them.
pub struct Writer<W: Write> {
    sink: W,
    out: String,
    pending: Option<char>,
    state: State,
    /// A blank line is needed before the next block.
    blank_due: bool,
    spans: Vec<OpenSpan>,
    link: Option<OpenLink>,
    /// How many `{SUP()}` and `{SUB()}` are open.
    scripts: usize,
    /// End of colored text within other colored text, if it is the last.
    color_end: Option<usize>,
    /// Whether each open list is ordered, outermost first.
    lists: Vec<bool>,
    /// Whether the list that ended right before this was ordered. It goes on
    /// if what follows can be part of it.
    after_list: Option<bool>,
    /// The same, at the start of a list.
    list_before: Option<bool>,
    /// The plugin name of each open container, and `lists` outside of it.
    containers: Vec<(&'static str, Vec<bool>)>,
    /// An implicit item has been started and has no content yet.
    implicit_item: bool,
    in_paragraph: bool,
    in_term: bool,
    in_table: bool,
    /// The rows of the table are separated by `||`.
    pipe_rows: bool,
    rows: usize,
    cells: usize,
    /// Length of the output at the start of the current cell, title or
    /// description, to tell if it is empty.
    mark: usize,
}

/// What the character about to be written comes after.
#[derive(Clone, Copy)]
struct State {
    /// The last character, or NUL if it cannot combine with the next.
    last: char,
    /// Nothing has been written on this line.
    line_start: bool,
    /// At the start of a range that is trimmed when read.
    edge: bool,
    /// Right after the `--` that opens strikethrough.
    strike_open: bool,
    /// Right after `{SUP()}` or `{SUB()}`, whose body is read like a line.
    script_start: bool,
    /// Right after the `|` or `:` that starts a label or description.
    part_start: bool,
}

const LINE_START: State = State {
    last: '\0',
    line_start: true,
    edge: true,
    strike_open: false,
    script_start: false,
    part_start: false,
};

struct OpenSpan {
    delimiter: Delimiter,
    /// `None` if the opener was left out, as for bold within bold.
    opened: Option<Opened>,
}

struct Opened {
    /// Length of the output and state before and after the opener.
    before: (usize, State),
    after: usize,
}

struct OpenLink {
    wiki: bool,
    has_label: bool,
    relation: Option<String>,
    /// Links within this link, which are written as their labels.
    nested: usize,
    /// The target is a single character, which needs a `|` to be read as a
    /// link.
    needs_pipe: bool,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Self::with_capacity(sink, 0)
    }

    /// Like [`Writer::new`], with a buffer of `capacity` bytes from the start.
    pub fn with_capacity(sink: W, capacity: usize) -> Self {
        Writer {
            sink,
            out: String::with_capacity(capacity),
            pending: None,
            state: LINE_START,
            blank_due: false,
            spans: Vec::new(),
            link: None,
            scripts: 0,
            color_end: None,
            lists: Vec::new(),
            after_list: None,
            list_before: None,
            containers: Vec::new(),
            implicit_item: false,
            in_paragraph: false,
            in_term: false,
            in_table: false,
            pipe_rows: false,
            rows: 0,
            cells: 0,
            mark: 0,
        }
    }

    /// Write out what is left and return the sink.
    pub fn finish(mut self) -> W {
        self.end_line();
        self.flush();
        self.sink
    }

    fn flush(&mut self) {
        if self.spans.is_empty() && !self.out.is_empty() {
            let _ = self.sink.write_all(self.out.as_bytes());
            self.out.clear();
        }
    }

    pub fn write_event(&mut self, event: Event<'_>) {
        match event {
            Event::StartParagraph => {
                self.begin_block();
                self.in_paragraph = true;
            }
            Event::StartHeading {
                level,
                fold,
                numbering,
            } => {
                self.begin_block();
                if self.lists.is_empty() {
                    let mut marker = "!".repeat(level.clamp(1, 6) as usize);
                    marker.push_str(fold_marker(fold));
                    marker.push_str(match numbering {
                        HeadingNumbering::None => "",
                        HeadingNumbering::Numbered => "#",
                        HeadingNumbering::Restart => "#)",
                    });
                    marker.push(' ');
                    self.prefix(&marker);
                }
            }
            Event::StartTitleBar => {
                self.begin_block();
                self.prefix("-=");
                self.mark = self.out.len();
            }
            Event::EndTitleBar => {
                self.end_part();
                self.raw("=-");
                self.end_block();
            }
            Event::EndParagraph | Event::EndHeading => {
                self.in_paragraph = false;
                self.end_block();
            }
            Event::CodeBlock { params, content } => {
                self.begin_block();
                if !is_balanced("CODE", &content) {
                    self.verbatim(1, &content);
                } else {
                    let params = syntax::format_params(&params);
                    self.raw(&format!("{{CODE({params})}}\n"));
                    self.raw(&content);
                    self.raw("\n{CODE}");
                }
                self.end_block();
            }
            Event::Preformatted { wiki, content } => {
                self.begin_block();
                self.verbatim(1 + wiki as usize, &content);
                self.end_block();
            }
            Event::StartBlockquote { params } => self.start_container("QUOTE", &params),
            Event::StartContainer { kind, params } => {
                self.start_container(kind.plugin_name(), &params);
            }
            Event::EndBlockquote | Event::EndContainer => self.end_container(),
            Event::HorizontalRule { width } => {
                self.begin_block();
                self.raw(&"-".repeat(width.max(3)));
                self.end_block();
            }
            Event::PageBreak => {
                self.begin_block();
                self.raw("...page...");
                self.end_block();
            }

            Event::StartList { ordered } => {
                self.implicit_item = false;
                if self.lists.is_empty() {
                    self.begin_block();
                    self.list_before = self.after_list.take();
                }
                self.lists.push(ordered);
            }
            Event::EndList => {
                self.end_line();
                let ordered = self.lists.pop();
                if self.lists.is_empty() {
                    self.end_block();
                    self.after_list = ordered;
                }
            }
            Event::StartListItem { implicit, fold } => {
                self.end_line();
                if let Some(ordered) = self.list_before.take()
                    && (implicit || self.lists == [ordered])
                {
                    // Ends the list before this one.
                    self.raw(NOTHING);
                    self.end_line();
                    self.out.push('\n');
                }
                if implicit {
                    self.implicit_item = true;
                } else {
                    self.item_marker(fold);
                }
            }
            Event::EndListItem => {
                if self.implicit_item {
                    self.item_marker(None);
                }
                self.end_line();
                self.flush();
            }

            Event::StartDefinitionList => {
                if self.lists.is_empty() {
                    self.begin_block();
                }
            }
            Event::EndDefinitionList => self.end_block(),
            Event::StartDefinitionItem => {
                self.end_line();
                self.continuation();
                self.prefix(";");
            }
            Event::EndDefinitionItem => {
                self.end_line();
                self.flush();
            }
            Event::StartDefinitionTerm => self.in_term = true,
            Event::EndDefinitionTerm => self.settle_end(),
            Event::StartDefinitionDesc => {
                self.in_term = false;
                self.prefix(":");
                self.state.part_start = true;
                self.mark = self.out.len();
            }
            Event::EndDefinitionDesc => self.end_part(),

            Event::StartTable => {
                self.begin_block();
                self.in_table = true;
                self.rows = 0;
            }
            Event::EndTable => {
                if self.rows > 0 {
                    self.pipe("||");
                }
                self.in_table = false;
                self.end_block();
            }
            Event::StartTableRow { delimiter } => {
                // The second row decides, as the two can't be mixed. In a
                // list item everything has to stay on the line.
                if self.rows <= 1 {
                    self.pipe_rows = delimiter == RowDelimiter::Pipes || !self.lists.is_empty();
                }
                if self.rows > 0 && !self.pipe_rows {
                    self.end_line();
                    self.flush();
                } else {
                    self.pipe("||");
                }
                self.rows += 1;
                self.cells = 0;
                self.mark = self.out.len();
            }
            Event::EndTableRow => {
                if self.cells <= 1 {
                    self.end_part();
                }
            }
            Event::StartTableCell => {
                if self.cells > 0 {
                    self.pipe("|");
                }
                self.cells += 1;
            }
            Event::EndTableCell => self.settle_end(),

            Event::Text(s) => {
                self.before_inline();
                self.text(&s);
            }
            Event::SoftBreak => self.soft_break(),
            Event::LineBreak => self.inline("%%%"),
            Event::StartBold => self.start_span(Delimiter::Bold, None),
            Event::EndBold => self.end_span(Delimiter::Bold),
            Event::StartItalic => self.start_span(Delimiter::Italic, None),
            Event::EndItalic => self.end_span(Delimiter::Italic),
            Event::StartUnderline => self.start_span(Delimiter::Underline, None),
            Event::EndUnderline => self.end_span(Delimiter::Underline),
            Event::StartStrikethrough => self.start_span(Delimiter::Strikethrough, None),
            Event::EndStrikethrough => self.end_span(Delimiter::Strikethrough),
            Event::StartBox => self.start_span(Delimiter::Box, None),
            Event::EndBox => self.end_span(Delimiter::Box),
            Event::StartCenter => self.start_span(Delimiter::Center, None),
            Event::EndCenter => self.end_span(Delimiter::Center),
            Event::StartColor {
                foreground,
                background,
            } => {
                let mut header = if foreground.is_empty() {
                    " ".to_string()
                } else {
                    foreground.to_string()
                };
                if let Some(background) = &background {
                    header.push(',');
                    header.push_str(background);
                }
                header.push(':');
                self.start_span(Delimiter::Color, Some(header));
            }
            Event::EndColor => self.end_span(Delimiter::Color),
            Event::StartSuperscript => self.start_script("{SUP()}"),
            Event::EndSuperscript => self.end_script("{SUP}"),
            Event::StartSubscript => self.start_script("{SUB()}"),
            Event::EndSubscript => self.end_script("{SUB}"),
            Event::InlineCode(s) => self.code(&s),
            Event::Nowiki(s) => {
                if !s.is_empty() {
                    self.before_inline();
                    self.verbatim(0, &s);
                }
            }
            Event::InlinePreformatted { wiki, content } => {
                self.before_inline();
                if self.state.line_start {
                    self.raw(NOTHING);
                }
                self.verbatim(1 + wiki as usize, &content);
            }
            Event::Comment { html, content } => {
                self.before_inline();
                self.verbatim(3 + html as usize, &content);
            }
            Event::CharRef { source, ch } => {
                self.before_inline();
                if syntax::char_ref(&source) == Some((source.len(), ch)) {
                    self.raw(&source);
                } else {
                    self.text(ch.encode_utf8(&mut [0; 4]));
                }
            }
            Event::Plugin { name, args, body } => self.plugin(&name, &args, body.as_deref()),
            Event::InlineImage { url, alt, params } => {
                let mut all = Params::new();
                if !url.is_empty() || (alt.is_empty() && params.is_empty()) {
                    all.push(("src".into(), url));
                }
                if !alt.is_empty() {
                    all.push(("alt".into(), alt));
                }
                all.extend(params);
                self.inline(&format!("{{img {}}}", syntax::format_params(&all)));
            }
            Event::StartLink { url, relation } => {
                self.start_link(&url, None, relation.as_deref(), false);
            }
            Event::StartWikiLink {
                page,
                anchor,
                relation,
            } => self.start_link(&page, anchor.as_deref(), relation.as_deref(), true),
            Event::EndLink | Event::EndWikiLink => self.end_link(),
        }
    }

    // ── Characters ──────────────────────────────────────────────────────

    fn wrote(&mut self, last: char) {
        self.state = State {
            last,
            line_start: false,
            edge: false,
            strike_open: false,
            script_start: false,
            part_start: false,
        };
    }

    /// Whether a colon now would make the end of colored text look like the
    /// start of more.
    fn after_color(&self) -> bool {
        self.color_end
            .and_then(|end| self.out.get(end..))
            .is_some_and(|s| s.len() < 80 && !s.contains(['~', '\n']))
    }

    /// Write markup as is.
    fn raw(&mut self, s: &str) {
        self.settle(s.chars().next());
        let first = s.find([':', '~', '\n']);
        if first.is_some_and(|i| s[i..].starts_with(':')) && self.after_color() {
            self.out.push_str(NOTHING);
        }
        self.out.push_str(s);
        if let Some(last) = s.chars().next_back() {
            self.wrote(last);
        }
    }

    /// Write markup after which blanks are not significant.
    fn prefix(&mut self, s: &str) {
        self.raw(s);
        self.state.edge = true;
    }

    /// Write inline markup.
    fn inline(&mut self, s: &str) {
        self.before_inline();
        self.raw(s);
    }

    /// Write the held character; `next` is the one that follows.
    fn settle(&mut self, next: Option<char>) {
        if let Some(c) = self.pending.take() {
            self.put(c, c.encode_utf8(&mut [0; 4]), next, false);
        }
    }

    /// Write the held character at the end of a range that is trimmed when
    /// read.
    fn settle_end(&mut self) {
        if let Some(c) = self.pending.take() {
            self.put(c, c.encode_utf8(&mut [0; 4]), None, true);
        }
    }

    fn text(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        self.settle(s.chars().next());
        let mut chars = s.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            let Some(&(_, next)) = chars.peek() else {
                self.pending = Some(c);
                return;
            };
            if c == next && self.is_harmless_pair(c, s[i + 2 * c.len_utf8()..].chars().next()) {
                chars.next();
                self.out.push(c);
                self.out.push(c);
                self.wrote('\0');
                continue;
            }
            self.put(c, &s[i..], Some(next), false);
        }
    }

    /// Pairs that are common in prose and only markup in some positions.
    fn is_harmless_pair(&self, c: char, after: Option<char>) -> bool {
        let Some(after) = after else {
            return false;
        };
        match c {
            '-' => {
                self.state.last == ' ' && after == ' ' && !self.is_open(Delimiter::Strikethrough)
            }
            // Markup in threes.
            '=' | '%' => {
                self.state.last != c
                    && after != c
                    && !self.state.line_start
                    && self.state.last != '-'
            }
            _ => false,
        }
    }

    /// Write a character of text. `tail` is the text from `c` on and `next`
    /// the character after `c`, both as far as known.
    fn put(&mut self, c: char, tail: &str, next: Option<char>, ends: bool) {
        if c == '[' && tail.len() > 1 && next != Some('[') {
            self.out.push_str("[[");
            self.wrote('\0');
        } else if self.needs_escape(c, tail, next, ends) {
            syntax::push_escaped(&mut self.out, c);
            self.wrote('~');
        } else {
            self.out.push(c);
            self.wrote(c);
        }
    }

    fn needs_escape(&self, c: char, tail: &str, next: Option<char>, ends: bool) -> bool {
        let state = &self.state;
        let doubled = state.last == c || next == Some(c);
        let in_link = self.link.is_some();
        let in_wiki_link = self.link.as_ref().is_some_and(|l| l.wiki);
        match c {
            '\n' | '\r' | '^' => true,
            ' ' | '\t' => state.edge || ends || state.strike_open,
            '_' | '\'' | '=' | '%' => doubled,
            '(' => doubled || syntax::wiki_link_opener(tail).is_some(),
            '+' => {
                (state.edge && state.last == '+')
                    || (state.line_start && self.after_list.is_some() && self.lists.is_empty())
            }
            ':' => doubled || self.in_term || self.after_color(),
            '\\' => self.in_table && ends,
            '|' => doubled || in_link || self.in_table,
            '-' => {
                state.last == '-'
                    || matches!(next, Some('-' | '+'))
                    || (state.line_start && next == Some('='))
            }
            ')' => in_wiki_link,
            '[' => true,
            ']' => in_link && !in_wiki_link,
            '{' => {
                syntax::is_brace_markup(tail)
                    || (tail.len() == 1 && next.is_some_and(|c| c.is_ascii_alphanumeric()))
            }
            '~' => !syntax::is_plain_tilde(tail),
            '&' => syntax::char_ref(tail).is_some(),
            '>' => state.strike_open,
            '/' => state.part_start || (state.last == '/' && next == Some('-')),
            '!' => state.line_start || (state.last == '<' && next == Some('-')),
            '*' | ';' => state.line_start,
            '#' => state.line_start || state.part_start,
            '.' => state.line_start && tail.starts_with("...page..."),
            _ => false,
        }
    }

    /// Encode a string that is not parsed for markup when read, except for
    /// escapes. `special` are the characters that would end it.
    fn encode(s: &str, special: &[char]) -> String {
        let mut out = String::with_capacity(s.len());
        for (i, c) in s.char_indices() {
            let tail = &s[i..];
            let at_end = i == 0 || tail.len() == c.len_utf8();
            let escape = special.contains(&c)
                || matches!(c, '\n' | '\r')
                || (c == '|' && (tail.starts_with("||") || out.ends_with('|')))
                || (at_end && is_blank(c))
                || (c == '~'
                    && (syntax::char_ref(tail).is_some()
                        || VERBATIM.iter().any(|(open, _)| tail.starts_with(open))
                        || tail[1..].starts_with(|c: char| c.is_ascii_digit())))
                || (c == '{' && syntax::is_brace_markup(tail));
            if escape {
                syntax::push_escaped(&mut out, c);
            } else {
                out.push(c);
            }
        }
        out
    }

    // ── Lines and blocks ────────────────────────────────────────────────

    fn end_line(&mut self) {
        self.settle_end();
        if !self.state.line_start {
            self.out.push('\n');
            self.after_list = None;
        }
        self.state = LINE_START;
    }

    fn begin_block(&mut self) {
        self.end_line();
        if self.lists.is_empty() {
            if std::mem::take(&mut self.blank_due) {
                self.out.push('\n');
            }
        } else {
            self.continuation();
        }
    }

    fn end_block(&mut self) {
        self.end_line();
        if self.lists.is_empty() {
            self.blank_due = true;
        }
        self.flush();
    }

    /// Start a line that belongs to the current list item, if there is one.
    fn continuation(&mut self) {
        if self.implicit_item {
            self.item_marker(None);
        } else if !self.lists.is_empty() {
            self.prefix(&"+".repeat(self.lists.len().min(MAX_DEPTH)));
        }
    }

    fn item_marker(&mut self, fold: Option<Fold>) {
        self.implicit_item = false;
        let ordered = self.lists.last().copied().unwrap_or(false);
        let depth = self.lists.len().clamp(1, MAX_DEPTH);
        let mut marker = if ordered { "#" } else { "*" }.repeat(depth);
        marker.push_str(fold_marker(fold));
        marker.push(' ');
        self.prefix(&marker);
    }

    /// End a part that must not be empty in the source.
    fn end_part(&mut self) {
        self.settle_end();
        if self.out.len() == self.mark {
            self.raw(NOTHING);
        }
    }

    /// Two empty cells must not look like the end of a row.
    fn pipe(&mut self, pipe: &str) {
        self.settle_end();
        if self.state.last == '|' {
            self.out.push(' ');
        }
        self.prefix(pipe);
    }

    fn start_container(&mut self, name: &'static str, params: &Params) {
        self.begin_block();
        let params = syntax::format_params(params);
        self.raw(&format!("{{{name}({params})}}"));
        self.end_line();
        self.blank_due = false;
        self.containers
            .push((name, std::mem::take(&mut self.lists)));
    }

    fn end_container(&mut self) {
        self.end_line();
        let Some((name, lists)) = self.containers.pop() else {
            return;
        };
        self.lists = lists;
        self.raw(&format!("{{{name}}}"));
        self.end_block();
    }

    // ── Inlines ─────────────────────────────────────────────────────────

    /// Write what was put off until it is known that there is content.
    fn before_inline(&mut self) {
        if self.implicit_item {
            self.item_marker(None);
        }
        if let Some(link) = &mut self.link
            && !link.has_label
        {
            link.has_label = true;
            self.raw("|");
            self.state.part_start = self.link.as_ref().is_some_and(|l| l.wiki);
        }
    }

    fn start_script(&mut self, tag: &str) {
        self.inline(tag);
        self.state.script_start = true;
        self.scripts += 1;
    }

    fn end_script(&mut self, tag: &str) {
        self.raw(tag);
        self.scripts = self.scripts.saturating_sub(1);
    }

    fn is_open(&self, delimiter: Delimiter) -> bool {
        self.spans
            .iter()
            .any(|s| s.delimiter == delimiter && s.opened.is_some())
    }

    fn soft_break(&mut self) {
        let one_line_block = !self.in_paragraph || !self.lists.is_empty();
        let within_line = (one_line_block && self.scripts == 0)
            || self.link.as_ref().is_some_and(|l| l.wiki)
            || self
                .spans
                .iter()
                .any(|s| s.opened.is_some() && !s.delimiter.spans_lines());
        if within_line {
            self.before_inline();
            self.text(" ");
        } else if !self.state.line_start || self.pending.is_some() {
            self.before_inline();
            self.end_line();
        }
    }

    fn start_span(&mut self, delimiter: Delimiter, color: Option<String>) {
        self.before_inline();
        let valid = match &color {
            Some(header) => {
                let round_trip = syntax::color_header(header);
                round_trip.is_some_and(|(len, ..)| len == header.len())
            }
            None => !self.is_open(delimiter) && !(self.in_term && delimiter == Delimiter::Center),
        };
        self.settle(delimiter.marker().chars().next());
        let opened = valid.then(|| self.write_opener(delimiter, color.as_deref()));
        self.spans.push(OpenSpan { delimiter, opened });
    }

    fn write_opener(&mut self, delimiter: Delimiter, color: Option<&str>) -> Opened {
        let before = (self.out.len(), self.state);
        self.raw(delimiter.marker());
        if let Some(color) = color {
            self.raw(color);
        }
        self.state.strike_open = delimiter == Delimiter::Strikethrough;
        Opened {
            before,
            after: self.out.len(),
        }
    }

    fn write_closer(&mut self, delimiter: Delimiter, opened: Opened) {
        self.settle(delimiter.marker().chars().next());
        if self.out.len() == opened.after {
            // Without content the markers would be read as text.
            self.out.truncate(opened.before.0);
            self.state = opened.before.1;
        } else {
            self.raw(delimiter.marker());
        }
    }

    fn end_span(&mut self, delimiter: Delimiter) {
        let Some(span) = self.spans.pop() else {
            return;
        };
        debug_assert!(span.delimiter == delimiter);
        let Some(opened) = span.opened else {
            return;
        };
        self.write_closer(delimiter, opened);
        if delimiter == Delimiter::Color {
            self.color_end = self.is_open(Delimiter::Color).then_some(self.out.len());
        }
    }

    /// Write one of the [`VERBATIM`] sections. A closer in the content cannot
    /// be escaped there, so it is written as text between two sections.
    fn verbatim(&mut self, index: usize, content: &str) {
        let (opener, closer) = VERBATIM[index];
        for (i, part) in content.split(closer).enumerate() {
            if i > 0 {
                self.raw("~126~");
                self.raw(&closer[1..]);
            }
            self.raw(opener);
            self.raw(part);
            self.raw(closer);
        }
    }

    fn code(&mut self, content: &str) {
        self.before_inline();
        self.settle(Some('-'));
        let state = &self.state;
        if !(state.line_start || state.script_start || is_blank(state.last)) {
            if !state.edge {
                self.raw("{MONO()}");
                self.text(content);
                self.raw("{MONO}");
                return;
            }
            self.raw(" ");
        }
        self.raw("-+");
        let mut special = Vec::new();
        if self.in_term {
            special.push(':');
        }
        if self.in_table || self.link.is_some() {
            special.push('|');
        }
        if self.link.is_some() {
            special.extend([']', ')']);
        }
        for (i, part) in content.split("+-").enumerate() {
            if i > 0 {
                self.raw("~43~-");
            }
            self.raw(&Self::encode(part, &special));
        }
        self.raw("+-");
    }

    fn plugin(&mut self, name: &str, args: &str, body: Option<&str>) {
        self.before_inline();
        let is_block = matches!(name, "CODE" | "QUOTE" | "DIV" | "CENTER" | "BOX");
        if is_block && self.state.line_start && body.is_some() {
            self.raw(NOTHING);
        }
        match body {
            Some(body) => {
                self.raw(&format!("{{{name}({args})}}"));
                self.raw(body);
                self.raw(&format!("{{{name}}}"));
            }
            None if syntax::is_short_plugin(name) => {
                let space = if args.is_empty() { "" } else { " " };
                self.raw(&format!("{{{name}{space}{args}}}"));
            }
            None => self.raw(&format!("{{{name}({args}) /}}")),
        }
    }

    fn start_link(
        &mut self,
        target: &str,
        anchor: Option<&str>,
        relation: Option<&str>,
        wiki: bool,
    ) {
        self.before_inline();
        if let Some(link) = &mut self.link {
            link.nested += 1;
            return;
        }
        if wiki {
            let page = Self::encode(target, &['|', '(', ')']);
            self.raw(&format!("({}({page}", relation.unwrap_or_default()));
            if let Some(anchor) = anchor {
                let anchor = Self::encode(anchor, &['|', '(', ')']);
                self.raw(&format!("|#{anchor}"));
            }
        } else {
            let url = Self::encode(target, &['|', '[', ']']);
            self.raw(&format!("[{url}"));
        }
        self.link = Some(OpenLink {
            wiki,
            has_label: false,
            relation: relation.filter(|_| !wiki).map(str::to_string),
            nested: 0,
            needs_pipe: target.len() == 1,
        });
    }

    fn end_link(&mut self) {
        if let Some(link) = &mut self.link
            && link.nested > 0
        {
            link.nested -= 1;
            return;
        }
        // A bracket or pipe at the end of the label still belongs to it.
        self.settle(None);
        let Some(link) = self.link.take() else {
            return;
        };
        if link.wiki {
            self.raw("))");
            return;
        }
        if !link.has_label && (link.relation.is_some() || link.needs_pipe) {
            self.raw("|");
        }
        if let Some(relation) = &link.relation {
            self.raw(&format!("|{}", Self::encode(relation, &[']'])));
        }
        self.raw("]");
    }
}

fn fold_marker(fold: Option<Fold>) -> &'static str {
    match fold {
        None => "",
        Some(Fold::Open) => "+",
        Some(Fold::Closed) => "-",
    }
}
