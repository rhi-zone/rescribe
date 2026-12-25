//! Replaces invalid UTF-8, and maps offsets back to the input.

use std::borrow::Cow;

use rescribe_format_api::{Diagnostic, Severity, Span};

use crate::ast::TikiwikiDoc;

/// Maps offsets in the decoded text, where each invalid sequence became a
/// U+FFFD, back to offsets in the input.
#[derive(Default)]
pub(crate) struct Repairs {
    /// Decoded and original offset of the end of each invalid sequence.
    ends: Vec<(usize, usize)>,
    /// Original offset of the first one.
    first: usize,
}

impl Repairs {
    fn original(&self, decoded: usize) -> usize {
        match self.ends[..self.ends.partition_point(|e| e.0 <= decoded)].last() {
            Some(&(d, o)) => o + (decoded - d),
            None => decoded,
        }
    }

    /// `len` invalid bytes became the U+FFFD at the decoded offset `start`.
    pub(crate) fn add(&mut self, start: usize, len: usize) {
        let original = self.original(start);
        if self.ends.is_empty() {
            self.first = original;
        }
        let decoded_end = start + char::REPLACEMENT_CHARACTER.len_utf8();
        self.ends.push((decoded_end, original + len));
    }

    /// Correct the spans, and add a diagnostic if there was anything invalid.
    pub(crate) fn apply(&self, (doc, diagnostics): &mut (TikiwikiDoc, Vec<Diagnostic>)) {
        if self.ends.is_empty() {
            return;
        }
        let original = |s: Span| Span::new(self.original(s.start), self.original(s.end));
        doc.map_spans(&mut |s| original(s));
        for d in diagnostics.iter_mut() {
            d.span = original(d.span);
        }
        diagnostics.insert(
            0,
            Diagnostic::new(Severity::Warning, "input is not valid UTF-8")
                .with_code("tikiwiki::invalid-utf8")
                .with_span(Span::new(self.first, doc.span.end)),
        );
    }
}

pub(crate) fn decode(input: &[u8]) -> (Cow<'_, str>, Repairs) {
    let mut repairs = Repairs::default();
    if let Ok(text) = std::str::from_utf8(input) {
        return (Cow::Borrowed(text), repairs);
    }
    let mut text = String::with_capacity(input.len());
    for chunk in input.utf8_chunks() {
        text.push_str(chunk.valid());
        if !chunk.invalid().is_empty() {
            repairs.add(text.len(), chunk.invalid().len());
            text.push(char::REPLACEMENT_CHARACTER);
        }
    }
    (Cow::Owned(text), repairs)
}
