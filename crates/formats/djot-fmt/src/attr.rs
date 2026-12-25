//! The `{...}` attribute syntax: an incremental parser and a serializer.

use crate::ast::Attr;

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Start,
    Scanning,
    Id,
    Class,
    Key,
    Value,
    BareValue,
    QuotedValue,
    Escaped,
    Comment,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Step {
    More,
    Done,
    Fail,
}

/// State machine fed one character at a time, so that a specifier can span
/// lines without being rescanned.
#[derive(Debug)]
pub(crate) struct AttrParser {
    state: State,
    attr: Attr,
    key: String,
    buf: String,
}

fn is_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '-')
}

fn is_id_char(c: char) -> bool {
    !c.is_whitespace() && !"][~!@#$%^&*(){}`,.<>\\|=+/?".contains(c)
}

impl AttrParser {
    pub(crate) fn new() -> Self {
        AttrParser {
            state: State::Start,
            attr: Attr::default(),
            key: String::new(),
            buf: String::new(),
        }
    }

    pub(crate) fn finish(self) -> Attr {
        self.attr
    }

    pub(crate) fn feed(&mut self, c: char) -> Step {
        let next = match self.state {
            State::Start => (c == '{').then_some(State::Scanning),
            State::Scanning => match c {
                '}' => return Step::Done,
                '#' => Some(State::Id),
                '.' => Some(State::Class),
                '%' => Some(State::Comment),
                c if c.is_whitespace() => Some(State::Scanning),
                c if is_key_char(c) => {
                    self.buf.push(c);
                    Some(State::Key)
                }
                _ => None,
            },
            State::Id if is_id_char(c) => self.push(c),
            State::Class if is_key_char(c) => self.push(c),
            State::BareValue if is_key_char(c) => self.push(c),
            State::Id | State::Class | State::BareValue => {
                if self.buf.is_empty() || !(c == '}' || c.is_whitespace()) {
                    return Step::Fail;
                }
                let word = std::mem::take(&mut self.buf);
                match self.state {
                    State::Id => self.attr.id = Some(word),
                    State::Class => self.attr.classes.push(word),
                    _ => self.attr.set(std::mem::take(&mut self.key), word),
                }
                if c == '}' {
                    return Step::Done;
                }
                Some(State::Scanning)
            }
            State::Key => match c {
                '=' => {
                    self.key = std::mem::take(&mut self.buf);
                    Some(State::Value)
                }
                c if is_key_char(c) => self.push(c),
                _ => None,
            },
            State::Value => match c {
                '"' => Some(State::QuotedValue),
                c if is_key_char(c) => {
                    self.buf.push(c);
                    Some(State::BareValue)
                }
                _ => None,
            },
            State::QuotedValue => match c {
                '"' => {
                    let raw = std::mem::take(&mut self.buf);
                    let value = unescape(&collapse(&raw));
                    self.attr.set(std::mem::take(&mut self.key), value);
                    Some(State::Scanning)
                }
                '\\' => {
                    self.buf.push(c);
                    Some(State::Escaped)
                }
                c => self.push(c),
            },
            State::Escaped => {
                self.buf.push(c);
                Some(State::QuotedValue)
            }
            State::Comment => match c {
                '%' | '}' => {
                    let raw = std::mem::take(&mut self.buf);
                    let words: Vec<&str> = raw.split_whitespace().collect();
                    self.attr.comments.push(words.join(" "));
                    if c == '}' {
                        return Step::Done;
                    }
                    Some(State::Scanning)
                }
                c => self.push(c),
            },
        };
        match next {
            Some(state) => {
                self.state = state;
                Step::More
            }
            None => Step::Fail,
        }
    }

    fn push(&mut self, c: char) -> Option<State> {
        self.buf.push(c);
        Some(self.state)
    }
}

/// Collapse runs of spaces and line breaks to one space.
fn collapse(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_run = false;
    for c in s.chars() {
        if matches!(c, ' ' | '\n' | '\r') {
            if !in_run {
                out.push(' ');
            }
            in_run = true;
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out
}

/// Resolve backslash escapes of ASCII punctuation, and of spaces.
pub(crate) fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(&next) = chars.peek()
            && (next.is_ascii_punctuation() || next == ' ')
        {
            out.push(next);
            chars.next();
        } else {
            out.push(c);
        }
    }
    out
}

/// Append `attr` as one `{...}` specifier. `in_cell` escapes what would
/// otherwise be read as a table cell boundary.
pub(crate) fn write_specifier(attr: &Attr, in_cell: bool, out: &mut String) {
    let start = out.len() + 1;
    out.push('{');
    let sep = |out: &mut String| {
        if out.len() > start {
            out.push(' ');
        }
    };
    let is_word = |s: &str| !s.is_empty() && s.chars().all(is_key_char);
    if let Some(id) = &attr.id {
        sep(out);
        if !id.is_empty() && id.chars().all(is_id_char) {
            out.push('#');
            out.push_str(id);
        } else {
            out.push_str("id=");
            write_quoted(id, in_cell, out);
        }
    }
    for class in &attr.classes {
        sep(out);
        if is_word(class) {
            out.push('.');
            out.push_str(class);
        } else {
            out.push_str("class=");
            write_quoted(class, in_cell, out);
        }
    }
    for (key, value) in &attr.kv {
        sep(out);
        // `{-` and `{_` open inline markup rather than attributes.
        if out.len() == start && key.starts_with(['-', '_']) {
            out.push(' ');
        }
        out.extend(key.chars().map(|c| if is_key_char(c) { c } else { '-' }));
        out.push('=');
        if is_word(value) {
            out.push_str(value);
        } else {
            write_quoted(value, in_cell, out);
        }
    }
    for comment in &attr.comments {
        sep(out);
        out.push_str("% ");
        out.extend(comment.chars().filter(|c| {
            !matches!(c, '%' | '}' | '\n' | '\r') && !(in_cell && matches!(c, '|' | '`'))
        }));
        out.push_str(" %");
    }
    out.push('}');
}

fn write_quoted(value: &str, in_cell: bool, out: &mut String) {
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' | '"' => {
                out.push('\\');
                out.push(c);
            }
            '|' | '`' if in_cell => {
                out.push('\\');
                out.push(c);
            }
            '\n' | '\r' => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
}
