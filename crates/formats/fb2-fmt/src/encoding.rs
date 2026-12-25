//! Character encodings.
//!
//! Encodings that extend ASCII are lexed on the raw bytes, and only text and names are decoded.
//! UTF-16 is converted to UTF-8 first, and [`Utf16`] knows where each converted character came
//! from. Either way, spans are offsets into the original input.

use std::borrow::Cow;
use std::collections::VecDeque;

use encoding_rs::{BIG5, EUC_KR, Encoding, GB18030, GBK, SHIFT_JIS, UTF_8};
use rescribe_format_api::Span;

use crate::xml::REPLACEMENT;

/// The encoding with this name, if it is supported and extends ASCII.
pub(crate) fn from_name(name: &str) -> Option<&'static Encoding> {
    Encoding::for_label(name.as_bytes()).filter(|e| e.is_ascii_compatible())
}

/// Decode `bytes`; the flag is false if some of them were invalid and became U+FFFD.
pub(crate) fn decode<'a>(encoding: &'static Encoding, bytes: &'a [u8]) -> (Cow<'a, str>, bool) {
    if encoding == UTF_8
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        return (Cow::Borrowed(text), true);
    }
    let (text, malformed) = encoding.decode_without_bom_handling(bytes);
    (text, !malformed)
}

/// Whether the second byte of a character can be an ASCII letter or bracket. None of these
/// encodings uses the bytes of other markup there.
pub(crate) fn has_ascii_trails(encoding: &'static Encoding) -> bool {
    [SHIFT_JIS, GBK, GB18030, BIG5, EUC_KR].contains(&encoding)
}

/// Tells the second bytes of characters from ASCII, in an encoding with ASCII trails.
#[derive(Clone, Copy, Default)]
pub(crate) struct Trails {
    after_lead: bool,
    /// Index of the last trail byte found.
    last: Option<usize>,
}

impl Trails {
    /// Account for the byte at `index`, the one after that of the last call.
    pub(crate) fn step(&mut self, encoding: &'static Encoding, index: usize, b: u8) {
        if self.after_lead && b >= 0x40 {
            self.last = Some(index);
            self.after_lead = false;
            return;
        }
        let is_halfwidth = encoding == SHIFT_JIS && matches!(b, 0xA0..=0xDF);
        self.after_lead = b > 0x80 && !is_halfwidth;
    }

    pub(crate) fn is_last(&self, index: usize) -> bool {
        self.last == Some(index)
    }
}

/// Converts UTF-16 input, which may arrive in pieces, to UTF-8.
pub(crate) struct Utf16 {
    big_endian: bool,
    /// First byte of a code unit whose second one hasn't arrived.
    byte: Option<u8>,
    /// First half of a surrogate pair.
    high: Option<u16>,
    /// Length of the byte order mark.
    start: usize,
    /// How much input has been converted, and to how much text.
    read: usize,
    written: usize,
    /// Where the text came from, in blocks of [`BLOCK`] bytes of it.
    blocks: VecDeque<Block>,
    /// How many blocks before those were forgotten.
    forgotten: usize,
    /// The first invalid piece of input, and how many there are.
    invalid: Option<(Span, usize)>,
}

const BLOCK: usize = 64;

struct Block {
    /// Offset in the input of the first character that starts in this block.
    origin: usize,
    /// One bit for each byte that starts a character.
    starts: u64,
    /// One bit for each of those that takes four bytes of input rather than two.
    wide: u64,
}

impl Utf16 {
    /// Recognizes UTF-16 by its byte order mark or first `<`, since a zero byte can't occur in the
    /// other encodings. Returns the input after the mark as well.
    pub(crate) fn detect(input: &[u8]) -> Option<(Self, &[u8])> {
        let (big_endian, start) = match input {
            [0xFF, 0xFE, ..] => (false, 2),
            [0xFE, 0xFF, ..] => (true, 2),
            [b'<', 0, ..] => (false, 0),
            [0, b'<', ..] => (true, 0),
            _ => return None,
        };
        let decoder = Utf16 {
            big_endian,
            byte: None,
            high: None,
            start,
            read: start,
            written: 0,
            blocks: VecDeque::new(),
            forgotten: 0,
            invalid: None,
        };
        Some((decoder, &input[start..]))
    }

    /// Append `chunk` to `out`, or what can be converted of it; the rest follows with the next one.
    pub(crate) fn push(&mut self, chunk: &[u8], last: bool, out: &mut Vec<u8>) {
        for &b in chunk {
            match self.byte.take() {
                None => self.byte = Some(b),
                Some(first) if self.big_endian => self.unit(u16::from_be_bytes([first, b]), out),
                Some(first) => self.unit(u16::from_le_bytes([first, b]), out),
            }
        }
        if last {
            if self.high.take().is_some() {
                self.invalid(2, out);
            }
            if self.byte.take().is_some() {
                self.invalid(1, out);
            }
        }
    }

    fn unit(&mut self, unit: u16, out: &mut Vec<u8>) {
        if let Some(high) = self.high.take() {
            if let Some(Ok(c)) = char::decode_utf16([high, unit]).next() {
                self.char(c, 4, out);
                return;
            }
            self.invalid(2, out);
        }
        match char::from_u32(unit.into()) {
            Some(c) => self.char(c, 2, out),
            None if unit < 0xDC00 => self.high = Some(unit),
            None => self.invalid(2, out),
        }
    }

    fn invalid(&mut self, len: usize, out: &mut Vec<u8>) {
        let here = Span::new(self.read, self.read + len);
        self.invalid.get_or_insert((here, 0)).1 += 1;
        self.char(REPLACEMENT, len, out);
    }

    /// Append `c`, which took `len` bytes of input.
    fn char(&mut self, c: char, len: usize, out: &mut Vec<u8>) {
        if self.written / BLOCK == self.forgotten + self.blocks.len() {
            self.blocks.push_back(Block {
                origin: self.read,
                starts: 0,
                wide: 0,
            });
        }
        if let Some(block) = self.blocks.back_mut() {
            let bit = 1 << (self.written % BLOCK);
            block.starts |= bit;
            if len == 4 {
                block.wide |= bit;
            }
        }
        out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        self.written += c.len_utf8();
        self.read += len;
    }

    /// Offset in the input of the character that starts at this offset in the text.
    pub(crate) fn origin(&self, offset: usize) -> usize {
        // Also covers the end of an odd number of bytes, the last of which became a character.
        if offset >= self.written {
            return self.read;
        }
        let block = (offset / BLOCK)
            .checked_sub(self.forgotten)
            .and_then(|i| self.blocks.get(i));
        let Some(block) = block else {
            return self.start;
        };
        let before = (1 << (offset % BLOCK)) - 1;
        let units = (block.starts & before).count_ones() + (block.wide & before).count_ones();
        block.origin + 2 * units as usize
    }

    /// Forget where the text before this offset came from, except that offset 0 is the start.
    #[cfg(feature = "reader-batch")]
    pub(crate) fn forget_before(&mut self, offset: usize) {
        while self.forgotten < offset / BLOCK && self.blocks.pop_front().is_some() {
            self.forgotten += 1;
        }
    }

    pub(crate) fn invalid_input(&self) -> Option<(Span, usize)> {
        self.invalid
    }
}
