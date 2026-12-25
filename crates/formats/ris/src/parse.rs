//! RIS AST parser.

use crate::ast::{Diagnostic, LineEnding, RisDoc, RisEntry, RisField, Severity, Span, StrayLine};
use crate::scan::{RawField, Scanner, Sink, decode};

/// Parse RIS text into a [`RisDoc`]. Infallible.
pub fn parse<I: AsRef<[u8]> + ?Sized>(input: &I) -> (RisDoc, Vec<Diagnostic>) {
    let input = input.as_ref();
    let mut scanner = Scanner::new();
    let mut builder = Builder {
        input,
        doc: RisDoc {
            span: Span::new(0, input.len()),
            ..RisDoc::default()
        },
        entry: RisEntry::default(),
        diagnostics: Vec::new(),
    };
    while scanner.advance(input, true, &mut builder) {}
    if scanner.mixed_line_endings() {
        builder.report(
            Severity::Info,
            "ris::mixed-line-endings",
            "lines end differently; only the first line's ending is kept",
            0,
            input.len(),
        );
    }
    (builder.doc, builder.diagnostics)
}

struct Builder<'a> {
    input: &'a [u8],
    /// Stray lines collect in `trailing` until an entry claims them.
    doc: RisDoc,
    entry: RisEntry,
    diagnostics: Vec<Diagnostic>,
}

impl Builder<'_> {
    fn report(
        &mut self,
        severity: Severity,
        code: &'static str,
        message: &'static str,
        start: usize,
        end: usize,
    ) {
        self.diagnostics.push(
            Diagnostic::new(severity, message)
                .with_span(Span::new(start, end))
                .with_code(code),
        );
    }

    fn text(&mut self, start: usize, end: usize) -> String {
        let raw = &self.input[start..end];
        if std::str::from_utf8(raw).is_err() {
            self.report(
                Severity::Error,
                "ris::invalid-utf8",
                "invalid UTF-8 was replaced with U+FFFD",
                start,
                end,
            );
        }
        decode(raw).into_owned()
    }

    /// Continuation lines such as `AU - Smith` are probably meant as fields.
    fn check_continuations(&mut self, start: usize, end: usize) {
        let input = self.input;
        let mut line_start = start;
        for line in input[start..end].split(|b| matches!(b, b'\r' | b'\n')) {
            let line_end = line_start + line.len();
            if line_start > start && resembles_tag(line) {
                self.report(
                    Severity::Warning,
                    "ris::malformed-tag",
                    "line resembles a field but lacks the exact `XX  - ` tag; it was joined to \
                     the previous field",
                    line_start,
                    line_end,
                );
            }
            line_start = line_end + 1;
        }
    }
}

impl Sink for Builder<'_> {
    fn start_document(&mut self, bom: bool, line_ending: LineEnding) {
        self.doc.bom = bom;
        self.doc.line_ending = line_ending;
    }

    fn stray(&mut self, start: usize, end: usize) {
        self.report(
            Severity::Warning,
            "ris::stray-line",
            "line is outside any entry",
            start,
            end,
        );
        let text = self.text(start, end);
        self.doc.trailing.push(StrayLine {
            text,
            span: Span::new(start, end),
        });
    }

    fn start_entry(&mut self, start: usize, type_start: usize, end: usize) {
        self.entry = RisEntry {
            leading: std::mem::take(&mut self.doc.trailing),
            entry_type: self.text(type_start, end),
            fields: Vec::new(),
            span: Span::new(start, end),
        };
    }

    fn field(&mut self, raw: RawField) {
        if raw.tag.is_none() {
            self.report(
                Severity::Warning,
                "ris::untagged-text",
                "text before the entry's first field has no tag",
                raw.start,
                raw.end,
            );
        }
        self.check_continuations(raw.value_start, raw.end);
        let field = RisField {
            tag: raw
                .tag
                .map_or_else(String::new, |t| t.map(char::from).iter().collect()),
            value: self.text(raw.value_start, raw.end),
            span: Span::new(raw.start, raw.end),
        };
        self.entry.fields.push(field);
        self.entry.span.end = raw.end;
    }

    fn end_entry(&mut self, end: Option<usize>) {
        let mut entry = std::mem::take(&mut self.entry);
        match end {
            Some(end) => entry.span.end = end,
            None => self.report(
                Severity::Warning,
                "ris::missing-er",
                "entry has no `ER  - ` line",
                entry.span.start,
                entry.span.end,
            ),
        }
        self.doc.entries.push(entry);
    }

    fn end_document(&mut self) {}

    fn blank_lines(&mut self, start: usize, end: usize) {
        self.report(
            Severity::Info,
            "ris::blank-line",
            "blank lines between fields are not kept",
            start,
            end,
        );
    }
}

/// Whether `line` is a tag and a hyphen with the wrong spacing.
fn resembles_tag(line: &[u8]) -> bool {
    let line = line.trim_ascii_start();
    let [b'A'..=b'Z', b'A'..=b'Z' | b'0'..=b'9', rest @ ..] = line else {
        return false;
    };
    let after_spaces = rest.trim_ascii_start();
    let has_space = after_spaces.len() < rest.len();
    match after_spaces {
        [b'-'] | [b'-', b' ', ..] => true,
        [b'-', ..] => has_space,
        _ => false,
    }
}
