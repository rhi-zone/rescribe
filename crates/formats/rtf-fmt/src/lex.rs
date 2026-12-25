//! The tokenizer behind every reader in this crate.
//!
//! [`next_token`] is resumable: on a buffer that may still grow it returns
//! `None` when the bytes at hand could belong to a longer token, so callers can
//! wait for more input and retry from the same position.

/// Letters read as one control word. The specification allows 32; the slack is
/// for tolerance, the bound for keeping retries on split input cheap.
const MAX_WORD: usize = 64;
const MAX_DIGITS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Token<'a> {
    Open,
    Close,
    Word {
        name: &'a str,
        param: Option<i32>,
    },
    /// `\` followed by a character that is neither a letter nor `'`.
    Symbol(u8),
    /// `\'hh`
    Hex(u8),
    /// Bytes without special meaning, never empty.
    Text(&'a [u8]),
    /// The payload of `\binN`.
    Bin(&'a [u8]),
    /// Unescaped CR/LF bytes, which RTF ignores.
    Newline,
    /// Malformed escape: these bytes stand for themselves.
    Literal(&'static str),
}

/// Reads the token at `buf[pos..]` and returns it with the position after it.
///
/// `eof` says that no bytes will follow `buf`. With `eof` set, `None` means
/// `pos` is at the end.
pub(crate) fn next_token(buf: &[u8], pos: usize, eof: bool) -> Option<(Token<'_>, usize)> {
    match *buf.get(pos)? {
        b'{' => Some((Token::Open, pos + 1)),
        b'}' => Some((Token::Close, pos + 1)),
        b'\r' | b'\n' => {
            let len = run(&buf[pos..], |b| matches!(b, b'\r' | b'\n'));
            Some((Token::Newline, pos + len))
        }
        b'\\' => escape(buf, pos, eof),
        _ => {
            let len = run(&buf[pos..], |b| {
                !matches!(b, b'{' | b'}' | b'\\' | b'\r' | b'\n')
            });
            Some((Token::Text(&buf[pos..pos + len]), pos + len))
        }
    }
}

fn run(bytes: &[u8], pred: impl Fn(u8) -> bool) -> usize {
    bytes.iter().position(|b| !pred(*b)).unwrap_or(bytes.len())
}

fn escape(buf: &[u8], pos: usize, eof: bool) -> Option<(Token<'_>, usize)> {
    let Some(&first) = buf.get(pos + 1) else {
        return eof.then_some((Token::Literal("\\"), pos + 1));
    };
    if first == b'\'' {
        let digits = &buf[pos + 2..buf.len().min(pos + 4)];
        let mut value = 0;
        for &d in digits {
            match (d as char).to_digit(16) {
                Some(v) => value = value * 16 + v as u8,
                None => return Some((Token::Literal("\\'"), pos + 2)),
            }
        }
        return match digits.len() {
            2 => Some((Token::Hex(value), pos + 4)),
            _ => eof.then_some((Token::Literal("\\'"), pos + 2)),
        };
    }
    if !first.is_ascii_alphabetic() {
        return Some((Token::Symbol(first), pos + 2));
    }

    let name_start = pos + 1;
    let limit = buf.len().min(name_start + MAX_WORD);
    let name_end = name_start + run(&buf[name_start..limit], |b| b.is_ascii_alphabetic());
    let more = |at: usize| at >= buf.len() && !eof;
    if more(name_end) {
        return None;
    }
    let negative = buf.get(name_end) == Some(&b'-');
    let digits_start = name_end + usize::from(negative);
    if more(digits_start) {
        return None;
    }
    let limit = buf.len().min(digits_start + MAX_DIGITS);
    let digits_end = digits_start + run(&buf[digits_start..limit], |b| b.is_ascii_digit());
    if more(digits_end) {
        return None;
    }
    let (param, mut end) = if digits_end == digits_start {
        // A hyphen without digits is not part of the control word.
        (None, name_end)
    } else {
        let magnitude = buf[digits_start..digits_end].iter().fold(0i64, |n, d| {
            n.saturating_mul(10).saturating_add(i64::from(d - b'0'))
        });
        let value = if negative { -magnitude } else { magnitude };
        let clamped = value.clamp(i64::from(i32::MIN), i64::from(i32::MAX));
        (Some(clamped as i32), digits_end)
    };
    if buf.get(end) == Some(&b' ') {
        end += 1;
    }
    let name = std::str::from_utf8(&buf[name_start..name_end]).unwrap_or_default();
    if name == "bin" {
        let len = param.map_or(0, |n| usize::try_from(n).unwrap_or(0));
        let stop = end.saturating_add(len);
        if stop > buf.len() && !eof {
            return None;
        }
        let stop = stop.min(buf.len());
        return Some((Token::Bin(&buf[end..stop]), stop));
    }
    Some((Token::Word { name, param }, end))
}

/// Tokens of a complete slice, each with its source bytes.
pub(crate) fn tokens(buf: &[u8]) -> impl Iterator<Item = (Token<'_>, &[u8])> {
    let mut pos = 0;
    std::iter::from_fn(move || {
        let (token, end) = next_token(buf, pos, true)?;
        let raw = &buf[pos..end];
        pos = end;
        Some((token, raw))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(input: &[u8]) -> Vec<Token<'_>> {
        tokens(input).map(|(t, _)| t).collect()
    }

    #[test]
    fn words_params_and_delimiters() {
        let word = |name, param| Token::Word { name, param };
        assert_eq!(
            all(br"\b\li-720 x\fs24y\a-z"),
            [
                word("b", None),
                word("li", Some(-720)),
                Token::Text(b"x"),
                word("fs", Some(24)),
                Token::Text(b"y"),
                word("a", None),
                Token::Text(b"-z"),
            ]
        );
    }

    #[test]
    fn malformed_escapes_are_literal() {
        assert_eq!(all(br"\'e9"), [Token::Hex(0xE9)]);
        assert_eq!(all(br"\'zz"), [Token::Literal("\\'"), Token::Text(b"zz")]);
        assert_eq!(all(b"\\"), [Token::Literal("\\")]);
    }

    #[test]
    fn waits_for_ambiguous_ends() {
        for partial in [
            &b"\\"[..],
            b"\\pa",
            b"\\li-",
            b"\\li72",
            b"\\'e",
            b"\\bin3 ab",
        ] {
            assert_eq!(next_token(partial, 0, false), None, "{partial:?}");
        }
        assert_eq!(all(b"\\bin3 {}}x"), [Token::Bin(b"{}}"), Token::Text(b"x")]);
    }
}
