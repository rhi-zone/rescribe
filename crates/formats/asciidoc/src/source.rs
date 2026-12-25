//! Input decoding and the mapping of positions back to the original input.

use crate::ast::Span;
use std::borrow::Cow;

/// Maps positions in a rewritten text to positions in the text it came from.
///
/// Each entry says that from position `.0` of the rewritten text onward, text
/// corresponds byte for byte to the original from `.1` onward.
#[derive(Debug, Default, Clone)]
pub(crate) struct SpanMap(Vec<(usize, usize)>);

impl SpanMap {
    pub(crate) fn push(&mut self, rewritten: usize, original: usize) {
        self.0.push((rewritten, original));
    }

    pub(crate) fn is_identity(&self) -> bool {
        self.0.is_empty()
    }

    fn position(&self, at: usize) -> usize {
        match self.0.partition_point(|entry| entry.0 <= at) {
            0 => at,
            n => {
                let (rewritten, original) = self.0[n - 1];
                original + (at - rewritten)
            }
        }
    }

    pub(crate) fn span(&self, span: Span) -> Span {
        Span::new(self.position(span.start), self.position(span.end))
    }
}

/// Decode UTF-8, replacing invalid sequences by U+FFFD. `rewritten` and
/// `original` are the positions of `bytes` in the decoded text and the input.
pub(crate) fn decode<'a>(
    bytes: &'a [u8],
    mut rewritten: usize,
    mut original: usize,
    map: &mut SpanMap,
) -> Cow<'a, str> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        out.push_str(chunk.valid());
        rewritten += chunk.valid().len();
        original += chunk.valid().len();
        if !chunk.invalid().is_empty() {
            out.push(char::REPLACEMENT_CHARACTER);
            rewritten += char::REPLACEMENT_CHARACTER.len_utf8();
            original += chunk.invalid().len();
            map.push(rewritten, original);
        }
    }
    Cow::Owned(out)
}

/// Drop the backslash from every `\c` with `c` in `escapable`, or the first
/// of every doubled `"` if `doubled_quotes`. `base` is the position of `text`.
pub(crate) fn unescape(
    text: &str,
    base: usize,
    escapable: &[u8],
    doubled_quotes: bool,
) -> Option<(String, SpanMap)> {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut map = SpanMap::default();
    let (mut from, mut at) = (0, 0);
    while at + 1 < bytes.len() {
        let drop = if doubled_quotes {
            bytes[at] == b'"' && bytes[at + 1] == b'"'
        } else {
            bytes[at] == b'\\' && escapable.contains(&bytes[at + 1])
        };
        if drop {
            out.push_str(&text[from..at]);
            from = at + 1;
            map.push(out.len(), base + from);
            at += 2;
        } else {
            at += 1;
        }
    }
    if map.is_identity() {
        return None;
    }
    if map.0[0].0 != 0 {
        map.0.insert(0, (0, base));
    }
    out.push_str(&text[from..]);
    Some((out, map))
}

/// Replace CRLF line ends by LF.
pub(crate) fn normalize_newlines(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    }
}
