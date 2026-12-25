//! The block parser: a state machine that reads one line at a time, groups
//! lines into paragraphs, and tracks the open `=over` and `=begin` regions.
//!
//! [`Machine`] keeps offsets, not text, so each reader decides where the input
//! lives, and it reports what it finds to a [`Sink`]: the tree builder here, or
//! the event APIs' [`EventSink`](crate::events::EventSink).
//!
//! Structure follows perlpodspec. Where that leaves the treatment of an error
//! open, it follows Pod::Simple, except that text Pod::Simple discards is kept.

use std::borrow::Cow;

use crate::ast::{
    Block, DefinitionItem, Diagnostic, FormatCode, Inline, ListItem, PodDoc, Severity, Span,
};
use crate::charset::{Charset, canonical};
use crate::inline::{Source, collapse, is_space, parse_inlines};

pub(crate) fn warning(span: Span, code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        span,
        severity: Severity::Warning,
        message: message.into(),
        code,
    }
}

/// Receives the parser's output: a method for the start and the end of each
/// construct that contains others, with the input offset (`at`, `end`), and one
/// for each that doesn't.
pub(crate) trait Sink<'a> {
    fn start_paragraph(&mut self, at: usize);
    fn end_paragraph(&mut self, end: usize);
    fn start_heading(&mut self, level: u32, at: usize);
    fn end_heading(&mut self, end: usize);
    fn start_list(&mut self, ordered: bool, indent: Option<String>, at: usize);
    fn end_list(&mut self, end: usize);
    fn start_item(&mut self, marker: Cow<'a, str>, inline: bool, at: usize);
    fn end_item(&mut self, end: usize);
    fn start_definition_list(&mut self, indent: Option<String>, at: usize);
    fn end_definition_list(&mut self, end: usize);
    fn start_term(&mut self, at: usize);
    fn end_term(&mut self, end: usize);
    fn end_description(&mut self, end: usize);
    fn start_quote(&mut self, indent: Option<String>, at: usize);
    fn end_quote(&mut self, end: usize);
    fn start_region(
        &mut self,
        format: Cow<'a, str>,
        parameter: Cow<'a, str>,
        is_for: bool,
        at: usize,
    );
    fn end_region(&mut self, end: usize);
    fn start_verbatim(&mut self, at: usize);
    fn end_verbatim(&mut self, end: usize);
    fn start_data(&mut self, format: &str, parameter: &str, at: usize);
    fn end_data(&mut self, end: usize);
    fn start_non_pod(&mut self, at: usize);
    fn end_non_pod(&mut self, end: usize);
    fn literal(&mut self, piece: Cow<'a, str>);
    fn for_data(&mut self, format: Cow<'a, str>, content: Cow<'a, str>, span: Span);
    fn encoding(&mut self, encoding: Cow<'a, str>, span: Span);
    fn command(&mut self, name: Cow<'a, str>, text: Cow<'a, str>, span: Span);
    fn text(&mut self, text: Cow<'a, str>, span: Span);
    fn entity(&mut self, name: Cow<'a, str>, span: Span);
    fn start_format(&mut self, code: FormatCode, brackets: usize, at: usize);
    fn end_format(&mut self, code: FormatCode, end: usize);
    fn start_link(&mut self, target: Cow<'a, str>, has_text: bool, brackets: usize, at: usize);
    fn end_link(&mut self, end: usize);

    fn diagnostic(&mut self, _diagnostic: Diagnostic) {}
}

/// The part of the input a reader currently holds.
#[derive(Clone, Copy)]
pub(crate) struct Window<'a> {
    bytes: &'a [u8],
    /// Input offset of `bytes[0]`.
    base: usize,
    /// Whether the input ends where `bytes` does.
    eof: bool,
}

impl<'a> Window<'a> {
    pub fn new(bytes: &'a [u8], base: usize, eof: bool) -> Self {
        Window { bytes, base, eof }
    }

    pub fn complete(bytes: &'a [u8]) -> Self {
        Window::new(bytes, 0, true)
    }

    fn end(&self) -> usize {
        self.base + self.bytes.len()
    }

    fn slice(&self, start: usize, end: usize) -> &'a [u8] {
        &self.bytes[start - self.base..end - self.base]
    }
}

/// A paragraph being collected.
#[derive(Clone, Copy)]
struct Para {
    is_command: bool,
    start: usize,
    end: usize,
    blank_lines_before: usize,
}

/// Lines that are reported as they are read.
#[derive(Clone, Copy)]
struct Run {
    kind: RunKind,
    /// End of its last non-blank line.
    end: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum RunKind {
    /// Verbatim paragraphs. `open` is false once a blank line followed, after
    /// which only an indented line continues the run.
    Verbatim { open: bool },
    /// Text outside POD.
    Code,
    /// Text outside POD inside a region that is itself data.
    CodeAsData,
}

enum Region {
    /// `=over`, before the paragraph that decides what sort of list it is.
    Over {
        indent: Option<String>,
        start: usize,
    },
    List {
        ordered: bool,
        items: usize,
    },
    DefinitionList {
        items: usize,
    },
    BlockQuote,
    /// `=begin :format`
    Pod {
        format: String,
    },
    /// `=begin format`
    Data(Box<DataRegion>),
}

struct DataRegion {
    format: String,
    parameter: String,
    start: usize,
    /// End of the last paragraph reported.
    end: usize,
    /// Formats of the regions open inside this one, which are data too.
    nested: Vec<String>,
    /// Whether a part is open in the sink. `=cut` ends a part.
    open: bool,
    /// Whether there has been a part.
    reported: bool,
}

pub(crate) struct Machine {
    started: bool,
    finished: bool,
    /// Start of the first line not yet read.
    pos: usize,
    /// No line ends in `pos..scanned`.
    scanned: usize,
    in_pod: bool,
    para: Option<Para>,
    run: Option<Run>,
    blank_lines: usize,
    regions: Vec<Region>,
    /// Indexes of the `Region::Pod` entries of `regions`.
    pod_regions: Vec<usize>,
    /// End of the last paragraph handled.
    last_end: usize,
    encoding: Encoding,
}

impl Machine {
    pub fn new() -> Self {
        Machine {
            started: false,
            finished: false,
            pos: 0,
            scanned: 0,
            in_pod: false,
            para: None,
            run: None,
            blank_lines: 0,
            regions: Vec::new(),
            pod_regions: Vec::new(),
            last_end: 0,
            encoding: Encoding::default(),
        }
    }

    /// For input that is already decoded, whatever its `=encoding` says.
    fn for_text() -> Self {
        let mut machine = Machine::new();
        machine.encoding.pod = Some(Charset::Utf8);
        machine.encoding.is_text = true;
        machine
    }

    /// Everything before this offset is no longer needed.
    #[cfg(feature = "reader-batch")]
    pub fn consumed(&self) -> usize {
        match (&self.para, &self.run) {
            (Some(para), _) => para.start,
            (None, Some(run)) => run.end,
            (None, None) => self.pos,
        }
    }

    /// Read one line. Returns false if that takes more input, or if the
    /// document is finished.
    pub fn step<'a, S: Sink<'a>>(&mut self, w: Window<'a>, sink: &mut S) -> bool {
        if !self.started {
            if w.bytes.len() < 3 && !w.eof {
                return false;
            }
            self.started = true;
            if w.bytes.starts_with(b"\xEF\xBB\xBF") {
                self.pos = 3;
                self.encoding.pod = Some(Charset::Utf8);
                self.encoding.settled = true;
            } else if w.bytes.starts_with(b"\xFE\xFF") || w.bytes.starts_with(b"\xFF\xFE") {
                sink.diagnostic(warning(
                    Span::new(0, 2),
                    "pod::utf16",
                    "UTF-16 input isn't supported; convert it to UTF-8 first",
                ));
            }
        }
        let from = self.scanned.max(self.pos);
        let newline = w
            .slice(from, w.end())
            .iter()
            .position(|&b| b == b'\n' || b == b'\r');
        let (end, next) = match newline {
            Some(i) => {
                let end = from + i;
                let after = w.slice(end, w.end());
                if after == b"\r" && !w.eof {
                    self.scanned = end;
                    return false;
                }
                let len = if after.starts_with(b"\r\n") { 2 } else { 1 };
                (end, end + len)
            }
            None if !w.eof => {
                self.scanned = w.end();
                return false;
            }
            None if self.pos < w.end() => (w.end(), w.end()),
            None => {
                if !self.finished {
                    self.finish(w, sink);
                    return true;
                }
                return false;
            }
        };
        self.line(w, self.pos, end, sink);
        self.pos = next;
        true
    }

    fn finish<'a, S: Sink<'a>>(&mut self, w: Window<'a>, sink: &mut S) {
        self.finished = true;
        self.flush(w, sink);
        while let Some(region) = self.regions.last() {
            let command = match region {
                Region::Pod { .. } | Region::Data(_) => "=begin without =end",
                _ => "=over without =back",
            };
            sink.diagnostic(warning(
                Span::new(self.last_end, self.last_end),
                "pod::unclosed-region",
                command,
            ));
            self.close_region(self.last_end, sink);
        }
    }

    fn line<'a, S: Sink<'a>>(&mut self, w: Window<'a>, start: usize, end: usize, sink: &mut S) {
        let line = w.slice(start, end);
        let blank = line.iter().all(|&b| b == b' ' || b == b'\t');
        let command = command_name(line);
        let is_cut = command == Some(b"cut");

        if !self.in_pod {
            if command.is_some() && !is_cut {
                self.flush(w, sink);
                self.in_pod = true;
                self.blank_lines = 0;
                self.start_para(true, start, end);
            } else if !blank {
                if is_cut {
                    sink.diagnostic(warning(
                        Span::new(start, end),
                        "pod::cut-outside-pod",
                        "=cut outside a POD block",
                    ));
                }
                match self.run {
                    Some(run) => self.continue_run(run, w, end, sink),
                    None => self.start_code(line, start, end, sink),
                }
            }
            return;
        }

        if is_cut {
            self.flush(w, sink);
            self.in_pod = false;
            ignored_text(line, "cut", start, sink);
            return;
        }
        if blank {
            self.blank_lines += 1;
            match &mut self.run {
                Some(run) => run.kind = RunKind::Verbatim { open: false },
                None => self.flush(w, sink),
            }
            return;
        }
        let indented = matches!(line[0], b' ' | b'\t');
        if let Some(mut run) = self.run {
            if indented || run.kind == (RunKind::Verbatim { open: true }) {
                run.kind = RunKind::Verbatim { open: true };
                self.blank_lines = 0;
                self.continue_run(run, w, end, sink);
                return;
            }
            self.flush(w, sink);
        }
        if let Some(para) = &mut self.para {
            para.end = end;
            return;
        }
        if indented && !matches!(self.regions.last(), Some(Region::Data(_))) {
            self.blank_lines = 0;
            self.decide_over(None, sink);
            sink.start_verbatim(start);
            let text = self.source(line, start, sink);
            sink.literal(text);
            self.start_run(RunKind::Verbatim { open: true }, end);
        } else {
            self.start_para(command.is_some(), start, end);
        }
    }

    fn start_para(&mut self, is_command: bool, start: usize, end: usize) {
        self.para = Some(Para {
            is_command,
            start,
            end,
            blank_lines_before: std::mem::take(&mut self.blank_lines),
        });
    }

    fn start_run(&mut self, kind: RunKind, end: usize) {
        self.run = Some(Run { kind, end });
        self.last_end = end;
    }

    /// Report a line of the current run and the blank lines before it.
    fn continue_run<'a, S: Sink<'a>>(&mut self, run: Run, w: Window<'a>, end: usize, sink: &mut S) {
        let bytes = w.slice(run.end, end);
        let text = if run.kind == RunKind::Code {
            self.encoding.decode_code(bytes)
        } else {
            self.encoding.decode(bytes, run.end, sink)
        };
        sink.literal(unify_newlines(text));
        self.start_run(run.kind, end);
        if let Some(Region::Data(data)) = self.regions.last_mut()
            && run.kind == RunKind::CodeAsData
        {
            data.end = end;
        }
    }

    /// Start a run of text outside POD. An undecided `=over` stays undecided:
    /// this isn't one of its paragraphs, and is reported ahead of the list.
    fn start_code<'a, S: Sink<'a>>(
        &mut self,
        line: &'a [u8],
        start: usize,
        end: usize,
        sink: &mut S,
    ) {
        if let Some(Region::Data(data)) = self.regions.last_mut() {
            if !data.nested.is_empty() {
                let blank_lines = std::mem::take(&mut self.blank_lines);
                data.paragraph("=cut".into(), start, end, blank_lines, sink);
                sink.literal("\n\n".into());
                let text = self.encoding.decode(line, start, sink);
                sink.literal(text);
                self.start_run(RunKind::CodeAsData, end);
                return;
            }
            data.end_part(sink);
        }
        sink.start_non_pod(start);
        sink.literal(self.encoding.decode_code(line));
        self.start_run(RunKind::Code, end);
    }

    /// Finish the current run or paragraph.
    fn flush<'a, S: Sink<'a>>(&mut self, w: Window<'a>, sink: &mut S) {
        if let Some(run) = self.run.take() {
            match run.kind {
                RunKind::Verbatim { .. } => sink.end_verbatim(run.end),
                RunKind::Code => sink.end_non_pod(run.end),
                RunKind::CodeAsData => sink.literal("\n\n=pod".into()),
            }
        }
        let Some(para) = self.para.take() else {
            return;
        };
        let bytes = w.slice(para.start, para.end);
        if let Some(Region::Data(_)) = self.regions.last() {
            self.data_paragraph(para, bytes, sink);
        } else if para.is_command {
            self.command(bytes, Span::new(para.start, para.end), sink);
        } else {
            self.decide_over(None, sink);
            self.paragraph(bytes, para.start, sink);
        }
        self.last_end = para.end;
    }

    /// Decode text that keeps its line structure.
    fn source<'a, S: Sink<'a>>(
        &mut self,
        bytes: &'a [u8],
        start: usize,
        sink: &mut S,
    ) -> Cow<'a, str> {
        unify_newlines(self.encoding.decode(bytes, start, sink))
    }

    fn words<'a, S: Sink<'a>>(
        &mut self,
        bytes: &'a [u8],
        start: usize,
        sink: &mut S,
    ) -> Cow<'a, str> {
        collapse(self.encoding.decode(bytes, start, sink))
    }

    fn inlines<'a, S: Sink<'a>>(&mut self, bytes: &'a [u8], start: usize, sink: &mut S) {
        let (bytes, base) = trim(bytes, start);
        let src = Source {
            bytes,
            base,
            charset: self.encoding.settle(bytes, base, sink),
        };
        parse_inlines(src, false, sink);
    }

    fn paragraph<'a, S: Sink<'a>>(&mut self, bytes: &'a [u8], start: usize, sink: &mut S) {
        sink.start_paragraph(start);
        self.inlines(bytes, start, sink);
        sink.end_paragraph(start + bytes.len());
    }

    fn command<'a, S: Sink<'a>>(&mut self, bytes: &'a [u8], span: Span, sink: &mut S) {
        let name = command_name(bytes).unwrap_or_default();
        let text_start = span.start + 1 + name.len();
        let (text, text_start) = trim(&bytes[1 + name.len()..], text_start);
        match name {
            b"pod" => ignored_text(bytes, "pod", span.start, sink),
            b"item" => self.item(text, text_start, span, sink),
            b"back" => {
                ignored_text(bytes, "back", span.start, sink);
                if self.in_over() {
                    self.close_region(span.end, sink);
                } else {
                    sink.diagnostic(warning(span, "pod::stray-back", "=back without =over"));
                }
            }
            b"end" => self.end(text, text_start, span, sink),
            [b'h', b'e', b'a', b'd', level @ b'1'..=b'6'] => {
                self.close_overs(span, sink);
                sink.start_heading(u32::from(level - b'0'), span.start);
                self.inlines(text, text_start, sink);
                sink.end_heading(span.end);
            }
            b"over" => {
                self.decide_over(None, sink);
                if !text.is_empty() && !is_indent(text) {
                    sink.diagnostic(warning(
                        span,
                        "pod::bad-indent",
                        "=over takes only a positive number",
                    ));
                }
                let indent = self.words(text, text_start, sink).into_owned();
                self.regions.push(Region::Over {
                    indent: Some(indent).filter(|indent| !indent.is_empty()),
                    start: span.start,
                });
            }
            b"begin" | b"for" => {
                self.decide_over(None, sink);
                self.begin(name == b"for", text, text_start, span, sink);
            }
            b"encoding" => {
                self.decide_over(None, sink);
                match std::str::from_utf8(text) {
                    Ok(encoding) if is_encoding_name(encoding) => {
                        if let Some(encoding) = self.encoding.declare(encoding, span, sink) {
                            sink.encoding(encoding, span);
                        }
                    }
                    _ => {
                        sink.diagnostic(warning(
                            span,
                            "pod::malformed-encoding",
                            "=encoding takes one encoding name",
                        ));
                        self.kept_command(name, text, span, sink);
                    }
                }
            }
            _ => {
                self.decide_over(None, sink);
                sink.diagnostic(warning(
                    span,
                    "pod::unknown-command",
                    format!("unknown command ={}", String::from_utf8_lossy(name)),
                ));
                self.kept_command(name, text, span, sink);
            }
        }
    }

    fn kept_command<'a, S: Sink<'a>>(
        &mut self,
        name: &'a [u8],
        text: &'a [u8],
        span: Span,
        sink: &mut S,
    ) {
        let name = self.source(name, span.start, sink);
        let text = self.source(text, span.start, sink);
        sink.command(name, text, span);
    }

    fn in_over(&self) -> bool {
        matches!(
            self.regions.last(),
            Some(
                Region::Over { .. }
                    | Region::List { .. }
                    | Region::DefinitionList { .. }
                    | Region::BlockQuote
            )
        )
    }

    /// Close the `=over` regions that a command at `span` can't be inside.
    fn close_overs<'a, S: Sink<'a>>(&mut self, span: Span, sink: &mut S) {
        while self.in_over() {
            sink.diagnostic(warning(
                Span::new(span.start, span.start),
                "pod::missing-back",
                "missing =back before this command",
            ));
            self.close_region(self.last_end, sink);
        }
    }

    /// Settle what sort of list an undecided `=over` is, given the text of its
    /// first paragraph if that is an `=item`.
    fn decide_over<'a, S: Sink<'a>>(&mut self, item: Option<&[u8]>, sink: &mut S) {
        let Some(Region::Over { indent, start }) = self.regions.last_mut() else {
            return;
        };
        let (indent, start) = (indent.take(), *start);
        self.regions.pop();
        self.regions.push(match item.map(ItemLine::first) {
            None => {
                sink.start_quote(indent, start);
                Region::BlockQuote
            }
            Some(ItemLine::Text) => {
                sink.start_definition_list(indent, start);
                Region::DefinitionList { items: 0 }
            }
            Some(line) => {
                let ordered = line == ItemLine::Number;
                sink.start_list(ordered, indent, start);
                Region::List { ordered, items: 0 }
            }
        });
    }

    fn item<'a, S: Sink<'a>>(
        &mut self,
        text: &'a [u8],
        text_start: usize,
        span: Span,
        sink: &mut S,
    ) {
        if !self.in_over() {
            sink.diagnostic(warning(span, "pod::stray-item", "=item without =over"));
            self.regions.push(Region::Over {
                indent: None,
                start: span.start,
            });
        }
        self.decide_over(Some(text), sink);

        match self.regions.last_mut() {
            Some(Region::List { ordered, items }) => {
                *items += 1;
                let (ordered, number) = (*ordered, *items);
                if number > 1 {
                    sink.end_item(self.last_end);
                }
                let (marker, rest) = text.split_at(marker_len(ordered, text));
                let is_expected = if ordered {
                    digits(marker) == number.to_string().as_bytes()
                } else {
                    text.is_empty() || !marker.is_empty()
                };
                if !is_expected {
                    let expected = if ordered {
                        number.to_string()
                    } else {
                        "*".into()
                    };
                    sink.diagnostic(warning(
                        span,
                        "pod::unexpected-item",
                        format!("expected \"=item {expected}\""),
                    ));
                }
                let (rest, rest_start) = trim(rest, text_start + marker.len());
                let marker = String::from_utf8_lossy(marker);
                sink.start_item(marker, !rest.is_empty(), span.start);
                if !rest.is_empty() {
                    self.paragraph(rest, rest_start, sink);
                }
            }
            Some(Region::DefinitionList { items }) => {
                *items += 1;
                if *items > 1 {
                    sink.end_description(self.last_end);
                }
                sink.start_term(span.start);
                self.inlines(text, text_start, sink);
                sink.end_term(span.end);
            }
            _ => {
                sink.diagnostic(warning(
                    span,
                    "pod::unexpected-item",
                    "=item in an =over that doesn't start with one; read as a paragraph",
                ));
                if !text.is_empty() {
                    self.paragraph(text, text_start, sink);
                }
            }
        }
    }

    fn begin<'a, S: Sink<'a>>(
        &mut self,
        is_for: bool,
        text: &'a [u8],
        text_start: usize,
        span: Span,
        sink: &mut S,
    ) {
        let target_len = text.iter().take_while(|&&b| !is_space(b)).count();
        let (target, rest) = text.split_at(target_len);
        let (rest, rest_start) = trim(rest, text_start + target_len);
        if target.is_empty() {
            let command = if is_for { "=for" } else { "=begin" };
            sink.diagnostic(warning(
                span,
                "pod::missing-format",
                format!("{command} without a format name"),
            ));
            return;
        }
        let format = self.encoding.decode(target, text_start, sink);
        let is_pod = target.starts_with(b":") || target.starts_with(b"!:");
        match (is_pod, is_for) {
            (false, true) => {
                let content = self.source(rest, rest_start, sink);
                sink.for_data(format, content, span);
            }
            (false, false) => {
                let parameter = self.words(rest, rest_start, sink).into_owned();
                self.regions.push(Region::Data(Box::new(DataRegion {
                    format: format.into_owned(),
                    parameter,
                    start: span.start,
                    end: span.end,
                    nested: Vec::new(),
                    open: false,
                    reported: false,
                })));
            }
            (true, true) => {
                sink.start_region(format, "".into(), true, span.start);
                if !rest.is_empty() {
                    self.paragraph(rest, rest_start, sink);
                }
                sink.end_region(span.end);
            }
            (true, false) => {
                self.pod_regions.push(self.regions.len());
                self.regions.push(Region::Pod {
                    format: format.to_string(),
                });
                let parameter = self.words(rest, rest_start, sink);
                sink.start_region(format, parameter, false, span.start);
            }
        }
    }

    fn end<'a, S: Sink<'a>>(
        &mut self,
        text: &'a [u8],
        text_start: usize,
        span: Span,
        sink: &mut S,
    ) {
        let name = self.encoding.decode(text, text_start, sink);
        let encloses =
            |&i: &usize| matches!(&self.regions[i], Region::Pod { format } if *format == name);
        if self.pod_regions.last().is_some_and(encloses) {
            self.close_overs(span, sink);
            self.close_region(span.end, sink);
            return;
        }
        self.decide_over(None, sink);
        sink.diagnostic(warning(
            span,
            "pod::stray-end",
            "=end doesn't match the open =begin",
        ));
        if !text.is_empty() {
            self.kept_command(b"end", text, span, sink);
        }
    }

    /// Handle a paragraph inside a `=begin format` region.
    fn data_paragraph<'a, S: Sink<'a>>(&mut self, para: Para, bytes: &'a [u8], sink: &mut S) {
        let source = self.source(bytes, para.start, sink);
        let Some(Region::Data(data)) = self.regions.last_mut() else {
            return;
        };
        let command = command_name(bytes);
        let argument = command.map_or("", |name| trim_spaces(&source[1 + name.len()..]));
        match command {
            Some(b"pod") => {
                ignored_text(bytes, "pod", para.start, sink);
                return;
            }
            Some(b"end") => {
                if data.nested.last().is_some_and(|format| format == argument) {
                    data.nested.pop();
                } else if data.nested.is_empty() && data.format == argument {
                    self.close_region(para.end, sink);
                    return;
                } else {
                    sink.diagnostic(warning(
                        Span::new(para.start, para.end),
                        "pod::stray-end",
                        "=end doesn't match the open =begin",
                    ));
                }
            }
            Some(b"begin") => {
                if let Some(format) = first_word(argument) {
                    data.nested.push(format.to_string());
                }
            }
            _ => {}
        }
        data.paragraph(source, para.start, para.end, para.blank_lines_before, sink);
    }

    fn close_region<'a, S: Sink<'a>>(&mut self, end: usize, sink: &mut S) {
        self.decide_over(None, sink);
        match self.regions.pop() {
            Some(Region::List { items, .. }) => {
                if items > 0 {
                    sink.end_item(self.last_end);
                }
                sink.end_list(end);
            }
            Some(Region::DefinitionList { items }) => {
                if items > 0 {
                    sink.end_description(self.last_end);
                }
                sink.end_definition_list(end);
            }
            Some(Region::BlockQuote) => sink.end_quote(end),
            Some(Region::Pod { .. }) => {
                self.pod_regions.pop();
                sink.end_region(end);
            }
            Some(Region::Data(mut data)) => {
                if !data.reported {
                    data.start_part(data.start, sink);
                }
                data.end = end;
                data.end_part(sink);
            }
            Some(Region::Over { .. }) | None => {}
        }
    }
}

impl DataRegion {
    fn start_part<'a, S: Sink<'a>>(&mut self, at: usize, sink: &mut S) {
        self.open = true;
        self.reported = true;
        sink.start_data(&self.format, &self.parameter, at);
    }

    fn end_part<'a, S: Sink<'a>>(&mut self, sink: &mut S) {
        if std::mem::take(&mut self.open) {
            sink.end_data(self.end);
        }
    }

    fn paragraph<'a, S: Sink<'a>>(
        &mut self,
        text: Cow<'a, str>,
        start: usize,
        end: usize,
        blank_lines_before: usize,
        sink: &mut S,
    ) {
        if self.open {
            sink.literal("\n".repeat(blank_lines_before.max(1) + 1).into());
        } else {
            let at = if self.reported { start } else { self.start };
            self.start_part(at, sink);
        }
        sink.literal(text);
        self.end = end;
    }
}

/// Decides how to decode the document.
///
/// As in Pod::Simple, whichever comes first settles it: a byte order mark, an
/// `=encoding`, or non-ASCII text, which is then examined. Text outside POD
/// doesn't count, so until then it is examined separately.
#[derive(Default)]
struct Encoding {
    pod: Option<Charset>,
    code: Option<Charset>,
    /// The [`canonical`] name that was declared.
    declared: Option<String>,
    /// A byte order mark or POD text outside ASCII has settled the encoding.
    settled: bool,
    /// The input is text that is already decoded.
    is_text: bool,
    warned: bool,
}

impl Encoding {
    /// The charset for POD text at `start`.
    fn settle<'a, S: Sink<'a>>(&mut self, bytes: &[u8], start: usize, sink: &mut S) -> Charset {
        if bytes.is_ascii() {
            return self.pod.unwrap_or(Charset::Utf8);
        }
        self.settled = true;
        let charset = *self
            .pod
            .get_or_insert_with(|| Charset::detect(bytes).unwrap_or(Charset::Utf8));
        let problem = match charset {
            Charset::Utf8 if std::str::from_utf8(bytes).is_err() => {
                Some(("pod::invalid-utf8", "invalid UTF-8, read as CP-1252"))
            }
            Charset::Bytes => Some((
                "pod::undecoded-text",
                "text in an encoding that can't be decoded, read as Latin-1",
            )),
            _ if charset.has_undefined(bytes) => Some((
                "pod::undefined-byte",
                "bytes that the encoding leaves undefined, read as U+F7xx",
            )),
            _ => None,
        };
        if let Some((code, message)) = problem
            && !std::mem::replace(&mut self.warned, true)
        {
            sink.diagnostic(warning(
                Span::new(start, start + bytes.len()),
                code,
                message,
            ));
        }
        charset
    }

    fn decode<'a, S: Sink<'a>>(
        &mut self,
        bytes: &'a [u8],
        start: usize,
        sink: &mut S,
    ) -> Cow<'a, str> {
        self.settle(bytes, start, sink).decode(bytes)
    }

    /// Decode text outside POD.
    fn decode_code<'a>(&mut self, bytes: &'a [u8]) -> Cow<'a, str> {
        if self.pod.is_none() && self.code.is_none() {
            self.code = Charset::detect(bytes);
        }
        self.pod
            .or(self.code)
            .unwrap_or(Charset::Utf8)
            .decode(bytes)
    }

    /// Handle an `=encoding`. Returns the name to report, or `None` if the
    /// declaration comes too late to have an effect. It might be true, but the
    /// document will be written as UTF-8 or in the encoding declared first, and
    /// then keeping it would make other readers garble the text.
    fn declare<'a, S: Sink<'a>>(
        &mut self,
        name: &'a str,
        span: Span,
        sink: &mut S,
    ) -> Option<Cow<'a, str>> {
        let canonical = canonical(name);
        let charset = Charset::named(&canonical);
        let is_unknown = matches!(charset, Charset::Bytes);
        if is_unknown && canonical != "ascii" {
            sink.diagnostic(warning(
                span,
                "pod::unsupported-encoding",
                format!("can't decode {name:?}"),
            ));
        }
        match &self.declared {
            Some(first) if *first != canonical => {
                sink.diagnostic(warning(
                    span,
                    "pod::contradictory-encoding",
                    format!("ignored: the document already declared {first:?}"),
                ));
                return None;
            }
            Some(_) => {}
            None if self.settled && !charset.is_utf8() => {
                sink.diagnostic(warning(
                    span,
                    "pod::late-encoding",
                    "ignored: a byte order mark or earlier text already settled the encoding",
                ));
                return None;
            }
            None => {
                self.declared = Some(canonical);
                if !self.settled && !self.is_text {
                    self.pod = Some(charset);
                }
            }
        }
        // Decoded text can't be written back in an encoding this crate lacks.
        Some(if self.is_text && is_unknown {
            "utf8".into()
        } else {
            name.into()
        })
    }
}

pub(crate) fn is_encoding_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_graphic())
}

fn unify_newlines(s: Cow<'_, str>) -> Cow<'_, str> {
    if s.contains('\r') {
        Cow::Owned(s.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        s
    }
}

/// Trim only what POD counts as whitespace.
pub(crate) fn trim_spaces(s: &str) -> &str {
    s.trim_matches([' ', '\t', '\n', '\r'])
}

pub(crate) fn first_word(s: &str) -> Option<&str> {
    s.split([' ', '\t', '\n', '\r'])
        .find(|word| !word.is_empty())
}

/// The name of the command that starts `line`, if one does.
pub(crate) fn command_name(line: &[u8]) -> Option<&[u8]> {
    let rest = line.strip_prefix(b"=")?;
    if !rest.first()?.is_ascii_alphabetic() {
        return None;
    }
    let len = rest
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric())
        .count();
    rest.get(len)
        .is_none_or(|&b| is_space(b))
        .then(|| &rest[..len])
}

/// What the text after `=item` says about its list.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ItemLine {
    /// `*`, `* text`, or nothing.
    Bullet,
    /// A number, with or without a period, and nothing else.
    Number,
    Text,
}

impl ItemLine {
    pub fn classify(text: &[u8]) -> Self {
        match text {
            [] | [b'*'] => ItemLine::Bullet,
            [b'*', next, ..] if is_space(*next) => ItemLine::Bullet,
            _ => {
                let number = digits(text);
                if !number.is_empty() && number.iter().all(u8::is_ascii_digit) {
                    ItemLine::Number
                } else {
                    ItemLine::Text
                }
            }
        }
    }

    /// Like `classify`, for the first item of a list: numbering starts at 1,
    /// so any other number is text.
    pub fn first(text: &[u8]) -> Self {
        match ItemLine::classify(text) {
            ItemLine::Number if digits(text) != b"1" => ItemLine::Text,
            line => line,
        }
    }
}

/// The length of the marker in an `=item` that isn't the first of its list.
/// Other text, like a number in a bullet list, is the item's text, as in
/// Pod::Simple.
pub(crate) fn marker_len(ordered: bool, text: &[u8]) -> usize {
    match (ordered, ItemLine::classify(text)) {
        (true, ItemLine::Number) => text.len(),
        (false, ItemLine::Bullet) => text.len().min(1),
        _ => 0,
    }
}

fn digits(marker: &[u8]) -> &[u8] {
    marker.strip_suffix(b".").unwrap_or(marker)
}

/// perlpodspec's `m/\A(\d*\.)?\d+\z/`.
fn is_indent(text: &[u8]) -> bool {
    let fraction = match text.iter().position(|&b| b == b'.') {
        Some(i) if text[..i].iter().all(u8::is_ascii_digit) => &text[i + 1..],
        Some(_) => return false,
        None => text,
    };
    !fraction.is_empty() && fraction.iter().all(u8::is_ascii_digit)
}

/// `bytes` without surrounding whitespace, and the offset where that starts,
/// given the offset of `bytes`.
fn trim(bytes: &[u8], start: usize) -> (&[u8], usize) {
    let lead = bytes.iter().take_while(|&&b| is_space(b)).count();
    let bytes = &bytes[lead..];
    let tail = bytes.iter().rev().take_while(|&&b| is_space(b)).count();
    (&bytes[..bytes.len() - tail], start + lead)
}

/// Note text that perlpodspec says to ignore.
fn ignored_text<'a, S: Sink<'a>>(command: &[u8], name: &str, start: usize, sink: &mut S) {
    let (text, text_start) = trim(&command[1 + name.len()..], start + 1 + name.len());
    if !text.is_empty() {
        sink.diagnostic(Diagnostic {
            span: Span::new(text_start, text_start + text.len()),
            severity: Severity::Info,
            message: format!(
                "text after ={name} is ignored: {:?}",
                String::from_utf8_lossy(text)
            ),
            code: "pod::ignored-text",
        });
    }
}

/// Builds the tree: constructs under construction are on a stack, and each is
/// added to the one containing it when it ends.
pub(crate) struct Builder {
    frames: Vec<Frame>,
    /// The content, start, and format and parameter of a literal block.
    literal: String,
    literal_start: usize,
    data: (String, String),
    diagnostics: Vec<Diagnostic>,
}

struct Frame {
    container: Container,
    start: usize,
    blocks: Vec<Block>,
    inlines: Vec<Inline>,
}

/// What is known about a construct when it starts.
enum Container {
    Document,
    /// A paragraph, or inlines parsed on their own.
    Inlines,
    Heading(u32),
    List {
        ordered: bool,
        indent: Option<String>,
        items: Vec<ListItem>,
    },
    Item {
        marker: String,
        inline: bool,
    },
    DefinitionList {
        indent: Option<String>,
        items: Vec<DefinitionItem>,
    },
    /// Holds the term once that is complete.
    Definition(Vec<Inline>),
    BlockQuote(Option<String>),
    Region {
        format: String,
        parameter: String,
        is_for: bool,
    },
    Format {
        brackets: usize,
    },
    Link {
        target: String,
        has_text: bool,
        brackets: usize,
    },
}

impl Builder {
    pub fn new() -> Self {
        let mut builder = Builder {
            frames: Vec::new(),
            literal: String::new(),
            literal_start: 0,
            data: Default::default(),
            diagnostics: Vec::new(),
        };
        builder.open(Container::Document, 0);
        builder
    }

    pub fn finish(mut self, end: usize) -> (PodDoc, Vec<Diagnostic>) {
        let doc = PodDoc {
            blocks: std::mem::take(&mut self.top().blocks),
            span: Span::new(0, end),
        };
        (doc, self.diagnostics)
    }

    fn open(&mut self, container: Container, start: usize) {
        self.frames.push(Frame {
            container,
            start,
            blocks: Vec::new(),
            inlines: Vec::new(),
        });
    }

    fn top(&mut self) -> &mut Frame {
        self.frames
            .last_mut()
            .expect("starts and ends are balanced")
    }

    fn close(&mut self, end: usize) -> (Container, Vec<Block>, Vec<Inline>, Span) {
        let frame = self.frames.pop().expect("starts and ends are balanced");
        let span = Span::new(frame.start, end);
        (frame.container, frame.blocks, frame.inlines, span)
    }

    fn end_literal(&mut self, end: usize) -> (String, Span) {
        let content = std::mem::take(&mut self.literal);
        (content, Span::new(self.literal_start, end))
    }

    fn block(&mut self, block: Block) {
        self.top().blocks.push(block);
    }

    fn inline(&mut self, inline: Inline) {
        self.top().inlines.push(inline);
    }
}

impl<'a> Sink<'a> for Builder {
    fn start_paragraph(&mut self, at: usize) {
        self.open(Container::Inlines, at);
    }
    fn end_paragraph(&mut self, end: usize) {
        let (_, _, inlines, span) = self.close(end);
        self.block(Block::Paragraph { inlines, span });
    }
    fn start_heading(&mut self, level: u32, at: usize) {
        self.open(Container::Heading(level), at);
    }
    fn end_heading(&mut self, end: usize) {
        if let (Container::Heading(level), _, inlines, span) = self.close(end) {
            self.block(Block::Heading {
                level,
                inlines,
                span,
            });
        }
    }
    fn start_list(&mut self, ordered: bool, indent: Option<String>, at: usize) {
        let items = Vec::new();
        self.open(
            Container::List {
                ordered,
                indent,
                items,
            },
            at,
        );
    }
    fn end_list(&mut self, end: usize) {
        if let (
            Container::List {
                ordered,
                indent,
                items,
            },
            _,
            _,
            span,
        ) = self.close(end)
        {
            self.block(Block::List {
                ordered,
                indent,
                items,
                span,
            });
        }
    }
    fn start_item(&mut self, marker: Cow<'a, str>, inline: bool, at: usize) {
        let marker = marker.into_owned();
        self.open(Container::Item { marker, inline }, at);
    }
    fn end_item(&mut self, end: usize) {
        if let (Container::Item { marker, inline }, blocks, _, span) = self.close(end)
            && let Container::List { items, .. } = &mut self.top().container
        {
            items.push(ListItem {
                marker,
                inline,
                blocks,
                span,
            });
        }
    }
    fn start_definition_list(&mut self, indent: Option<String>, at: usize) {
        let items = Vec::new();
        self.open(Container::DefinitionList { indent, items }, at);
    }
    fn end_definition_list(&mut self, end: usize) {
        if let (Container::DefinitionList { indent, items }, _, _, span) = self.close(end) {
            self.block(Block::DefinitionList {
                indent,
                items,
                span,
            });
        }
    }
    fn start_term(&mut self, at: usize) {
        self.open(Container::Definition(Vec::new()), at);
    }
    fn end_term(&mut self, _end: usize) {
        let top = self.top();
        let inlines = std::mem::take(&mut top.inlines);
        if let Container::Definition(term) = &mut top.container {
            *term = inlines;
        }
    }
    fn end_description(&mut self, end: usize) {
        if let (Container::Definition(term), desc, _, span) = self.close(end)
            && let Container::DefinitionList { items, .. } = &mut self.top().container
        {
            items.push(DefinitionItem { term, desc, span });
        }
    }
    fn start_quote(&mut self, indent: Option<String>, at: usize) {
        self.open(Container::BlockQuote(indent), at);
    }
    fn end_quote(&mut self, end: usize) {
        if let (Container::BlockQuote(indent), blocks, _, span) = self.close(end) {
            self.block(Block::BlockQuote {
                indent,
                blocks,
                span,
            });
        }
    }
    fn start_region(
        &mut self,
        format: Cow<'a, str>,
        parameter: Cow<'a, str>,
        is_for: bool,
        at: usize,
    ) {
        self.open(
            Container::Region {
                format: format.into_owned(),
                parameter: parameter.into_owned(),
                is_for,
            },
            at,
        );
    }
    fn end_region(&mut self, end: usize) {
        if let (
            Container::Region {
                format,
                parameter,
                is_for,
            },
            blocks,
            _,
            span,
        ) = self.close(end)
        {
            self.block(Block::Region {
                format,
                parameter,
                is_for,
                blocks,
                span,
            });
        }
    }
    fn start_verbatim(&mut self, at: usize) {
        self.literal_start = at;
    }
    fn end_verbatim(&mut self, end: usize) {
        let (content, span) = self.end_literal(end);
        self.block(Block::CodeBlock { content, span });
    }
    fn start_data(&mut self, format: &str, parameter: &str, at: usize) {
        self.literal_start = at;
        self.data = (format.to_string(), parameter.to_string());
    }
    fn end_data(&mut self, end: usize) {
        let (content, span) = self.end_literal(end);
        let (format, parameter) = std::mem::take(&mut self.data);
        self.block(Block::RawBlock {
            format,
            parameter,
            content,
            span,
        });
    }
    fn start_non_pod(&mut self, at: usize) {
        self.literal_start = at;
    }
    fn end_non_pod(&mut self, end: usize) {
        let (content, span) = self.end_literal(end);
        self.block(Block::NonPod { content, span });
    }
    fn literal(&mut self, piece: Cow<'a, str>) {
        self.literal.push_str(&piece);
    }
    fn for_data(&mut self, format: Cow<'a, str>, content: Cow<'a, str>, span: Span) {
        self.block(Block::ForBlock {
            format: format.into_owned(),
            content: content.into_owned(),
            span,
        });
    }
    fn encoding(&mut self, encoding: Cow<'a, str>, span: Span) {
        let encoding = encoding.into_owned();
        self.block(Block::Encoding { encoding, span });
    }
    fn command(&mut self, name: Cow<'a, str>, text: Cow<'a, str>, span: Span) {
        self.block(Block::Command {
            name: name.into_owned(),
            text: text.into_owned(),
            span,
        });
    }
    fn text(&mut self, text: Cow<'a, str>, span: Span) {
        self.inline(Inline::Text(text.into_owned(), span));
    }
    fn entity(&mut self, name: Cow<'a, str>, span: Span) {
        self.inline(Inline::Entity(name.into_owned(), span));
    }
    fn start_format(&mut self, _code: FormatCode, brackets: usize, at: usize) {
        self.open(Container::Format { brackets }, at);
    }
    fn end_format(&mut self, code: FormatCode, end: usize) {
        if let (Container::Format { brackets }, _, inlines, span) = self.close(end) {
            self.inline(Inline::Format {
                code,
                brackets,
                inlines,
                span,
            });
        }
    }
    fn start_link(&mut self, target: Cow<'a, str>, has_text: bool, brackets: usize, at: usize) {
        self.open(
            Container::Link {
                target: target.into_owned(),
                has_text,
                brackets,
            },
            at,
        );
    }
    fn end_link(&mut self, end: usize) {
        if let (
            Container::Link {
                target,
                has_text,
                brackets,
            },
            _,
            inlines,
            span,
        ) = self.close(end)
        {
            self.inline(Inline::Link {
                text: has_text.then_some(inlines),
                target,
                brackets,
                span,
            });
        }
    }

    fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }
}

pub(crate) fn parse(input: &[u8]) -> (PodDoc, Vec<Diagnostic>) {
    run(Machine::new(), input)
}

/// Parse text that is already decoded, so that its encoding isn't in question
/// and an `=encoding` only tells how to write it.
///
/// If this crate can't write the encoding, the tree declares `utf8` instead.
pub fn parse_text(input: &str) -> (PodDoc, Vec<Diagnostic>) {
    run(Machine::for_text(), input.as_bytes())
}

fn run(mut machine: Machine, input: &[u8]) -> (PodDoc, Vec<Diagnostic>) {
    let window = Window::complete(input);
    let mut builder = Builder::new();
    while machine.step(window, &mut builder) {}
    builder.finish(input.len())
}

/// Parse the formatting codes in the text of one paragraph.
pub fn parse_inline(text: &str) -> Vec<Inline> {
    build_inlines(text, false)
}

/// Parse part of a link's target, where a nested link isn't one.
pub(crate) fn parse_link_part(text: &str) -> Vec<Inline> {
    build_inlines(text, true)
}

fn build_inlines(text: &str, in_link: bool) -> Vec<Inline> {
    let src = Source {
        bytes: text.as_bytes(),
        base: 0,
        charset: Charset::Utf8,
    };
    let mut builder = Builder::new();
    parse_inlines(src, in_link, &mut builder);
    std::mem::take(&mut builder.top().inlines)
}
