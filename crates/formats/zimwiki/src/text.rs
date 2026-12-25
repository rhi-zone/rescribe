//! Decoded pieces of input that remember where they came from.

use std::borrow::Cow;
use std::ops::Range;

use crate::ast::Span;

/// A piece of decoded text. Borrowed when it is a verbatim slice of the input.
#[derive(Debug, Clone)]
pub(crate) struct Run<'a> {
    text: Cow<'a, str>,
    /// Input offset of the first byte.
    base: usize,
    /// `(text offset, input offset)` wherever the distance between the two
    /// changes, in order. Empty for a verbatim slice.
    map: Vec<(usize, usize)>,
}

impl<'a> Run<'a> {
    /// Decodes `bytes`, found at input offset `base`. Each invalid UTF-8
    /// sequence becomes U+FFFD.
    pub fn decode(bytes: &'a [u8], base: usize) -> Self {
        if let Ok(text) = std::str::from_utf8(bytes) {
            return Run {
                text: Cow::Borrowed(text),
                base,
                map: Vec::new(),
            };
        }
        let mut text = String::with_capacity(bytes.len());
        let mut map = Vec::new();
        let mut offset = base;
        for chunk in bytes.utf8_chunks() {
            text.push_str(chunk.valid());
            offset += chunk.valid().len();
            if !chunk.invalid().is_empty() {
                map.push((text.len(), offset));
                text.push(char::REPLACEMENT_CHARACTER);
                offset += chunk.invalid().len();
                map.push((text.len(), offset));
            }
        }
        Run {
            text: Cow::Owned(text),
            base,
            map,
        }
    }

    /// Resolves backslash escapes: `\n`, `\t`, and `\` before any other
    /// character for that character.
    pub fn unescape(self) -> Self {
        if !self.text.contains('\\') {
            return self;
        }
        let mut text = String::with_capacity(self.text.len());
        let mut map = Vec::new();
        let mut chars = self.text.char_indices();
        while let Some((at, c)) = chars.next() {
            if !self.map.is_empty() || c == '\\' {
                map.push((text.len(), self.offset(at)));
            }
            let mut escaped = None;
            if c == '\\' {
                escaped = chars.next();
            }
            match escaped {
                None => text.push(c),
                Some((next_at, next)) => {
                    text.push(match next {
                        'n' => '\n',
                        't' => '\t',
                        other => other,
                    });
                    map.push((text.len(), self.offset(next_at + next.len_utf8())));
                }
            }
        }
        map.push((text.len(), self.offset(self.text.len())));
        Run {
            text: Cow::Owned(text),
            base: self.base,
            map,
        }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    fn offset(&self, at: usize) -> usize {
        match self.map.partition_point(|&(text, _)| text <= at) {
            0 => self.base + at,
            n => {
                let (text, input) = self.map[n - 1];
                input + (at - text)
            }
        }
    }

    pub fn span(&self, range: &Range<usize>) -> Span {
        Span::new(self.offset(range.start), self.offset(range.end))
    }

    pub fn slice(&self, range: Range<usize>) -> Cow<'a, str> {
        match &self.text {
            Cow::Borrowed(text) => Cow::Borrowed(&text[range]),
            Cow::Owned(text) => Cow::Owned(text[range].to_string()),
        }
    }

    pub fn into_text(self) -> Cow<'a, str> {
        self.text
    }

    /// The ranges between newlines, which only an unescaped table cell has.
    pub fn lines(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        let mut start = Some(0);
        std::iter::from_fn(move || {
            let from = start?;
            let end = self.text[from..].find('\n').map(|n| from + n);
            start = end.map(|end| end + 1);
            Some(from..end.unwrap_or(self.text.len()))
        })
    }
}
