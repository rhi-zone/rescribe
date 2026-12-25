//! Tokenizer. Resumable: when the buffer ends inside a token, it remembers
//! where it stopped, so every byte is examined once.

use std::borrow::Cow;
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenKind {
    /// One of `{}()[]:,`.
    Punct(u8),
    /// A name, number or boolean.
    Word,
    /// A quoted string.
    Str { escaped: bool, closed: bool },
    /// Characters no other token starts with.
    Other,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Token {
    pub kind: TokenKind,
    pub start: usize,
    pub end: usize,
}

impl Token {
    /// The token's meaning: a string's content, or the text of a word.
    pub fn text(&self) -> Text {
        match self.kind {
            TokenKind::Str { escaped, closed } => {
                let range = self.start + 1..self.end - usize::from(closed);
                if escaped {
                    Text::Escaped(range)
                } else {
                    Text::Verbatim(range)
                }
            }
            _ => self.source(),
        }
    }

    pub fn source(&self) -> Text {
        Text::Verbatim(self.start..self.end)
    }
}

/// Text located in the buffer but not decoded yet.
#[derive(Debug, Clone)]
pub(crate) enum Text {
    Verbatim(Range<usize>),
    Escaped(Range<usize>),
    Static(&'static str),
}

impl Text {
    pub fn decode<'a>(&self, buf: &'a [u8]) -> Cow<'a, str> {
        match self {
            Text::Verbatim(range) => String::from_utf8_lossy(&buf[range.clone()]),
            Text::Escaped(range) => {
                Cow::Owned(unescape(&String::from_utf8_lossy(&buf[range.clone()])))
            }
            Text::Static(text) => Cow::Borrowed(text),
        }
    }
}

/// Decode the escapes Rust's `{:?}` produces, which the writer uses. Any other
/// backslash is kept.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('\\') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let (c, len) = escape(rest).unwrap_or(('\\', 1));
        out.push(c);
        rest = &rest[len..];
    }
    out.push_str(rest);
    out
}

/// The escape `text` starts with, and its length.
fn escape(text: &str) -> Option<(char, usize)> {
    let c = match text.as_bytes().get(1)? {
        b'n' => '\n',
        b'r' => '\r',
        b't' => '\t',
        b'0' => '\0',
        b'\\' => '\\',
        b'"' => '"',
        b'\'' => '\'',
        b'u' => {
            // At most six digits, so that an unclosed brace costs nothing.
            let digits = text.get(2..)?.strip_prefix('{')?;
            let len = digits.bytes().take(7).position(|b| b == b'}')?;
            let c = char::from_u32(u32::from_str_radix(&digits[..len], 16).ok()?)?;
            return Some((c, len + 4));
        }
        _ => return None,
    };
    Some((c, 2))
}

/// Characters of names. A name with any other character has to be quoted.
pub(crate) fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Punct,
    Quote,
    Word,
    Other,
}

/// The class and length of the character at `pos`; `None` if it is cut off.
fn classify(buf: &[u8], pos: usize, eof: bool) -> Option<(Class, usize)> {
    let of_char = |c: char| match c {
        '{' | '}' | '(' | ')' | '[' | ']' | ':' | ',' => Class::Punct,
        '"' => Class::Quote,
        '.' | '-' | '+' => Class::Word,
        c if is_name_char(c) => Class::Word,
        c if c.is_whitespace() => Class::Space,
        _ => Class::Other,
    };
    if buf[pos].is_ascii() {
        return Some((of_char(char::from(buf[pos])), 1));
    }
    let window = &buf[pos..buf.len().min(pos + 4)];
    let valid = match std::str::from_utf8(window) {
        Ok(text) => text,
        Err(e) if e.valid_up_to() == 0 => {
            return match e.error_len() {
                Some(len) => Some((Class::Other, len)),
                None if eof => Some((Class::Other, window.len())),
                None => None,
            };
        }
        Err(e) => std::str::from_utf8(&window[..e.valid_up_to()]).unwrap_or_default(),
    };
    valid.chars().next().map(|c| (of_char(c), c.len_utf8()))
}

#[derive(Clone, Copy)]
enum State {
    Between,
    Run(Class),
    Str {
        escaped: bool,
        after_backslash: bool,
    },
}

pub(crate) struct Lexer {
    state: State,
    /// Start of the unfinished token.
    start: usize,
    pos: usize,
}

impl Lexer {
    pub fn new() -> Self {
        Lexer {
            state: State::Between,
            start: 0,
            pos: 0,
        }
    }

    pub fn start(&self) -> usize {
        match self.state {
            State::Between => self.pos,
            _ => self.start,
        }
    }

    pub fn rebase(&mut self, consumed: usize) {
        self.start = self.start.saturating_sub(consumed);
        self.pos -= consumed;
    }

    /// Leave out the next `len` bytes.
    pub fn skip(&mut self, len: usize) {
        self.pos += len;
    }

    /// The next token, or `None` at the end of the buffer.
    pub fn next(&mut self, buf: &[u8], eof: bool) -> Option<Token> {
        while self.pos < buf.len() {
            match self.state {
                State::Between => {
                    let (class, len) = classify(buf, self.pos, eof)?;
                    self.start = self.pos;
                    self.pos += len;
                    match class {
                        Class::Space => {}
                        Class::Punct => {
                            return Some(self.token(TokenKind::Punct(buf[self.start])));
                        }
                        Class::Quote => {
                            self.state = State::Str {
                                escaped: false,
                                after_backslash: false,
                            };
                        }
                        Class::Word | Class::Other => self.state = State::Run(class),
                    }
                }
                State::Run(run) => {
                    let (class, len) = classify(buf, self.pos, eof)?;
                    if class != run {
                        return Some(self.run(run));
                    }
                    self.pos += len;
                }
                State::Str {
                    escaped,
                    after_backslash,
                } => {
                    let byte = buf[self.pos];
                    self.pos += 1;
                    if byte == b'"' && !after_backslash {
                        self.state = State::Between;
                        return Some(self.token(TokenKind::Str {
                            escaped,
                            closed: true,
                        }));
                    }
                    let backslash = byte == b'\\' && !after_backslash;
                    self.state = State::Str {
                        escaped: escaped || backslash,
                        after_backslash: backslash,
                    };
                }
            }
        }
        if !eof {
            return None;
        }
        match self.state {
            State::Between => None,
            State::Run(run) => Some(self.run(run)),
            State::Str { escaped, .. } => {
                self.state = State::Between;
                Some(self.token(TokenKind::Str {
                    escaped,
                    closed: false,
                }))
            }
        }
    }

    fn run(&mut self, class: Class) -> Token {
        self.state = State::Between;
        self.token(if class == Class::Word {
            TokenKind::Word
        } else {
            TokenKind::Other
        })
    }

    fn token(&self, kind: TokenKind) -> Token {
        Token {
            kind,
            start: self.start,
            end: self.pos,
        }
    }
}
