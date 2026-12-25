//! From bytes to text: encodings, line ends, and the characters XML allows.

use std::borrow::Cow;

#[derive(Clone, Copy)]
pub(crate) enum Encoding {
    Utf8,
    /// ISO-8859-1, read as windows-1252: they differ only in control characters, which documents
    /// labeled ISO-8859-1 use to mean the windows-1252 characters.
    Windows1252,
}

impl Encoding {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "utf-8" | "utf8" | "us-ascii" | "ascii" => Some(Encoding::Utf8),
            "iso-8859-1" | "latin1" | "windows-1252" | "cp1252" => Some(Encoding::Windows1252),
            _ => None,
        }
    }

    /// The flag is false if some bytes were invalid and became U+FFFD.
    pub(crate) fn decode(self, bytes: &[u8]) -> (Cow<'_, str>, bool) {
        match (std::str::from_utf8(bytes), self) {
            (Ok(text), Encoding::Utf8) => (Cow::Borrowed(text), true),
            (Ok(text), Encoding::Windows1252) if text.is_ascii() => (Cow::Borrowed(text), true),
            (Err(_), Encoding::Utf8) => (String::from_utf8_lossy(bytes), false),
            (_, Encoding::Windows1252) => (
                bytes
                    .iter()
                    .map(|&b| match b {
                        0x80..=0x9F => WINDOWS_1252[usize::from(b) - 0x80],
                        _ => char::from(b),
                    })
                    .collect::<String>()
                    .into(),
                true,
            ),
        }
    }
}

/// Characters for the bytes 0x80..=0x9F.
#[rustfmt::skip]
static WINDOWS_1252: [char; 32] = [
    '\u{20ac}','\u{0081}','\u{201a}','\u{0192}','\u{201e}','\u{2026}','\u{2020}','\u{2021}',
    '\u{02c6}','\u{2030}','\u{0160}','\u{2039}','\u{0152}','\u{008d}','\u{017d}','\u{008f}',
    '\u{0090}','\u{2018}','\u{2019}','\u{201c}','\u{201d}','\u{2022}','\u{2013}','\u{2014}',
    '\u{02dc}','\u{2122}','\u{0161}','\u{203a}','\u{0153}','\u{009d}','\u{017e}','\u{0178}',
];

/// Make all line ends `\n`, as XML requires of a parser (section 2.11).
pub(crate) fn normalize_line_ends(text: Cow<'_, str>) -> Cow<'_, str> {
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        text
    }
}

/// UTF-16 on its way to UTF-8.
pub(crate) struct Utf16 {
    big_endian: bool,
    /// Bytes of a character that isn't complete yet.
    rest: Vec<u8>,
}

impl Utf16 {
    /// Recognize UTF-16 by the first two bytes of a document: a byte order mark, or the `<` that
    /// a document without one starts with (appendix F). Also gives the length of the mark.
    pub(crate) fn detect(start: &[u8]) -> Option<(Self, usize)> {
        let (big_endian, mark) = match start {
            [0xFF, 0xFE, ..] => (false, 2),
            [0xFE, 0xFF, ..] => (true, 2),
            [b'<', 0, ..] => (false, 0),
            [0, b'<', ..] => (true, 0),
            _ => return None,
        };
        let rest = Vec::new();
        Some((Utf16 { big_endian, rest }, mark))
    }

    /// Append what `bytes` mean to `out`, and account for it in `map`. False if something was
    /// invalid and became U+FFFD.
    pub(crate) fn decode(
        &mut self,
        bytes: &[u8],
        eof: bool,
        out: &mut Vec<u8>,
        map: &mut SourceMap,
    ) -> bool {
        self.rest.extend_from_slice(bytes);
        let unit = |at: usize| {
            let pair = [*self.rest.get(at)?, *self.rest.get(at + 1)?];
            Some(if self.big_endian {
                u16::from_be_bytes(pair)
            } else {
                u16::from_le_bytes(pair)
            })
        };
        let mut valid = true;
        let mut at = 0;
        let mut push = |c: Option<char>, len: usize| {
            valid &= c.is_some();
            let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
            out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            map.push(c.len_utf8(), len);
        };
        while let Some(first) = unit(at) {
            if !(0xD800..0xDC00).contains(&first) {
                push(char::from_u32(first.into()), 2);
                at += 2;
                continue;
            }
            let second = unit(at + 2);
            if second.is_none() && !eof {
                break;
            }
            let pair = second.and_then(|second| char::decode_utf16([first, second]).next()?.ok());
            let len = if pair.is_some() { 4 } else { 2 };
            push(pair, len);
            at += len;
        }
        if eof && at < self.rest.len() {
            push(None, self.rest.len() - at);
            at = self.rest.len();
        }
        self.rest.drain(..at);
        valid
    }
}

/// Characters of the same length, one after another.
struct Run {
    text: usize,
    source: usize,
    text_unit: usize,
    source_unit: usize,
}

/// Tells where a position in converted text is in the input. Without conversion they are the same.
#[derive(Default)]
pub(crate) struct SourceMap {
    runs: Vec<Run>,
    text_end: usize,
    source_end: usize,
}

impl SourceMap {
    /// For text that begins `source` bytes into the input.
    pub(crate) fn starting_at(source: usize) -> Self {
        SourceMap {
            source_end: source,
            ..SourceMap::default()
        }
    }

    /// The length of the text so far.
    pub(crate) fn end(&self) -> usize {
        self.text_end
    }

    fn push(&mut self, text_unit: usize, source_unit: usize) {
        let same = |run: &Run| (run.text_unit, run.source_unit) == (text_unit, source_unit);
        if !self.runs.last().is_some_and(same) {
            self.runs.push(Run {
                text: self.text_end,
                source: self.source_end,
                text_unit,
                source_unit,
            });
        }
        self.text_end += text_unit;
        self.source_end += source_unit;
    }

    pub(crate) fn source(&self, text: usize) -> usize {
        let after = self.runs.partition_point(|run| run.text <= text);
        match after.checked_sub(1).and_then(|i| self.runs.get(i)) {
            Some(run) => run.source + (text - run.text) / run.text_unit * run.source_unit,
            None => text,
        }
    }

    /// Forget what is only needed for positions before `text`.
    #[cfg(feature = "reader-batch")]
    pub(crate) fn forget(&mut self, text: usize) {
        let after = self.runs.partition_point(|run| run.text <= text);
        self.runs.drain(..after.saturating_sub(1));
    }
}
