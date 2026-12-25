//! Streaming POD writer.
//!
//! Each paragraph goes to the sink when it ends; the only text held back is the
//! paragraph being written, because whether it needs protecting from being read
//! as a command or list marker depends on all of it. Literal text goes out as it
//! comes.

use std::io::{self, Write};

use crate::charset::{Charset, canonical};
use crate::events::Event;
use crate::parse::{ItemLine, command_name, first_word, is_encoding_name, marker_len, trim_spaces};

/// Writes a document given its events.
///
/// Text is escaped only where it would otherwise be read as markup, so writing
/// what was parsed keeps literal `<` and `>` as they were.
///
/// Output is in the encoding that an [`Event::Encoding`] declares, or UTF-8
/// without one. A declaration that would be false is left out: one that comes
/// after non-ASCII text without being UTF-8, or that contradicts an earlier one.
///
/// Code before the first declaration has to be written before that is known. If
/// it isn't ASCII, it is written as UTF-8, and [`Writer::error`] tells if the
/// declaration then names something else. `PodDoc::emit` looks ahead instead.
pub struct Writer<W: Write> {
    sink: W,
    error: Option<io::Error>,
    sink_failed: bool,
    charset: Charset,
    force_utf8: bool,
    /// The canonical name of the encoding declared.
    declared: Option<String>,
    /// How to write code before the first declaration, if that was looked up.
    code_charset: Option<Charset>,
    /// Non-ASCII code was written as UTF-8 for not knowing better.
    guessed_code: bool,
    /// The declarations that were left out or replaced.
    changed_encodings: Vec<String>,
    /// Non-ASCII POD text has been written.
    seen_non_ascii: bool,
    literal: Option<Literal>,
    /// What would close the regions around raw data that opens a region without
    /// ending it. At the end of the document they are better left open, since
    /// that data can only have been read there; before anything else they have to
    /// be closed.
    unclosed: Option<String>,
    /// The paragraph being written.
    out: String,
    regions: Vec<Region>,
    codes: Vec<OpenCode>,
    /// The kind of paragraph being written, and where its text starts in `out`.
    para: Option<(Para, usize)>,
    /// An `=item` whose text may follow on the same line.
    open_item: bool,
    /// The last block was verbatim, so another would merge with it.
    after_verbatim: bool,
    /// The number of literal `>` at the end of `out` if whitespace precedes
    /// them: enough of these would close a code like `C<< x >>`.
    closers: Option<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum Para {
    Plain,
    Heading,
    /// The text of an `=item` with no marker.
    BareItem,
    /// The text after an `=item *`, or after `=for :format`.
    Continued,
    /// A term; `first` if it decides what sort of list this is.
    Term {
        first: bool,
    },
}

enum Region {
    List { ordered: bool, items: usize },
    DefinitionList { items: usize },
    BlockQuote,
    Begin { format: String },
    For,
}

struct OpenCode {
    brackets: usize,
    /// For a link, its target.
    target: Option<String>,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Self::with_capacity(sink, 4096)
    }

    /// Like [`Writer::new`], but reserves `capacity` bytes for the paragraph
    /// buffer.
    pub fn with_capacity(sink: W, capacity: usize) -> Self {
        let mut out = String::with_capacity(capacity);
        out.push_str("=pod\n\n");
        Writer {
            sink,
            error: None,
            sink_failed: false,
            charset: Charset::Utf8,
            force_utf8: false,
            declared: None,
            code_charset: None,
            guessed_code: false,
            changed_encodings: Vec::new(),
            seen_non_ascii: false,
            literal: None,
            unclosed: None,
            out,
            regions: Vec::new(),
            codes: Vec::new(),
            para: None,
            open_item: false,
            after_verbatim: false,
            closers: None,
        }
    }

    /// Write UTF-8, whatever encoding is declared.
    pub fn force_utf8(mut self) -> Self {
        self.force_utf8 = true;
        self
    }

    /// Write code before the first declaration in this charset.
    #[cfg(feature = "writer-builder")]
    pub(crate) fn code_charset(mut self, charset: Charset) -> Self {
        self.code_charset = Some(charset);
        self
    }

    /// The declarations that were left out or replaced because they would have
    /// been false.
    #[cfg(all(feature = "rescribe", feature = "writer-builder"))]
    pub(crate) fn take_changed_encodings(&mut self) -> Vec<String> {
        std::mem::take(&mut self.changed_encodings)
    }

    /// The first error. If the sink returned it, nothing is written after it. It
    /// is `InvalidData` if the output is in two encodings, or if literal text has
    /// characters outside the declared one, which are written as `?`.
    pub fn error(&self) -> Option<&io::Error> {
        self.error.as_ref()
    }

    /// Write the closing `=cut` and return the sink.
    pub fn finish(mut self) -> W {
        self.end_item_line();
        self.out.push_str("=cut\n");
        self.flush();
        self.sink
    }

    fn flush(&mut self) {
        let is_code = matches!(
            &self.literal,
            Some(Literal {
                kind: LiteralKind::Code,
                ..
            })
        );
        let mut charset = self.charset;
        if !self.out.is_ascii() {
            self.seen_non_ascii |= !is_code;
            if is_code && self.declared.is_none() {
                self.guessed_code |= self.code_charset.is_none();
                charset = self.code_charset.unwrap_or(charset);
            }
        }
        let (bytes, lossy) = charset.encode(&self.out);
        if lossy {
            invalid_data(
                &mut self.error,
                "literal text doesn't fit the declared encoding",
            );
        }
        if !self.sink_failed
            && let Err(error) = self.sink.write_all(&bytes)
        {
            self.sink_failed = true;
            self.error.get_or_insert(error);
        }
        self.out.clear();
    }

    fn end_item_line(&mut self) {
        if std::mem::take(&mut self.open_item) {
            self.out.push_str("\n\n");
        }
    }

    pub fn write_event(&mut self, event: Event<'_>) {
        let closes_region = matches!(
            event,
            Event::EndList
                | Event::EndListItem
                | Event::EndDefinitionList
                | Event::EndDefinitionDesc
                | Event::EndBlockQuote
                | Event::EndRegion
        );
        if !closes_region && let Some(closing) = self.unclosed.take() {
            self.out.push_str(&closing);
        }
        match event {
            Event::Text(s) => self.text(&s),
            Event::Literal(s) => self.write_literal(&s),
            Event::EndCodeBlock | Event::EndRawBlock | Event::EndNonPod => {
                self.end_literal();
                self.flush();
                self.literal = None;
            }
            Event::Entity(name) => {
                self.out.push_str("E<");
                self.out.push_str(&name);
                self.out.push('>');
                self.closers = None;
            }
            Event::StartFormat { code, brackets } => self.open_code(code.letter(), brackets, None),
            Event::EndFormat { .. } => self.close_code(),
            Event::StartLink {
                target,
                has_text,
                brackets,
            } => {
                self.open_code('L', brackets, Some(target.into_owned()));
                if !has_text {
                    self.write_target();
                }
            }
            Event::EndLink => {
                if self.codes.last().is_some_and(|code| code.target.is_some()) {
                    self.out.push('|');
                    self.write_target();
                }
                self.close_code();
            }
            Event::StartParagraph => {
                let para = if std::mem::take(&mut self.open_item) {
                    self.out.push(' ');
                    if self.out.ends_with("=item ") {
                        Para::BareItem
                    } else {
                        Para::Continued
                    }
                } else if matches!(self.regions.last(), Some(Region::For)) {
                    Para::Continued
                } else {
                    Para::Plain
                };
                self.para = Some((para, self.out.len()));
            }
            Event::EndParagraph | Event::EndHeading | Event::EndDefinitionTerm => self.end_para(),
            block => {
                self.end_item_line();
                let after_verbatim = std::mem::take(&mut self.after_verbatim);
                let start = self.out.len();
                self.block(block, after_verbatim);
                if closes_region && let Some(closing) = &mut self.unclosed {
                    closing.push_str(&self.out[start..]);
                    self.out.truncate(start);
                }
                if self.para.is_none() && !self.open_item {
                    self.flush();
                }
            }
        }
    }

    fn block(&mut self, event: Event<'_>, after_verbatim: bool) {
        match event {
            Event::StartHeading { level } => {
                self.out.push_str(&format!("=head{level} "));
                self.para = Some((Para::Heading, self.out.len()));
            }
            Event::StartList { ordered, indent } => {
                self.over(indent.as_deref());
                self.regions.push(Region::List { ordered, items: 0 });
            }
            Event::StartDefinitionList { indent } => {
                self.over(indent.as_deref());
                self.regions.push(Region::DefinitionList { items: 0 });
            }
            Event::StartBlockQuote { indent } => {
                self.over(indent.as_deref());
                self.regions.push(Region::BlockQuote);
            }
            Event::StartListItem { marker, inline } => self.item(&marker, inline),
            Event::StartDefinitionTerm => {
                let mut first = false;
                if let Some(Region::DefinitionList { items }) = self.regions.last_mut() {
                    first = *items == 0;
                    *items += 1;
                }
                self.out.push_str("=item ");
                self.para = Some((Para::Term { first }, self.out.len()));
            }
            Event::EndList | Event::EndDefinitionList | Event::EndBlockQuote => {
                self.regions.pop();
                self.out.push_str("=back\n\n");
            }
            Event::StartRegion {
                format,
                parameter,
                is_for,
            } => {
                if is_for {
                    self.out.push_str(&format!("=for {format} "));
                    self.regions.push(Region::For);
                } else {
                    self.begin(&format, &parameter);
                    self.regions.push(Region::Begin {
                        format: format.into_owned(),
                    });
                }
            }
            Event::EndRegion => match self.regions.pop() {
                Some(Region::Begin { format }) => {
                    self.out.push_str(&format!("=end {format}\n\n"));
                }
                _ => self.out.push_str("\n\n"),
            },
            Event::StartCodeBlock => {
                if after_verbatim {
                    self.out.push_str("=pod\n\n");
                }
                self.start_literal(LiteralKind::Verbatim { indent: None });
                self.after_verbatim = after_verbatim;
            }
            Event::StartRawBlock { format, parameter } => self.start_data(&format, &parameter),
            Event::StartNonPod => {
                self.out.push_str("=cut\n\n");
                self.flush();
                self.start_literal(LiteralKind::Code);
            }
            Event::ForBlock { format, content } => {
                let needs_region = content.starts_with([' ', '\t'])
                    || content.split('\n').any(|line| {
                        trim_spaces(line).is_empty()
                            || command_name(line.as_bytes()) == Some(b"cut")
                    });
                if needs_region && !content.is_empty() {
                    self.start_data(&format, "");
                    self.write_literal(&content);
                    self.end_literal();
                    self.literal = None;
                } else {
                    let format = data_format(&format);
                    self.out.push_str(&format!("=for {format} {content}\n\n"));
                }
            }
            Event::Encoding { encoding } => {
                if !self.encoding(&encoding) {
                    self.after_verbatim = after_verbatim;
                }
            }
            Event::Command { name, text } => {
                self.out.push_str(&format!("={name} {text}\n\n"));
            }
            _ => {}
        }
    }

    fn over(&mut self, indent: Option<&str>) {
        match indent {
            Some(indent) => self.out.push_str(&format!("=over {indent}\n\n")),
            None => self.out.push_str("=over\n\n"),
        }
    }

    fn begin(&mut self, format: &str, parameter: &str) {
        let space = if parameter.is_empty() { "" } else { " " };
        self.out
            .push_str(&format!("=begin {format}{space}{parameter}\n\n"));
    }

    /// Returns whether the declaration was written.
    fn encoding(&mut self, name: &str) -> bool {
        self.flush();
        if !is_encoding_name(name) {
            self.changed_encodings.push(name.to_string());
            return false;
        }
        let mut name = name;
        let mut canonical = canonical(name);
        if self.force_utf8 && canonical != "utf8" {
            self.changed_encodings.push(name.to_string());
            name = "utf8";
            canonical = "utf8".into();
        }
        let charset = Charset::named(&canonical);
        let is_false = match &self.declared {
            Some(declared) => *declared != canonical,
            None => self.seen_non_ascii && !charset.is_utf8(),
        };
        if is_false {
            self.changed_encodings.push(name.to_string());
            return false;
        }
        if self.guessed_code && !charset.is_utf8() {
            invalid_data(
                &mut self.error,
                "code before the declaration was written as UTF-8",
            );
        }
        self.out.push_str(&format!("=encoding {name}\n\n"));
        self.declared = Some(canonical);
        self.charset = charset;
        true
    }

    fn start_data(&mut self, format: &str, parameter: &str) {
        let format = data_format(format);
        self.begin(format, parameter);
        self.start_literal(LiteralKind::Data(Data {
            format: format.to_string(),
            nested: Vec::new(),
            in_code: false,
            begin_without_format: false,
            end: None,
        }));
    }

    /// Start an item. The first one decides what sort of list this is, so its
    /// marker has to agree.
    fn item(&mut self, marker: &str, inline: bool) {
        let mut line = marker.to_string();
        if let Some(Region::List { ordered, items }) = self.regions.last_mut() {
            *items += 1;
            let agrees = if *items > 1 {
                marker_len(*ordered, marker.as_bytes()) == marker.len()
            } else {
                match ItemLine::first(marker.as_bytes()) {
                    ItemLine::Number => *ordered,
                    ItemLine::Bullet => !*ordered && !(inline && marker.is_empty()),
                    ItemLine::Text => false,
                }
            };
            if !agrees {
                line = if *ordered {
                    format!("{items}.")
                } else {
                    "*".into()
                };
            }
        }
        self.out.push_str("=item");
        if !line.is_empty() {
            self.out.push(' ');
            self.out.push_str(&line);
        }
        if inline && (line.is_empty() || line == "*") {
            self.open_item = true;
        } else {
            self.out.push_str("\n\n");
        }
    }

    fn end_para(&mut self) {
        while !self.codes.is_empty() {
            self.close_code();
        }
        let Some((para, start)) = self.para.take() else {
            return;
        };
        let ordered = matches!(
            self.regions.last(),
            Some(Region::List { ordered: true, .. })
        );
        let text = &self.out.as_bytes()[start..];
        let misread = match para {
            Para::Plain => matches!(text, [b' ', ..]) || command_name(text).is_some(),
            Para::BareItem => marker_len(ordered, text) > 0,
            Para::Term { first: true } => ItemLine::first(text) != ItemLine::Text,
            Para::Heading | Para::Continued | Para::Term { first: false } => false,
        };
        if misread {
            // An escape for the first character reads back as text. `Z<>` would
            // stay in the tree, so it is only for an empty term.
            match text.first() {
                Some(&first) => {
                    let escape = format!("E<{first}>");
                    self.out.replace_range(start..=start, &escape);
                }
                None => self.out.push_str("Z<>"),
            }
        }
        self.closers = None;
        if para == Para::Plain {
            if self.out.len() == start {
                return;
            }
            self.after_verbatim = false;
        }
        if para != Para::Continued || !matches!(self.regions.last(), Some(Region::For)) {
            self.out.push_str("\n\n");
        }
        self.flush();
    }

    fn open_code(&mut self, letter: char, brackets: usize, target: Option<String>) {
        let brackets = brackets.max(1);
        self.out.push(letter);
        self.out.extend(std::iter::repeat_n('<', brackets));
        self.closers = None;
        if brackets > 1 {
            self.out.push(' ');
        }
        self.codes.push(OpenCode { brackets, target });
    }

    fn close_code(&mut self) {
        if let Some(code) = self.codes.pop() {
            if code.brackets > 1 {
                self.out.push(' ');
            }
            self.out.extend(std::iter::repeat_n('>', code.brackets));
            self.closers = None;
        }
    }

    fn write_target(&mut self) {
        if let Some(target) = self.codes.last_mut().and_then(|code| code.target.take()) {
            for c in target.chars() {
                self.push_char(c);
            }
        }
    }

    fn text(&mut self, s: &str) {
        let (closer, in_link_text) = self
            .codes
            .last()
            .map_or((0, false), |code| (code.brackets, code.target.is_some()));
        for c in s.chars() {
            match c {
                ' ' | '\n' | '\r' | '\t' => {
                    self.protect_opener();
                    self.out.push(' ');
                    self.closers = Some(0);
                    continue;
                }
                '>' => {
                    let run = self.closers.map(|n| n + 1);
                    if closer == 1 || (closer > 1 && run == Some(closer)) {
                        self.out.push_str("E<gt>");
                        self.closers = None;
                    } else {
                        self.out.push('>');
                        self.closers = run;
                    }
                    continue;
                }
                '<' if self.out.ends_with(|c: char| c.is_ascii_uppercase()) => {
                    self.out.push_str("E<lt>");
                }
                '|' if in_link_text => self.out.push_str("E<verbar>"),
                c => self.push_char(c),
            }
            self.closers = None;
        }
    }

    /// Push a character of text, where an escape works.
    fn push_char(&mut self, c: char) {
        if self.charset.can_encode(c) {
            self.out.push(c);
        } else {
            self.out.push_str(&format!("E<0x{:X}>", u32::from(c)));
        }
    }

    /// Before whitespace: `B<` and a literal `<` would together read as the
    /// opening of `B<< x >>`.
    fn protect_opener(&mut self) {
        let before = self.out.trim_end_matches('<');
        let run = self.out.len() - before.len();
        if run > 1 && before.ends_with(|c: char| c.is_ascii_uppercase()) {
            self.out.pop();
            self.out.push_str("E<lt>");
        }
    }
}

fn invalid_data(error: &mut Option<io::Error>, message: &str) {
    error.get_or_insert_with(|| io::Error::new(io::ErrorKind::InvalidData, message));
}

/// A name that `=begin` and `=for` take as that of a data format.
fn data_format(format: &str) -> &str {
    let mut format = first_word(format).unwrap_or_default();
    while let Some(rest) = format.strip_prefix(':').or(format.strip_prefix("!:")) {
        format = rest;
    }
    if format.is_empty() { "text" } else { format }
}

/// Literal text being written, line by line.
struct Literal {
    kind: LiteralKind,
    /// Whether a non-blank line has been written.
    started: bool,
    /// Whether the next piece starts a line.
    at_line_start: bool,
    /// Whether that line starts a paragraph.
    after_blank: bool,
    /// What followed the last non-blank line. It is written only if another one
    /// follows, so blank lines around the content don't add up.
    blank: String,
}

enum LiteralKind {
    /// `indent` tells whether every line gets indented, once that is known.
    Verbatim {
        indent: Option<bool>,
    },
    Code,
    Data(Data),
}

/// Tracks the commands in raw data as a parser would, so that the data can't end
/// its own region.
struct Data {
    format: String,
    /// Formats of the regions open inside the data.
    nested: Vec<String>,
    /// After a `=cut` inside a nested region.
    in_code: bool,
    /// The paragraph is a `=begin` whose format has to be on the next line.
    begin_without_format: bool,
    /// The paragraph is, so far, an `=end` for this format, whose line starts at
    /// this offset of `out`.
    end: Option<(usize, String)>,
}

impl Data {
    /// Take note of a line that will be written at the end of `out`. Returns
    /// whether it has to be kept from being read as a command, by indenting it.
    fn line(&mut self, line: &str, starts_paragraph: bool, out: &str) -> bool {
        let command = command_name(line.as_bytes());
        if command == Some(b"cut") {
            self.in_code = !self.nested.is_empty();
            return !self.in_code;
        }
        let resumes = self.in_code && command.is_some();
        if self.in_code && !resumes {
            return false;
        }
        self.in_code = false;
        if !starts_paragraph && !resumes {
            self.end = None;
            if std::mem::take(&mut self.begin_without_format) {
                self.nested.extend(first_word(line).map(str::to_string));
            }
            return false;
        }
        let argument = command.map_or("", |name| trim_spaces(&line[1 + name.len()..]));
        match command {
            Some(b"pod") => return !resumes,
            Some(b"begin") => {
                self.nested.extend(first_word(argument).map(str::to_string));
                self.begin_without_format = argument.is_empty();
            }
            Some(b"end") => self.end = Some((out.len(), argument.to_string())),
            _ => {}
        }
        false
    }

    fn end_paragraph(&mut self, out: &mut String) {
        self.begin_without_format = false;
        if let Some((offset, format)) = self.end.take() {
            if self.nested.last() == Some(&format) {
                self.nested.pop();
            } else if self.nested.is_empty() && format == self.format {
                out.insert(offset, ' ');
            }
        }
    }
}

impl<W: Write> Writer<W> {
    fn start_literal(&mut self, kind: LiteralKind) {
        self.literal = Some(Literal {
            kind,
            started: false,
            at_line_start: true,
            after_blank: true,
            blank: String::new(),
        });
    }

    fn write_literal(&mut self, s: &str) {
        let Some(literal) = &mut self.literal else {
            return;
        };
        let out = &mut self.out;
        let mut lines = s.split('\n').peekable();
        let mut is_first = true;
        while let Some(line) = lines.next() {
            if !std::mem::take(&mut is_first) {
                literal.blank.push('\n');
                literal.at_line_start = true;
            }
            if trim_spaces(line).is_empty() {
                // In data, only the number of blank lines counts.
                if !matches!(&literal.kind, LiteralKind::Data(data) if !data.in_code) {
                    literal.blank.push_str(line);
                }
                // At the end of a piece, the line may be yet to come.
                if literal.at_line_start && lines.peek().is_some() {
                    literal.after_blank = true;
                    if let LiteralKind::Data(data) = &mut literal.kind {
                        data.end_paragraph(out);
                    }
                }
                continue;
            }
            if literal.started {
                out.push_str(&literal.blank);
            }
            literal.blank.clear();
            if literal.at_line_start {
                let is_command = command_name(line.as_bytes()).is_some();
                let is_cut = command_name(line.as_bytes()) == Some(b"cut");
                let starts_paragraph = literal.after_blank;
                match &mut literal.kind {
                    LiteralKind::Verbatim { indent } => {
                        let is_flush = !line.starts_with([' ', '\t']);
                        if *indent.get_or_insert(is_flush)
                            || is_cut
                            || (starts_paragraph && is_flush)
                        {
                            out.push_str("    ");
                        }
                    }
                    LiteralKind::Code => {
                        if is_command && !is_cut {
                            out.push(' ');
                        }
                    }
                    LiteralKind::Data(data) => {
                        if data.line(line, starts_paragraph, out) {
                            out.push(' ');
                        }
                    }
                }
            }
            out.push_str(line);
            literal.started = true;
            literal.at_line_start = false;
            literal.after_blank = false;
        }
        let undecided = matches!(&literal.kind, LiteralKind::Data(data) if data.end.is_some());
        if !undecided {
            self.flush();
        }
    }

    fn end_literal(&mut self) {
        let Some(literal) = &mut self.literal else {
            return;
        };
        let started = literal.started;
        if let LiteralKind::Data(data) = &mut literal.kind {
            data.end_paragraph(&mut self.out);
            if data.in_code {
                self.out.push_str("\n\n=pod");
            }
            let mut closing = String::new();
            for format in data.nested.iter().rev().chain([&data.format]) {
                closing.push_str(&format!("=end {format}\n\n"));
            }
            if started {
                self.out.push_str("\n\n");
            }
            if data.nested.is_empty() {
                self.out.push_str(&closing);
            } else {
                self.unclosed = Some(closing);
            }
            return;
        }
        let is_code = matches!(literal.kind, LiteralKind::Code);
        if started {
            self.out.push_str("\n\n");
        }
        if is_code {
            self.out.push_str("=pod\n\n");
        } else {
            self.after_verbatim |= started;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alloc_probe::{CURRENT_BYTES, PEAK_BYTES};
    use crate::ast::FormatCode;

    fn write(events: Vec<Event<'_>>) -> String {
        let mut w = Writer::new(Vec::new());
        for event in events {
            w.write_event(event);
        }
        String::from_utf8(w.finish()).unwrap()
    }

    fn paragraph(inline: Vec<Event<'static>>) -> String {
        let mut events = vec![Event::StartParagraph];
        events.extend(inline);
        events.push(Event::EndParagraph);
        let out = write(events);
        out["=pod\n\n".len()..out.len() - "\n\n=cut\n".len()].to_string()
    }

    fn code(brackets: usize, text: &'static str) -> Vec<Event<'static>> {
        let code = FormatCode::Code;
        vec![
            Event::StartFormat { code, brackets },
            Event::Text(text.into()),
            Event::EndFormat { code },
        ]
    }

    #[test]
    fn escapes_only_what_would_be_markup() {
        let text = |s: &'static str| paragraph(vec![Event::Text(s.into())]);
        assert_eq!(text("a < b > c"), "a < b > c");
        assert_eq!(text("A<b>"), "AE<lt>b>");
        assert_eq!(text("=head1 x"), "E<61>head1 x");
        assert_eq!(paragraph(code(1, "$a->b")), "C<$a-E<gt>b>");
        assert_eq!(paragraph(code(1, "< x")), "C<E<lt> x>");
        assert_eq!(paragraph(code(2, "a >> b > c")), "C<< a >E<gt> b > c >>");
    }

    #[test]
    fn reaches_the_sink_before_finish() {
        let mut sink = Vec::new();
        let mut w = Writer::new(&mut sink);
        w.write_event(Event::StartParagraph);
        w.write_event(Event::Text("Hello".into()));
        w.write_event(Event::EndParagraph);
        drop(w);
        assert_eq!(sink, b"=pod\n\nHello\n\n");
    }

    #[test]
    fn peak_memory_is_independent_of_length() {
        fn peak(paragraphs: usize) -> usize {
            PEAK_BYTES.with(|p| p.set(0));
            let before = CURRENT_BYTES.with(|c| c.get());
            let mut w = Writer::new(io::sink());
            for i in 0..paragraphs {
                w.write_event(Event::StartParagraph);
                w.write_event(Event::Text(format!("paragraph number {i}").into()));
                w.write_event(Event::EndParagraph);
            }
            w.finish();
            PEAK_BYTES.with(|p| p.get()).saturating_sub(before)
        }
        assert!(peak(5000) < 2 * peak(500).max(1));
    }
}
