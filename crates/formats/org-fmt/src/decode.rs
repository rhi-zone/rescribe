//! Decoding input bytes, and keeping spans on them when some are replaced.

use crate::ast::{Diagnostic, Severity, Span};

/// Diagnostics so far, with spans that refer to the original bytes.
#[derive(Default)]
pub(crate) struct Log {
    pub diagnostics: Vec<Diagnostic>,
    /// `(offset in the decoded text, matching offset in the input)` after each
    /// replaced sequence.
    offsets: Vec<(usize, usize)>,
}

impl Log {
    /// `original` is the byte range replaced, and `after` the offset just after
    /// the replacement character in the decoded text.
    fn replaced(&mut self, original: Span, after: usize) {
        self.offsets.push((after, original.end));
        self.diagnostics.push(
            Diagnostic::new(Severity::Warning, "invalid UTF-8 replaced by U+FFFD")
                .with_span(original)
                .with_code("org::invalid-utf8"),
        );
    }

    /// Record a diagnostic whose span refers to the decoded text.
    pub fn diagnostic(&mut self, mut diagnostic: Diagnostic) {
        diagnostic.span = self.map_span(diagnostic.span);
        self.diagnostics.push(diagnostic);
    }

    fn map_offset(&self, offset: usize) -> usize {
        let index = self.offsets.partition_point(|(after, _)| *after <= offset);
        match index.checked_sub(1).map(|i| self.offsets[i]) {
            Some((decoded, original)) => original + (offset - decoded),
            None => offset,
        }
    }

    pub fn map_span(&self, span: Span) -> Span {
        if self.offsets.is_empty() {
            return span;
        }
        Span::new(self.map_offset(span.start), self.map_offset(span.end))
    }
}

/// Decode a whole document, borrowing it if it is valid.
pub(crate) fn decode<'a>(input: &'a [u8], log: &mut Log) -> std::borrow::Cow<'a, str> {
    if let Ok(text) = std::str::from_utf8(input) {
        return text.into();
    }
    let mut decoder = Decoder::default();
    let mut text = String::with_capacity(input.len());
    decoder.decode(input, &mut text, log);
    decoder.finish(&mut text, log);
    text.into()
}

/// Incremental lossy UTF-8 decoder, equivalent to `String::from_utf8_lossy`
/// over the concatenated chunks.
#[derive(Default)]
pub(crate) struct Decoder {
    /// An incomplete sequence at the end of the last chunk.
    partial: Vec<u8>,
    consumed: usize,
    produced: usize,
}

impl Decoder {
    pub fn decode(&mut self, chunk: &[u8], out: &mut String, log: &mut Log) {
        if self.partial.is_empty() {
            self.decode_all(chunk, out, log);
            return;
        }
        // Complete the partial sequence with as few bytes as it takes.
        let mut rest = chunk;
        while let Some((first, tail)) = rest.split_first() {
            let mut joined = std::mem::take(&mut self.partial);
            joined.push(*first);
            rest = tail;
            self.decode_all(&joined, out, log);
            if self.partial.is_empty() {
                break;
            }
        }
        self.decode_all(rest, out, log);
    }

    fn decode_all(&mut self, mut bytes: &[u8], out: &mut String, log: &mut Log) {
        while !bytes.is_empty() {
            let (valid, error) = match std::str::from_utf8(bytes) {
                Ok(text) => (text, None),
                Err(error) => {
                    let (valid, _) = bytes.split_at(error.valid_up_to());
                    (
                        std::str::from_utf8(valid).unwrap_or_default(),
                        Some(error.error_len()),
                    )
                }
            };
            out.push_str(valid);
            self.consumed += valid.len();
            self.produced += valid.len();
            bytes = &bytes[valid.len()..];
            match error {
                None => return,
                Some(Some(length)) => {
                    self.replace(length, out, log);
                    bytes = &bytes[length..];
                }
                Some(None) => {
                    self.partial.extend_from_slice(bytes);
                    return;
                }
            }
        }
    }

    fn replace(&mut self, length: usize, out: &mut String, log: &mut Log) {
        out.push('\u{fffd}');
        let original = Span::new(self.consumed, self.consumed + length);
        self.consumed += length;
        self.produced += '\u{fffd}'.len_utf8();
        log.replaced(original, self.produced);
    }

    pub fn finish(&mut self, out: &mut String, log: &mut Log) {
        let length = std::mem::take(&mut self.partial).len();
        if length > 0 {
            self.replace(length, out, log);
        }
    }
}
