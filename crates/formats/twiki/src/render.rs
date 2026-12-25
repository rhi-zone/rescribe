//! Writes one piece of text (a paragraph, heading, list item, cell, term or link label).
//!
//! TWiki has no general escape character, and whether `*`, `_`, `=` or a WikiWord is markup
//! depends on its neighbors. So this works in two passes. [`Layout`] chooses how each construct
//! is spelled: with TWiki's own markup where its neighbors and content allow that, else with
//! HTML tags or brackets. That fixes the bytes around every piece of literal text, and
//! [`Escaper`] then walks the text with the predicates the parser uses, and escapes exactly the
//! characters or words for which one holds: with `!` before links, else with a character
//! reference.
//!
//! An unfinished `%NAME{` or `|>>` isn't markup yet, and what follows isn't known, so those are
//! left alone; [`State`] remembers them, and a later text that would complete one is escaped.

use crate::ast::CodeTag;
use crate::entities::{decode_entities, encode_entities, match_entity, starts_variable};
use crate::events::{Event, OwnedEvent};
use crate::inline::{
    Autolink, Closers, Emphasis, MAX_DEPTH, alnum_len, email_len, emphasis_at, ends_word,
    escape_text, escaped_end, find_closers, link_at, scheme_len, starts_word, topic_len, url_len,
    wiki_word_label, wiki_word_len,
};
use crate::scan::{find_close, macro_name_end, parse_tag, scan_all};
use crate::sink::{is_continued, is_space};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// `column_zero`: its lines start in the first column.
    Paragraph {
        column_zero: bool,
    },
    Item,
    Description,
    Heading,
    Cell {
        is_header: bool,
    },
    Term,
    /// `in_term`: the link is part of a definition term.
    Label {
        in_term: bool,
        in_cell: bool,
    },
    /// The content of `=...=` or `<code>`.
    Code,
}

#[derive(Clone, Copy)]
pub(crate) struct Env<'e> {
    pub place: Place,
    /// Written for a soft break.
    pub line_end: &'e str,
    /// The text is somewhere inside a multi-line cell.
    pub in_block_cell: bool,
}

impl Env<'_> {
    fn is_label(&self) -> bool {
        matches!(self.place, Place::Label { .. })
    }
    fn in_term(&self) -> bool {
        matches!(self.place, Place::Term | Place::Label { in_term: true, .. })
    }
    fn in_cell(&self) -> bool {
        matches!(
            self.place,
            Place::Cell { .. } | Place::Label { in_cell: true, .. }
        )
    }
    fn column_zero(&self) -> bool {
        self.place == Place::Paragraph { column_zero: true }
    }
}

/// What earlier output leaves open.
#[derive(Default)]
pub(crate) struct State {
    pub no_autolink: bool,
    /// Bytes written since an unfinished `%NAME{` in text.
    pub macro_open: Option<usize>,
    /// Bytes written since a `|>>` in text.
    pub cell_open: Option<usize>,
    /// The current line has an unfinished tag in text.
    pub tag_open: bool,
}

/// Write `s` as the content of `=...=` or `<code>`, so that nothing in it is markup.
/// [`decode_entities`] undoes it.
pub fn encode_code(s: &str) -> String {
    let env = Env {
        place: Place::Code,
        line_end: " ",
        in_block_cell: false,
    };
    let mut layout = Layout::new(&[], env, false);
    layout.literal(s);
    layout.escape(&mut State::default())
}

pub(crate) fn render(events: &[OwnedEvent], env: Env<'_>, state: &mut State) -> String {
    let mut layout = Layout::new(events, env, state.no_autolink);
    layout.run(state);
    layout.escape(state)
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Text, to be escaped.
    Literal,
    /// Content of `=...=`, in which characters may be replaced by references.
    Code,
    Fixed,
    /// Opens a span; the emphasis if it is written as such.
    Open(Option<Emphasis>),
    Close,
    /// `<noautolink>` (true) or its end.
    NoAutolink(bool),
}

struct Piece {
    kind: Kind,
    start: usize,
}

struct Layout<'e> {
    events: &'e [OwnedEvent],
    /// For each start event, the index of its end.
    ends: Vec<usize>,
    env: Env<'e>,
    /// The output, before escaping.
    raw: String,
    pieces: Vec<Piece>,
    /// Closing tag or indicator of each open span.
    closing: Vec<String>,
    /// Index of the last event that `==` comes from, which could end `==...==`.
    last_double: usize,
    no_autolink: bool,
}

fn is_start(event: &OwnedEvent) -> bool {
    matches!(
        event,
        Event::StartBold
            | Event::StartItalic
            | Event::StartBoldItalic
            | Event::StartStrikethrough
            | Event::StartSuperscript
            | Event::StartSubscript
            | Event::StartUnderline
            | Event::StartElement { .. }
            | Event::StartLink { .. }
    )
}

fn is_end(event: &OwnedEvent) -> bool {
    matches!(
        event,
        Event::EndBold
            | Event::EndItalic
            | Event::EndBoldItalic
            | Event::EndStrikethrough
            | Event::EndSuperscript
            | Event::EndSubscript
            | Event::EndUnderline
            | Event::EndElement
            | Event::EndLink
    )
}

fn indicator(kind: Emphasis) -> &'static str {
    match kind {
        Emphasis::Bold => "*",
        Emphasis::Italic => "_",
        Emphasis::BoldItalic => "__",
        Emphasis::Code => "=",
        Emphasis::BoldCode => "==",
    }
}

/// Whether `text`, not subject to escaping, has something that would end emphasis of `kind`.
/// `at_end` tells whether an indicator at the very end would.
fn has_closer(text: &str, kind: Emphasis, at_end: bool) -> bool {
    let sign = indicator(kind).as_bytes();
    let text = text.as_bytes();
    text.windows(sign.len()).enumerate().any(|(i, w)| {
        let next = i + sign.len();
        w == sign
            && (i == 0 || !is_space(text[i - 1]))
            && if next == text.len() {
                at_end
            } else {
                ends_word(text, next, text.len())
            }
    })
}

/// Whether `text` has a line end that isn't escaped.
fn has_line_end(text: &str) -> bool {
    let bytes = text.as_bytes();
    (0..bytes.len()).any(|i| bytes[i] == b'\n' && !is_continued(bytes, i))
}

impl<'e> Layout<'e> {
    fn new(events: &'e [OwnedEvent], env: Env<'e>, no_autolink: bool) -> Self {
        let mut ends = vec![events.len(); events.len()];
        let mut open = Vec::new();
        for (i, event) in events.iter().enumerate() {
            if is_start(event) {
                open.push(i);
            } else if is_end(event)
                && let Some(start) = open.pop()
            {
                ends[start] = i;
            }
        }
        let last_double = events.iter().rposition(|event| match event {
            Event::Text(text) => text.contains("=="),
            Event::BoldCode(_) => true,
            _ => false,
        });
        Layout {
            last_double: last_double.unwrap_or(0),
            events,
            ends,
            env,
            raw: String::new(),
            pieces: Vec::new(),
            closing: Vec::new(),
            no_autolink,
        }
    }

    fn push(&mut self, kind: Kind, text: &str) {
        self.pieces.push(Piece {
            kind,
            start: self.raw.len(),
        });
        self.raw.push_str(text);
    }

    fn fixed(&mut self, text: &str) {
        self.push(Kind::Fixed, text);
    }

    /// Line ends in text would be markup wherever they are.
    fn literal(&mut self, text: &str) {
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.fixed("&#10;");
            }
            let (line, cr) = match line.strip_suffix('\r') {
                Some(line) => (line, "&#13;"),
                None => (line, ""),
            };
            if !line.is_empty() {
                self.push(Kind::Literal, line);
            }
            if !cr.is_empty() {
                self.fixed(cr);
            }
        }
    }

    // ── Neighbors ────────────────────────────────────────────────────────────────────────

    /// Whether emphasis or an automatic link can start here.
    fn at_word_start(&self) -> bool {
        // Whitespace at the start of a line gets escaped.
        if let [before @ .., last] = &self.pieces[..]
            && last.kind == Kind::Literal
            && matches!(&self.raw[last.start..], " " | "\t")
            && before.last().is_none_or(|p| {
                p.kind == Kind::Fixed
                    && self.env.line_end.contains('\n')
                    && self.raw[p.start..last.start] == *self.env.line_end
            })
        {
            return false;
        }
        starts_word(self.raw.as_bytes(), self.raw.len())
    }

    /// Whether nothing but a line end follows event `i`, so whitespace there gets escaped.
    fn is_last_on_line(&self, i: usize) -> bool {
        matches!(self.events.get(i + 1), None | Some(Event::SoftBreak))
    }

    /// Whether emphasis can end before event `i`.
    fn ends_word(&self, i: usize) -> bool {
        match self.events.get(i) {
            None | Some(Event::SoftBreak) => true,
            Some(Event::Escape { source, .. }) => source == "\\\n",
            Some(Event::Text(text)) => {
                let mut chars = text.chars();
                match chars.next() {
                    Some(' ' | '\t') => text.len() > 1 || !self.is_last_on_line(i),
                    Some(',' | '.' | ';' | '?' | ')') => true,
                    Some(':') => !self.env.in_term(),
                    Some('!') => match chars.next() {
                        Some(c) => c != '!',
                        None => !matches!(
                            self.events.get(i + 1),
                            Some(
                                Event::RawInline { .. }
                                    | Event::LineBreak { .. }
                                    | Event::Escape { .. }
                            )
                        ),
                    },
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// Whether an automatic link can end before event `i` without taking in what follows. A
    /// WikiWord ends at the first character that can't belong to it, an e-mail address only
    /// where a word can end, and a URL at whitespace, a tag or a quote.
    fn ends_link(&self, i: usize, kind: Autolink) -> bool {
        let text = match self.events.get(i) {
            None | Some(Event::SoftBreak) => return true,
            Some(Event::Text(text)) => text,
            Some(Event::RawInline { content }) if content.starts_with("!!") => return true,
            Some(
                Event::StartLink { .. }
                | Event::RawInline { .. }
                | Event::Escape { .. }
                | Event::LineBreak { html: false }
                | Event::Autolink { .. }
                | Event::WikiWord { .. },
            ) => return kind == Autolink::WikiWord,
            // The rest are written as tags, or end the span that bounds the link.
            Some(event) => return kind != Autolink::Email || is_end(event),
        };
        let bytes = text.as_bytes();
        match kind {
            Autolink::WikiWord => match bytes {
                [b'.', next, ..] => !next.is_ascii_alphanumeric(),
                [b, ..] => !(b.is_ascii_alphanumeric() || *b >= 0x80 || matches!(b, b'_' | b'#')),
                [] => true,
            },
            Autolink::Email => match bytes {
                [b'.', next, ..] => is_space(*next) || b",.;:!?)".contains(next) && *next != b'.',
                _ => self.ends_word(i),
            },
            Autolink::Url => {
                let in_cell = self.env.in_cell() || self.env.in_block_cell;
                let in_bold = self.closing.iter().any(|c| c == "*");
                let trimmed = bytes
                    .iter()
                    .take_while(|b| match b {
                        b'.' | b',' | b'!' | b'?' | b';' | b')' => true,
                        b':' => !self.env.in_term(),
                        b'|' => !in_cell,
                        b'*' => !in_bold,
                        _ => false,
                    })
                    .count();
                match &bytes[trimmed..] {
                    [] => self.ends_link(i + 1, kind),
                    rest @ [b'<', ..] => {
                        !rest.starts_with(b"<!--") && !rest.contains(&b'>') && trimmed == 0
                    }
                    [b, ..] => is_space(*b) || matches!(b, b'"' | b'>'),
                }
            }
        }
    }
    // ── Choices ──────────────────────────────────────────────────────────────────────────

    /// Whether the span from event `start` to event `end` can be written with the indicator of
    /// `kind`.
    fn fits(&self, kind: Emphasis, start: usize, end: usize) -> bool {
        if self.closing.len() >= MAX_DEPTH || !self.at_word_start() || !self.ends_word(end + 1) {
            return false;
        }
        let content = &self.events[start + 1..end];
        let starts = match content.first() {
            None | Some(Event::SoftBreak) => false,
            Some(Event::Text(text)) => !text.starts_with(|c: char| c.is_ascii_whitespace()),
            Some(_) => true,
        };
        let ends = match content.last() {
            Some(Event::Text(text)) => !text.ends_with(|c: char| c.is_ascii_whitespace()),
            Some(Event::Escape { source, .. }) => source != "\\\n",
            Some(Event::SoftBreak) => false,
            _ => true,
        };
        // `*` around all of a cell would make it a header.
        let makes_header = kind == Emphasis::Bold
            && self.env.place == (Place::Cell { is_header: false })
            && self.raw.is_empty()
            && match self.events.last() {
                Some(Event::EndBold) => true,
                Some(Event::Text(text)) => text.ends_with('*'),
                _ => false,
            };
        starts && ends && !makes_header && !self.breaks(kind, start + 1, end)
    }

    /// Whether something from event `start` up to `end` would end emphasis of `kind` early.
    /// Literal text doesn't, since it gets escaped.
    fn breaks(&self, kind: Emphasis, start: usize, end: usize) -> bool {
        let mut label_end = 0;
        (start..end).any(|i| match &self.events[i] {
            Event::Text(text) => i < label_end && has_closer(text, kind, false),
            Event::Escape { source, .. } => has_closer(source, kind, true),
            Event::SoftBreak => self.env.line_end.contains('\n'),
            Event::InlineCode(code) | Event::BoldCode(code) => has_closer(code, kind, false),
            Event::Autolink { url: text, .. } | Event::WikiWord { word: text } => {
                has_closer(text, kind, true)
            }
            Event::StartLink { url } => {
                label_end = self.ends[i];
                has_closer(url, kind, false)
            }
            Event::RawInline { content }
            | Event::Html { content }
            | Event::Verbatim { content, .. } => has_line_end(content),
            Event::StartBold | Event::StartItalic | Event::StartBoldItalic => {
                let same = match self.events[i] {
                    Event::StartBold => kind == Emphasis::Bold,
                    Event::StartItalic => kind == Emphasis::Italic,
                    _ => kind != Emphasis::Bold,
                };
                same && !matches!(self.events.get(self.ends[i] + 1), Some(Event::EndLink))
            }
            _ => false,
        })
    }

    /// Whether `code` can be written between the indicators of `kind`.
    fn code_fits(&self, kind: Emphasis, code: &str, i: usize) -> bool {
        if !self.at_word_start() || !self.ends_word(i + 1) {
            return false;
        }
        let sign = indicator(kind);
        let token = format!("{sign}{code}{sign}");
        let bytes = token.as_bytes();
        let atoms = scan_all(bytes, 0, false);
        let closers = find_closers(bytes, &atoms, bytes.len());
        let whole = (kind, sign.len(), bytes.len() - sign.len());
        emphasis_at(bytes, &closers, 0, bytes.len()) == Some(whole)
            && atoms.iter().all(|a| a.closed)
            && !has_line_end(code)
            && find_close(bytes, 0, b"blockquote").found().is_none()
            // `==a=` followed by `b==` would be a longer span.
            && (kind == Emphasis::BoldCode
                || !code.starts_with('=')
                || self.last_double < i)
    }

    fn code(&mut self, kind: Emphasis, code: &str, i: usize) {
        if self.code_fits(kind, code, i) {
            self.fixed(indicator(kind));
            self.push(Kind::Code, code);
            self.fixed(indicator(kind));
            return;
        }
        let (open, close) = match kind {
            Emphasis::BoldCode => ("<b><code>", "</code></b>"),
            _ => ("<code>", "</code>"),
        };
        self.fixed(open);
        self.push(Kind::Code, &encode_code(&decode_entities(code)));
        self.fixed(close);
    }

    fn autolink(&mut self, url: &str, email: bool, i: usize, state: &mut State) {
        let bytes = url.as_bytes();
        let fits = if email {
            self.at_word_start()
                && email_len(bytes) == Some(bytes.len())
                && self.ends_link(i + 1, Autolink::Email)
        } else {
            (self.at_word_start() || self.raw.ends_with(['-', '*', '|']))
                && url_len(bytes) == Some(bytes.len())
                && self.ends_link(i + 1, Autolink::Url)
                && !(self.env.in_cell() && url.contains('|'))
        };
        if self.env.is_label() {
            self.literal(url);
        } else if fits {
            self.fixed(url);
        } else if email {
            self.bracket_link(
                &format!("mailto:{url}"),
                &[Event::Text(url.to_string().into())],
                state,
            );
        } else {
            self.bracket_link(url, &[], state);
        }
    }

    fn wiki_word(&mut self, word: &str, i: usize, state: &mut State) {
        let shown = wiki_word_label(word);
        if self.env.is_label() {
            self.literal(shown);
        } else if self.at_word_start()
            && !self.no_autolink
            && topic_len(word.as_bytes()) == Some(word.len())
            && self.ends_link(i + 1, Autolink::WikiWord)
        {
            self.fixed(word);
        } else if shown == word {
            self.bracket_link(word, &[], state);
        } else {
            self.bracket_link(word, &[Event::Text(shown.to_string().into())], state);
        }
    }

    fn bracket_link(&mut self, url: &str, label: &[OwnedEvent], state: &mut State) {
        let target = self.link_target(url);
        if target.contains('{') {
            state.macro_open = Some(0);
        }
        let env = Env {
            place: Place::Label {
                in_term: self.env.in_term(),
                in_cell: self.env.in_cell(),
            },
            line_end: " ",
            ..self.env
        };
        let label = render(label, env, state);
        if label.trim().is_empty() {
            self.fixed(&format!("[[{target}]]"));
        } else {
            self.fixed(&format!("[[{target}][{label}]]"));
        }
    }

    /// `url` without the characters that would end the link or what it is in.
    fn link_target(&self, url: &str) -> String {
        let atoms = scan_all(url.as_bytes(), 0, false);
        let unfinished = atoms.iter().any(|a| !a.closed) || url.contains("}%");
        let mut out = String::with_capacity(url.len());
        let mut chars = url.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '[' => out.push_str("%5B"),
                ']' => out.push_str("%5D"),
                '\n' | '\r' => out.push_str("%20"),
                '|' if self.env.in_cell() || self.env.in_block_cell => out.push_str("%7C"),
                '<' if unfinished => out.push_str("%3C"),
                '}' if unfinished => out.push_str("%7D"),
                ':' if self.env.in_term() && chars.peek() == Some(&' ') => out.push_str("%3A"),
                c => out.push(c),
            }
        }
        out
    }

    fn link(&mut self, url: &str, start: usize, end: usize, state: &mut State) -> usize {
        let label = &self.events[start + 1..end];
        if self.env.is_label() {
            // Links don't nest; the inner one leaves its text.
            if label.is_empty() {
                self.literal(url);
            }
            self.push(Kind::Open(None), "");
            self.closing.push(String::new());
            return start + 1;
        }
        let has_bracket = label.iter().any(|e| match e {
            Event::RawInline { content }
            | Event::Html { content }
            | Event::Verbatim { content, .. } => content.contains(']'),
            _ => false,
        });
        if url.is_empty() || (has_bracket && !label.is_empty()) {
            let mut tag = "<a".to_string();
            push_attribute(&mut tag, "href", &encode_entities(url), self.env);
            tag.push('>');
            self.push(Kind::Open(None), &tag);
            self.closing.push("</a>".to_string());
            return start + 1;
        }
        self.bracket_link(url, label, state);
        end + 1
    }

    fn open(&mut self, i: usize, kind: Option<Emphasis>, tags: &[&str]) {
        if let Some(kind) = kind
            && self.fits(kind, i, self.ends[i])
        {
            self.push(Kind::Open(Some(kind)), indicator(kind));
            self.closing.push(indicator(kind).to_string());
            return;
        }
        let open: String = tags.iter().map(|t| format!("<{t}>")).collect();
        let close: String = tags.iter().rev().map(|t| format!("</{t}>")).collect();
        self.push(Kind::Open(None), &open);
        self.closing.push(close);
    }

    fn escape_event(&mut self, source: &str, text: &str, i: usize) {
        if source == "\\\n" {
            // At the end it would join the next line.
            if i + 1 < self.events.len() {
                self.fixed(source);
            }
            return;
        }
        let allowed = match source.strip_prefix('!') {
            Some(rest) => rest.starts_with('%') || self.at_word_start(),
            None => true,
        };
        if allowed
            && escape_text(source).as_deref() == Some(text)
            && !(self.env.in_cell() && source.contains('|'))
            && !(self.env.is_label() && source.contains(']'))
        {
            self.fixed(source);
        } else {
            self.literal(text);
        }
    }

    fn run(&mut self, state: &mut State) {
        let mut i = 0;
        while let Some(event) = self.events.get(i) {
            let mut next = i + 1;
            match event {
                Event::Text(text) => self.literal(text),
                Event::Escape { source, text } => self.escape_event(source, text, i),
                Event::SoftBreak => {
                    // An empty line would end the paragraph.
                    let redundant = self.raw.is_empty()
                        || i + 1 == self.events.len()
                        || matches!(self.events[i - 1], Event::SoftBreak);
                    if !redundant {
                        self.fixed(self.env.line_end);
                    }
                }
                Event::LineBreak { html: true } => self.fixed("<br />"),
                Event::LineBreak { html: false } => self.fixed("%BR%"),
                Event::InlineCode(code) => self.code(Emphasis::Code, code, i),
                Event::BoldCode(code) => self.code(Emphasis::BoldCode, code, i),
                Event::Verbatim {
                    content,
                    tag,
                    attrs,
                } => {
                    let element = raw_element(content, *tag, attrs);
                    if self.env.is_label() && element.contains(']') {
                        self.code(Emphasis::Code, &encode_code(content), i);
                    } else {
                        self.fixed(&element);
                    }
                }
                Event::Autolink { url, email } => self.autolink(url, *email, i, state),
                Event::WikiWord { word } => self.wiki_word(word, i, state),
                Event::Image { url, alt, attrs } => {
                    let mut tag = "<img".to_string();
                    push_attribute(&mut tag, "src", url, self.env);
                    if !alt.is_empty() {
                        push_attribute(&mut tag, "alt", alt, self.env);
                    }
                    for (name, value) in attrs {
                        push_attribute(&mut tag, name, value, self.env);
                    }
                    tag.push_str(" />");
                    self.fixed(&tag);
                }
                Event::RawInline { content } => {
                    let tag = parse_tag(content.as_bytes(), 0).filter(|t| t.is(b"noautolink"));
                    match tag {
                        Some(tag) => {
                            self.no_autolink = !tag.closing;
                            self.push(Kind::NoAutolink(!tag.closing), content);
                        }
                        None => self.fixed(content),
                    }
                }
                Event::Html { content } => self.fixed(content),
                Event::Anchor { name } => {
                    let line_start = matches!(
                        i.checked_sub(1).map(|j| &self.events[j]),
                        None | Some(Event::SoftBreak)
                    );
                    if line_start
                        && self.env.column_zero()
                        && wiki_word_len(name.as_bytes()) == Some(name.len())
                        && self.ends_link(i + 1, Autolink::WikiWord)
                    {
                        self.fixed(&format!("#{name}"));
                    } else {
                        let mut tag = "<a".to_string();
                        push_attribute(&mut tag, "name", name, self.env);
                        self.fixed(&format!("{tag}></a>"));
                    }
                }
                Event::StartLink { url } => next = self.link(url, i, self.ends[i], state),
                Event::StartBold => self.open(i, Some(Emphasis::Bold), &["b"]),
                Event::StartItalic => self.open(i, Some(Emphasis::Italic), &["i"]),
                Event::StartBoldItalic => {
                    self.open(i, Some(Emphasis::BoldItalic), &["b", "i"]);
                }
                Event::StartStrikethrough => self.open(i, None, &["del"]),
                Event::StartSuperscript => self.open(i, None, &["sup"]),
                Event::StartSubscript => self.open(i, None, &["sub"]),
                Event::StartUnderline => self.open(i, None, &["u"]),
                Event::StartElement { tag, attrs } => {
                    let open = format!("<{tag}{}>", tag_attrs(attrs));
                    self.push(Kind::Open(None), &open);
                    self.closing.push(format!("</{tag}>"));
                }
                // Block events aren't part of a text, so what remains are ends of spans.
                _ => {
                    if let Some(close) = self.closing.pop() {
                        self.push(Kind::Close, &close);
                    }
                }
            }
            i = next;
        }
        while let Some(close) = self.closing.pop() {
            self.push(Kind::Close, &close);
        }
    }

    // ── Escaping ─────────────────────────────────────────────────────────────────────────

    fn escape(self, state: &mut State) -> String {
        let raw = self.raw.as_bytes();
        let piece_end = |i: usize| self.pieces.get(i + 1).map_or(raw.len(), |p| p.start);

        // The parser doesn't look for the end of emphasis inside these.
        let mut atoms = Vec::new();
        // For each span, where it closes.
        let mut closes = vec![raw.len(); self.pieces.len()];
        let mut open = Vec::new();
        for (i, piece) in self.pieces.iter().enumerate() {
            match piece.kind {
                Kind::Literal => {}
                Kind::Open(_) => open.push(i),
                Kind::Close => {
                    if let Some(start) = open.pop() {
                        closes[start] = piece.start;
                    }
                }
                _ => {}
            }
            if piece.kind != Kind::Literal {
                atoms.extend(scan_all(
                    &raw[piece.start..piece_end(i)],
                    piece.start,
                    false,
                ));
            }
        }

        let mut escaper = Escaper {
            closers: find_closers(raw, &atoms, raw.len()),
            raw,
            env: self.env,
            state,
            out: String::with_capacity(self.raw.len() + 16),
            spans: Vec::new(),
            line_start: matches!(self.env.place, Place::Paragraph { .. }),
            line_end: 0,
            checked: 0,
        };
        for (i, piece) in self.pieces.iter().enumerate() {
            let (start, end) = (piece.start, piece_end(i));
            let text = &self.raw[start..end];
            match piece.kind {
                Kind::Literal => {
                    escaper.literal(&self.raw, start, end);
                    continue;
                }
                Kind::Code => escaper.code(text),
                Kind::Fixed => escaper.out.push_str(text),
                Kind::NoAutolink(value) => {
                    escaper.state.no_autolink = value;
                    escaper.out.push_str(text);
                }
                Kind::Open(kind) => {
                    escaper.spans.push((kind, start, end, closes[i]));
                    escaper.out.push_str(text);
                }
                Kind::Close => {
                    escaper.spans.pop();
                    escaper.out.push_str(text);
                }
            }
            if !text.is_empty() {
                escaper.line_start = text == self.env.line_end && text.starts_with('\n');
            }
        }
        let Escaper { out, state, .. } = escaper;
        if let Some(i) = out.rfind('<') {
            let rest = out[i + 1..].trim_start_matches('/');
            state.tag_open =
                rest.starts_with(|c: char| c.is_ascii_alphabetic()) && !rest.contains('>');
        }
        out
    }
}

struct Escaper<'r, 's> {
    raw: &'r [u8],
    closers: Closers,
    env: Env<'r>,
    state: &'s mut State,
    out: String,
    /// The open spans: emphasis if written as such, start, start of the content, and end of the
    /// content.
    spans: Vec<(Option<Emphasis>, usize, usize, usize)>,
    /// Nothing was written yet on a line that isn't the first of a list item or the like.
    line_start: bool,
    /// End of the line most recently asked about.
    line_end: usize,
    /// Up to here, `out` has no `<`.
    checked: usize,
}

impl Escaper<'_, '_> {
    fn at_word_start(&self) -> bool {
        if self.out.is_empty() && self.env.place == Place::Code {
            return false;
        }
        starts_word(self.out.as_bytes(), self.out.len())
    }

    fn end_of_line(&mut self, i: usize) -> usize {
        if self.line_end <= i {
            self.line_end = (i..self.raw.len())
                .find(|&j| self.raw[j] == b'\n' && !is_continued(self.raw, j))
                .unwrap_or(self.raw.len());
        }
        self.line_end
    }

    /// Whether a `>` here would finish a tag left open before this text.
    fn in_open_tag(&mut self) -> bool {
        if self.state.tag_open && self.out[self.checked..].contains('<') {
            self.state.tag_open = false;
        }
        self.checked = self.out.len();
        self.state.tag_open
    }

    fn reference(&mut self, b: u8) {
        self.out.push_str(&format!("&#{b};"));
    }

    fn literal(&mut self, raw: &str, start: usize, end: usize) {
        let mut i = start;
        // An `@` that would make an e-mail address.
        let mut at_sign = None;
        while i < end {
            let b = self.raw[i];
            if b.is_ascii_alphanumeric() || b >= 0x80 {
                let run = i + alnum_len(&self.raw[i..end]);
                let inside = i > 0 && {
                    let before = self.raw[i - 1];
                    before.is_ascii_alphanumeric() || before >= 0x80
                };
                if !inside
                    && b < 0x80
                    && let Some(kind) = self.autolink_at(i)
                {
                    if let Some(next) = self.protected(i, end) {
                        self.out.push('!');
                        self.out.push_str(&raw[i..next]);
                        i = next;
                    } else {
                        match kind {
                            Autolink::Url => {
                                let scheme = scheme_len(&self.raw[i..]).unwrap_or(1).min(end - i);
                                self.out.push_str(&raw[i..i + scheme - 1]);
                                self.reference(self.raw[i + scheme - 1]);
                                i += scheme;
                            }
                            Autolink::Email => {
                                at_sign = raw[i..end].find('@').map(|n| i + n);
                                self.out.push_str(&raw[i..run]);
                                i = run;
                            }
                            Autolink::WikiWord => {
                                self.reference(b);
                                self.out.push_str(&raw[i + 1..run]);
                                i = run;
                            }
                        }
                    }
                } else {
                    self.out.push_str(&raw[i..run]);
                    i = run;
                }
            } else {
                if at_sign == Some(i) || self.needs_reference(b, i) {
                    self.reference(b);
                } else {
                    self.out.push(b as char);
                }
                i += 1;
            }
            self.line_start = false;
        }
    }

    /// The automatic link that would start at `i`.
    fn autolink_at(&self, i: usize) -> Option<Autolink> {
        if self.env.is_label() {
            return None;
        }
        let word_start = self.at_word_start();
        let end = self.spans.last().map_or(self.raw.len(), |s| s.3);
        let rest = &self.raw[i..end];
        if (word_start || self.out.ends_with(['-', '*', '|']))
            && let Some(scheme) = scheme_len(rest)
            // A `<` that gets escaped no longer ends the URL.
            && (url_len(rest).is_some() || parse_tag(self.raw, i + scheme).is_some())
        {
            return Some(Autolink::Url);
        }
        if !word_start {
            None
        } else if email_len(rest).is_some() {
            Some(Autolink::Email)
        } else if !self.state.no_autolink && topic_len(rest).is_some() {
            Some(Autolink::WikiWord)
        } else {
            None
        }
    }

    /// The end of what `!` before `i` would protect, if that is a way to escape the automatic
    /// link there. It isn't when what it protects still contains something to escape, or
    /// reaches beyond the text's `end`.
    fn protected(&self, i: usize, end: usize) -> Option<usize> {
        if !self.at_word_start() || self.env.place == Place::Code {
            return None;
        }
        let limit = self.spans.last().map_or(self.raw.len(), |s| s.3);
        let next = escaped_end(self.raw, i, limit, |_| None).filter(|&next| next <= end)?;
        let ends_span = |j: usize| {
            self.spans
                .iter()
                .any(|s| s.0.is_some_and(|kind| self.closers.contains(kind, j)))
        };
        let plain = (i..next).all(|j| match self.raw[j] {
            b'|' => !self.env.in_cell() && !self.env.in_block_cell,
            b'%' | b'}' | b'&' => false,
            b'*' | b'_' => !ends_span(j),
            _ => true,
        });
        plain.then_some(next)
    }

    fn needs_reference(&mut self, b: u8, i: usize) -> bool {
        let raw = self.raw;
        let next = raw.get(i + 1).copied();
        let rest = &raw[i..];
        let place = self.env.place;
        match b {
            b' ' | b'\t' | b'\r' => {
                let first = self.line_start || self.out.is_empty();
                first || matches!(next, None | Some(b'\n'))
            }
            b'\\' => matches!(next, None | Some(b'\n')) && place != Place::Code,
            b'%' => {
                if !starts_variable(raw, i) {
                    return false;
                }
                if place == Place::Code || raw[macro_name_end(raw, i + 1)] == b'%' {
                    return true;
                }
                self.state.macro_open = Some(0);
                false
            }
            b'}' => next == Some(b'%') && (self.state.macro_open.is_some() || self.env.is_label()),
            b'<' if place == Place::Code => {
                next.is_none_or(|n| n.is_ascii_alphabetic() || b"/!?<".contains(&n))
            }
            b'<' => {
                rest.starts_with(b"<!--")
                    || parse_tag(raw, i).is_some()
                    || (rest.starts_with(b"<<|")
                        && (self.env.in_block_cell || self.state.cell_open.is_some()))
            }
            b'>' => self.in_open_tag(),
            b'&' => match_entity(rest).is_some(),
            b'*' | b'_' | b'=' => self.is_emphasis(b, i),
            b'[' => {
                !self.env.is_label() && {
                    let end = self.spans.last().map_or(raw.len(), |s| s.3);
                    link_at(raw, i, end).is_some()
                }
            }
            b']' => self.env.is_label(),
            b'!' => {
                if matches!(place, Place::Heading | Place::Code)
                    && (next == Some(b'!') || self.out.ends_with('!'))
                {
                    return true;
                }
                let end = self.spans.last().map_or(raw.len(), |s| s.3);
                let variable = next == Some(b'%') && starts_variable(raw, i + 1);
                variable
                    || (self.at_word_start()
                        && next != Some(b'%')
                        && escaped_end(raw, i + 1, end, |_| None).is_some())
            }
            b'#' => {
                self.line_start && self.env.column_zero() && wiki_word_len(&raw[i + 1..]).is_some()
            }
            b'-' => self.line_start && self.env.column_zero() && rest.starts_with(b"---"),
            b'|' => {
                if self.env.in_cell() || (self.env.in_block_cell && rest.starts_with(b"|>>")) {
                    return true;
                }
                if self.line_start {
                    let end = self.end_of_line(i);
                    if end > i + 1 && raw[end - 1] == b'|' {
                        return true;
                    }
                }
                if rest.starts_with(b"|>>") {
                    self.state.cell_open = Some(0);
                }
                false
            }
            b':' => {
                (self.env.in_term() && next.is_some_and(is_space))
                    || (place == Place::Item && i == 4 && is_icon(raw))
            }
            b'^' => place == (Place::Cell { is_header: false }) && raw == b"^",
            _ => false,
        }
    }

    /// Whether the indicator character at `i` would open emphasis, or close an open span.
    fn is_emphasis(&mut self, b: u8, i: usize) -> bool {
        if self.env.place == Place::Code && b == b'=' {
            let last = i + 1 == self.raw.len();
            if i == 0 || last || ends_word(self.raw, i + 1, self.raw.len()) {
                return i == 0 || last || !is_space(self.raw[i - 1]);
            }
        }
        if self.out.is_empty()
            && b == b'*'
            && self.env.place == (Place::Cell { is_header: false })
            && self.raw.len() > 1
            && self.raw.ends_with(b"*")
        {
            return true;
        }
        let limit = self.end_of_line(i);
        let end = self.spans.last().map_or(limit, |s| s.3.min(limit));
        if self.at_word_start() && emphasis_at(self.raw, &self.closers, i, end).is_some() {
            return true;
        }
        self.spans.iter().any(|&(kind, start, inner, end)| {
            let Some(kind) = kind.filter(|&k| indicator(k).as_bytes()[0] == b) else {
                return false;
            };
            if i == inner {
                // `_` followed by `_` could open `__` instead.
                let opened = emphasis_at(self.raw, &self.closers, start, limit);
                return opened.is_some_and(|(k, ..)| k != kind);
            }
            i < end && self.closers.contains(kind, i)
        })
    }

    /// Write the content of `=...=`, replacing what would end something it is in.
    fn code(&mut self, code: &str) {
        let bytes = code.as_bytes();
        for (i, c) in code.char_indices() {
            let rest = &bytes[i..];
            let next = rest.get(1).copied();
            let escape = match c {
                '|' => self.env.in_cell() || (self.env.in_block_cell && rest.starts_with(b"|>>")),
                '<' => self.env.in_block_cell && rest.starts_with(b"<<|"),
                ']' => self.env.is_label(),
                '}' => {
                    next == Some(b'%') && (self.state.macro_open.is_some() || self.env.is_label())
                }
                '>' => self.in_open_tag(),
                ':' => self.env.in_term() && next.is_some_and(is_space),
                '%' if bytes.get(macro_name_end(bytes, i + 1)) == Some(&b'{')
                    && starts_variable(bytes, i) =>
                {
                    self.state.macro_open = Some(0);
                    false
                }
                _ => false,
            };
            if escape {
                self.reference(bytes[i]);
            } else {
                self.out.push(c);
            }
        }
    }
}

/// Whether the text of a list item starts with what names an icon.
fn is_icon(text: &[u8]) -> bool {
    let Some(name) = text.strip_prefix(b"icon:") else {
        return false;
    };
    let len = name
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        .count();
    len > 0 && name.get(len).is_none_or(|&b| is_space(b))
}

/// Attributes as they stand in a tag: starting with a space, without what would end it.
pub(crate) fn tag_attrs(attrs: &str) -> String {
    let mut out = String::with_capacity(attrs.len() + 1);
    if !attrs.is_empty() && !attrs.starts_with([' ', '\t']) {
        out.push(' ');
    }
    for c in attrs.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\n' | '\r' => out.push(' '),
            c => out.push(c),
        }
    }
    // A final slash would make the tag self-closing.
    if out.ends_with('/') {
        out.push(' ');
    }
    out
}

fn push_attribute(out: &mut String, name: &str, value: &str, env: Env<'_>) {
    let quote = if value.contains('"') && !value.contains('\'') {
        '\''
    } else {
        '"'
    };
    out.push(' ');
    out.push_str(name);
    out.push('=');
    out.push(quote);
    for c in value.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\n' | '\r' => out.push(' '),
            '|' if env.in_cell() => out.push_str("&#124;"),
            ']' if env.is_label() => out.push_str("&#93;"),
            c if c == quote => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out.push(quote);
}

fn has_closing_tag(content: &str, name: &str) -> bool {
    // The tag written after the content could complete one that starts in it.
    let content = format!("{content}</");
    find_close(content.as_bytes(), 0, name.as_bytes())
        .found()
        .is_some()
}

/// The element's name and content, spelled so that the content has no closing tag.
pub(crate) fn raw_content(content: &str, tag: CodeTag) -> (&'static str, String) {
    match tag {
        CodeTag::Verbatim if !has_closing_tag(content, "verbatim") => {
            ("verbatim", content.to_string())
        }
        CodeTag::Verbatim => ("pre", encode_entities(content)),
        CodeTag::Pre if !has_closing_tag(content, "pre") => ("pre", content.to_string()),
        CodeTag::Pre => ("pre", encode_entities(&crate::pre_text(content))),
    }
}

/// `<verbatim>` or `<pre>` within text.
fn raw_element(content: &str, tag: CodeTag, attrs: &str) -> String {
    let (name, content) = raw_content(content, tag);
    let attrs = tag_attrs(attrs);
    // A line end next to a tag belongs to the tag.
    if content.contains('\n') || (content.trim().is_empty() && !content.is_empty()) {
        format!("<{name}{attrs}>\n{content}\n</{name}>")
    } else {
        format!("<{name}{attrs}>{content}</{name}>")
    }
}

/// The source of a tag's attributes, from names and the text of their values.
/// [`crate::parse_attributes`] undoes it, up to character references.
pub fn tag_attributes(attrs: &[(&str, String)]) -> String {
    let env = Env {
        place: Place::Description,
        line_end: " ",
        in_block_cell: false,
    };
    let mut out = String::new();
    for (name, value) in attrs {
        push_attribute(&mut out, name, &encode_entities(value), env);
    }
    out
}
