//! Chunk-driven parsing, for input that isn't in memory as a whole.
//!
//! ```
//! use jira_fmt::{OwnedEvent, StreamingParser};
//!
//! let mut events = Vec::new();
//! let mut p = StreamingParser::new(|ev: OwnedEvent| events.push(ev));
//! p.feed(b"h1. He");
//! p.feed(b"llo\n\nA paragraph.\n");
//! p.finish();
//! assert_eq!(events[0], OwnedEvent::StartHeading { level: 1 });
//! ```
//!
//! Only the unfinished line, paragraph or code block is held: markup in a paragraph (a color
//! that spans lines) can depend on its last line, and the content of a code block is one event.
//! From an `{html}` tag on, the input is held until its closing tag; if there is none, to the
//! end, since the tag is only then known to be a lone one.
//! Lists, tables, quotes and panels are delivered as they arrive.

use std::borrow::Cow;

use crate::ast::*;
use crate::block::{self, Machine, Window};
use crate::events::{Event, EventSink, OwnedEvent, ToEvents};
use crate::inline::Phrase;
#[cfg(feature = "reader-ast")]
use crate::parse::TreeBuilder;
use crate::sink::{Construct, Sink};
pub use rescribe_format_api::Handler;

/// Decodes chunks and runs the block parser over the complete lines.
///
/// Positions in the machine count bytes of *decoded* text. They differ from input positions
/// after an invalid UTF-8 sequence, whose length is not that of the U+FFFD replacing it.
#[derive(Default)]
pub(crate) struct Feeder {
    machine: Machine,
    buf: String,
    /// Decoded position of `buf[0]`.
    base: usize,
    /// Decoded position of the first unprocessed line.
    pos: usize,
    /// Bytes of `buf` already known not to complete a line.
    searched: usize,
    /// An incomplete UTF-8 sequence at the end of the last chunk.
    partial: Vec<u8>,
    offsets: Offsets,
}

#[derive(Default)]
struct Offsets(Vec<(usize, usize)>);

impl Offsets {
    fn to_input(&self, decoded: usize) -> usize {
        match self.0.partition_point(|&(d, _)| d <= decoded) {
            0 => decoded,
            i => self.0[i - 1].1 + (decoded - self.0[i - 1].0),
        }
    }

    /// Record that `decoded` corresponds to `input`, from there on.
    fn push(&mut self, decoded: usize, input: usize) {
        self.0.push((decoded, input));
    }

    fn forget_before(&mut self, decoded: usize) {
        let i = self.0.partition_point(|&(d, _)| d <= decoded);
        self.0.drain(..i.saturating_sub(1));
    }
}

struct Mapped<'m, S> {
    inner: &'m mut S,
    offsets: &'m Offsets,
}

impl<S> Mapped<'_, S> {
    fn map(&self, span: Span) -> Span {
        Span::new(
            self.offsets.to_input(span.start),
            self.offsets.to_input(span.end),
        )
    }
}

impl<'s, S: Sink<'s>> Sink<'s> for Mapped<'_, S> {
    fn start_paragraph(&mut self, at: usize) {
        self.inner.start_paragraph(self.offsets.to_input(at));
    }

    fn start_heading(&mut self, level: u8, at: usize) {
        self.inner.start_heading(level, self.offsets.to_input(at));
    }

    fn start_quote_line(&mut self, at: usize) {
        self.inner.start_quote_line(self.offsets.to_input(at));
    }

    fn start_quote(&mut self, params: Vec<Param>, at: usize) {
        self.inner.start_quote(params, self.offsets.to_input(at));
    }

    fn start_panel(&mut self, title: Option<String>, params: Vec<Param>, at: usize) {
        self.inner
            .start_panel(title, params, self.offsets.to_input(at));
    }

    fn start_list(&mut self, marker: ListMarker, at: usize) {
        self.inner.start_list(marker, self.offsets.to_input(at));
    }

    fn start_item(&mut self, at: usize) {
        self.inner.start_item(self.offsets.to_input(at));
    }

    fn start_table(&mut self, at: usize) {
        self.inner.start_table(self.offsets.to_input(at));
    }

    fn start_row(&mut self, at: usize) {
        self.inner.start_row(self.offsets.to_input(at));
    }

    fn start_cell(&mut self, is_header: bool, at: usize) {
        self.inner.start_cell(is_header, self.offsets.to_input(at));
    }

    fn start_phrase(&mut self, phrase: Phrase, at: usize) {
        self.inner.start_phrase(phrase, self.offsets.to_input(at));
    }

    fn start_link(
        &mut self,
        url: Cow<'s, str>,
        title: Option<Cow<'s, str>>,
        form: LinkForm,
        at: usize,
    ) {
        self.inner
            .start_link(url, title, form, self.offsets.to_input(at));
    }

    fn start_color(&mut self, color: Cow<'s, str>, at: usize) {
        self.inner.start_color(color, self.offsets.to_input(at));
    }

    fn end(&mut self, construct: Construct, span: Span) {
        self.inner.end(construct, self.map(span));
    }

    fn code_block(
        &mut self,
        language: Option<String>,
        params: Vec<Param>,
        content: &'s str,
        span: Span,
    ) {
        self.inner
            .code_block(language, params, content, self.map(span));
    }

    fn noformat(&mut self, params: Vec<Param>, content: &'s str, span: Span) {
        self.inner.noformat(params, content, self.map(span));
    }

    fn rule(&mut self, span: Span) {
        self.inner.rule(self.map(span));
    }

    fn text(&mut self, text: Cow<'s, str>, span: Span) {
        self.inner.text(text, self.map(span));
    }

    fn code(&mut self, content: Cow<'s, str>, span: Span) {
        self.inner.code(content, self.map(span));
    }

    fn image(&mut self, url: Cow<'s, str>, attributes: Vec<Param>, span: Span) {
        self.inner.image(url, attributes, self.map(span));
    }

    fn mention(&mut self, name: Cow<'s, str>, span: Span) {
        self.inner.mention(name, self.map(span));
    }

    fn anchor(&mut self, name: Cow<'s, str>, span: Span) {
        self.inner.anchor(name, self.map(span));
    }

    fn line_break(&mut self, span: Span) {
        self.inner.line_break(self.map(span));
    }

    fn newline(&mut self, span: Span) {
        self.inner.newline(self.map(span));
    }

    fn en_dash(&mut self, span: Span) {
        self.inner.en_dash(self.map(span));
    }

    fn em_dash(&mut self, span: Span) {
        self.inner.em_dash(self.map(span));
    }

    fn emoticon(&mut self, source: &'s str, span: Span) {
        self.inner.emoticon(source, self.map(span));
    }

    fn entity(&mut self, source: &'s str, span: Span) {
        self.inner.entity(source, self.map(span));
    }

    fn raw_macro(&mut self, source: &'s str, span: Span) {
        self.inner.raw_macro(source, self.map(span));
    }

    fn diagnostic(&mut self, diagnostic: Diagnostic) {
        let span = self.map(diagnostic.span);
        self.inner.diagnostic(diagnostic.with_span(span));
    }
}

impl Feeder {
    pub(crate) fn feed<S: for<'s> Sink<'s>>(&mut self, chunk: &[u8], sink: &mut S) {
        if self.partial.is_empty() {
            self.decode(chunk, sink);
        } else {
            let mut joined = std::mem::take(&mut self.partial);
            joined.extend_from_slice(chunk);
            self.decode(&joined, sink);
        }
        self.run(sink);
    }

    pub(crate) fn finish<S: for<'s> Sink<'s>>(&mut self, sink: &mut S) {
        if !self.partial.is_empty() {
            let len = self.partial.len();
            self.partial.clear();
            self.replace_invalid(len, sink);
        }
        self.run(sink);
        let mut sink = Mapped {
            inner: sink,
            offsets: &self.offsets,
        };
        let window = Window::new(&self.buf, self.base);
        let local = self.pos - self.base;
        if local < self.buf.len() {
            let (end, _) = block::line_end(&self.buf, local);
            self.machine
                .line(window, self.pos, self.base + end, &mut sink);
        }
        self.machine.finish(window, &mut sink);
    }

    fn decode<S: for<'s> Sink<'s>>(&mut self, mut bytes: &[u8], sink: &mut S) {
        loop {
            match std::str::from_utf8(bytes) {
                Ok(s) => {
                    self.buf.push_str(s);
                    return;
                }
                Err(e) => {
                    let (valid, rest) = bytes.split_at(e.valid_up_to());
                    self.buf
                        .push_str(std::str::from_utf8(valid).unwrap_or_default());
                    match e.error_len() {
                        Some(len) => {
                            self.replace_invalid(len, sink);
                            bytes = &rest[len..];
                        }
                        None => {
                            self.partial = rest.to_vec();
                            return;
                        }
                    }
                }
            }
        }
    }

    fn replace_invalid<S: for<'s> Sink<'s>>(&mut self, len: usize, sink: &mut S) {
        let at = self.base + self.buf.len();
        let input = self.offsets.to_input(at);
        self.buf.push(char::REPLACEMENT_CHARACTER);
        self.offsets.push(self.base + self.buf.len(), input + len);
        sink.diagnostic(
            Diagnostic::new(Severity::Warning, "invalid UTF-8 replaced by U+FFFD")
                .with_span(Span::new(input, input + len))
                .with_code("jira::invalid-utf8"),
        );
    }

    fn run<S: for<'s> Sink<'s>>(&mut self, sink: &mut S) {
        let window = Window::new(&self.buf, self.base);
        let mut sink = Mapped {
            inner: sink,
            offsets: &self.offsets,
        };
        while let Some(i) = self.buf[self.searched..].find('\n') {
            let next = self.searched + i + 1;
            let (end, _) = block::line_end(&self.buf, self.pos - self.base);
            self.machine
                .line(window, self.pos, self.base + end, &mut sink);
            self.pos = self.base + next;
            self.searched = next;
        }
        self.searched = self.buf.len();

        // Compacting only when at least half is garbage keeps the copying linear overall.
        let used = self.machine.needed_from().unwrap_or(self.pos) - self.base;
        if used * 2 > self.buf.len() {
            self.buf.drain(..used);
            self.base += used;
            self.searched -= used;
            self.offsets.forget_before(self.base);
        }
    }
}

#[cfg(feature = "reader-batch")]
/// Chunked parser that delivers each event to a [`Handler`] as soon as it's certain.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    feeder: Feeder,
    sink: ToEvents<ToHandler<H>>,
}

#[cfg(feature = "reader-batch")]
struct ToHandler<H>(H);

#[cfg(feature = "reader-batch")]
impl<'s, H: Handler<OwnedEvent>> EventSink<'s> for ToHandler<H> {
    fn event(&mut self, event: Event<'s>, _: Span) {
        self.0.handle(event.into_owned());
    }
}

#[cfg(feature = "reader-batch")]
/// [`StreamingParser`] with a closure as its handler.
pub type BatchSink<F> = StreamingParser<F>;

#[cfg(feature = "reader-batch")]
impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            feeder: Feeder::default(),
            sink: ToEvents(ToHandler(handler)),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, &mut self.sink);
    }

    pub fn finish(mut self) {
        self.feeder.finish(&mut self.sink);
    }
}

#[cfg(all(feature = "reader-batch", feature = "reader-ast"))]
/// Chunked parser that builds the AST as the input arrives.
#[derive(Default)]
pub struct BatchParser {
    feeder: Feeder,
    tree: TreeBuilder,
    len: usize,
}

#[cfg(all(feature = "reader-batch", feature = "reader-ast"))]
impl BatchParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.len += chunk.len();
        self.feeder.feed(chunk, &mut self.tree);
    }

    pub fn finish(mut self) -> (JiraDoc, Vec<Diagnostic>) {
        self.feeder.finish(&mut self.tree);
        self.tree.finish(self.len)
    }
}

#[cfg(all(test, feature = "read"))]
mod tests {
    use super::*;
    use crate::events::events_str;

    fn stream(chunks: &[&[u8]]) -> Vec<OwnedEvent> {
        let mut out = Vec::new();
        let mut p = StreamingParser::new(|e| out.push(e));
        for c in chunks {
            p.feed(c);
        }
        p.finish();
        out
    }

    #[test]
    fn chunking_does_not_matter() {
        let s = "h1. T\u{e9}st\r\n{quote}\n|a|b\n\nx *y*\n{quote}\n{code}\n\n1\n{code}\n* a\n** b";
        let whole: Vec<_> = events_str(s).map(Event::into_owned).collect();
        for n in 1..s.len() {
            let chunks: Vec<&[u8]> = s.as_bytes().chunks(n).collect();
            assert_eq!(stream(&chunks), whole, "chunk size {n}");
        }
    }

    #[test]
    fn items_arrive_before_the_list_ends() {
        let mut n = 0;
        let mut p = StreamingParser::new(|_: OwnedEvent| n += 1);
        p.feed(b"* a\n* b\n");
        drop(p);
        assert!(n > 0);
    }

    #[test]
    fn spans_after_invalid_utf8_are_input_positions() {
        let input = b"\xff\n\n*b*";
        let mut p = BatchParser::new();
        p.feed(input);
        let (doc, diags) = p.finish();
        assert_eq!(diags.len(), 1);
        assert_eq!(doc.blocks[0].span(), Span::new(0, 1));
        assert_eq!(doc.blocks[1].span(), Span::new(3, 6));
    }
}
