//! RTF as a sequence of tokens, for tools that work on the notation itself.

use crate::codepage::windows1252_to_char;
use crate::lex::{Token, tokens};
use rescribe_format_api::Span;

/// A token of an RTF file.
#[derive(Debug, Clone, PartialEq)]
pub enum TokenEvent {
    /// `{`
    GroupStart { span: Span },
    /// `}`
    GroupEnd { span: Span },
    /// `\word`, `\wordN` or `\word-N`
    ControlWord {
        name: String,
        param: Option<i32>,
        /// The space that may end a control word followed. It is part of the
        /// token and not text.
        had_delimiter_space: bool,
        span: Span,
    },
    /// `\X`, where X is not a letter
    ControlSymbol {
        ch: char,
        /// The byte `\'hh` stands for, when `ch` is `'`.
        hex_byte: Option<u8>,
        span: Span,
    },
    /// Text without escapes, 8-bit characters read as Windows-1252.
    Text { text: String, span: Span },
    /// CR and LF characters. They are not text, but one can end a control word.
    LineEnd { text: String, span: Span },
    /// The data of `\binN`
    Binary { data: Vec<u8>, span: Span },
}

/// The event for a token whose text, `source`, is at `start`.
pub(crate) fn token_event(token: Token<'_>, source: &[u8], start: usize) -> TokenEvent {
    let span = Span::new(start, start + source.len());
    match token {
        Token::Open => TokenEvent::GroupStart { span },
        Token::Close => TokenEvent::GroupEnd { span },
        Token::Word { name, param } => TokenEvent::ControlWord {
            name: name.to_string(),
            param,
            had_delimiter_space: source.last() == Some(&b' '),
            span,
        },
        Token::Symbol(b) => TokenEvent::ControlSymbol {
            ch: windows1252_to_char(b),
            hex_byte: None,
            span,
        },
        Token::Hex(b) => TokenEvent::ControlSymbol {
            ch: '\'',
            hex_byte: Some(b),
            span,
        },
        Token::Text(text) => TokenEvent::Text {
            text: text.iter().map(|b| windows1252_to_char(*b)).collect(),
            span,
        },
        Token::Bin(data) => TokenEvent::Binary {
            data: data.to_vec(),
            span,
        },
        Token::Literal(text) => TokenEvent::Text {
            text: text.to_string(),
            span,
        },
        Token::Newline => TokenEvent::LineEnd {
            text: String::from_utf8_lossy(source).into_owned(),
            span,
        },
    }
}

/// Iterate over the tokens of `input`.
pub fn token_events(input: &[u8]) -> impl Iterator<Item = TokenEvent> + '_ {
    let mut pos = 0;
    tokens(input).map(move |(token, source)| {
        let start = pos;
        pos += source.len();
        token_event(token, source, start)
    })
}

/// [`token_events`] for a string.
pub fn token_events_str(input: &str) -> impl Iterator<Item = TokenEvent> + '_ {
    token_events(input.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_with_spans() {
        let events: Vec<_> = token_events(b"{\\b1 \xe9\n\\'41}").collect();
        let span = Span::new;
        assert_eq!(
            events,
            [
                TokenEvent::GroupStart { span: span(0, 1) },
                TokenEvent::ControlWord {
                    name: "b".into(),
                    param: Some(1),
                    had_delimiter_space: true,
                    span: span(1, 5),
                },
                TokenEvent::Text {
                    text: "é".into(),
                    span: span(5, 6),
                },
                TokenEvent::LineEnd {
                    text: "\n".into(),
                    span: span(6, 7),
                },
                TokenEvent::ControlSymbol {
                    ch: '\'',
                    hex_byte: Some(0x41),
                    span: span(7, 11),
                },
                TokenEvent::GroupEnd { span: span(11, 12) },
            ]
        );
    }
}
