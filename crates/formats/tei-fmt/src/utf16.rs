//! Converting UTF-16 input to UTF-8, and offsets in the result back to offsets in the input.

use std::collections::VecDeque;

/// Characters in a row that each take `width` bytes in UTF-8.
struct Run {
    /// Offset of the first one in the UTF-8.
    start: usize,
    /// And in the input.
    source: usize,
    width: usize,
}

pub(crate) struct Utf16 {
    big_endian: bool,
    /// The first byte of a code unit whose second hasn't arrived.
    half: Option<u8>,
    high_surrogate: Option<u16>,
    /// How much input has been converted, and to how much UTF-8.
    source_len: usize,
    len: usize,
    runs: VecDeque<Run>,
    /// Where in the UTF-8 a U+FFFD stands for something invalid.
    invalid: VecDeque<usize>,
}

impl Utf16 {
    /// Recognize UTF-16 by its byte order mark or its first `<`: a zero byte can't occur in the
    /// other encodings. Gives the converter and the length of the byte order mark. Needs two bytes
    /// of input.
    pub(crate) fn detect(input: &[u8]) -> Option<(Utf16, usize)> {
        let (big_endian, mark) = match input {
            [0xFF, 0xFE, ..] => (false, 2),
            [0xFE, 0xFF, ..] => (true, 2),
            [b'<', 0, ..] => (false, 0),
            [0, b'<', ..] => (true, 0),
            _ => return None,
        };
        let converter = Utf16 {
            big_endian,
            half: None,
            high_surrogate: None,
            source_len: mark,
            len: 0,
            runs: VecDeque::new(),
            invalid: VecDeque::new(),
        };
        Some((converter, mark))
    }

    /// Append `chunk`, converted, to `out`.
    pub(crate) fn push(&mut self, chunk: &[u8], out: &mut Vec<u8>) {
        for &byte in chunk {
            match self.half.take() {
                None => self.half = Some(byte),
                Some(first) if self.big_endian => {
                    self.unit(u16::from_be_bytes([first, byte]), out);
                }
                Some(first) => self.unit(u16::from_le_bytes([first, byte]), out),
            }
        }
    }

    /// There is no more input.
    pub(crate) fn finish(&mut self, out: &mut Vec<u8>) {
        if self.high_surrogate.take().is_some() {
            self.replace(2, out);
        }
        if self.half.take().is_some() {
            self.replace(1, out);
        }
    }

    fn unit(&mut self, unit: u16, out: &mut Vec<u8>) {
        if let Some(high) = self.high_surrogate.take() {
            if let Some(Ok(c)) = char::decode_utf16([high, unit]).next() {
                self.write(c, 4, out);
                return;
            }
            self.replace(2, out);
        }
        match char::from_u32(u32::from(unit)) {
            Some(c) => self.write(c, 2, out),
            None if unit < 0xDC00 => self.high_surrogate = Some(unit),
            None => self.replace(2, out),
        }
    }

    fn replace(&mut self, source_width: usize, out: &mut Vec<u8>) {
        self.invalid.push_back(self.len);
        self.write('\u{FFFD}', source_width, out);
    }

    fn write(&mut self, c: char, source_width: usize, out: &mut Vec<u8>) {
        let width = c.len_utf8();
        if self.runs.back().is_none_or(|run| run.width != width) {
            self.runs.push_back(Run {
                start: self.len,
                source: self.source_len,
                width,
            });
        }
        out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        self.len += width;
        self.source_len += source_width;
    }

    /// The offset in the input of the character at `offset` in the UTF-8.
    pub(crate) fn source_offset(&self, offset: usize) -> usize {
        let after = self.runs.partition_point(|run| run.start <= offset);
        let Some(run) = after.checked_sub(1).and_then(|i| self.runs.get(i)) else {
            return self.source_len.min(2);
        };
        let source_width = if run.width == 4 { 4 } else { 2 };
        let source = run.source + (offset - run.start) / run.width * source_width;
        source.min(self.source_len)
    }

    /// Whether the UTF-8 from `start` to `end` is free of replaced characters.
    pub(crate) fn is_valid(&self, start: usize, end: usize) -> bool {
        let next = self.invalid.partition_point(|&at| at < start);
        self.invalid.get(next).is_none_or(|&at| at >= end)
    }

    /// Offsets in the UTF-8 before this one won't be asked for anymore.
    #[cfg(feature = "reader-batch")]
    pub(crate) fn forget_before(&mut self, offset: usize) {
        while self.runs.get(1).is_some_and(|next| next.start <= offset) {
            self.runs.pop_front();
        }
        while self.invalid.front().is_some_and(|&at| at < offset) {
            self.invalid.pop_front();
        }
    }
}
