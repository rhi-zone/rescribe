//! Parsing into the tree.

use crate::ast::*;
use crate::block::Machine;
use crate::events::advance;
use crate::inline::{Context, DocAttrs, Newlines, Notes, scan};
use crate::sink::Rebased;
use crate::source::{SpanMap, decode};
use crate::tree::Builder;

/// Parse an AsciiDoc document.
pub fn parse_str(input: &str) -> (AsciiDoc, Vec<Diagnostic>) {
    parse_decoded(input, &SpanMap::default())
}

/// Invalid UTF-8 is replaced by U+FFFD, with a diagnostic; spans refer to `input`.
pub(crate) fn parse(input: &[u8]) -> (AsciiDoc, Vec<Diagnostic>) {
    let mut map = SpanMap::default();
    let text = decode(input, 0, 0, &mut map);
    let (doc, mut diagnostics) = parse_decoded(&text, &map);
    if !map.is_identity() {
        diagnostics.insert(0, invalid_utf8(input.len()));
    }
    (doc, diagnostics)
}

pub(crate) fn invalid_utf8(len: usize) -> Diagnostic {
    Diagnostic::new(Severity::Warning, "input is not valid UTF-8")
        .with_span(Span::new(0, len))
        .with_code("asciidoc::invalid-utf8")
}

fn parse_decoded(text: &str, map: &SpanMap) -> (AsciiDoc, Vec<Diagnostic>) {
    let mut machine = Machine::new();
    let mut builder = Builder::default();
    let mut pos = 0;
    if map.is_identity() {
        while !advance(&mut machine, text, &mut pos, &mut builder) {}
    } else {
        let mut out = Rebased {
            inner: &mut builder,
            map,
        };
        while !advance(&mut machine, text, &mut pos, &mut out) {}
    }
    let mut diagnostics = machine.diagnostics;
    for diagnostic in &mut diagnostics {
        diagnostic.span = map.span(diagnostic.span);
    }
    let span = map.span(Span::new(0, text.len()));
    (builder.finish(span), diagnostics)
}

/// Parse text as the content of a paragraph, with no document attributes defined.
pub fn parse_inline_content(content: &str) -> Vec<Inline> {
    let attrs = DocAttrs::new();
    let mut builder = Builder::default();
    let context = Context::new(&attrs, Newlines::Soft, true);
    scan(content, 0, &context, &mut builder, &mut Notes::default());
    builder.finish_inlines()
}
