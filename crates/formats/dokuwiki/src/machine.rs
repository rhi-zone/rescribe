//! The block-level state machine and the inline parser.
//!
//! [`Machine::step`] consumes one construct (a paragraph, a list item, a table row, ...) and
//! reports it to a [`Sink`]. `parse`, `events` and `StreamingParser` differ only in the sink and
//! in who calls `step`.

use std::borrow::Cow;

use crate::ast::{Align, Diagnostic, LinkSyntax, Separator, Severity, Span};
use crate::scan::{Atom, Mode, More, R, Scanner, is_blank, text, verbatim};

/// Nesting limit for blockquotes and lists, which would otherwise let the input choose the depth
/// of the tree. Inline nesting needs none: a format can't contain itself, so at most eight nest,
/// and blocks in a footnote can't contain another one, except for a quote.
pub(crate) const MAX_DEPTH: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Container {
    Paragraph,
    Blockquote,
    List { ordered: bool },
    ListItem,
    Table,
    TableRow,
    TableCell,
    Inline(Mode),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct CellProps {
    pub(crate) is_header: bool,
    pub(crate) align: Option<Align>,
    pub(crate) colspan: usize,
    pub(crate) continues_above: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct ImageParts<'a> {
    pub(crate) url: Cow<'a, str>,
    pub(crate) params: Option<Cow<'a, str>>,
    pub(crate) alt: Option<Cow<'a, str>>,
    pub(crate) align: Option<Align>,
}

#[derive(Debug, Clone)]
pub(crate) enum LabelParts<'a> {
    Text(Cow<'a, str>),
    Image(ImageParts<'a>),
}

#[derive(Debug, Clone)]
pub(crate) struct CodeParts<'a> {
    /// `<file>` rather than `<code>`.
    pub(crate) file: bool,
    pub(crate) language: Option<Cow<'a, str>>,
    pub(crate) filename: Option<Cow<'a, str>>,
    pub(crate) options: Option<Cow<'a, str>>,
    pub(crate) content: Cow<'a, str>,
}

fn owned(s: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(s.into_owned())
}

impl CodeParts<'_> {
    fn into_owned(self) -> CodeParts<'static> {
        CodeParts {
            file: self.file,
            language: self.language.map(owned),
            filename: self.filename.map(owned),
            options: self.options.map(owned),
            content: owned(self.content),
        }
    }
}

impl LabelParts<'_> {
    fn into_owned(self) -> LabelParts<'static> {
        match self {
            LabelParts::Text(s) => LabelParts::Text(owned(s)),
            LabelParts::Image(image) => LabelParts::Image(image.into_owned()),
        }
    }
}

impl ImageParts<'_> {
    fn into_owned(self) -> ImageParts<'static> {
        ImageParts {
            url: owned(self.url),
            params: self.params.map(owned),
            alt: self.alt.map(owned),
            align: self.align,
        }
    }
}

/// Receives parsed constructs. Positions are offsets into the document.
pub(crate) trait Sink<'a> {
    fn open(&mut self, container: Container, start: usize);
    fn close(&mut self, container: Container, end: usize);
    /// Sets the properties of the innermost open table cell. Called right before it closes.
    fn cell(&mut self, props: CellProps);
    /// Sets the properties of the innermost open table row. Called right before it closes.
    fn row(&mut self, is_header: bool, closed_by: Option<Separator>);

    fn heading(&mut self, level: u8, text: Cow<'a, str>, span: Span);
    fn horizontal_rule(&mut self, span: Span);
    fn preformatted(&mut self, content: Cow<'a, str>, span: Span);
    fn code(&mut self, code: CodeParts<'a>, span: Span);
    fn raw_block(&mut self, format: &'static str, content: Cow<'a, str>, span: Span);

    fn text(&mut self, text: Cow<'a, str>, span: Span);
    fn soft_break(&mut self, span: Span);
    fn line_break(&mut self, span: Span);
    fn entity(&mut self, source: Cow<'a, str>, span: Span);
    fn smiley(&mut self, source: Cow<'a, str>, span: Span);
    fn control_macro(&mut self, name: Cow<'a, str>, span: Span);
    fn rss(&mut self, source: Cow<'a, str>, span: Span);
    fn nowiki(&mut self, content: Cow<'a, str>, tag: bool, span: Span);
    fn raw_inline(&mut self, format: &'static str, content: Cow<'a, str>, span: Span);
    fn link(
        &mut self,
        url: Cow<'a, str>,
        label: Option<(LabelParts<'a>, Span)>,
        syntax: LinkSyntax,
        span: Span,
    );
    fn image(&mut self, image: ImageParts<'a>, span: Span);

    fn diagnostic(&mut self, diagnostic: Diagnostic);
}

/// Whether the line end before the current position can still start a block. DokuWiki's list,
/// table and indented-code patterns begin with that line end, but a list or table that just
/// ended has consumed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    Start,
    AfterConsumedNewline,
    Middle,
}

#[derive(Debug, Clone)]
pub(crate) struct State {
    line: Line,
    /// Depth and type of each open list, outermost first.
    lists: Vec<(usize, bool)>,
    in_table: bool,
    /// Every row of the open table so far belongs to its head.
    in_table_head: bool,
    quote_depth: usize,
}

impl State {
    pub(crate) fn new() -> Self {
        State {
            line: Line::Start,
            lists: Vec::new(),
            in_table: false,
            in_table_head: false,
            quote_depth: 0,
        }
    }
}

pub(crate) struct Machine<'a> {
    scanner: Scanner<'a>,
    /// Document offset of the first byte of the scanner's input.
    base: usize,
    pub(crate) pos: usize,
    pub(crate) state: State,
    /// Parsing the text of a blockquote, where headlines and further quotes aren't recognized.
    quoted: bool,
    /// Parsing a block in a footnote.
    in_footnote: bool,
    /// The last indented code block was left out because it held only blanks.
    skipped_code: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockStart {
    List,
    Preformatted,
    Blank,
    Header,
    Table,
    Rule,
    Quote,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    Paragraph,
    ListItem,
    TableCell,
}

/// Where [`Machine::inline`] stopped.
struct Stop {
    at: usize,
    /// End of the content, without trailing blanks.
    content_end: usize,
}

/// Forwards a blockquote's content to the outer sink, mapping positions in the unprefixed text
/// back to the document.
struct QuoteSink<'s, 'a> {
    outer: &'s mut dyn Sink<'a>,
    /// Offset in the unprefixed text and in the document of each line, in order.
    lines: &'s [(usize, usize)],
}

impl QuoteSink<'_, '_> {
    fn start(&self, at: usize) -> usize {
        let line = self.lines.partition_point(|&(from, _)| from <= at) - 1;
        let (from, to) = self.lines[line];
        to + (at - from)
    }

    fn end(&self, at: usize) -> usize {
        at.checked_sub(1)
            .map_or_else(|| self.start(0), |last| self.start(last) + 1)
    }

    fn span(&self, span: Span) -> Span {
        Span::new(self.start(span.start), self.end(span.end))
    }
}

impl<'b> Sink<'b> for QuoteSink<'_, '_> {
    fn open(&mut self, container: Container, start: usize) {
        self.outer.open(container, self.start(start));
    }

    fn close(&mut self, container: Container, end: usize) {
        self.outer.close(container, self.end(end));
    }

    fn cell(&mut self, props: CellProps) {
        self.outer.cell(props);
    }

    fn row(&mut self, is_header: bool, closed_by: Option<Separator>) {
        self.outer.row(is_header, closed_by);
    }

    fn heading(&mut self, level: u8, text: Cow<'b, str>, span: Span) {
        self.outer.heading(level, owned(text), self.span(span));
    }

    fn horizontal_rule(&mut self, span: Span) {
        self.outer.horizontal_rule(self.span(span));
    }

    fn preformatted(&mut self, content: Cow<'b, str>, span: Span) {
        self.outer.preformatted(owned(content), self.span(span));
    }

    fn code(&mut self, code: CodeParts<'b>, span: Span) {
        self.outer.code(code.into_owned(), self.span(span));
    }

    fn raw_block(&mut self, format: &'static str, content: Cow<'b, str>, span: Span) {
        self.outer
            .raw_block(format, owned(content), self.span(span));
    }

    fn text(&mut self, text: Cow<'b, str>, span: Span) {
        self.outer.text(owned(text), self.span(span));
    }

    fn soft_break(&mut self, span: Span) {
        self.outer.soft_break(self.span(span));
    }

    fn line_break(&mut self, span: Span) {
        self.outer.line_break(self.span(span));
    }

    fn entity(&mut self, source: Cow<'b, str>, span: Span) {
        self.outer.entity(owned(source), self.span(span));
    }

    fn smiley(&mut self, source: Cow<'b, str>, span: Span) {
        self.outer.smiley(owned(source), self.span(span));
    }

    fn control_macro(&mut self, name: Cow<'b, str>, span: Span) {
        self.outer.control_macro(owned(name), self.span(span));
    }

    fn rss(&mut self, source: Cow<'b, str>, span: Span) {
        self.outer.rss(owned(source), self.span(span));
    }

    fn nowiki(&mut self, content: Cow<'b, str>, tag: bool, span: Span) {
        self.outer.nowiki(owned(content), tag, self.span(span));
    }

    fn raw_inline(&mut self, format: &'static str, content: Cow<'b, str>, span: Span) {
        self.outer
            .raw_inline(format, owned(content), self.span(span));
    }

    fn link(
        &mut self,
        url: Cow<'b, str>,
        label: Option<(LabelParts<'b>, Span)>,
        syntax: LinkSyntax,
        span: Span,
    ) {
        let label = label.map(|(label, span)| (label.into_owned(), self.span(span)));
        self.outer.link(owned(url), label, syntax, self.span(span));
    }

    fn image(&mut self, image: ImageParts<'b>, span: Span) {
        self.outer.image(image.into_owned(), self.span(span));
    }

    fn diagnostic(&mut self, mut diagnostic: Diagnostic) {
        diagnostic.span = self.span(diagnostic.span);
        self.outer.diagnostic(diagnostic);
    }
}

impl<'a> Machine<'a> {
    /// `eof` says whether `src` ends where the document ends.
    pub(crate) fn new(src: &'a [u8], base: usize, eof: bool, state: State) -> Self {
        Machine {
            scanner: Scanner::new(src, eof),
            base,
            pos: 0,
            state,
            quoted: false,
            in_footnote: false,
            skipped_code: false,
        }
    }

    /// Parses the next construct. Returns false at the end of the document.
    ///
    /// On [`More`], `pos` is unchanged, but the caller has to restore `state` and discard what
    /// the sink received.
    pub(crate) fn step<S: Sink<'a>>(&mut self, sink: &mut S) -> R<bool> {
        let start = self.pos;
        let result = self.construct(sink);
        if result.is_err() {
            self.pos = start;
        }
        result
    }

    fn construct<S: Sink<'a>>(&mut self, sink: &mut S) -> R<bool> {
        if self.state.quote_depth > 0 {
            self.quote(sink)?;
            return Ok(true);
        }
        if !self.state.lists.is_empty() {
            self.list_item(sink)?;
            return Ok(true);
        }
        if self.state.in_table {
            self.table_row(sink)?;
            return Ok(true);
        }
        let start = self.pos;
        if self.scanner.at(start)?.is_none() {
            return Ok(false);
        }
        if self.state.line == Line::Middle {
            let next = self.scanner.skip_blanks(start)?;
            if let Some(len) = self.scanner.newline(next)? {
                self.pos = next + len;
                self.state.line = Line::Start;
            } else {
                self.paragraph(sink, next)?;
            }
            return Ok(true);
        }
        match self.block_start(start, self.state.line == Line::Start)? {
            Some(BlockStart::List) => self.list_item(sink)?,
            Some(BlockStart::Preformatted) => self.preformatted(sink)?,
            Some(BlockStart::Blank) => {
                let (end, len) = self.scanner.line_end(start)?;
                self.pos = end + len;
                self.state.line = Line::Start;
            }
            Some(BlockStart::Header) => self.header(sink)?,
            Some(BlockStart::Table) => {
                sink.open(Container::Table, self.base + start);
                self.state.in_table = true;
                self.state.in_table_head = true;
                self.table_row(sink)?;
            }
            Some(BlockStart::Rule) => {
                let (end, len) = self.scanner.line_end(start)?;
                sink.horizontal_rule(self.span(start, end));
                self.pos = end + len;
                self.state.line = Line::Start;
            }
            Some(BlockStart::Quote) => self.quote(sink)?,
            None => {
                let content = self.scanner.skip_blanks(start)?;
                self.paragraph(sink, content)?;
            }
        }
        Ok(true)
    }

    fn span(&self, start: usize, end: usize) -> Span {
        Span::new(self.base + start, self.base + end)
    }

    fn trim_end(&self, start: usize, mut end: usize) -> usize {
        while end > start && is_blank(self.scanner.src[end - 1]) {
            end -= 1;
        }
        end
    }

    /// The block other than a paragraph that starts with the line at `i`. `newline` says whether
    /// the line end before `i` is available.
    fn block_start(&self, i: usize, newline: bool) -> R<Option<BlockStart>> {
        let s = &self.scanner;
        let Some(first) = s.at(i)? else {
            return Ok(None);
        };
        if newline {
            if self.list_marker(i)?.is_some() {
                return Ok(Some(BlockStart::List));
            }
            if self.indentation(i)?.is_some() {
                return Ok(Some(BlockStart::Preformatted));
            }
        }
        let content = s.skip_blanks(i)?;
        if s.newline(content)?.is_some() {
            return Ok(Some(BlockStart::Blank));
        }
        if !self.quoted && s.starts_with(content, "==")? && self.header_parts(content)?.is_some() {
            return Ok(Some(BlockStart::Header));
        }
        if first == b'>' && !self.quoted {
            return Ok(Some(BlockStart::Quote));
        }
        if !newline {
            return Ok(None);
        }
        if matches!(first, b'|' | b'^') {
            return Ok(Some(BlockStart::Table));
        }
        if first == b'-' && s.starts_with(i, "----")? {
            let mut end = i + 4;
            while s.at(end)? == Some(b'-') {
                end += 1;
            }
            if s.newline(end)?.is_some() {
                return Ok(Some(BlockStart::Rule));
            }
        }
        Ok(None)
    }

    /// The length of an indented code line's prefix.
    fn indentation(&self, i: usize) -> R<Option<usize>> {
        let s = &self.scanner;
        Ok(match s.at(i)? {
            Some(b'\t') => Some(1),
            Some(b' ') if s.at(i + 1)? == Some(b' ') => Some(2),
            _ => None,
        })
    }

    /// For a list item line at `i`: its depth, whether it is ordered, and its content's position.
    fn list_marker(&self, i: usize) -> R<Option<(usize, bool, usize)>> {
        let s = &self.scanner;
        let Some(indent @ (b' ' | b'\t')) = s.at(i)? else {
            return Ok(None);
        };
        let mut marker = i;
        while s.at(marker)? == Some(indent) {
            marker += 1;
        }
        let ordered = match s.at(marker)? {
            Some(b'-') => true,
            Some(b'*') => false,
            _ => return Ok(None),
        };
        let depth = if indent == b' ' {
            (marker - i) / 2
        } else {
            marker - i
        };
        Ok((depth > 0).then_some((depth, ordered, marker + 1)))
    }

    /// For a headline starting at `i`: its level, its text's range, its end and the line end.
    #[allow(clippy::type_complexity)]
    fn header_parts(&self, i: usize) -> R<Option<(u8, (usize, usize), usize, usize)>> {
        let src = self.scanner.src;
        let (line_end, len) = self.scanner.line_end(i)?;
        let end = self.trim_end(i, line_end);
        if end - i < 5 || !src[i..end].ends_with(b"==") {
            return Ok(None);
        }
        let run = src[i..end].iter().take_while(|&&c| c == b'=').count();
        let level = 7 - run.min(6) as u8;
        let (mut from, mut to) = (i + run, end);
        while to > from && src[to - 1] == b'=' {
            to -= 1;
        }
        while from < to && is_blank(src[from]) {
            from += 1;
        }
        to = self.trim_end(from, to);
        Ok(Some((level, (from, to), end, line_end + len)))
    }

    fn header<S: Sink<'a>>(&mut self, sink: &mut S) -> R<()> {
        let start = self.scanner.skip_blanks(self.pos)?;
        if let Some((level, (from, to), end, next)) = self.header_parts(start)? {
            let text = text(&self.scanner.src[from..to]);
            sink.heading(level, text, self.span(start, end));
            self.pos = next;
        }
        self.state.line = Line::Start;
        Ok(())
    }

    fn preformatted<S: Sink<'a>>(&mut self, sink: &mut S) -> R<()> {
        let start = self.pos;
        let mut content: Vec<u8> = Vec::new();
        let mut line = start;
        let mut end;
        loop {
            let from = line + self.indentation(line)?.unwrap_or(0);
            let len;
            (end, len) = self.scanner.line_end(from)?;
            content.extend_from_slice(&self.scanner.src[from..end]);
            line = end + len;
            if len == 0 || self.indentation(line)?.is_none() {
                break;
            }
            content.push(b'\n');
        }
        self.skipped_code = content.iter().all(u8::is_ascii_whitespace);
        if !self.skipped_code {
            let content = text(&content);
            let content = content.trim_matches('\n').to_string();
            sink.preformatted(Cow::Owned(content), self.span(start, end));
        }
        self.pos = line;
        self.state.line = match self.scanner.at(line)? {
            Some(c) if is_blank(c) => Line::AfterConsumedNewline,
            _ => Line::Start,
        };
        Ok(())
    }

    fn list_item<S: Sink<'a>>(&mut self, sink: &mut S) -> R<()> {
        let start = self.pos;
        let Some((mut depth, ordered, content)) = self.list_marker(start)? else {
            return Ok(());
        };
        let at = self.base + start;
        // Lists closed by this item end where the previous line did.
        let previous_end = self.base + self.before_newline(start);
        let lists = &mut self.state.lists;
        let mut open_list = true;
        if let Some(&(outermost, _)) = lists.first() {
            depth = depth.max(outermost);
            let top = lists[lists.len() - 1].0;
            if depth > top && lists.len() >= MAX_DEPTH {
                sink.diagnostic(
                    Diagnostic::new(
                        Severity::Warning,
                        "list nested too deeply; level kept as is",
                    )
                    .with_code("dokuwiki::list-depth")
                    .with_span(Span::new(at, self.base + content)),
                );
                depth = top;
            }
            if depth <= top {
                sink.close(Container::ListItem, previous_end);
                while let Some(&(current, was_ordered)) = lists.last()
                    && current > depth
                {
                    sink.close(
                        Container::List {
                            ordered: was_ordered,
                        },
                        previous_end,
                    );
                    sink.close(Container::ListItem, previous_end);
                    lists.pop();
                }
                if let Some(&(current, was_ordered)) = lists.last() {
                    depth = current;
                    if was_ordered == ordered {
                        open_list = false;
                    } else {
                        sink.close(
                            Container::List {
                                ordered: was_ordered,
                            },
                            previous_end,
                        );
                        lists.pop();
                    }
                }
            }
        }
        if open_list {
            sink.open(Container::List { ordered }, at);
            lists.push((depth, ordered));
        }
        sink.open(Container::ListItem, at);
        let content = self.scanner.skip_blanks(content)?;
        let stop = self.inline(sink, content, Context::ListItem)?;
        let len = self.scanner.newline(stop.at)?.unwrap_or(0);
        let next = stop.at + len;
        if len == 0 || self.list_marker(next)?.is_none() {
            let end = self.base + stop.at;
            while let Some((_, ordered)) = self.state.lists.pop() {
                sink.close(Container::ListItem, end);
                sink.close(Container::List { ordered }, end);
            }
            self.state.line = Line::AfterConsumedNewline;
        }
        self.pos = next;
        Ok(())
    }

    /// The position before the line end that precedes `i`.
    fn before_newline(&self, i: usize) -> usize {
        if self.scanner.src[..i].ends_with(b"\r\n") {
            i - 2
        } else {
            i.saturating_sub(1)
        }
    }

    fn separator(&self, i: usize) -> Separator {
        match self.scanner.src[i] {
            b'^' => Separator::Header,
            _ => Separator::Data,
        }
    }

    fn table_row<S: Sink<'a>>(&mut self, sink: &mut S) -> R<()> {
        let start = self.pos;
        sink.open(Container::TableRow, self.base + start);
        let mut i = start;
        let (mut header_cells, mut data_cells) = (0, 0);
        let mut count = |separator: Separator| match separator {
            Separator::Header => header_cells += 1,
            Separator::Data => data_cells += 1,
        };
        let mut closed_by = None;
        let end = loop {
            // `i` is at a cell separator.
            let separator = self.separator(i);
            count(separator);
            let after = i + 1;
            let content = self.scanner.skip_blanks(after)?;
            if self.scanner.newline(content)?.is_some() {
                closed_by = Some(separator);
                break content;
            }
            sink.open(Container::TableCell, self.base + i);
            let marker_end = if self.scanner.starts_with(content, ":::")? {
                let end = self.scanner.skip_blanks(content + 3)?;
                matches!(self.scanner.at(end)?, Some(b'|' | b'^')).then_some(end)
            } else {
                None
            };
            let (stop, align) = if let Some(end) = marker_end {
                (end, None)
            } else {
                let stop = self.inline(sink, content, Context::TableCell)?;
                let wide = |from: usize, to: usize| {
                    to - from >= 2 || self.scanner.src[from..to].contains(&b'\t')
                };
                let left_pad = wide(after, content);
                let align = if content == stop.at {
                    left_pad.then_some(Align::Left)
                } else {
                    match (left_pad, wide(stop.content_end, stop.at)) {
                        (true, true) => Some(Align::Center),
                        (true, false) => Some(Align::Right),
                        (false, true) => Some(Align::Left),
                        (false, false) => None,
                    }
                };
                (stop.at, align)
            };
            let mut colspan = 1;
            i = stop;
            let separated = self.scanner.newline(i)?.is_none();
            if separated {
                while matches!(self.scanner.at(i + 1)?, Some(b'|' | b'^')) {
                    count(self.separator(i));
                    i += 1;
                    colspan += 1;
                }
            }
            sink.cell(CellProps {
                is_header: separator == Separator::Header,
                align,
                colspan,
                continues_above: marker_end.is_some(),
            });
            sink.close(Container::TableCell, self.base + i + usize::from(separated));
            if !separated {
                sink.diagnostic(
                    Diagnostic::new(Severity::Warning, "table row doesn't end in a separator")
                        .with_code("dokuwiki::unclosed-table-row")
                        .with_span(self.span(start, i)),
                );
                break i;
            }
        };
        let head = self.state.in_table_head
            && header_cells > 0
            && data_cells <= 2
            && 2 * data_cells <= header_cells;
        self.state.in_table_head = head;
        sink.row(head, closed_by);
        sink.close(Container::TableRow, self.base + end);
        let len = self.scanner.newline(end)?.unwrap_or(0);
        let next = end + len;
        if len == 0 || !matches!(self.scanner.at(next)?, Some(b'|' | b'^')) {
            sink.close(Container::Table, self.base + end);
            let text = self.scanner.skip_blanks(next)?;
            if len > 0
                && self.scanner.newline(text)?.is_none()
                && self.block_start(next, true)? == Some(BlockStart::Preformatted)
            {
                sink.diagnostic(
                    Diagnostic::new(
                        Severity::Warning,
                        "indented line after a table, which DokuWiki drops, kept as text",
                    )
                    .with_code("dokuwiki::indented-after-table")
                    .with_span(self.span(next, self.scanner.line_end(next)?.0)),
                );
            }
            self.state.in_table = false;
            self.state.line = Line::AfterConsumedNewline;
        }
        self.pos = next;
        Ok(())
    }

    /// The depth of the quote line at `i` and the position of its content.
    fn quote_prefix(&self, mut i: usize) -> R<(usize, usize)> {
        let mut depth = 0;
        while depth < MAX_DEPTH && self.scanner.at(i)? == Some(b'>') {
            depth += 1;
            i += 1;
            if self.scanner.at(i)? == Some(b' ') {
                i += 1;
            }
        }
        Ok((depth, i))
    }

    /// Parses consecutive quote lines of one depth. Their text without the prefixes is a
    /// document of its own.
    fn quote<S: Sink<'a>>(&mut self, sink: &mut S) -> R<()> {
        let start = self.pos;
        let (depth, mut from) = self.quote_prefix(start)?;
        if depth == MAX_DEPTH && self.scanner.at(from)? == Some(b'>') {
            sink.diagnostic(
                Diagnostic::new(
                    Severity::Warning,
                    "quote nested too deeply; `>` kept as text",
                )
                .with_code("dokuwiki::quote-depth")
                .with_span(self.span(start, from)),
            );
        }
        let mut body: Vec<u8> = Vec::new();
        let mut lines = Vec::new();
        let (end, next) = loop {
            lines.push((body.len(), self.base + from));
            let (end, len) = self.scanner.line_end(from)?;
            body.extend_from_slice(&self.scanner.src[from..end]);
            let next = end + len;
            if len == 0 || self.scanner.at(next)? != Some(b'>') {
                break (end, next);
            }
            let (next_depth, content) = self.quote_prefix(next)?;
            if next_depth != depth {
                break (end, next);
            }
            body.push(b'\n');
            from = content;
        };
        let previous_end = self.base + self.before_newline(start);
        while self.state.quote_depth > depth {
            sink.close(Container::Blockquote, previous_end);
            self.state.quote_depth -= 1;
        }
        while self.state.quote_depth < depth {
            sink.open(Container::Blockquote, self.base + start);
            self.state.quote_depth += 1;
        }
        {
            let mut inner = Machine::new(&body, 0, true, State::new());
            inner.quoted = true;
            inner.scanner.quote_lines = false;
            let mut mapped = QuoteSink {
                outer: sink,
                lines: &lines,
            };
            while inner.step(&mut mapped)? {}
        }
        if self.scanner.at(next)? != Some(b'>') {
            for _ in 0..depth {
                sink.close(Container::Blockquote, self.base + end);
            }
            self.state.quote_depth = 0;
            self.state.line = Line::Start;
        }
        self.pos = next;
        Ok(())
    }

    fn paragraph<S: Sink<'a>>(&mut self, sink: &mut S, start: usize) -> R<()> {
        self.inline(sink, start, Context::Paragraph).map(drop)
    }

    /// Whether the line at `i` ends the paragraph before it.
    fn ends_paragraph(&self, i: usize) -> R<bool> {
        Ok(self.scanner.at(i)?.is_none() || self.block_start(i, true)?.is_some())
    }

    /// Parses inline content from `start`, which isn't a blank.
    ///
    /// In a paragraph this also opens and closes the paragraph, consumes the code block that
    /// interrupts it, if any, and updates `pos` and `state`. In a list item or table cell it
    /// stops at the line end or separator.
    fn inline<S: Sink<'a>>(&mut self, sink: &mut S, start: usize, context: Context) -> R<Stop> {
        let mut run = Run {
            text: start,
            content_end: start,
            open: context != Context::Paragraph,
            line_break: None,
        };
        // Open formats and where each closes. A format only opens if it closes before the one
        // around it, so the top closes first. Only blocks in a footnote can go past a closer,
        // since their content doesn't end at one.
        let mut stack: Vec<(Mode, usize)> = Vec::new();
        let mut i = start;
        loop {
            let mut closer = None;
            if let Some((mode, close)) = stack.last_mut() {
                let delimiter = mode.delimiters().1;
                if *mode == Mode::Footnote {
                    if self.scanner.starts_with(i, delimiter)? {
                        closer = Some((*mode, delimiter.len()));
                    }
                } else if *close >= i {
                    closer = (*close == i).then_some((*mode, delimiter.len()));
                } else {
                    match self.scanner.closer(*mode, i)? {
                        Some(next) => *close = next,
                        None => closer = Some((*mode, 0)),
                    }
                    if *close == i {
                        closer = Some((*mode, delimiter.len()));
                    }
                }
            }
            if let Some((mode, len)) = closer {
                self.flush(sink, &mut run, i, false);
                if let Some(span) = run.line_break.take() {
                    sink.soft_break(span);
                }
                i += len;
                sink.close(Container::Inline(mode), self.base + i);
                stack.pop();
                run.skip_to(i);
                continue;
            }
            let in_footnote = stack
                .last()
                .is_some_and(|&(mode, _)| mode == Mode::Footnote);
            if let Some(len) = self.scanner.newline(i)? {
                if in_footnote && len > 0 && self.starts_footnote_block(i + len, true)? {
                    self.flush(sink, &mut run, i, true);
                    let from = run
                        .line_break
                        .take()
                        .map_or(self.base + i, |span| span.start);
                    let reported;
                    (i, reported) = self.footnote_blocks(sink, i + len)?;
                    run.skip_to(i);
                    if !reported {
                        run.line_break = Some(Span::new(from, self.base + i));
                    }
                    if let Some((_, close)) = stack.last_mut()
                        && *close < i
                    {
                        *close = self
                            .scanner
                            .closer(Mode::Footnote, i)?
                            .unwrap_or(usize::MAX);
                    }
                    if self.scanner.newline(i)?.is_none() {
                        i = self.scanner.skip_blanks(i)?;
                        run.text = i;
                    }
                    continue;
                }
                let ends = stack.is_empty()
                    && (context != Context::Paragraph || self.ends_paragraph(i + len)?);
                if ends || len == 0 {
                    self.flush(sink, &mut run, i, true);
                    if !stack.is_empty() {
                        sink.diagnostic(
                            Diagnostic::new(
                                Severity::Warning,
                                "footnote whose closer is in a list or table runs to the end",
                            )
                            .with_code("dokuwiki::unclosed-footnote")
                            .with_span(self.span(i, i)),
                        );
                    }
                    while let Some((mode, _)) = stack.pop() {
                        sink.close(Container::Inline(mode), self.base + i);
                        run.content_end = i;
                    }
                    if context == Context::Paragraph {
                        self.end_paragraph(sink, &run);
                        self.pos = i + len;
                        self.state.line = Line::Start;
                    }
                    return Ok(Stop {
                        at: i,
                        content_end: run.content_end,
                    });
                }
                self.flush(sink, &mut run, i, true);
                if in_footnote && let Some(span) = &mut run.line_break {
                    // Blank lines don't separate anything here.
                    span.end = self.base + i + len;
                } else {
                    self.start_content(sink, &mut run, i);
                    run.line_break = Some(self.span(i, i + len));
                }
                if !stack.is_empty() && !in_footnote {
                    self.start_content(sink, &mut run, i);
                }
                i = self.scanner.skip_blanks(i + len)?;
                run.text = i;
                continue;
            }
            let c = self.scanner.src[i];
            if stack.is_empty() && context == Context::TableCell && matches!(c, b'|' | b'^') {
                self.flush(sink, &mut run, i, true);
                return Ok(Stop {
                    at: i,
                    content_end: run.content_end,
                });
            }
            if let Some(mode) = self.scanner.opener(i)?
                && !(mode == Mode::Footnote && self.in_footnote)
            {
                let content = i + mode.delimiters().0.len();
                let close = self.scanner.closer(mode, content)?;
                let limit = match stack.last() {
                    Some(&(_, close)) => close,
                    None if self.in_footnote => self
                        .scanner
                        .closer(Mode::Footnote, content)?
                        .unwrap_or(usize::MAX),
                    None => usize::MAX,
                };
                if let Some(close) = close.filter(|&close| close < limit) {
                    self.flush(sink, &mut run, i, false);
                    self.start_content(sink, &mut run, i);
                    sink.open(Container::Inline(mode), self.base + i);
                    stack.push((mode, close));
                    i = content;
                    run.skip_to(i);
                } else {
                    self.unclosed(sink, i, content);
                    i += 1;
                }
                continue;
            }
            let protected = stack.last().is_none_or(|&(mode, _)| mode == Mode::Footnote);
            let limit = stack.last().map_or(usize::MAX, |&(_, close)| close);
            match self.scanner.atom(i, protected)? {
                Some((atom, end)) if end <= limit => {
                    let interrupts =
                        atom.is_block() && context == Context::Paragraph && stack.is_empty();
                    self.flush(sink, &mut run, i, interrupts);
                    if interrupts {
                        self.end_paragraph(sink, &run);
                    } else {
                        self.start_content(sink, &mut run, i);
                    }
                    self.atom(sink, atom, i, end);
                    if interrupts {
                        self.pos = end;
                        self.state.line = Line::Middle;
                        return Ok(Stop {
                            at: end,
                            content_end: end,
                        });
                    }
                    i = end;
                    run.skip_to(i);
                }
                _ => {
                    if matches!(c, b'[' | b'{' | b'%') && self.scanner.at(i + 1)? == Some(c) {
                        self.unclosed(sink, i, i + 2);
                    }
                    i += 1;
                }
            }
        }
    }

    fn unclosed<S: Sink<'a>>(&self, sink: &mut S, start: usize, end: usize) {
        sink.diagnostic(
            Diagnostic::new(Severity::Info, "delimiter without a closer kept as text")
                .with_code("dokuwiki::unclosed-delimiter")
                .with_span(self.span(start, end)),
        );
    }

    /// Emits the pending text up to `end`.
    fn flush<S: Sink<'a>>(&self, sink: &mut S, run: &mut Run, end: usize, trim: bool) {
        let end = if trim {
            self.trim_end(run.text, end)
        } else {
            end
        };
        if end > run.text {
            self.start_content(sink, run, run.text);
            sink.text(
                text(&self.scanner.src[run.text..end]),
                self.span(run.text, end),
            );
            run.content_end = end;
        }
        run.text = end;
    }

    /// Reports what has to precede the content at `at`.
    fn start_content<S: Sink<'a>>(&self, sink: &mut S, run: &mut Run, at: usize) {
        if !run.open {
            sink.open(Container::Paragraph, self.base + at);
            run.open = true;
        }
        if let Some(span) = run.line_break.take() {
            sink.soft_break(span);
        }
    }

    fn end_paragraph<S: Sink<'a>>(&self, sink: &mut S, run: &Run) {
        if run.open {
            sink.close(Container::Paragraph, self.base + run.content_end);
        }
    }

    /// Whether the line at `i`, inside a footnote, starts a block other than text.
    fn starts_footnote_block(&self, i: usize, newline: bool) -> R<bool> {
        Ok(matches!(
            self.block_start(i, newline)?,
            Some(
                BlockStart::List
                    | BlockStart::Preformatted
                    | BlockStart::Table
                    | BlockStart::Rule
                    | BlockStart::Quote
            )
        ))
    }

    /// Parses the block at `at`, inside a footnote, and those directly after it. Returns where
    /// the text of the footnote continues, and whether anything was reported.
    fn footnote_blocks<S: Sink<'a>>(&mut self, sink: &mut S, at: usize) -> R<(usize, bool)> {
        let outer = std::mem::replace(&mut self.state, State::new());
        let was_in_footnote = std::mem::replace(&mut self.in_footnote, true);
        self.pos = at;
        let mut reported = false;
        loop {
            self.skipped_code = false;
            self.construct(sink)?;
            reported |= !self.skipped_code;
            let open =
                !self.state.lists.is_empty() || self.state.in_table || self.state.quote_depth > 0;
            if !open && !self.starts_footnote_block(self.pos, self.state.line == Line::Start)? {
                break;
            }
        }
        self.state = outer;
        self.in_footnote = was_in_footnote;
        Ok((self.pos, reported))
    }

    fn atom<S: Sink<'a>>(&self, sink: &mut S, atom: Atom, start: usize, end: usize) {
        let src = self.scanner.src;
        let span = self.span(start, end);
        let whole = &src[start..end];
        let inner = |open: usize, close: usize| &src[start + open..end - close];
        match atom {
            Atom::LineBreak => sink.line_break(span),
            Atom::Entity => sink.entity(text(whole), span),
            Atom::Smiley => sink.smiley(text(whole), span),
            Atom::Macro => sink.control_macro(text(inner(2, 2)), span),
            Atom::Percent => sink.nowiki(verbatim(inner(2, 2)), false, span),
            Atom::NowikiTag => sink.nowiki(verbatim(inner(8, 9)), true, span),
            Atom::Bare => sink.link(text(whole), None, LinkSyntax::Bare, span),
            Atom::Email => sink.link(text(inner(1, 1)), None, LinkSyntax::Email, span),
            Atom::Link => self.link(sink, start, end),
            Atom::Media => {
                let content = inner(2, 2);
                match content.strip_prefix(b"rss>") {
                    Some(source) if !source.is_empty() && !source.contains(&b'}') => {
                        sink.rss(verbatim(source), span);
                    }
                    _ => sink.image(image_parts(content), span),
                }
            }
            Atom::Code | Atom::File => {
                sink.code(code_parts(inner(5, 7), atom == Atom::File), span);
            }
            Atom::RawInline(format) => {
                let content = inner(format.len() + 2, format.len() + 3);
                sink.raw_inline(format, verbatim(content), span);
            }
            Atom::RawBlock(format) => {
                let content = inner(format.len() + 2, format.len() + 3);
                sink.raw_block(format, verbatim(content), span);
            }
        }
    }

    fn link<S: Sink<'a>>(&self, sink: &mut S, start: usize, end: usize) {
        let content = &self.scanner.src[start + 2..end - 2];
        let bar = content.iter().position(|&c| c == b'|');
        let target = content[..bar.unwrap_or(content.len())].trim_ascii();
        let label = bar.map(|bar| {
            let label = &content[bar + 1..];
            let image = label
                .strip_prefix(b"{{")
                .and_then(|rest| rest.strip_suffix(b"}}"))
                .filter(|image| !image.is_empty() && !image.contains(&b'}'));
            let parts = match image {
                Some(image) => LabelParts::Image(image_parts(image)),
                None => LabelParts::Text(verbatim(label)),
            };
            (parts, self.span(start + 2 + bar + 1, end - 2))
        });
        sink.link(
            verbatim(target),
            label,
            LinkSyntax::Bracket,
            self.span(start, end),
        );
    }
}

/// The text not yet reported by [`Machine::inline`].
struct Run {
    text: usize,
    content_end: usize,
    /// The container of the content has been opened.
    open: bool,
    /// A line end not yet reported: before a code block it isn't content.
    line_break: Option<Span>,
}

impl Run {
    fn skip_to(&mut self, i: usize) {
        self.text = i;
        self.content_end = i;
    }
}

fn image_parts(content: &[u8]) -> ImageParts<'_> {
    let bar = content.iter().position(|&c| c == b'|');
    let target = &content[..bar.unwrap_or(content.len())];
    let align = match (target.starts_with(b" "), target.ends_with(b" ")) {
        (true, true) => Some(Align::Center),
        (true, false) => Some(Align::Right),
        (false, true) => Some(Align::Left),
        (false, false) => None,
    };
    let target = target.trim_ascii();
    let query = target.iter().rposition(|&c| c == b'?');
    ImageParts {
        url: verbatim(&target[..query.unwrap_or(target.len())]),
        params: query.map(|query| verbatim(&target[query + 1..])),
        alt: bar.map(|bar| verbatim(&content[bar + 1..])),
        align,
    }
}

/// `content` is what lies between `<code` and `</code>`.
fn code_parts(content: &[u8], file: bool) -> CodeParts<'_> {
    let bracket = content.iter().position(|&c| c == b'>');
    let attributes = &content[..bracket.unwrap_or(content.len())];
    let body = bracket.map_or(&[][..], |bracket| &content[bracket + 1..]);
    let body = body
        .strip_prefix(b"\r\n")
        .or_else(|| body.strip_prefix(b"\n"))
        .unwrap_or(body);
    let body = body
        .strip_suffix(b"\r\n")
        .or_else(|| body.strip_suffix(b"\n"))
        .unwrap_or(body);

    let open = attributes.iter().position(|&c| c == b'[');
    let close = attributes.iter().rposition(|&c| c == b']');
    let (options, names) = match (open, close) {
        (Some(open), Some(close)) if open < close => (
            Some(verbatim(&attributes[open..=close])),
            Cow::Owned([&attributes[..open], &attributes[close + 1..]].concat()),
        ),
        _ => (None, Cow::Borrowed(attributes)),
    };
    let (language, filename) = match names {
        Cow::Borrowed(names) => {
            let (language, filename) = code_names(names);
            (language.map(verbatim), filename.map(verbatim))
        }
        Cow::Owned(names) => {
            let (language, filename) = code_names(&names);
            (
                language.map(|s| owned(verbatim(s))),
                filename.map(|s| owned(verbatim(s))),
            )
        }
    };
    CodeParts {
        file,
        language,
        filename,
        options,
        content: verbatim(body),
    }
}

/// Splits `language filename`; `-` stands for no language.
fn code_names(names: &[u8]) -> (Option<&[u8]>, Option<&[u8]>) {
    let names = names.trim_ascii();
    let split = names
        .iter()
        .position(u8::is_ascii_whitespace)
        .unwrap_or(names.len());
    let (language, filename) = names.split_at(split);
    let filename = filename.trim_ascii();
    (
        Some(language).filter(|l| !l.is_empty() && *l != b"-"),
        Some(filename).filter(|f| !f.is_empty()),
    )
}

/// Runs the machine to the end of a complete document.
pub(crate) fn run<'a, S: Sink<'a>>(src: &'a [u8], sink: &mut S) {
    let mut machine = Machine::new(src, 0, true, State::new());
    loop {
        match machine.step(sink) {
            Ok(true) => {}
            Ok(false) | Err(More) => break,
        }
    }
}
