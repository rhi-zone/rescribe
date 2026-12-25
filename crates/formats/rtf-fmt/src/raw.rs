//! Keeping source verbatim, as ASCII.

use crate::lex::Token;
use crate::props::push_control;
use std::fmt::Write as _;

/// RTF source under construction.
#[derive(Debug, Default)]
pub(crate) struct RawBuf {
    pub(crate) rtf: String,
    /// The last thing written is a control word without its delimiter.
    in_word: bool,
}

impl RawBuf {
    /// Adds a token as it stands in the source, except that bytes above 0x7F
    /// become `\'hh` and binary data becomes hexadecimal, the notation `\pict`
    /// and `\objdata` accept in its place.
    pub(crate) fn push(&mut self, token: Token<'_>, source: &[u8]) {
        let was_in_word = std::mem::take(&mut self.in_word);
        match token {
            Token::Open => self.rtf.push('{'),
            Token::Close => self.rtf.push('}'),
            Token::Word { name, param } => {
                if source.is_ascii() {
                    self.rtf.extend(source.iter().map(|b| *b as char));
                } else {
                    push_control(&mut self.rtf, name, param);
                }
                self.in_word = source.last() != Some(&b' ');
            }
            Token::Newline => {
                // It ended the control word before it.
                if was_in_word {
                    self.rtf.push(' ');
                }
            }
            Token::Hex(b) => self.push_hex_char(b),
            Token::Symbol(b'\r' | b'\n') => self.rtf.push_str("\\par "),
            Token::Symbol(b) if b.is_ascii() => {
                self.rtf.push('\\');
                self.rtf.push(b as char);
            }
            Token::Symbol(b) => self.push_hex_char(b),
            Token::Literal(s) => {
                self.rtf.push('\\');
                self.rtf.push_str(s);
            }
            Token::Text(text) => {
                let joins = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'-');
                if was_in_word && text.first().is_some_and(joins) {
                    self.rtf.push(' ');
                }
                for &b in text {
                    if b.is_ascii() {
                        self.rtf.push(b as char);
                    } else {
                        self.push_hex_char(b);
                    }
                }
            }
            Token::Bin(data) => {
                if was_in_word {
                    self.rtf.push(' ');
                }
                for b in data {
                    let _ = write!(self.rtf, "{b:02x}");
                }
            }
        }
    }

    pub(crate) fn push_word(&mut self, name: &str, param: Option<i32>) {
        push_control(&mut self.rtf, name, param);
        self.in_word = true;
    }

    /// Adds a complete group.
    pub(crate) fn push_group(&mut self, group: &str) {
        self.rtf.push_str(group);
        self.in_word = false;
    }

    fn push_hex_char(&mut self, b: u8) {
        let _ = write!(self.rtf, "\\'{b:02x}");
    }
}

/// `rtf` in the form raw source has in the tree: ASCII, with balanced groups.
#[cfg_attr(not(feature = "rescribe"), allow(dead_code))]
pub(crate) fn verbatim(rtf: &str) -> String {
    let mut out = RawBuf::default();
    let mut depth = 0usize;
    for (token, source) in crate::lex::tokens(rtf.as_bytes()) {
        match token {
            Token::Open => depth += 1,
            Token::Close if depth == 0 => continue,
            Token::Close => depth -= 1,
            _ => {}
        }
        out.push(token, source);
    }
    for _ in 0..depth {
        out.push(Token::Close, b"}");
    }
    out.rtf
}
