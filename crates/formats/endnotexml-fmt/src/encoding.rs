//! Character encodings of XML documents.
//!
//! UTF-16 is converted to UTF-8 before it is tokenized. The other encodings
//! represent XML's delimiters as ASCII does, so those are decoded piece by
//! piece afterwards.

use std::io::{self, Write};

use encoding_rs::{EncoderResult, Encoding as Table};
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Encoding {
    #[default]
    Utf8,
    Utf16 {
        big_endian: bool,
    },
    Other {
        table: &'static Table,
        repertoire: Repertoire,
    },
}

/// Which of a table's bytes the label in the XML declaration covers. The WHATWG
/// Encoding Standard reads some labels with the table of a larger encoding.
/// Other XML parsers don't, so the additions can be read but not written.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Repertoire {
    Whole,
    /// ISO standards and GB 2312, which leave out 0x80..=0x9F.
    NoC1,
    Ascii,
}

impl Repertoire {
    fn has(self, byte: u8) -> bool {
        match self {
            Repertoire::Whole => true,
            Repertoire::NoC1 => !(0x80..=0x9F).contains(&byte),
            Repertoire::Ascii => byte.is_ascii(),
        }
    }
}

impl Encoding {
    pub(crate) fn from_label(label: &str) -> Option<Encoding> {
        let label = label.trim().to_ascii_lowercase();
        let table = match label.as_str() {
            "latin-1" => encoding_rs::WINDOWS_1252,
            _ => Table::for_label(label.as_bytes())?,
        };
        if table == encoding_rs::UTF_8 {
            return Some(Encoding::Utf8);
        }
        if table == encoding_rs::UTF_16LE || table == encoding_rs::UTF_16BE {
            return Some(Encoding::Utf16 {
                big_endian: table == encoding_rs::UTF_16BE,
            });
        }
        if !table.is_ascii_compatible() {
            return None;
        }
        let starts = |prefixes: &[&str]| prefixes.iter().any(|p| label.starts_with(p));
        let repertoire = if starts(&["ascii", "us-ascii", "ansi_x3.4"]) {
            Repertoire::Ascii
        } else if starts(&["iso", "latin", "l1", "l5", "tis", "gb2312", "gb_2312"]) {
            Repertoire::NoC1
        } else {
            Repertoire::Whole
        };
        Some(Encoding::Other { table, repertoire })
    }

    /// Decode a piece of the input, and say whether all of it was valid.
    pub(crate) fn decode(self, raw: &[u8]) -> (Cow<'_, str>, bool) {
        match self {
            Encoding::Utf8 | Encoding::Utf16 { .. } => match std::str::from_utf8(raw) {
                Ok(s) => (Cow::Borrowed(s), true),
                Err(_) => (String::from_utf8_lossy(raw), false),
            },
            Encoding::Other { table, repertoire } => {
                let (s, malformed) = table.decode_without_bom_handling(raw);
                (s, !malformed && raw.iter().all(|&b| repertoire.has(b)))
            }
        }
    }

    /// Whether character data can hold `c` as it is. It needs a character
    /// reference otherwise.
    pub(crate) fn can_encode(self, c: char) -> bool {
        match self {
            Encoding::Utf8 | Encoding::Utf16 { .. } => true,
            Encoding::Other { table, repertoire } => {
                c.is_ascii()
                    || !('\u{80}'..='\u{9F}').contains(&c)
                        && encode(table, c).is_some_and(|(bytes, len)| {
                            bytes[..len].iter().all(|&b| repertoire.has(b))
                        })
            }
        }
    }

    /// Whether [`Encoding::write`] can write `c`. Where there are no character
    /// references, that has to do.
    pub(crate) fn has(self, c: char) -> bool {
        match self {
            Encoding::Utf8 | Encoding::Utf16 { .. } => true,
            Encoding::Other { table, .. } => c.is_ascii() || encode(table, c).is_some(),
        }
    }

    /// Write `s`, with `?` for what the encoding lacks.
    pub(crate) fn write(self, sink: &mut impl Write, s: &str) -> io::Result<()> {
        match self {
            Encoding::Utf8 => sink.write_all(s.as_bytes()),
            Encoding::Utf16 { big_endian } => {
                let bytes: Vec<u8> = s
                    .encode_utf16()
                    .flat_map(|unit| match big_endian {
                        true => unit.to_be_bytes(),
                        false => unit.to_le_bytes(),
                    })
                    .collect();
                sink.write_all(&bytes)
            }
            Encoding::Other { .. } if s.is_ascii() => sink.write_all(s.as_bytes()),
            Encoding::Other { table, .. } => {
                let mut out = Vec::with_capacity(s.len());
                for c in s.chars() {
                    match encode(table, c) {
                        Some((bytes, len)) => out.extend_from_slice(&bytes[..len]),
                        None => out.push(b'?'),
                    }
                }
                sink.write_all(&out)
            }
        }
    }
}

fn encode(table: &'static Table, c: char) -> Option<([u8; 8], usize)> {
    let mut utf8 = [0; 4];
    let mut bytes = [0; 8];
    let (result, _, len) = table.new_encoder().encode_from_utf8_without_replacement(
        c.encode_utf8(&mut utf8),
        &mut bytes,
        true,
    );
    (result == EncoderResult::InputEmpty).then_some((bytes, len))
}

// ── UTF-16 input ────────────────────────────────────────────────────────────

// Bytes that UTF-8 never contains stand for what UTF-16 can't mean, so that it
// is reported like other malformed input.
/// A surrogate without its other half.
const LONE_SURROGATE: u8 = 0xFF;
/// The first half of a code unit at the end of the input.
const HALF_UNIT: u8 = 0xFE;

/// How many bytes of UTF-16 input were converted to this.
pub(crate) fn utf16_len(converted: &[u8]) -> usize {
    converted
        .iter()
        .map(|b| match b {
            0x80..=0xBF => 0,
            0xF0..=0xF4 => 4,
            &HALF_UNIT => 1,
            _ => 2,
        })
        .sum()
}

/// Converts UTF-16 to UTF-8 as it arrives.
#[derive(Debug)]
pub(crate) struct Utf16 {
    big_endian: bool,
    half_unit: Option<u8>,
    high_surrogate: Option<u16>,
}

impl Utf16 {
    /// `None` if a document that starts with these two bytes isn't UTF-16. It
    /// starts with a byte order mark or a `<` (XML 1.0 appendix F).
    pub(crate) fn detect(input: &[u8]) -> Option<Utf16> {
        let big_endian = match input {
            [0xFE, 0xFF, ..] | [0, b'<', ..] => true,
            [0xFF, 0xFE, ..] | [b'<', 0, ..] => false,
            _ => return None,
        };
        Some(Utf16 {
            big_endian,
            half_unit: None,
            high_surrogate: None,
        })
    }

    pub(crate) fn push(&mut self, input: &[u8], out: &mut Vec<u8>) {
        for &b in input {
            match self.half_unit.take() {
                None => self.half_unit = Some(b),
                Some(a) if self.big_endian => self.unit(u16::from_be_bytes([a, b]), out),
                Some(a) => self.unit(u16::from_le_bytes([a, b]), out),
            }
        }
    }

    pub(crate) fn finish(&mut self, out: &mut Vec<u8>) {
        out.extend(self.high_surrogate.take().map(|_| LONE_SURROGATE));
        out.extend(self.half_unit.take().map(|_| HALF_UNIT));
    }

    fn unit(&mut self, unit: u16, out: &mut Vec<u8>) {
        if let Some(high) = self.high_surrogate.take() {
            if let Some(Ok(c)) = char::decode_utf16([high, unit]).next() {
                out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                return;
            }
            out.push(LONE_SURROGATE);
        }
        match char::from_u32(unit.into()) {
            Some(c) => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            None if unit < 0xDC00 => self.high_surrogate = Some(unit),
            None => out.push(LONE_SURROGATE),
        }
    }
}

// ── Chunked input ───────────────────────────────────────────────────────────

/// Input that arrives in chunks. Keeps what the reader couldn't use yet.
#[derive(Debug, Default)]
pub(crate) struct Chunks {
    kind: Kind,
    pub(crate) pending: Vec<u8>,
}

#[derive(Debug, Default)]
enum Kind {
    /// Fewer than two bytes have arrived.
    #[default]
    Unknown,
    Utf16(Utf16),
    Bytes,
}

/// A stretch of the input for the tokenizer.
#[derive(Clone, Copy)]
pub(crate) struct Window<'a> {
    pub(crate) bytes: &'a [u8],
    /// The input ends here.
    pub(crate) eof: bool,
    /// Converted from UTF-16.
    pub(crate) utf16: bool,
}

impl<'a> Window<'a> {
    /// All of an input that isn't UTF-16.
    pub(crate) fn whole(bytes: &'a [u8]) -> Self {
        Window {
            bytes,
            eof: true,
            utf16: false,
        }
    }
}

impl Chunks {
    /// `read` gets everything that is available, and returns how much of it it
    /// is done with.
    pub(crate) fn feed(&mut self, chunk: &[u8], read: impl FnOnce(Window<'_>) -> usize) {
        if let Kind::Unknown = self.kind {
            if self.pending.len() + chunk.len() < 2 {
                self.pending.extend_from_slice(chunk);
                return;
            }
            let start = self.pending.iter().chain(chunk).take(2);
            self.start(&start.copied().collect::<Vec<u8>>());
        }
        let window = |bytes, utf16| Window {
            bytes,
            eof: false,
            utf16,
        };
        match &mut self.kind {
            Kind::Utf16(utf16) => {
                utf16.push(chunk, &mut self.pending);
                let consumed = read(window(&self.pending, true));
                self.pending.drain(..consumed);
            }
            _ if self.pending.is_empty() => {
                let consumed = read(window(chunk, false));
                self.pending.extend_from_slice(&chunk[consumed..]);
            }
            _ => {
                self.pending.extend_from_slice(chunk);
                let consumed = read(window(&self.pending, false));
                self.pending.drain(..consumed);
            }
        }
    }

    pub(crate) fn finish(mut self, read: impl FnOnce(Window<'_>)) {
        if let Kind::Utf16(utf16) = &mut self.kind {
            utf16.finish(&mut self.pending);
        }
        read(Window {
            bytes: &self.pending,
            eof: true,
            utf16: matches!(self.kind, Kind::Utf16(_)),
        });
    }

    fn start(&mut self, first_bytes: &[u8]) {
        self.kind = match Utf16::detect(first_bytes) {
            Some(mut utf16) => {
                let input = std::mem::take(&mut self.pending);
                utf16.push(&input, &mut self.pending);
                Kind::Utf16(utf16)
            }
            None => Kind::Bytes,
        };
    }
}

/// Give `read` an input that is all in memory.
pub(crate) fn read_all(input: &[u8], read: impl FnOnce(Window<'_>)) {
    let Some(mut utf16) = Utf16::detect(input) else {
        return read(Window::whole(input));
    };
    let mut converted = Vec::new();
    utf16.push(input, &mut converted);
    utf16.finish(&mut converted);
    read(Window {
        utf16: true,
        ..Window::whole(&converted)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_limit_what_can_be_written() {
        let can = |label, c| Encoding::from_label(label).unwrap().can_encode(c);
        assert!(can("windows-1252", '\u{2019}'));
        assert!(!can("ISO-8859-1", '\u{2019}'));
        assert!(can("ISO-8859-1", '\u{E9}'));
        assert!(!can("US-ASCII", '\u{E9}'));
        assert!(can("ISO-8859-15", '\u{20AC}'));
        assert!(can("Shift_JIS", '\u{65E5}'));
        assert!(Encoding::from_label("no-such-encoding").is_none());
    }

    #[test]
    fn utf16_keeps_track_of_its_length() {
        let mut input = Vec::new();
        for unit in [
            0xFEFF, 0x61, 0xE9, 0x20AC, 0xD83D, 0xDE00, 0xD800, 0x62, 0xDC00,
        ] {
            input.extend_from_slice(&u16::to_be_bytes(unit));
        }
        input.push(0);
        let mut out = Vec::new();
        let mut utf16 = Utf16::detect(&input).unwrap();
        utf16.push(&input, &mut out);
        utf16.finish(&mut out);
        assert_eq!(utf16_len(&out), input.len());
        assert_eq!(
            String::from_utf8_lossy(&out),
            "\u{FEFF}a\u{E9}\u{20AC}\u{1F600}\u{FFFD}b\u{FFFD}\u{FFFD}"
        );
    }
}
