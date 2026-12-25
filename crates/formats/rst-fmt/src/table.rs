//! Table layout: finding cells in the two-dimensional text of grid and simple
//! tables.

use crate::block::Line;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct Row {
    pub is_header: bool,
    pub cells: Vec<Cell>,
}

pub(crate) struct Cell {
    pub colspan: usize,
    pub rowspan: usize,
    /// Absolute byte range of the cell's part of each line.
    pub lines: Vec<(usize, usize)>,
}

/// Display columns of `c`: East Asian wide characters take two.
pub(crate) fn char_width(c: char) -> usize {
    match c {
        '\u{1100}'..='\u{115f}'
        | '\u{2e80}'..='\u{303e}'
        | '\u{3041}'..='\u{a4cf}'
        | '\u{ac00}'..='\u{d7a3}'
        | '\u{f900}'..='\u{faff}'
        | '\u{fe30}'..='\u{fe6f}'
        | '\u{ff00}'..='\u{ff60}'
        | '\u{ffe0}'..='\u{ffe6}'
        | '\u{1f300}'..='\u{1f64f}'
        | '\u{1f900}'..='\u{1f9ff}'
        | '\u{20000}'..='\u{3fffd}' => 2,
        _ => 1,
    }
}

pub(crate) fn str_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

/// A line addressed by display column.
struct Columns<'s> {
    text: &'s str,
    /// Absolute offset of the text, and the columns before it.
    start: usize,
    indent: usize,
    /// Byte offset of each column; `None` when columns are bytes.
    offsets: Option<Vec<usize>>,
}

impl<'s> Columns<'s> {
    fn new(src: &'s str, base: usize, line: &Line, left: usize) -> Self {
        let text = &src[line.start - base..line.end - base];
        let offsets = (!text.is_ascii()).then(|| {
            let mut v = Vec::with_capacity(text.len() + 1);
            for (i, c) in text.char_indices() {
                v.push(i);
                // The second column of a wide character belongs after it.
                v.extend(std::iter::repeat_n(i + c.len_utf8(), char_width(c) - 1));
            }
            v
        });
        Columns {
            text,
            start: line.start,
            indent: line.col.saturating_sub(left),
            offsets,
        }
    }

    fn width(&self) -> usize {
        self.indent + self.offsets.as_ref().map_or(self.text.len(), Vec::len)
    }

    /// The ASCII character at `col`, or a space.
    fn at(&self, col: usize) -> u8 {
        if col < self.indent || col >= self.width() {
            return b' ';
        }
        self.text.as_bytes()[self.offset(col).min(self.text.len() - 1)]
    }

    fn offset(&self, col: usize) -> usize {
        let col = col.saturating_sub(self.indent);
        match &self.offsets {
            Some(v) => v.get(col).copied().unwrap_or(self.text.len()),
            None => col.min(self.text.len()),
        }
    }

    fn slice(&self, left: usize, right: usize) -> (usize, usize) {
        let from = self.offset(left);
        (self.start + from, self.start + self.offset(right).max(from))
    }

    fn is_blank(&self, left: usize, right: usize) -> bool {
        (left..right.min(self.width())).all(|c| self.at(c) == b' ')
    }
}

fn is_header_separator(text: &str) -> bool {
    text.starts_with("+=") && text.ends_with('+') && text.bytes().all(|b| b == b'=' || b == b'+')
}

#[derive(Clone, Copy)]
struct Rect {
    top: usize,
    left: usize,
    bottom: usize,
    right: usize,
}

struct Grid<'s> {
    lines: Vec<Columns<'s>>,
    separator: Option<usize>,
}

impl Grid<'_> {
    fn at(&self, row: usize, col: usize) -> u8 {
        match self.lines[row].at(col) {
            b'=' if self.separator == Some(row) => b'-',
            b => b,
        }
    }

    /// Whether the cell with its top-left corner at (`top`, `left`) and right
    /// edge at `right` closes; tries each `+` down the right edge.
    fn scan_down(&self, top: usize, left: usize, right: usize) -> Option<usize> {
        for row in top + 1..self.lines.len() {
            match self.at(row, right) {
                b'+' => {
                    let bottom_ok = self.at(row, left) == b'+'
                        && (left + 1..right).all(|c| matches!(self.at(row, c), b'-' | b'+'));
                    let left_ok = bottom_ok
                        && (top + 1..row).all(|r| matches!(self.at(r, left), b'|' | b'+'));
                    if left_ok {
                        return Some(row);
                    }
                }
                b'|' => {}
                _ => return None,
            }
        }
        None
    }

    fn scan_cell(&self, top: usize, left: usize) -> Option<Rect> {
        for col in left + 1..self.lines[top].width() {
            match self.at(top, col) {
                b'+' => {
                    if let Some(bottom) = self.scan_down(top, left, col) {
                        return Some(Rect {
                            top,
                            left,
                            bottom,
                            right: col,
                        });
                    }
                }
                b'-' => {}
                _ => return None,
            }
        }
        None
    }
}

/// Lay out a grid table; `None` if its lines do not form one.
pub(crate) fn grid(src: &str, base: usize, lines: &[Line]) -> Option<Vec<Row>> {
    let left = lines.first()?.col;
    if lines.len() < 3 || lines.iter().any(|l| l.col != left) {
        return None;
    }
    let mut separators =
        (0..lines.len()).filter(|&i| is_header_separator(lines[i].text(src, base)));
    let separator = separators.next();
    if separators.next().is_some() || separator.is_some_and(|s| s == 0 || s + 1 == lines.len()) {
        return None;
    }
    let grid = Grid {
        lines: lines
            .iter()
            .map(|l| Columns::new(src, base, l, left))
            .collect(),
        separator,
    };
    let width = grid.lines[0].width();
    if grid.lines.iter().any(|l| l.width() != width) {
        return None;
    }

    let (bottom, right) = (lines.len() - 1, width - 1);
    // Rows covered so far in each column; a column is complete at `bottom`.
    let mut done = vec![0usize; right];
    let mut corners = BTreeSet::from([(0, 0)]);
    let mut rects = Vec::new();
    while let Some((top, left)) = corners.pop_first() {
        if top == bottom || left == right || top < done[left] {
            continue;
        }
        let Some(rect) = grid.scan_cell(top, left) else {
            continue;
        };
        if done[left..rect.right].iter().any(|&d| d != top) {
            return None;
        }
        done[left..rect.right].fill(rect.bottom);
        corners.insert((top, rect.right));
        corners.insert((rect.bottom, left));
        rects.push(rect);
    }
    if done.iter().any(|&d| d != bottom) {
        return None;
    }

    let index = |values: BTreeSet<usize>| -> BTreeMap<usize, usize> {
        values
            .into_iter()
            .enumerate()
            .map(|(i, v)| (v, i))
            .collect()
    };
    let rows = index(rects.iter().flat_map(|r| [r.top, r.bottom]).collect());
    let cols = index(rects.iter().flat_map(|r| [r.left, r.right]).collect());
    let mut out: Vec<Row> = rows
        .keys()
        .take(rows.len() - 1)
        .map(|&top| Row {
            is_header: separator.is_some_and(|s| top < s),
            cells: Vec::new(),
        })
        .collect();
    // `rects` is in (top, left) order because corners are taken in that order.
    for r in rects {
        out[rows[&r.top]].cells.push(Cell {
            colspan: cols[&r.right] - cols[&r.left],
            rowspan: rows[&r.bottom] - rows[&r.top],
            lines: (r.top + 1..r.bottom)
                .map(|row| grid.lines[row].slice(r.left + 1, r.right))
                .collect(),
        });
    }
    Some(out)
}

/// `===  ===`
pub(crate) fn is_simple_border(text: &str) -> bool {
    text.starts_with('=') && text.contains(" =") && text.bytes().all(|b| b == b'=' || b == b' ')
}

fn runs(text: &str, mark: u8) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (i, _) in text.bytes().enumerate().filter(|&(_, b)| b == mark) {
        match out.last_mut() {
            Some(run) if run.1 == i => run.1 = i + 1,
            _ => out.push((i, i + 1)),
        }
    }
    out
}

/// Lay out a simple table; `None` if its lines do not form one.
pub(crate) fn simple(src: &str, base: usize, lines: &[Line]) -> Option<Vec<Row>> {
    let (first, rest) = lines.split_first()?;
    let left = first.col;
    let columns = runs(first.text(src, base), b'=');
    let (last, body) = rest.split_last()?;
    if !is_simple_border(last.text(src, base)) {
        return None;
    }
    let body: Vec<(Columns<'_>, &str, bool)> = body
        .iter()
        .map(|l| {
            let text = l.text(src, base);
            (Columns::new(src, base, l, left), text, l.is_blank())
        })
        .collect();

    let mut out: Vec<Row> = Vec::new();
    let mut row: Vec<usize> = Vec::new();
    let finish = |row: &mut Vec<usize>, spans: Option<&str>, out: &mut Vec<Row>| {
        while row.last().is_some_and(|&i| body[i].2) {
            row.pop();
        }
        if row.is_empty() {
            return Some(());
        }
        let cells = match spans {
            None => columns.iter().map(|&(a, b)| (a, b, 1)).collect(),
            Some(underline) => {
                let mut cells = Vec::new();
                let mut next = 0;
                for (a, b) in runs(underline, b'-') {
                    let from = next;
                    if columns.get(next)?.0 != a {
                        return None;
                    }
                    while columns.get(next).is_some_and(|c| c.1 < b) {
                        next += 1;
                    }
                    if columns.get(next)?.1 != b {
                        return None;
                    }
                    next += 1;
                    cells.push((a, b, next - from));
                }
                (next == columns.len()).then_some(cells)?
            }
        };
        let mut built = Vec::with_capacity(cells.len());
        for (n, &(a, b, colspan)) in cells.iter().enumerate() {
            // The last column is unbounded; text in a margin is malformed.
            let next = cells.get(n + 1).map(|c| c.0);
            let mut slices = Vec::with_capacity(row.len());
            for &i in row.iter() {
                let line = &body[i].0;
                match next {
                    Some(next) if !line.is_blank(b, next) => return None,
                    Some(_) => slices.push(line.slice(a, b)),
                    None => slices.push(line.slice(a, line.width().max(a))),
                }
            }
            built.push(Cell {
                colspan,
                rowspan: 1,
                lines: slices,
            });
        }
        out.push(Row {
            is_header: false,
            cells: built,
        });
        row.clear();
        Some(())
    };
    for (i, (line, text, blank)) in body.iter().enumerate() {
        if is_simple_border(text) {
            finish(&mut row, None, &mut out)?;
            out.iter_mut().for_each(|r| r.is_header = true);
        } else if text.starts_with("--") && text.bytes().all(|b| b == b'-' || b == b' ') {
            finish(&mut row, Some(text), &mut out)?;
        } else {
            let starts_row = !blank && !line.is_blank(columns[0].0, columns[0].1);
            if starts_row {
                finish(&mut row, None, &mut out)?;
            }
            if !blank || !row.is_empty() {
                row.push(i);
            }
        }
    }
    finish(&mut row, None, &mut out)?;
    Some(out)
}
