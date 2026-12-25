//! Block parser: a state machine over lines.
//!
//! [`Machine`] holds the construct being read and nothing else. It reports to a
//! [`Sink`], which makes it the parser behind [`parse()`], the event iterator
//! and the chunked parser alike.
//!
//! As in php-textile, blocks are separated by blank lines, and signatures
//! (`h1.`, `bc..`) count only at the start of a block. Lists and tables may
//! begin at any line of a paragraph or quotation and take the rest of the block.
//!
//! Whether there is a table shows only at the end of the block, which has to be
//! a `|`, so its lines are held until then. So are those of RedCloth's
//! definition lists, which need a `:=` somewhere.

use std::borrow::Cow;
use std::ops::Range;

use crate::ast::{BlockAttrs, DefinitionStyle, Diagnostic, RowGroup, Severity, Span, TextileDoc};
use crate::inline;
use crate::sink::{Sink, TreeSink};
use crate::syntax::{self, ItemKind, Marker, NoteStart, Signature, Tag};

/// Parse a Textile document. Never fails: what isn't valid markup is text.
pub fn parse(input: &str) -> (TextileDoc, Vec<Diagnostic>) {
    parse_bytes(input.as_bytes())
}

/// Like [`parse()`]; invalid UTF-8 is replaced by U+FFFD, with a diagnostic.
pub fn parse_bytes(input: &[u8]) -> (TextileDoc, Vec<Diagnostic>) {
    let mut sink = TreeSink::default();
    let mut machine = Machine::new(Some(input));
    for line in Lines::new(input) {
        machine.line(line, &mut sink);
    }
    machine.finish(&mut sink);
    let mut diagnostics = std::mem::take(&mut sink.diagnostics);
    if let Err(e) = std::str::from_utf8(input) {
        let at = e.valid_up_to();
        diagnostics.push(
            Diagnostic::new(Severity::Warning, "input is not valid UTF-8")
                .with_span(Span::new(
                    at,
                    at + e.error_len().unwrap_or(input.len() - at),
                ))
                .with_code("textile::invalid-utf8"),
        );
    }
    let doc = TextileDoc {
        blocks: sink.into_blocks(),
        span: Span::new(0, input.len()),
    };
    (doc, diagnostics)
}

// ── Lines ─────────────────────────────────────────────────────────────────────

/// A line without its terminator.
#[derive(Clone)]
pub(crate) struct Line<'a> {
    text: Cow<'a, str>,
    start: usize,
    end: usize,
    /// Where `text` and the input stop running in parallel: pairs of an offset
    /// in `text` and the input offset it corresponds to. Empty unless invalid
    /// UTF-8 was replaced.
    map: Vec<(usize, usize)>,
}

impl<'a> Line<'a> {
    pub fn decode(bytes: &'a [u8], start: usize) -> Self {
        let end = start + bytes.len();
        if let Ok(s) = std::str::from_utf8(bytes) {
            return Line {
                text: Cow::Borrowed(s),
                start,
                end,
                map: Vec::new(),
            };
        }
        let mut text = String::with_capacity(bytes.len());
        let mut map = Vec::new();
        let mut at = start;
        for chunk in bytes.utf8_chunks() {
            text.push_str(chunk.valid());
            at += chunk.valid().len();
            if !chunk.invalid().is_empty() {
                map.push((text.len(), at));
                text.push(char::REPLACEMENT_CHARACTER);
                at += chunk.invalid().len();
                map.push((text.len(), at));
            }
        }
        Line {
            text: Cow::Owned(text),
            start,
            end,
            map,
        }
    }

    pub fn into_owned(self) -> Line<'static> {
        Line {
            text: Cow::Owned(self.text.into_owned()),
            start: self.start,
            end: self.end,
            map: self.map,
        }
    }
}

/// Splits at LF, CRLF and CR.
pub(crate) struct Lines<'a> {
    input: &'a [u8],
    pos: usize,
}

impl<'a> Lines<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        Lines { input, pos: 0 }
    }
}

impl<'a> Iterator for Lines<'a> {
    type Item = Line<'a>;

    fn next(&mut self) -> Option<Line<'a>> {
        let start = self.pos;
        let rest = &self.input[start..];
        if rest.is_empty() {
            return None;
        }
        let len = rest
            .iter()
            .position(|&b| b == b'\n' || b == b'\r')
            .unwrap_or(rest.len());
        self.pos = start
            + match rest[len..] {
                [] => len,
                [b'\r', b'\n', ..] => len + 2,
                _ => len + 1,
            };
        Some(Line::decode(&rest[..len], start))
    }
}

// ── The text of a construct ───────────────────────────────────────────────────

/// Lines joined by LF, with the way back to input offsets.
pub(crate) struct Source<'a> {
    text: Cow<'a, str>,
    /// Like [`Line::map`], starting at offset 0.
    map: Vec<(usize, usize)>,
}

impl<'a> Source<'a> {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn slice(&self, range: Range<usize>) -> Cow<'a, str> {
        match &self.text {
            Cow::Borrowed(s) => Cow::Borrowed(&s[range]),
            Cow::Owned(s) => Cow::Owned(s[range].to_string()),
        }
    }

    /// The lines of a part of the text.
    fn lines(&self, range: Range<usize>) -> Vec<Line<'a>> {
        let mut out = Vec::new();
        let mut at = range.start;
        for line in self.text[range].split('\n') {
            let range = at..at + line.len();
            at = range.end + 1;
            let span = self.span(range.clone());
            let map = self
                .map
                .iter()
                .filter(|(text, _)| range.start < *text && *text <= range.end)
                .map(|&(text, input)| (text - range.start, input))
                .collect();
            out.push(Line {
                text: self.slice(range),
                start: span.start,
                end: span.end,
                map,
            });
        }
        out
    }

    /// Input offset of the character at `offset`.
    fn locate(&self, offset: usize) -> usize {
        let i = self.map.partition_point(|&(text, _)| text <= offset);
        let (text, input) = self.map[i - 1];
        let at = input + (offset - text);
        match self.map.get(i) {
            Some(&(_, next)) => at.min(next),
            None => at,
        }
    }

    pub fn start(&self, offset: usize) -> usize {
        self.locate(offset)
    }

    /// Input offset just after the character that ends at `offset`.
    pub fn end(&self, offset: usize) -> usize {
        if offset == 0 {
            return self.locate(0);
        }
        let i = self.map.partition_point(|&(text, _)| text < offset);
        let (text, input) = self.map[i - 1];
        let at = input + (offset - text);
        match self.map.get(i) {
            // A line break in the input can be two bytes long.
            Some(&(text, next)) if text == offset && next == at + 1 => next,
            Some(&(_, next)) => at.min(next),
            None => at,
        }
    }

    pub fn span(&self, range: Range<usize>) -> Span {
        if range.is_empty() {
            let at = self.locate(range.start);
            return Span::new(at, at);
        }
        Span::new(self.start(range.start), self.end(range.end))
    }
}

/// Lines collected for a construct, each from the given offset on.
#[derive(Default)]
struct Parts<'a> {
    lines: Vec<(Line<'a>, usize)>,
}

impl<'a> Parts<'a> {
    fn new(line: Line<'a>, from: usize) -> Self {
        Parts {
            lines: vec![(line, from)],
        }
    }

    fn push(&mut self, line: Line<'a>, from: usize) {
        self.lines.push((line, from));
    }

    fn start(&self) -> usize {
        self.lines.first().map_or(0, |(line, _)| line.start)
    }

    fn end(&self) -> usize {
        self.lines.last().map_or(0, |(line, _)| line.end)
    }

    fn join(mut self, input: Option<&'a [u8]>) -> Source<'a> {
        if self.lines.is_empty() {
            return Source {
                text: Cow::Borrowed(""),
                map: vec![(0, 0)],
            };
        }
        let borrowed = self
            .lines
            .iter()
            .all(|(line, _)| matches!(line.text, Cow::Borrowed(_)));
        let contiguous = self
            .lines
            .windows(2)
            .all(|w| w[0].0.end + 1 == w[1].0.start && w[1].1 == 0);
        let start = self.lines[0].0.start + self.lines[0].1;
        if borrowed
            && contiguous
            && let Some(input) = input
            && input[start..self.end()].iter().all(|&b| b != b'\r')
            && let Ok(s) = std::str::from_utf8(&input[start..self.end()])
        {
            return Source {
                text: Cow::Borrowed(s),
                map: vec![(0, start)],
            };
        }
        let mut map = Vec::new();
        let mut text = String::new();
        for (i, (line, from)) in self.lines.iter_mut().enumerate() {
            if i > 0 {
                text.push('\n');
            }
            let base = text.len();
            // A cut inside replaced text doesn't happen: `from` follows markup.
            let shift = line
                .map
                .iter()
                .rfind(|&&(at, _)| at <= *from)
                .map_or(line.start + *from, |&(at, input)| input + (*from - at));
            map.push((base, shift));
            map.extend(
                line.map
                    .iter()
                    .filter(|&&(at, _)| at > *from)
                    .map(|&(at, input)| (base + at - *from, input)),
            );
            text.push_str(&line.text[*from..]);
        }
        Source {
            text: Cow::Owned(text),
            map,
        }
    }
}

pub(crate) fn trim(text: &str, range: Range<usize>) -> Range<usize> {
    let ws = |c: char| matches!(c, ' ' | '\t' | '\n');
    let s = &text[range.clone()];
    let start = range.end - s.trim_start_matches(ws).len();
    let end = range.start + s.trim_end_matches(ws).len();
    start..end.max(start)
}

// ── The state machine ─────────────────────────────────────────────────────────

/// The construct being read, whose lines are not parsed until it is complete.
enum Current<'a> {
    None,
    Text(Parts<'a>),
    /// Text in which no lists or tables are recognized, and where it starts.
    Titled(Title, usize, Parts<'a>),
    /// Text of the open list item.
    Item(Parts<'a>),
    Verbatim {
        signature: Signature,
        start: usize,
        parts: Parts<'a>,
        /// Blank lines, which are content only if more content follows.
        blanks: Vec<Line<'a>>,
    },
}

enum Title {
    Heading(u8, BlockAttrs),
    Footnote(String, BlockAttrs),
    Note(NoteStart),
}

struct Level {
    level: usize,
    kind: ItemKind,
}

/// What is known about the block being read.
#[derive(Default)]
struct BlockState<'a> {
    /// Lines from the first one on whose meaning depends on the rest of the
    /// block: a table counts only if the block ends with `|`, a RedCloth list
    /// only if a `:=` follows.
    held: Vec<(Line<'a>, usize)>,
    /// The first line held begins the block and may begin an HTML block.
    maybe_html: bool,
    /// The lines held are being read again, and are known not to begin any of
    /// these.
    settled: bool,
    /// The block starts with a space.
    indented: bool,
    /// What looked like a list began below the first level, which makes the
    /// rest of the block text.
    no_lists: bool,
}

pub(crate) struct Machine<'a> {
    input: Option<&'a [u8]>,
    /// Reads the content of a table cell, which has no block signatures or
    /// tables.
    in_cell: bool,
    current: Current<'a>,
    block: BlockState<'a>,
    /// The next line that isn't blank begins a block.
    at_block: bool,
    /// The extended signature (`p..`) that applies to blocks without one.
    extended: Option<Signature>,
    in_quote: bool,
    lists: Vec<Level>,
    /// Link aliases among the lines of the open list item.
    aliases: Vec<(String, String, Span)>,
    /// Attributes, start and end of a `p.` signature whose paragraph hasn't
    /// begun.
    paragraph: Option<(BlockAttrs, usize, usize)>,
    /// End of the last line that wasn't blank.
    end: usize,
}

impl<'a> Machine<'a> {
    /// With `input`, text is borrowed from it where possible.
    pub fn new(input: Option<&'a [u8]>) -> Self {
        Machine {
            input,
            in_cell: false,
            current: Current::None,
            block: BlockState::default(),
            at_block: true,
            extended: None,
            in_quote: false,
            lists: Vec::new(),
            aliases: Vec::new(),
            paragraph: None,
            end: 0,
        }
    }

    pub fn line<S: Sink<'a>>(&mut self, line: Line<'a>, sink: &mut S) {
        let from = if line.start == 0 && line.text.starts_with('\u{feff}') {
            3
        } else {
            0
        };
        let blank = syntax::is_blank(&line.text[from..]);
        let end = line.end;
        if let Current::Verbatim {
            signature,
            parts,
            blanks,
            ..
        } = &mut self.current
        {
            let ends = if blank {
                !signature.extended
            } else {
                !blanks.is_empty() && syntax::signature(&line.text[from..]).is_some()
            };
            if !ends {
                if blank {
                    blanks.push(line);
                } else {
                    // The line break after an empty signature line isn't content.
                    if blanks.is_empty()
                        && let [(first, at)] = &parts.lines[..]
                        && first.text.len() == *at
                    {
                        parts.lines.clear();
                    }
                    for blank in blanks.drain(..) {
                        let len = blank.text.len();
                        parts.push(blank, len);
                    }
                    parts.push(line, 0);
                    self.end = end;
                }
                return;
            }
            self.end_block(sink);
        }
        if blank {
            self.end_block(sink);
            return;
        }
        if self.at_block {
            self.at_block = false;
            self.begin_block(line, from, sink);
        } else {
            self.body_line(line, from, sink);
        }
        self.end = end;
    }

    pub fn finish<S: Sink<'a>>(&mut self, sink: &mut S) {
        self.end_block(sink);
        self.end_quote(sink);
    }

    fn begin_block<S: Sink<'a>>(&mut self, line: Line<'a>, from: usize, sink: &mut S) {
        let start = line.start + from;
        let text = &line.text[from..];
        let Some((signature, used)) = syntax::signature(text) else {
            match &self.extended {
                Some(Signature {
                    tag: Tag::Quote { .. },
                    ..
                }) => {}
                Some(signature) => {
                    let signature = signature.clone();
                    self.titled(signature, line, from, start, sink);
                    return;
                }
                None => {
                    if let Some(note) = syntax::note_start(text) {
                        let parts = Parts::new(line, from + note.used);
                        self.current = Current::Titled(Title::Note(note), start, parts);
                        return;
                    }
                    self.block.indented = text.starts_with(' ');
                    if syntax::starts_html_block(text) {
                        self.block.maybe_html = true;
                        self.block.held.push((line, from));
                        return;
                    }
                }
            }
            self.body_line(line, from, sink);
            return;
        };
        self.end_quote(sink);
        self.extended = None;
        let from = from + used;
        match &signature.tag {
            Tag::Code | Tag::Pre | Tag::Raw | Tag::Comment => {
                self.current = Current::Verbatim {
                    signature,
                    start,
                    parts: Parts::new(line, from),
                    blanks: Vec::new(),
                };
            }
            Tag::Quote { cite } => {
                sink.quote(
                    signature.attrs.clone(),
                    cite.clone(),
                    signature.extended,
                    start,
                );
                self.in_quote = true;
                if signature.extended {
                    self.extended = Some(signature);
                }
                self.body_line(line, from, sink);
            }
            Tag::Paragraph | Tag::Heading(_) | Tag::Footnote(_) => {
                if signature.extended {
                    self.extended = Some(signature.clone());
                }
                self.titled(signature, line, from, start, sink);
            }
        }
    }

    fn titled<S: Sink<'a>>(
        &mut self,
        signature: Signature,
        line: Line<'a>,
        from: usize,
        start: usize,
        sink: &mut S,
    ) {
        let attrs = signature.attrs;
        let title = match signature.tag {
            Tag::Heading(level) => Title::Heading(level, attrs),
            Tag::Footnote(label) => Title::Footnote(label, attrs),
            _ => {
                self.paragraph = Some((attrs, start, line.start + from));
                self.body_line(line, from, sink);
                return;
            }
        };
        self.current = Current::Titled(title, start, Parts::new(line, from));
    }

    /// Whether what this line begins, if anything, depends on the lines after
    /// it.
    fn is_undecided(&self, text: &str) -> bool {
        syntax::redcloth_marker(text).is_some()
            || !self.in_cell
                && (syntax::row_start(text).is_some() || syntax::table_signature(text).is_some())
    }

    /// A line of a paragraph, quotation, list or table.
    fn body_line<S: Sink<'a>>(&mut self, line: Line<'a>, from: usize, sink: &mut S) {
        if !self.block.held.is_empty() {
            self.block.held.push((line, from));
            return;
        }
        let text = &line.text[from..];
        let alias = syntax::link_alias(text).filter(|_| !self.in_cell);
        let alias = alias.map(|(name, url)| {
            let span = Span::new(line.start + from, line.end);
            (name.to_string(), url.to_string(), span)
        });
        if !self.lists.is_empty() {
            if let Some(alias) = alias {
                self.aliases.push(alias);
            } else if let Some(marker) = syntax::list_marker(text) {
                self.end_text(sink);
                self.list_item(marker, line, from, sink);
            } else if let Current::Item(parts) = &mut self.current {
                parts.push(line, from);
            }
            return;
        }
        if let Some((name, url, span)) = alias {
            // The heading or paragraph around it hasn't been reported yet, so
            // this doesn't split it.
            sink.link_alias(name, url, span);
            return;
        }
        if let Current::Titled(_, _, parts) = &mut self.current {
            parts.push(line, from);
            return;
        }
        if syntax::is_blank(text) {
            return;
        }
        if !self.block.settled && self.is_undecided(text) {
            self.block.held.push((line, from));
            return;
        }
        if !self.block.no_lists
            && let Some(marker) = syntax::list_marker(text)
        {
            if marker.level == 1 {
                self.leave_paragraph(sink);
                self.list_item(marker, line, from, sink);
                return;
            }
            self.block.no_lists = true;
        }
        if let Current::Text(parts) = &mut self.current {
            parts.push(line, from);
        } else {
            self.current = Current::Text(Parts::new(line, from));
        }
    }

    // ── Lines held ────────────────────────────────────────────────────────────

    /// Decide what the lines held are, now that the block has ended.
    fn release<S: Sink<'a>>(&mut self, sink: &mut S) {
        let end = self.end;
        if std::mem::take(&mut self.block.maybe_html) {
            let lines = std::mem::take(&mut self.block.held);
            let parts = Parts { lines };
            let span = Span::new(parts.start() + parts.lines[0].1, parts.end());
            let source = parts.join(self.input);
            if syntax::is_html_block(source.text()) {
                sink.html_block(source.slice(0..source.text().len()), span);
                return;
            }
            for line in source.lines(0..source.text().len()) {
                self.replay(line, 0, sink);
            }
        }
        let mut lines = std::mem::take(&mut self.block.held);
        lines.retain(|(line, from)| {
            let alias = syntax::link_alias(&line.text[*from..]);
            if let Some((name, url)) = alias {
                let span = Span::new(line.start + from, line.end);
                sink.link_alias(name.to_string(), url.to_string(), span);
            }
            alias.is_none()
        });
        self.block.settled = true;
        let table = self.find_table(&lines).map(|at| lines.split_off(at));
        let list = find_redcloth_list(&lines).map(|at| lines.split_off(at));
        for (line, from) in lines {
            self.replay(line, from, sink);
        }
        if let Some(lines) = list {
            self.leave_paragraph(sink);
            self.end_lists(0, None, sink);
            self.redcloth_list(lines, sink);
        }
        if let Some(lines) = table {
            self.leave_paragraph(sink);
            self.end_lists(0, None, sink);
            self.table(lines, sink);
        }
        self.end = end;
    }

    fn replay<S: Sink<'a>>(&mut self, line: Line<'a>, from: usize, sink: &mut S) {
        let end = line.end;
        self.body_line(line, from, sink);
        self.end = end;
    }

    /// Index of the line that begins a table: the first that begins a row, or
    /// the `table.` line before it, provided that the last line closes a row.
    fn find_table(&self, lines: &[(Line<'a>, usize)]) -> Option<usize> {
        if self.in_cell {
            return None;
        }
        let text = |i: usize| &lines[i].0.text[lines[i].1..];
        let last = lines.len().checked_sub(1)?;
        if !text(last).trim_end_matches([' ', '\t']).ends_with('|') {
            return None;
        }
        let row = (0..=last).find(|&i| syntax::row_start(text(i)).is_some())?;
        if row == last && !syntax::closes_row(text(last), true) {
            return None;
        }
        let signed = row > 0 && syntax::table_signature(text(row - 1)).is_some();
        Some(row - signed as usize)
    }

    // ── Lists ─────────────────────────────────────────────────────────────────

    fn list_item<S: Sink<'a>>(
        &mut self,
        marker: Marker,
        line: Line<'a>,
        from: usize,
        sink: &mut S,
    ) {
        let start = line.start + from;
        self.end_lists(marker.level, Some(marker.kind), sink);
        if let Some(list) = self.lists.last_mut()
            && list.level >= marker.level
        {
            list.level = marker.level;
            sink.close(self.end);
        } else {
            if marker.kind.is_definition() {
                sink.definition_list(DefinitionStyle::Textile, start);
            } else {
                sink.list(marker.kind == ItemKind::Ordered, start);
            }
            self.lists.push(Level {
                level: marker.level,
                kind: marker.kind,
            });
        }
        if marker.kind.is_definition() {
            sink.definition_item(marker.kind == ItemKind::Term, marker.attrs, start);
        } else {
            sink.item(marker.attrs, marker.number, start);
        }
        self.current = Current::Item(Parts::new(line, from + marker.used));
    }

    /// Close the lists that an item of this level and kind can't be part of.
    ///
    /// Levels may be skipped: after `*` and `***`, `**` continues the list that
    /// `***` began.
    fn end_lists<S: Sink<'a>>(&mut self, level: usize, kind: Option<ItemKind>, sink: &mut S) {
        while let Some(last) = self.lists.last() {
            let parent = self.lists.len().checked_sub(2).map(|i| self.lists[i].level);
            let above = last.level > level && parent.is_none_or(|parent| parent >= level);
            let same = kind.is_some_and(|kind| last.kind.same_list(kind));
            if !above && (last.level < level || same) {
                break;
            }
            self.lists.pop();
            sink.close(self.end);
            sink.close(self.end);
            if !above {
                break;
            }
        }
    }

    /// `- term := description`, each part over any number of lines.
    fn redcloth_list<S: Sink<'a>>(&mut self, lines: Vec<(Line<'a>, usize)>, sink: &mut S) {
        let end = lines.last().map_or(self.end, |(line, _)| line.end);
        let mut item = Parts::default();
        let mut attrs = BlockAttrs::default();
        for (i, (line, from)) in lines.into_iter().enumerate() {
            if i == 0 {
                sink.definition_list(DefinitionStyle::RedCloth, line.start + from);
            }
            if let Some((next, used)) = syntax::redcloth_marker(&line.text[from..]) {
                let attrs = std::mem::replace(&mut attrs, next);
                self.redcloth_item(attrs, std::mem::take(&mut item), sink);
                item.push(line, from + used);
            } else {
                item.push(line, from);
            }
        }
        self.redcloth_item(attrs, item, sink);
        sink.close(end);
    }

    fn redcloth_item<S: Sink<'a>>(&mut self, attrs: BlockAttrs, parts: Parts<'a>, sink: &mut S) {
        if parts.lines.is_empty() {
            return;
        }
        let (start, end) = (parts.start(), parts.end());
        let source = parts.join(self.input);
        let text = source.text();
        let split = text.find(":=");
        let term = trim(text, 0..split.unwrap_or(text.len()));
        sink.definition_item(true, attrs, start);
        let term_end = source.end(term.end);
        self.content(&source, term, sink);
        sink.close(term_end);
        let Some(split) = split else {
            return;
        };
        let mut range = trim(text, split + 2..text.len());
        let body = &text[range.clone()];
        if body.ends_with("=:") || body.ends_with(":=") {
            range = trim(text, range.start..range.end - 2);
        }
        if !range.is_empty() {
            sink.definition_item(false, BlockAttrs::default(), source.start(split));
            self.content(&source, range, sink);
            sink.close(end);
        }
    }

    /// Report text as a paragraph, unless it is empty.
    fn content<S: Sink<'a>>(&self, source: &Source<'a>, range: Range<usize>, sink: &mut S) {
        if !range.is_empty() {
            let span = source.span(range.clone());
            sink.paragraph(BlockAttrs::default(), false, span.start);
            inline::parse(source, range, sink);
            sink.close(span.end);
        }
    }

    // ── Tables ────────────────────────────────────────────────────────────────

    fn table<S: Sink<'a>>(&mut self, mut lines: Vec<(Line<'a>, usize)>, sink: &mut S) {
        let (first, from) = &lines[0];
        let start = first.start + from;
        let end = lines.last().map_or(start, |(line, _)| line.end);
        if let Some((attrs, summary)) = syntax::table_signature(&first.text[*from..]) {
            sink.table(attrs, summary, start);
            lines.remove(0);
        } else {
            sink.table(BlockAttrs::default(), None, start);
        }
        let (mut has_caption, mut has_columns, mut has_rows) = (false, false, false);
        let mut group: Option<(RowGroup, Span)> = None;
        let mut row = Parts::default();
        for (line, from) in lines {
            let text = &line.text[from..];
            let first = row.lines.is_empty();
            let span = Span::new(line.start + from, line.end);
            if first {
                if !has_caption
                    && !has_rows
                    && let Some((attrs, used)) = syntax::caption_start(text)
                {
                    has_caption = true;
                    sink.caption(attrs, span.start);
                    let source = Parts::new(line, from).join(self.input);
                    let text = source.text().trim_end_matches([' ', '\t']);
                    let len = text.trim_end_matches('|').len();
                    inline::parse(&source, trim(source.text(), used..len.max(used)), sink);
                    sink.close(span.end);
                    continue;
                }
                if !has_columns
                    && !has_rows
                    && let Some(spec) = syntax::columns(text)
                {
                    has_columns = true;
                    sink.columns(spec.to_string());
                    continue;
                }
                if let Some(next) = syntax::row_group(text) {
                    if let Some(empty) = group.replace((next, span)) {
                        empty_group(empty, sink);
                    }
                    has_rows = true;
                    continue;
                }
            }
            let closed = syntax::closes_row(text, first);
            row.push(line, from);
            if closed {
                has_rows = true;
                self.row(std::mem::take(&mut row), group.take(), sink);
            }
        }
        if !row.lines.is_empty() {
            self.row(row, group.take(), sink);
        }
        if let Some(empty) = group {
            empty_group(empty, sink);
        }
        sink.close(end);
    }

    fn row<S: Sink<'a>>(
        &mut self,
        parts: Parts<'a>,
        group: Option<(RowGroup, Span)>,
        sink: &mut S,
    ) {
        let start = parts.start() + parts.lines[0].1;
        let source = parts.join(self.input);
        let text = source.text();
        let (group, row_start) = match group {
            Some((group, span)) => (Some(group), span.start),
            None => (None, start),
        };
        let signature = syntax::row_start(text);
        // A row that doesn't begin with `|` begins with a cell.
        let first = signature.as_ref().map_or(0, |&(_, pipe)| pipe + 1);
        sink.row(signature.unwrap_or_default().0, group, row_start);
        let mut from = first;
        let mut pipes = inline::pipes(text, first);
        if pipes.is_empty() {
            pipes.push(text.len());
        }
        for close in pipes {
            let (is_header, scanned, used) =
                syntax::cell_start(&text[from..close]).unwrap_or_default();
            sink.cell(
                is_header,
                scanned.attrs,
                scanned.colspan,
                scanned.rowspan,
                source.start(from.saturating_sub(1)),
            );
            self.cell(&source, trim(text, from + used..close), sink);
            sink.close(source.end(close));
            from = (close + 1).min(text.len());
        }
        sink.close(source.end(text.trim_end_matches([' ', '\t']).len()));
    }

    fn cell<S: Sink<'a>>(&self, source: &Source<'a>, range: Range<usize>, sink: &mut S) {
        if range.is_empty() {
            return;
        }
        let mut cell = Machine::new(self.input);
        cell.in_cell = true;
        cell.at_block = false;
        for line in source.lines(range) {
            cell.replay(line, 0, sink);
        }
        cell.end_block(sink);
    }

    // ── Ends ──────────────────────────────────────────────────────────────────

    fn end_block<S: Sink<'a>>(&mut self, sink: &mut S) {
        self.at_block = true;
        if !self.block.held.is_empty() {
            self.release(sink);
        }
        self.end_text(sink);
        self.end_lists(0, None, sink);
        if let Some((attrs, start, _)) = self.paragraph.take() {
            sink.paragraph(attrs, false, start);
            sink.close(self.end.max(start));
        }
        self.block = BlockState::default();
        if self.extended.is_none() {
            self.end_quote(sink);
        }
    }

    fn end_quote<S: Sink<'a>>(&mut self, sink: &mut S) {
        if std::mem::take(&mut self.in_quote) {
            sink.close(self.end);
        }
    }

    /// End the paragraph before a list or table.
    fn leave_paragraph<S: Sink<'a>>(&mut self, sink: &mut S) {
        self.end_text(sink);
        // A `p.` with attributes that only leads up to a list or table keeps
        // them on an empty paragraph.
        if let Some((attrs, start, end)) = self.paragraph.take()
            && !attrs.is_empty()
        {
            sink.paragraph(attrs, false, start);
            sink.close(end);
        }
    }

    /// Parse and report the current construct.
    fn end_text<S: Sink<'a>>(&mut self, sink: &mut S) {
        match std::mem::replace(&mut self.current, Current::None) {
            Current::None => {}
            Current::Text(parts) => self.end_paragraph(parts, sink),
            Current::Titled(title, start, parts) => {
                let end = parts.end();
                let source = parts.join(self.input);
                match title {
                    Title::Heading(level, attrs) => sink.heading(level, attrs, start),
                    Title::Footnote(label, attrs) => sink.footnote(label, attrs, start),
                    Title::Note(note) => sink.note(note.label, note.backlinks, note.attrs, start),
                }
                inline::parse(&source, trim(source.text(), 0..source.text().len()), sink);
                sink.close(end);
            }
            Current::Item(parts) => {
                let source = parts.join(self.input);
                self.content(&source, trim(source.text(), 0..source.text().len()), sink);
                for (name, url, span) in self.aliases.drain(..) {
                    sink.link_alias(name, url, span);
                }
            }
            Current::Verbatim {
                signature,
                start,
                parts,
                ..
            } => {
                let span = Span::new(start, parts.end());
                let source = parts.join(self.input);
                let content = source.slice(0..source.text().len());
                match signature.tag {
                    Tag::Raw => sink.raw_block(content, span),
                    Tag::Comment => sink.comment(content, span),
                    tag => sink.code_block(content, tag == Tag::Pre, signature.attrs, span),
                }
            }
        }
    }

    fn end_paragraph<S: Sink<'a>>(&mut self, parts: Parts<'a>, sink: &mut S) {
        let explicit = self.paragraph.take();
        let indented = std::mem::take(&mut self.block.indented);
        let start = match &explicit {
            Some((_, start, _)) => *start,
            None => parts.start() + parts.lines[0].1,
        };
        let span = Span::new(start, parts.end());
        let source = parts.join(self.input);
        let range = trim(source.text(), 0..source.text().len());
        if explicit.is_none() && !indented && !self.in_cell {
            let text = &source.text()[range.clone()];
            if syntax::is_rule(text) {
                sink.rule(span);
                return;
            }
            if let Some(list) = syntax::note_list(text) {
                sink.note_list(
                    list.attrs,
                    list.start,
                    list.backlinks,
                    list.unreferenced,
                    span,
                );
                return;
            }
        }
        let content = inline::Content::new(&source, range);
        let bare = explicit.is_none()
            && !self.in_cell
            && !self.in_quote
            && (indented || content.has_block_tag(&source));
        let attrs = explicit.map(|(attrs, ..)| attrs).unwrap_or_default();
        sink.paragraph(attrs, bare, span.start);
        content.report(&source, sink);
        sink.close(span.end);
    }
}

/// A row group without rows is kept as a row without cells.
fn empty_group<'a, S: Sink<'a>>((group, span): (RowGroup, Span), sink: &mut S) {
    sink.row(BlockAttrs::default(), Some(group), span.start);
    sink.close(span.end);
}

/// Index of the first line with a RedCloth list marker, if a `:=` comes after
/// it.
fn find_redcloth_list(lines: &[(Line<'_>, usize)]) -> Option<usize> {
    let marker = |(line, from): &(Line<'_>, usize)| {
        syntax::redcloth_marker(&line.text[*from..]).map(|(_, used)| from + used)
    };
    let at = lines.iter().position(|line| marker(line).is_some())?;
    let used = marker(&lines[at])?;
    let follows = lines[at].0.text[used..].contains(":=")
        || lines[at + 1..]
            .iter()
            .any(|(line, from)| line.text[*from..].contains(":="));
    follows.then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{Block, Inline};

    fn blocks(input: &str) -> Vec<Block> {
        parse(input).0.strip_spans().blocks
    }

    fn text(s: &str) -> Vec<Inline> {
        vec![Inline::Text(s.into(), Span::NONE)]
    }

    #[test]
    fn a_signature_counts_only_at_the_start_of_a_block() {
        let got = blocks("h2. One\nh3. Two\n");
        assert!(
            matches!(&got[..], [Block::Heading { level: 2, inlines, .. }] if inlines.len() == 3)
        );
    }

    #[test]
    fn code_keeps_its_lines() {
        let got = blocks("bc. a\n  b\n\nbc.. c\n\n  d\n\n\np. e");
        let code: Vec<_> = got
            .iter()
            .filter_map(|b| match b {
                Block::CodeBlock { content, .. } => Some(content.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(code, ["a\n  b", "c\n\n  d"]);
        assert_eq!(got.len(), 3);
    }

    #[test]
    fn extended_signatures_apply_to_the_blocks_that_follow() {
        let got = blocks("p(x).. a\n\nb\n\np. c");
        let classes: Vec<_> = got
            .iter()
            .map(|b| match b {
                Block::Paragraph { attrs, .. } => attrs.class.as_deref(),
                _ => panic!("{b:?}"),
            })
            .collect();
        assert_eq!(classes, [Some("x"), Some("x"), None]);
    }

    #[test]
    fn lists_nest_by_marker_length() {
        let got = blocks("* a\n** b\n## c\n* d");
        let [Block::List { items, .. }] = &got[..] else {
            panic!("{got:?}")
        };
        assert_eq!(items.len(), 2);
        assert!(matches!(
            &items[0].blocks[..],
            [
                Block::Paragraph { .. },
                Block::List { ordered: false, .. },
                Block::List { ordered: true, .. }
            ]
        ));
    }

    #[test]
    fn a_table_takes_the_rest_of_its_block() {
        for (input, rows) in [
            ("|a|b|\n|c", 0),
            ("|a|b|\nfoo", 0),
            ("|", 0),
            ("|a|b|\n|c|", 2),
            ("text\n|a|", 1),
            ("table(x). s\n|a|", 1),
            ("|a|\n[x]http://x.org/", 1),
            ("|a\nb|\n|c|", 2),
        ] {
            let found = blocks(input).iter().find_map(|b| match b {
                Block::Table { rows, .. } => Some(rows.len()),
                _ => None,
            });
            assert_eq!(found.unwrap_or(0), rows, "{input}");
        }
        assert_eq!(blocks("|a|b|\n|c").len(), 1);
    }

    /// The kinds of the blocks, with those inside lists, items and cells.
    fn outline(blocks: &[Block]) -> String {
        let mut out = Vec::new();
        for block in blocks {
            out.push(match block {
                Block::Paragraph { bare: true, .. } => "bare".to_string(),
                Block::Paragraph { .. } => "p".to_string(),
                Block::Html { .. } => "html".to_string(),
                Block::LinkAlias { .. } => "alias".to_string(),
                Block::Heading { .. } => "h".to_string(),
                Block::List { items, .. } => {
                    let items: Vec<_> = items.iter().map(|i| outline(&i.blocks)).collect();
                    format!("list({})", items.join("; "))
                }
                Block::DefinitionList { items, .. } => {
                    let items: Vec<_> = items
                        .iter()
                        .map(|i| {
                            let kind = if i.is_term { "dt" } else { "dd" };
                            format!("{kind} {}", outline(&i.blocks))
                        })
                        .collect();
                    format!("dl({})", items.join("; "))
                }
                Block::Table { rows, .. } => {
                    let cells = rows.iter().flat_map(|r| &r.cells);
                    let cells: Vec<_> = cells.map(|c| outline(&c.blocks)).collect();
                    format!("table({})", cells.join("; "))
                }
                other => panic!("{other:?}"),
            });
        }
        out.join(" ")
    }

    #[test]
    fn block_structure() {
        for (input, expected) in [
            // RedCloth lists, whose `:=` may come late.
            ("- a\n- b := c", "dl(dt p; dt p; dd p)"),
            ("- long\nterm := x", "dl(dt p; dd p)"),
            ("- a\n- b", "p"),
            ("x\n- a := b", "p dl(dt p; dd p)"),
            // Lists begin at the first level.
            ("** a\n* b", "p"),
            ("x\n** a\n* b", "p"),
            ("* a\n** b", "list(p list(p))"),
            // Nested definitions.
            ("; a\n: b\n:: c\n; d", "dl(dt p; dd p dl(dd p); dt p)"),
            ("* a\n*; b\n*: c", "list(p dl(dt p; dd p))"),
            // Lists in cells.
            ("|* a\n* b|c|", "table(list(p; p); p)"),
            ("|_. x\n# a|", "table(p list(p))"),
            ("|---|", "table(p)"),
            // Aliases on any line.
            ("* \"x\":h\n[h]http://h.com/", "list(p alias)"),
            ("h1. \"x\":h\n[h]http://h.com/", "alias h"),
            ("|a|\n[h]http://h.com/\n|b|", "alias table(p; p)"),
            // Without `<p>`.
            (" a\nb", "bare"),
            ("<div>\na\n</div>", "bare"),
            ("a <div>", "bare"),
            ("p. <div>", "p"),
            ("<b>a</b>", "p"),
            // HTML blocks.
            ("<hr />", "html"),
            ("<br><br/>", "html"),
            ("<style>\n* a\n</style>", "html"),
            ("<!-- a -->", "html"),
            ("<!-- a --> b", "p"),
            ("<style> a\n* b", "p list(p)"),
        ] {
            assert_eq!(outline(&blocks(input)), expected, "{input}");
        }
    }

    #[test]
    fn attributes_with_any_characters_are_kept() {
        let (doc, diagnostics) = parse("bc[c++]. *p = 1;\n\np(a, b). x\n\np(. y");
        let [
            Block::CodeBlock { attrs: code, .. },
            Block::Paragraph { attrs: text, .. },
            Block::Paragraph { attrs: padded, .. },
        ] = &doc.blocks[..]
        else {
            panic!("{doc:?}")
        };
        assert_eq!(code.lang.as_deref(), Some("c++"));
        assert_eq!(text.class.as_deref(), Some("a, b"));
        assert_eq!(padded.indent_left, 1);
        assert_eq!(diagnostics.len(), 2);
    }

    #[test]
    fn spans_in_cells_refer_to_the_input() {
        let input = "|a|* b\r\n* c|\r\n";
        let doc = parse(input).0;
        let Block::Table { rows, .. } = &doc.blocks[0] else {
            panic!()
        };
        let [Block::List { items, .. }] = &rows[0].cells[1].blocks[..] else {
            panic!("{rows:?}")
        };
        let slices: Vec<_> = items
            .iter()
            .map(|i| &input[i.span.start..i.span.end])
            .collect();
        assert_eq!(slices, ["* b", "* c"]);
        assert_eq!(rows[0].cells[1].span, Span::new(2, 11));
    }

    #[test]
    fn spans_refer_to_the_input() {
        let input = "* caf\u{e9}\r\n  two\r\n* x";
        let (doc, _) = parse(input);
        let Block::List { items, span, .. } = &doc.blocks[0] else {
            panic!()
        };
        assert_eq!(*span, Span::new(0, input.len()));
        assert_eq!(
            &input[items[0].span.start..items[0].span.end],
            "* caf\u{e9}\r\n  two"
        );
        let Block::Paragraph { inlines, .. } = &items[0].blocks[0] else {
            panic!()
        };
        let slices: Vec<_> = inlines
            .iter()
            .map(|i| &input[i.span().start..i.span().end])
            .collect();
        assert_eq!(slices, ["caf\u{e9}", "\r\n  ", "two"]);
    }

    #[test]
    fn definition_lists() {
        for input in ["; a\n: b", "- a := b"] {
            let got = blocks(input);
            let [Block::DefinitionList { items, .. }] = &got[..] else {
                panic!("{got:?}")
            };
            for (item, expected) in items.iter().zip(["a", "b"]) {
                let [Block::Paragraph { inlines, .. }] = &item.blocks[..] else {
                    panic!("{item:?}")
                };
                assert_eq!(*inlines, text(expected));
            }
        }
    }
}
