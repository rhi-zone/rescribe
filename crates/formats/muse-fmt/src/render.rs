//! Writes the inline content of one block.
//!
//! Anything in text that would be read as markup goes in `<verbatim>`. An
//! empty `<verbatim></verbatim>` is also used, to separate `*`, `_` and `=`
//! from neighbors that would keep them from being read as markup.

use crate::ast::{MarkupSyntax, SpanKind};
use crate::events::{MuseEvent, OwnedMuseEvent};
use crate::scan::*;

const EMPTY: &str = "<verbatim></verbatim>";

#[derive(Default)]
pub(crate) struct Context {
    /// Whether the text starts where the parser looks for block markup.
    pub line_start: bool,
    /// The indentation of further lines, or `None` to stay on one line.
    pub lines: Option<usize>,
    /// Whether lines are indented, so that `- ` or `1. ` would start a list.
    pub list_markers: bool,
    /// Whether this is in a list item, where `[1] ` doesn't start a footnote.
    pub in_item: bool,
}

/// ` name="value"`. Muse has no escapes in attributes, so characters that
/// can't be in one are replaced.
pub(crate) fn attribute(name: &str, value: &str) -> String {
    let value: String = value
        .chars()
        .map(|c| match c {
            '"' => '\'',
            '<' | '>' | '\n' => ' ',
            c => c,
        })
        .collect();
    format!(" {name}=\"{value}\"")
}

pub(crate) fn literal_attributes(style: Option<&str>, exact: bool) -> String {
    let mut out = style.map_or(String::new(), |s| attribute("style", s));
    if exact {
        out.push_str(" exact=\"t\"");
    }
    out
}

struct Renderer<'e> {
    events: &'e [OwnedMuseEvent],
    /// For each start event the index of its end, and the reverse.
    mates: Vec<usize>,
    /// Punctuation written as a tag, by the index of its start event.
    as_tag: Vec<bool>,
    context: &'e Context,
    out: String,
    /// The next event is the first on a line the parser scans for blocks.
    line_start: bool,
    /// Whitespace would be dropped here.
    left_edge: bool,
    /// The last thing written is opening punctuation.
    after_open: bool,
    /// The last thing written is this closing punctuation.
    after_close: Option<u8>,
    /// The end event of the open link or image.
    link_end: Option<usize>,
    /// How many `**` and `*` are open.
    open_marks: [usize; 2],
}

pub(crate) fn render(events: &[OwnedMuseEvent], context: &Context) -> String {
    let events = normalize(events);
    let mut mates = vec![0; events.len()];
    let mut open = Vec::new();
    for (i, event) in events.iter().enumerate() {
        match event {
            MuseEvent::StartBold { .. }
            | MuseEvent::StartItalic { .. }
            | MuseEvent::StartUnderline
            | MuseEvent::StartStrikethrough
            | MuseEvent::StartSuperscript
            | MuseEvent::StartSubscript
            | MuseEvent::StartSpan { .. }
            | MuseEvent::StartLink { .. }
            | MuseEvent::StartImage { .. } => {
                mates[i] = events.len();
                open.push(i);
            }
            MuseEvent::EndBold
            | MuseEvent::EndItalic
            | MuseEvent::EndUnderline
            | MuseEvent::EndStrikethrough
            | MuseEvent::EndSuperscript
            | MuseEvent::EndSubscript
            | MuseEvent::EndSpan
            | MuseEvent::EndLink
            | MuseEvent::EndImage => {
                if let Some(start) = open.pop() {
                    mates[start] = i;
                    mates[i] = start;
                }
            }
            _ => {}
        }
    }
    let mut r = Renderer {
        events: &events,
        mates,
        as_tag: vec![false; events.len()],
        context,
        out: String::new(),
        line_start: context.line_start,
        left_edge: true,
        after_open: false,
        after_close: None,
        link_end: None,
        open_marks: [0; 2],
    };
    let mut i = 0;
    while i < events.len() {
        i = r.event(i);
    }
    if r.out.is_empty() && context.lines.is_some() {
        r.out.push_str(EMPTY);
    }
    r.out
}

/// Join adjacent text, and turn line breaks in it into events.
fn normalize(events: &[OwnedMuseEvent]) -> Vec<OwnedMuseEvent> {
    let mut out: Vec<OwnedMuseEvent> = Vec::with_capacity(events.len());
    for event in events {
        let MuseEvent::Text(text) = event else {
            out.push(event.clone());
            continue;
        };
        for (n, line) in text.split('\n').enumerate() {
            if n > 0 {
                out.push(MuseEvent::SoftBreak);
            }
            if line.is_empty() {
                continue;
            }
            if let Some(MuseEvent::Text(last)) = out.last_mut() {
                last.to_mut().push_str(line);
            } else {
                out.push(MuseEvent::Text(line.to_owned().into()));
            }
        }
    }
    out
}

fn one_line(s: &str) -> String {
    s.replace('\n', " ")
}

fn link_target(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for c in url.chars() {
        match c {
            '[' => out.push_str("%5B"),
            ']' => out.push_str("%5D"),
            '\n' => out.push_str("%0A"),
            c => out.push(c),
        }
    }
    out
}

/// Whether `=content=` reads back as code with this content.
fn code_fits(content: &str) -> bool {
    let quoted = format!("={content}=");
    let t = quoted.as_bytes();
    !content.is_empty()
        && !content.starts_with('=')
        && !is_gap(t.get(1))
        && (2..t.len()).find(|&p| is_code_closer(t, p)) == Some(t.len() - 1)
}

fn is_punctuation(event: &OwnedMuseEvent) -> bool {
    matches!(
        event,
        MuseEvent::StartBold {
            syntax: MarkupSyntax::Punctuation
        } | MuseEvent::StartItalic {
            syntax: MarkupSyntax::Punctuation
        }
    )
}

impl Renderer<'_> {
    fn put(&mut self, s: &str) {
        let first = s.as_bytes().first();
        if first.is_none() {
            return;
        }
        let blocks_open = self.after_open && is_gap(first);
        let blocks_close = self
            .after_close
            .is_some_and(|c| first == Some(&c) || alnum_at(s.as_bytes(), 0));
        if blocks_open || blocks_close {
            self.out.push_str(EMPTY);
        }
        self.out.push_str(s);
        self.after_open = false;
        self.after_close = None;
        self.line_start = false;
        self.left_edge = false;
    }

    fn last(&self) -> Option<&u8> {
        self.out.as_bytes().last()
    }

    fn open(&mut self, mark: &str) {
        let same = self.last() == mark.as_bytes().first();
        if same || alnum_before(self.out.as_bytes(), self.out.len()) {
            self.after_close = None;
            self.after_open = false;
            self.put(EMPTY);
        }
        self.put(mark);
        self.after_open = true;
    }

    fn close(&mut self, mark: &str) {
        if self.after_open || is_gap(self.last()) || self.last() == mark.as_bytes().first() {
            self.out.push_str(EMPTY);
        }
        self.out.push_str(mark);
        self.after_open = false;
        self.after_close = Some(mark.as_bytes()[0]);
        self.line_start = false;
        self.left_edge = false;
    }

    /// Whether the bold text at `start` and the italic text in it have the same
    /// extent, which `***` is for.
    fn is_triple(&self, start: usize) -> bool {
        let syntax = MarkupSyntax::Punctuation;
        self.events.get(start) == Some(&MuseEvent::StartBold { syntax })
            && self.events.get(start + 1) == Some(&MuseEvent::StartItalic { syntax })
            && self.mates[start + 1] + 1 == self.mates[start]
            && !self.as_tag[start]
    }

    /// Whether the opening punctuation at `i` would instead close the same
    /// markup around it.
    fn would_close(&self, i: usize, mark: usize) -> bool {
        let starts_word = match self.events.get(i + 1) {
            Some(MuseEvent::Text(s)) => alnum_at(s.as_bytes(), 0),
            _ => false,
        };
        self.open_marks[mark] > 0 && !starts_word && !is_gap(self.last())
    }

    fn line_break(&mut self) {
        match self.context.lines {
            Some(indent) => {
                if self.line_start || self.out.is_empty() {
                    // A blank line would end the paragraph.
                    self.put(EMPTY);
                }
                self.put("\n");
                self.out.extend(std::iter::repeat_n(' ', indent));
                self.line_start = true;
                self.left_edge = true;
            }
            None => self.put(" "),
        }
    }

    /// Whether what comes after event `i` is on another line.
    fn ends_line(&self, i: usize) -> bool {
        matches!(self.events.get(i + 1), None | Some(MuseEvent::SoftBreak))
    }

    fn event(&mut self, i: usize) -> usize {
        let events = self.events;
        match &events[i] {
            MuseEvent::Text(s) => self.text(s, i),
            MuseEvent::SoftBreak => self.line_break(),
            MuseEvent::NonBreakingSpace => self.put("~~"),
            MuseEvent::LineBreak => self.put("<br>"),
            MuseEvent::StartBold { syntax } => match syntax {
                MarkupSyntax::Tag => self.put("<strong>"),
                MarkupSyntax::Punctuation if self.would_close(i, 0) => {
                    self.as_tag[i] = true;
                    self.put("<strong>");
                }
                MarkupSyntax::Punctuation => {
                    self.open("**");
                    if !self.is_triple(i) {
                        self.open_marks[0] += 1;
                    }
                }
            },
            MuseEvent::StartItalic { syntax } => match syntax {
                MarkupSyntax::Tag => self.put("<em>"),
                MarkupSyntax::Punctuation if i > 0 && self.is_triple(i - 1) => self.out.push('*'),
                MarkupSyntax::Punctuation if self.would_close(i, 1) => {
                    self.as_tag[i] = true;
                    self.put("<em>");
                }
                MarkupSyntax::Punctuation => {
                    self.open("*");
                    self.open_marks[1] += 1;
                }
            },
            MuseEvent::EndBold => {
                let start = self.mates[i];
                if self.as_tag[start] || !is_punctuation(&events[start]) {
                    self.put("</strong>");
                } else if self.is_triple(start) {
                    self.out.push_str("**");
                } else {
                    self.open_marks[0] = self.open_marks[0].saturating_sub(1);
                    self.close("**");
                }
            }
            MuseEvent::EndItalic => {
                let start = self.mates[i];
                if is_punctuation(&events[start]) && !self.as_tag[start] {
                    if start == 0 || !self.is_triple(start - 1) {
                        self.open_marks[1] = self.open_marks[1].saturating_sub(1);
                    }
                    self.close("*");
                } else {
                    self.put("</em>");
                }
            }
            MuseEvent::StartUnderline => self.open("_"),
            MuseEvent::EndUnderline => self.close("_"),
            MuseEvent::StartStrikethrough => self.put("<del>"),
            MuseEvent::EndStrikethrough => self.put("</del>"),
            MuseEvent::StartSuperscript => self.put("<sup>"),
            MuseEvent::EndSuperscript => self.put("</sup>"),
            MuseEvent::StartSubscript => self.put("<sub>"),
            MuseEvent::EndSubscript => self.put("</sub>"),
            MuseEvent::StartSpan { kind } => match kind {
                SpanKind::SmallCaps => self.put("<sc>"),
                SpanKind::SansSerif => self.put("<sf>"),
                SpanKind::Class(name) => self.put(&format!("<class{}>", attribute("name", name))),
                SpanKind::Language(code) => self.put(&format!("<[{code}]>")),
                SpanKind::RightToLeft => self.put("<<<"),
                SpanKind::LeftToRight => self.put(">>>"),
            },
            MuseEvent::EndSpan => {
                if let MuseEvent::StartSpan { kind } = &events[self.mates[i]] {
                    match kind {
                        SpanKind::SmallCaps => self.put("</sc>"),
                        SpanKind::SansSerif => self.put("</sf>"),
                        SpanKind::Class(_) => self.put("</class>"),
                        SpanKind::Language(code) => self.put(&format!("</[{code}]>")),
                        SpanKind::RightToLeft => self.put(">>>"),
                        SpanKind::LeftToRight => self.put("<<<"),
                    }
                }
            }
            MuseEvent::Code { content, syntax } => self.code(&one_line(content), *syntax),
            MuseEvent::FootnoteRef { label, secondary } => {
                if self.line_start && !self.context.in_item && self.gap_after(i) {
                    self.put(EMPTY);
                }
                if *secondary {
                    self.put(&format!("{{{label}}}"));
                } else {
                    self.put(&format!("[{label}]"));
                }
            }
            MuseEvent::Anchor { name } => self.anchor(name, i),
            MuseEvent::StartLink { url } => return self.start_link(url, i),
            MuseEvent::EndLink | MuseEvent::EndImage => {
                if self.link_end == Some(i) {
                    if self.last() == Some(&b']') {
                        self.put(EMPTY);
                    }
                    self.put("]]");
                    self.link_end = None;
                }
            }
            MuseEvent::StartImage { src, options } => {
                return self.start_image(src, options.as_deref(), i);
            }
            MuseEvent::Ruby { base, text } => {
                self.put(&format!(
                    "<ruby>{}|{}</ruby>",
                    one_line(base),
                    one_line(text)
                ));
            }
            MuseEvent::Evaluated { source } => match self.context.lines {
                // Further lines still have their indentation.
                Some(_) => self.put(source),
                None => self.put(&one_line(source)),
            },
            MuseEvent::Math(s) => self.put(&format!("<math>{}</math>", one_line(s))),
            MuseEvent::Literal {
                style,
                exact,
                content,
            } => {
                let style = literal_attributes(style.as_deref(), *exact);
                self.put(&format!("<literal{style}>{}</literal>", one_line(content)));
            }
            MuseEvent::Cite { kind, content } => {
                let kind = kind
                    .as_ref()
                    .map_or(String::new(), |k| attribute("type", k));
                self.put(&format!("<cite{kind}>{}</cite>", one_line(content)));
            }
            _ => {}
        }
        i + 1
    }

    fn gap_after(&self, i: usize) -> bool {
        match self.events.get(i + 1) {
            None | Some(MuseEvent::SoftBreak) => true,
            Some(MuseEvent::Text(s)) => is_gap(s.as_bytes().first()),
            _ => false,
        }
    }

    fn code(&mut self, content: &str, syntax: MarkupSyntax) {
        let tag_fits = !content.contains("</code>");
        if code_fits(content) && (syntax == MarkupSyntax::Punctuation || !tag_fits) {
            if alnum_before(self.out.as_bytes(), self.out.len()) {
                self.put(EMPTY);
            }
            self.put(&format!("={content}="));
            // Another `=` may follow, but a word may not.
            self.after_close = Some(0);
        } else {
            // Content with a closing tag in it can only be split.
            let content = content.replace("</code>", "</co</code><code>de>");
            self.put(&format!("<code>{content}</code>"));
        }
    }

    fn anchor(&mut self, name: &str, i: usize) {
        if !self.line_start {
            if self.context.lines.is_none() || self.link_end.is_some() {
                return self.put(&format!("<verbatim>#{name}</verbatim>"));
            }
            self.line_break();
        }
        self.put(&format!("#{name}"));
        if !self.ends_line(i) {
            self.put(" ");
        }
        self.left_edge = true;
    }

    fn start_link(&mut self, url: &str, i: usize) -> usize {
        if self.link_end.is_some() {
            return i + 1;
        }
        let url = link_target(url);
        let forced = url.starts_with("URL:") || image_target(&url).is_some();
        let prefix = if forced { "URL:" } else { "" };
        self.put(&format!("[[{prefix}{url}]"));
        let end = self.mates[i];
        if end == i + 1 {
            self.put("]");
            return end + 1;
        }
        self.put("[");
        match &self.events[i + 1] {
            MuseEvent::StartImage { src, options: None }
                if self.mates[i + 1] + 1 == end
                    && !src.contains([' ', '<', '[', ']', '\n', '\t'])
                    && image_target(src).is_some() =>
            {
                self.put(src);
                self.put("]]");
                return end + 1;
            }
            // Would be read as an image otherwise.
            MuseEvent::Text(s) if i + 2 == end && image_target(s).is_some() => self.put(EMPTY),
            _ => {}
        }
        self.link_end = Some(end);
        i + 1
    }

    fn start_image(&mut self, src: &str, options: Option<&str>, i: usize) -> usize {
        let end = self.mates[i];
        if self.link_end.is_some() {
            // Only possible for a lone image, which `start_link` handles.
            if end == i + 1 {
                self.text(src, i);
            }
            return i + 1;
        }
        self.put(&format!("[[{}", link_target(src)));
        if let Some(options) = options {
            self.put(" ");
            self.put(options);
        }
        self.put("]");
        if end == i + 1 {
            self.put("]");
            return end + 1;
        }
        self.put("[");
        self.link_end = Some(end);
        i + 1
    }

    fn text(&mut self, s: &str, i: usize) {
        let ends_line = self.ends_line(i);
        let escaper = Escaper {
            t: s.as_bytes(),
            before: self.out.as_bytes().last().copied(),
            line_start: self.line_start,
            left_edge: self.left_edge,
            // Where trailing whitespace to be kept starts
            tail: if ends_line {
                s.trim_end_matches([' ', '\t', '\r']).len()
            } else {
                s.len()
            },
            next_is_markup: !ends_line,
            list_markers: self.context.list_markers,
            in_link: self.link_end.is_some(),
        };
        let mut escaped = String::with_capacity(s.len());
        let mut p = 0;
        while p < s.len() {
            let (mut special, len) = escaper.at(p);
            if !special {
                escaped.push_str(&s[p..p + len]);
                p += len;
                continue;
            }
            let start = p;
            p += len;
            // `]]` ends a link even in <verbatim>, so each `]` gets its own.
            while p < s.len() && !(self.link_end.is_some() && s.as_bytes()[p] == b']') {
                let len;
                (special, len) = escaper.at(p);
                if !special {
                    break;
                }
                p += len;
            }
            escaped.push_str("<verbatim>");
            escaped.push_str(&s[start..p]);
            escaped.push_str("</verbatim>");
        }
        self.put(&escaped);
    }
}

/// Finds what in a text would be read as markup.
struct Escaper<'t> {
    t: &'t [u8],
    before: Option<u8>,
    line_start: bool,
    left_edge: bool,
    tail: usize,
    /// Whether other markup follows on the same line.
    next_is_markup: bool,
    list_markers: bool,
    in_link: bool,
}

impl Escaper<'_> {
    /// Whether to escape the characters at `i`, and how many bytes they are.
    fn at(&self, i: usize) -> (bool, usize) {
        let t = self.t;
        let b = t[i];
        if i >= self.tail {
            return (true, t.len() - i);
        }
        if i == 0 && self.left_edge && is_space(b) {
            return (true, t.iter().take_while(|&&b| is_space(b)).count());
        }
        let line_start = i == 0 && self.line_start;
        let prev = match i {
            0 => self.before,
            _ => Some(t[i - 1]),
        };
        let gap_before = is_gap(prev.as_ref());
        match b {
            b'*' | b'_' | b'~' | b'<' | b'>' | b'[' | b'{' | b'|' | b':' | b'-' => {}
            b'=' => {
                // Only the last of a run can open code.
                let len = run(t, i, b'=');
                let opens = match t.get(i + len) {
                    None => self.next_is_markup,
                    next => !is_gap(next),
                };
                return (opens && (len > 1 || !self.word_before(i)), len);
            }
            b']' => return (self.in_link, 1),
            b'#' => return (line_start, 1),
            b';' => return (line_start && is_gap(t.get(1)), 1),
            b'+' => return (line_start && matches!(t.get(1), Some(b'+' | b'-')), 1),
            _ if line_start && self.list_markers && b.is_ascii_alphanumeric() => {
                let len = t.iter().take_while(|b| b.is_ascii_alphanumeric()).count();
                if len <= 20 && t.get(len) == Some(&b'.') && is_gap(t.get(len + 1)) {
                    return (true, len + 1);
                }
                return (false, len);
            }
            _ => {
                let len = t[i + 1..]
                    .iter()
                    .take_while(|b| b.is_ascii_alphanumeric() || !b.is_ascii())
                    .count();
                return (false, len + 1);
            }
        }

        let len = run(t, i, b);
        let end = i + len;
        let next = t.get(end);
        // Could join with the markup after it.
        let joins = prev == Some(b) || (end == t.len() && self.next_is_markup);
        let special = match b {
            b'*' | b'_' => {
                let max = if b == b'*' { 3 } else { 1 };
                let opens = !self.word_before(i) && !is_gap(next);
                let closes = !gap_before && !alnum_at(t, end);
                joins
                    || (i == 0 && !gap_before)
                    || (line_start && b == b'*' && is_gap(next))
                    || (len <= max && (opens || closes))
            }
            b'~' => len >= 2 || joins,
            b'<' => len >= 3 || joins || could_be_tag(t, end - 1),
            b'>' => len >= 3 || joins || (line_start && len == 1 && is_gap(next)),
            b'[' => len >= 2 || joins || note_marker(t, i).is_some(),
            b'{' => note_marker(t, end - 1).is_some() || (line_start && len == 3),
            b'|' => gap_before || prev == Some(b'+') || next == Some(&b'+'),
            b':' => len == 2 && gap_before && is_gap(next),
            _ => {
                line_start
                    && ((len == 1 && self.list_markers && is_gap(next))
                        || (len >= 4 && end == t.len()))
            }
        };
        (special, len)
    }

    fn word_before(&self, i: usize) -> bool {
        if i == 0 {
            // Only `put` separates markup from a word, so all that can come
            // right before text is markup or the start of the line.
            return false;
        }
        alnum_before(self.t, i)
    }
}
