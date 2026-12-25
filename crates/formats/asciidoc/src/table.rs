//! Tables, parsed a line at a time.
//!
//! A row is emitted when the next one starts, so the table holds at most one
//! row. The first row can't be emitted earlier: whether it is a header depends
//! on the line after it.

use crate::ast::*;
use crate::block::{Line, Machine, Src};
use crate::inline::Newlines;
use crate::sink::Sink;
use crate::source::{normalize_newlines, unescape};
use std::ops::Range;

/// Cap on the repeat counts `n*` of cells and columns.
const MAX_REPEAT: usize = 1000;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Format {
    /// Cells start with the separator, which a specifier may precede.
    Psv,
    /// Separated values, quoted with `"`.
    Csv,
    /// Separated values, escaped with `\`.
    Dsv,
}

/// The data format and cell separator of a table.
pub(crate) fn format_of(delimiter: &str, attrs: Option<&BlockAttrs>) -> (Format, char) {
    let named = |name| attrs.and_then(|a| a.rest.get(name));
    let first = delimiter.chars().next();
    let (format, separator) = match (named("format"), first) {
        (Some("csv"), _) | (None, Some(',')) => (Format::Csv, ','),
        (Some("tsv"), _) => (Format::Csv, '\t'),
        (Some("dsv"), _) | (None, Some(':')) => (Format::Dsv, ':'),
        (_, Some('!')) => (Format::Psv, '!'),
        _ => (Format::Psv, '|'),
    };
    let own = named("separator").and_then(|s| {
        if s == "\\t" {
            Some('\t')
        } else {
            s.chars().next()
        }
    });
    (format, own.unwrap_or(separator))
}

#[derive(Default)]
pub(crate) struct Columns {
    pub styles: Vec<Option<char>>,
    /// Whether a repeat count was above the limit.
    pub is_cut: bool,
}

/// The columns of the `cols` attribute, if there is one.
pub(crate) fn columns_of(attrs: Option<&BlockAttrs>) -> Option<Columns> {
    let cols = attrs?.rest.get("cols")?.trim_ascii();
    if let Ok(count) = cols.parse::<usize>() {
        return Some(Columns {
            styles: vec![None; count.clamp(1, MAX_REPEAT)],
            is_cut: count > MAX_REPEAT,
        });
    }
    let mut out = Vec::new();
    let mut is_cut = false;
    for column in cols.split([',', ';']) {
        let column = column.trim_ascii();
        let (count, spec) = match column.split_once('*') {
            Some((count, spec)) => (count.trim_ascii().parse().unwrap_or(1), spec),
            None => (1, column),
        };
        let style = spec.chars().next_back().filter(|&c| is_cell_style(c));
        is_cut |= count > MAX_REPEAT;
        out.resize(out.len() + count.clamp(1, MAX_REPEAT), style);
    }
    Some(Columns {
        styles: out,
        is_cut,
    })
}

fn is_cell_style(c: char) -> bool {
    matches!(c, 'a' | 'd' | 'e' | 'h' | 'l' | 'm' | 's' | 'v')
}

/// Parse a complete cell specifier into the specifier and the repeat count.
fn parse_spec(text: &str) -> Option<(CellSpec, usize)> {
    let mut spec = CellSpec::default();
    let mut repeat = 1;
    let mut rest = text;
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let columns = digits(rest);
    let after = &rest[columns..];
    let rows = after.strip_prefix('.').map_or(0, digits);
    let factor = columns + if rows > 0 { rows + 1 } else { 0 };
    if factor > 0 && matches!(rest.as_bytes().get(factor), Some(b'+' | b'*')) {
        let number = |s: &str| s.parse::<usize>().unwrap_or(usize::MAX).max(1);
        let first = if columns > 0 {
            number(&rest[..columns])
        } else {
            1
        };
        if rest.as_bytes()[factor] == b'*' {
            repeat = first;
        } else {
            spec.colspan = first;
            if rows > 0 {
                spec.rowspan = number(&rest[columns + 1..factor]);
            }
        }
        rest = &rest[factor + 1..];
    }
    let align = |s: &str| s.chars().next().filter(|c| matches!(c, '<' | '^' | '>'));
    spec.halign = align(rest);
    if spec.halign.is_some() {
        rest = &rest[1..];
    }
    if let Some(vertical) = rest.strip_prefix('.') {
        spec.valign = align(vertical);
        spec.valign?;
        rest = &vertical[1..];
    }
    if let Some(style) = rest.chars().next().filter(|&c| is_cell_style(c)) {
        spec.style = Some(style);
        rest = &rest[1..];
    }
    rest.is_empty().then_some((spec, repeat))
}

/// Split the source between two separators into the previous cell's content
/// and the specifier of the next cell. Returns the specifier's position.
fn trailing_spec(chunk: &str, line_start: bool) -> (usize, CellSpec, usize) {
    let start = chunk.rfind([' ', '\t']).map_or(0, |at| at + 1);
    if start > 0 || line_start {
        if let Some((spec, repeat)) = parse_spec(&chunk[start..]) {
            return (start, spec, repeat);
        }
    }
    (chunk.len(), CellSpec::default(), 1)
}

#[derive(Clone)]
struct Cell {
    spec: CellSpec,
    /// Start of the specifier.
    origin: usize,
    text: Range<usize>,
    quoted: bool,
}

#[derive(PartialEq)]
enum FirstRow {
    Expected,
    /// On the line just read.
    Read,
    /// Followed by a blank line.
    Separated,
    Done,
}

pub(crate) struct Table {
    pub(crate) block_start: usize,
    pub(crate) delimiter: String,
    format: Format,
    separator: char,
    /// Known from the `cols` attribute or after the first line.
    column_count: Option<usize>,
    styles: Vec<Option<char>>,
    row: Vec<Cell>,
    row_width: usize,
    /// Rows left and columns taken by each cell that spans rows.
    spans: Vec<(usize, usize)>,
    /// The cell being read, and how often it repeats.
    cell: Option<(Cell, usize)>,
    first_row: FirstRow,
    has_header: bool,
    rows_emitted: bool,
    /// Start of a CSV record with an open quote.
    record: Option<usize>,
}

impl Table {
    /// The table, and whether it has fewer columns than its attributes ask for.
    pub(crate) fn new(
        delimiter: &str,
        block_start: usize,
        attrs: Option<&BlockAttrs>,
    ) -> (Self, bool) {
        let (format, separator) = format_of(delimiter, attrs);
        let columns = columns_of(attrs);
        let option = |name| attrs.is_some_and(|a| a.has_option(name));
        let has_header = option("header");
        let is_cut = columns.as_ref().is_some_and(|columns| columns.is_cut);
        let table = Table {
            block_start,
            delimiter: delimiter.to_string(),
            format,
            separator,
            column_count: columns.as_ref().map(|columns| columns.styles.len()),
            styles: columns.unwrap_or_default().styles,
            row: Vec::new(),
            row_width: 0,
            spans: Vec::new(),
            cell: None,
            first_row: if has_header || option("noheader") {
                FirstRow::Done
            } else {
                FirstRow::Expected
            },
            has_header,
            rows_emitted: false,
            record: None,
        };
        (table, is_cut)
    }

    pub(crate) fn needed_from(&self) -> Option<usize> {
        let row = self.row.first().map(|cell| cell.origin);
        let cell = self.cell.as_ref().map(|(cell, _)| cell.origin);
        row.or(cell).or(self.record)
    }

    pub(crate) fn line<'s>(
        &mut self,
        machine: &mut Machine,
        src: Src<'s>,
        line: Line<'s>,
        out: &mut dyn Sink<'s>,
    ) {
        if line.text.is_empty() && self.record.is_none() {
            self.first_row = match self.first_row {
                FirstRow::Read | FirstRow::Separated => FirstRow::Separated,
                // A blank line before the first row rules out an implicit header.
                _ => FirstRow::Done,
            };
            return;
        }
        match self.format {
            Format::Psv => self.cells_line(machine, src, line, out),
            _ => self.record_line(machine, src, line, out),
        }
        if self.column_count.is_none() && self.record.is_none() {
            let open = self.cell.as_ref().map_or(0, |(cell, repeat)| {
                cell.spec.colspan.saturating_mul(*repeat)
            });
            self.column_count = Some(self.row_width.saturating_add(open).max(1));
        }
        self.first_row = match self.first_row {
            FirstRow::Expected if self.record.is_none() => FirstRow::Read,
            FirstRow::Expected => FirstRow::Expected,
            _ => FirstRow::Done,
        };
    }

    fn cells_line<'s>(
        &mut self,
        machine: &mut Machine,
        src: Src<'s>,
        line: Line<'s>,
        out: &mut dyn Sink<'s>,
    ) {
        let text = line.text;
        let mut from = 0;
        let mut search = 0;
        while let Some(found) = text[search..].find(self.separator) {
            let at = search + found;
            search = at + self.separator.len_utf8();
            if text[..at].ends_with('\\') {
                continue;
            }
            let chunk = &text[from..at];
            let (spec_start, spec, mut repeat) = trailing_spec(chunk, from == 0);
            if repeat > MAX_REPEAT {
                repeat = MAX_REPEAT;
                machine.warn(
                    line.start + from + spec_start..line.start + at,
                    "asciidoc::too-many",
                    "a cell repeated more than 1000 times is cut",
                );
            }
            let content = &chunk[..spec_start];
            if from == 0 && self.first_row == FirstRow::Separated {
                self.has_header = content.trim_ascii().is_empty() && !self.rows_emitted;
                self.first_row = FirstRow::Done;
            }
            self.extend_cell(line.start + from, content);
            self.end_cell(machine, src, out);
            let cell = Cell {
                spec,
                origin: line.start + from + spec_start,
                text: line.start + search..line.start + search,
                quoted: false,
            };
            self.cell = Some((cell, repeat));
            from = search;
        }
        self.extend_cell(line.start + from, &text[from..]);
    }

    /// Add source text to the open cell. Text before the first separator
    /// becomes a cell of its own.
    fn extend_cell(&mut self, start: usize, text: &str) {
        if text.trim_ascii().is_empty() {
            return;
        }
        let content_start = start + text.len() - text.trim_ascii_start().len();
        let end = start + text.trim_ascii_end().len();
        let (cell, _) = self.cell.get_or_insert_with(|| {
            let cell = Cell {
                spec: CellSpec::default(),
                origin: content_start,
                text: content_start..content_start,
                quoted: false,
            };
            (cell, 1)
        });
        if cell.text.is_empty() && !matches!(cell.spec.style, Some('l')) {
            cell.text.start = content_start;
        }
        cell.text.end = end;
    }

    fn end_cell<'s>(&mut self, machine: &mut Machine, src: Src<'s>, out: &mut dyn Sink<'s>) {
        if let Some((cell, repeat)) = self.cell.take() {
            for _ in 0..repeat {
                self.push_cell(machine, src, cell.clone(), out);
            }
        }
    }

    fn push_cell<'s>(
        &mut self,
        machine: &mut Machine,
        src: Src<'s>,
        cell: Cell,
        out: &mut dyn Sink<'s>,
    ) {
        if self.row_is_full() {
            self.end_row(machine, src, out);
        }
        self.row_width = self.row_width.saturating_add(cell.spec.colspan);
        self.row.push(cell);
    }

    fn row_is_full(&self) -> bool {
        let taken = self.spans.iter().map(|span| span.1);
        let width = taken.fold(self.row_width, usize::saturating_add);
        !self.row.is_empty() && self.column_count.is_some_and(|count| width >= count)
    }

    fn end_row<'s>(&mut self, machine: &mut Machine, src: Src<'s>, out: &mut dyn Sink<'s>) {
        let row = std::mem::take(&mut self.row);
        self.row_width = 0;
        let (Some(first), Some(last)) = (row.first(), row.last()) else {
            return;
        };
        let is_header = self.has_header && !self.rows_emitted;
        self.rows_emitted = true;
        let start = first.origin;
        let span = Span::new(start, last.text.end.max(start));
        out.open_row(is_header, Span::new(start, start));

        for span in &mut self.spans {
            span.0 -= 1;
        }
        self.spans.extend(
            row.iter()
                .filter(|cell| cell.spec.rowspan > 1)
                .map(|cell| (cell.spec.rowspan - 1, cell.spec.colspan)),
        );
        // Rows whose every column is taken by a cell above have no cells.
        loop {
            self.spans.retain(|span| span.0 > 0);
            let taken = self.spans.iter().map(|span| span.1);
            let taken = taken.fold(0, usize::saturating_add);
            let full = self.column_count.is_some_and(|count| taken >= count);
            let Some(least) = self.spans.iter().map(|span| span.0).min().filter(|_| full) else {
                break;
            };
            for span in &mut self.spans {
                span.0 -= least;
            }
        }

        for (column, cell) in row.into_iter().enumerate() {
            let style = cell_style(&cell.spec, &self.styles, column, is_header);
            let span = Span::new(cell.origin, cell.text.end.max(cell.origin));
            let start = Span::new(cell.origin, cell.origin);
            out.open_cell(cell.spec.clone(), start);
            self.cell_content(machine, src, &cell, style, out);
            out.close(span);
        }
        out.close(span);
    }

    fn cell_content<'s>(
        &self,
        machine: &mut Machine,
        src: Src<'s>,
        cell: &Cell,
        style: Option<char>,
        out: &mut dyn Sink<'s>,
    ) {
        let range = cell.text.clone();
        if range.is_empty() {
            return;
        }
        let mut separator = [0; 4];
        let separator = self.separator.encode_utf8(&mut separator).as_bytes();
        let escapable = if self.format == Format::Csv || separator.len() > 1 {
            &[]
        } else {
            &*separator
        };
        let Some((text, map)) =
            unescape(src.get(range.clone()), range.start, escapable, cell.quoted)
        else {
            content(machine, src, range, style, out);
            return;
        };
        machine.rewritten(&text, &map, out, |machine, src, out| {
            content(machine, src, 0..text.len(), style, out);
        });
    }

    /// Read a line of CSV or DSV. Quotes can continue a record on the next line.
    fn record_line<'s>(
        &mut self,
        machine: &mut Machine,
        src: Src<'s>,
        line: Line<'s>,
        out: &mut dyn Sink<'s>,
    ) {
        let continued = self.record.is_some();
        let start = self.record.unwrap_or(line.start);
        if self.format == Format::Csv {
            let quotes = line.text.bytes().filter(|&b| b == b'"').count();
            if (quotes % 2 == 1) != continued {
                self.record = Some(start);
                return;
            }
        }
        self.record = None;
        if self.first_row == FirstRow::Separated {
            self.has_header = !self.rows_emitted;
        }
        self.split_record(machine, src, start..line.end, out);
    }

    fn split_record<'s>(
        &mut self,
        machine: &mut Machine,
        src: Src<'s>,
        range: Range<usize>,
        out: &mut dyn Sink<'s>,
    ) {
        let text = src.get(range.clone());
        let mut from = 0;
        let mut in_quotes = false;
        let mut escaped = false;
        let ends = text.char_indices().map(|(at, c)| (at, Some(c)));
        for (at, c) in ends.chain([(text.len(), None)]) {
            let ends_cell = match c {
                None => true,
                Some(c) => c == self.separator && !in_quotes && !escaped,
            };
            in_quotes ^= c == Some('"') && self.format == Format::Csv;
            escaped = c == Some('\\') && self.format == Format::Dsv && !escaped;
            if !ends_cell {
                continue;
            }
            let field = &text[from..at];
            let origin = range.start + from;
            let trimmed = field.trim_ascii();
            let mut start = origin + field.len() - field.trim_ascii_start().len();
            let mut end = start + trimmed.len();
            let quoted = self.format == Format::Csv
                && trimmed.len() >= 2
                && trimmed.starts_with('"')
                && trimmed.ends_with('"');
            if quoted {
                start += 1;
                end -= 1;
            }
            let cell = Cell {
                spec: CellSpec::default(),
                origin,
                text: start..end,
                quoted,
            };
            self.push_cell(machine, src, cell, out);
            from = at + c.map_or(0, char::len_utf8);
        }
    }

    pub(crate) fn finish<'s>(
        mut self,
        machine: &mut Machine,
        src: Src<'s>,
        out: &mut dyn Sink<'s>,
    ) {
        if let Some(start) = self.record.take() {
            let end = machine.last_end.max(start);
            machine.warn(
                start..end,
                "asciidoc::unclosed-quote",
                "quote is not closed",
            );
            self.split_record(machine, src, start..end, out);
        }
        self.end_cell(machine, src, out);
        if self.first_row == FirstRow::Separated {
            self.has_header = !self.rows_emitted;
        }
        if !self.row.is_empty() && !self.row_is_full() {
            let start = self
                .row
                .first()
                .map_or(self.block_start, |cell| cell.origin);
            let end = self
                .row
                .last()
                .map_or(start, |cell| cell.text.end.max(start));
            machine.warn(
                start..end,
                "asciidoc::incomplete-row",
                "the last table row has too few cells",
            );
        }
        self.end_row(machine, src, out);
    }
}

/// The style that decides how a cell's content is parsed.
pub(crate) fn cell_style(
    spec: &CellSpec,
    columns: &[Option<char>],
    column: usize,
    is_header: bool,
) -> Option<char> {
    if is_header {
        return None;
    }
    spec.style.or(columns.get(column).copied().flatten())
}

fn content<'s>(
    machine: &mut Machine,
    src: Src<'s>,
    range: Range<usize>,
    style: Option<char>,
    out: &mut dyn Sink<'s>,
) {
    match style {
        Some('a') => machine.nested(src, range, out),
        Some('l') => {
            let span = Span::new(range.start, range.end);
            out.text(normalize_newlines(src.get(range)), span);
        }
        _ => machine.inlines(src, range, Newlines::Soft, false, out),
    }
}
