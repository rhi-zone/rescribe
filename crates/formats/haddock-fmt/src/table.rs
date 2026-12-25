//! Grid table layout: from lines to cells, and from cells to lines.

use std::collections::BTreeSet;

use crate::ast::Span;
use crate::source::{Src, is_blank, is_space, trim_span};

pub(crate) struct GridTable {
    pub rows: Vec<GridRow>,
}

pub(crate) struct GridRow {
    pub header: bool,
    pub cells: Vec<GridCell>,
    pub span: Span,
}

pub(crate) struct GridCell {
    pub colspan: usize,
    pub rowspan: usize,
    pub lines: Vec<Span>,
    pub span: Span,
}

/// Width of a top border `+--+--+`.
pub(crate) fn top_border(line: &str) -> Option<usize> {
    let line = line.trim_matches(is_space);
    (line.len() >= 2
        && line.starts_with('+')
        && line.ends_with('+')
        && line.bytes().all(|b| matches!(b, b'+' | b'-')))
    .then_some(line.len())
}

/// Whether a line below the top border belongs to the table.
pub(crate) fn is_table_line(line: &str, width: usize) -> bool {
    let line = line.trim_matches(is_space);
    line.starts_with(['+', '|']) && line.ends_with(['+', '|']) && line.chars().count() == width
}

/// Character grid of equally wide lines.
struct Grid {
    width: usize,
    height: usize,
    chars: Vec<char>,
    /// `width + 1` source offsets for each line.
    offsets: Vec<usize>,
    /// For each position, the last position of the horizontal border it is on,
    /// or `None` if it isn't part of one.
    right: Vec<Option<usize>>,
    /// Likewise for vertical borders.
    down: Vec<Option<usize>>,
    header: Option<usize>,
}

impl Grid {
    fn new(src: Src, lines: &[Span], width: usize) -> Self {
        let height = lines.len();
        let mut chars = Vec::with_capacity(width * height);
        let mut offsets = Vec::with_capacity((width + 1) * height);
        let mut header = None;
        for (y, line) in lines.iter().enumerate() {
            let line = trim_span(src, *line);
            let text = src.get(line);
            let is_header = header.is_none() && text.bytes().all(|b| matches!(b, b'+' | b'='));
            if is_header {
                header = Some(y);
            }
            for (i, c) in text.char_indices() {
                chars.push(if is_header && c == '=' { '-' } else { c });
                offsets.push(line.start + i);
            }
            offsets.push(line.end);
        }
        let mut right = vec![None; chars.len()];
        let mut down = vec![None; chars.len()];
        for y in (0..height).rev() {
            for x in (0..width).rev() {
                let i = y * width + x;
                if matches!(chars[i], '+' | '-') {
                    let next = if x + 1 < width { right[i + 1] } else { None };
                    right[i] = next.or(Some(x));
                }
                if matches!(chars[i], '+' | '|') {
                    let next = if y + 1 < height {
                        down[i + width]
                    } else {
                        None
                    };
                    down[i] = next.or(Some(y));
                }
            }
        }
        Grid {
            width,
            height,
            chars,
            offsets,
            right,
            down,
            header,
        }
    }

    fn at(&self, y: usize, x: usize) -> usize {
        y * self.width + x
    }

    fn offset(&self, y: usize, x: usize) -> usize {
        self.offsets[y * (self.width + 1) + x]
    }

    /// The bottom right corner of the cell with the given top left corner.
    fn cell(&self, y: usize, x: usize) -> Option<(usize, usize)> {
        if y + 1 >= self.height || x + 1 >= self.width {
            return None;
        }
        let right = self.right[self.at(y, x + 1)]?;
        let left_bottom = self.down[self.at(y, x)]?;
        for x2 in x + 1..=right {
            if self.chars[self.at(y, x2)] != '+' {
                continue;
            }
            let Some(bottom) = self.down[self.at(y + 1, x2)] else {
                continue;
            };
            for y2 in y + 1..=bottom.min(left_bottom) {
                if self.chars[self.at(y2, x2)] == '+'
                    && self.right[self.at(y2, x)].is_some_and(|right| right >= x2)
                {
                    return Some((y2, x2));
                }
            }
        }
        None
    }
}

/// Split table lines into cells. Returns `None` if the lines don't form a
/// table, or if there is text outside the cells.
pub(crate) fn parse(src: Src, lines: &[Span], width: usize) -> Option<GridTable> {
    let grid = Grid::new(src, lines, width);
    let mut cells = Vec::new();
    let mut covered = vec![false; grid.chars.len()];
    let mut corners = BTreeSet::from([(0, 0)]);
    while let Some((y, x)) = corners.pop_first() {
        let Some((y2, x2)) = grid.cell(y, x) else {
            continue;
        };
        for row in y + 1..y2 {
            for col in x + 1..x2 {
                if std::mem::replace(&mut covered[grid.at(row, col)], true) {
                    return None;
                }
            }
        }
        cells.push((y, x, y2, x2));
        corners.extend([(y, x2), (y2, x), (y2, x2)]);
    }
    let stray =
        |(c, covered): (&char, &bool)| !covered && !matches!(c, '+' | '-' | '|') && !is_space(*c);
    if cells.is_empty() || grid.chars.iter().zip(&covered).any(stray) {
        return None;
    }

    let stops = |f: &dyn Fn(&(usize, usize, usize, usize)) -> [usize; 2]| {
        let mut stops: Vec<usize> = cells.iter().flat_map(f).collect();
        stops.sort_unstable();
        stops.dedup();
        stops
    };
    let columns = stops(&|c| [c.1, c.3]);
    let row_stops = stops(&|c| [c.0, c.2]);
    let distance = |stops: &[usize], from: usize, to: usize| {
        stops.partition_point(|&s| s < to) - stops.partition_point(|&s| s < from)
    };
    let header = grid.header.filter(|h| row_stops.binary_search(h).is_ok());

    let mut rows: Vec<GridRow> = row_stops
        .windows(2)
        .map(|w| GridRow {
            header: header.is_some_and(|h| w[0] < h),
            cells: Vec::new(),
            span: Span::new(grid.offset(w[0], 0), grid.offset(w[1], grid.width)),
        })
        .collect();
    for &(y, x, y2, x2) in &cells {
        let mut lines: Vec<Span> = (y + 1..y2)
            .map(|row| {
                let line = Span::new(grid.offset(row, x + 1), grid.offset(row, x2));
                trim_span(src, line)
            })
            .collect();
        let blank = |line: &Span| is_blank(src.get(*line));
        while lines.last().is_some_and(blank) {
            lines.pop();
        }
        let first = lines.iter().position(|line| !blank(line)).unwrap_or(0);
        lines.drain(..first);
        let row = row_stops.partition_point(|&s| s < y);
        rows[row].cells.push(GridCell {
            colspan: distance(&columns, x, x2),
            rowspan: distance(&row_stops, y, y2),
            lines,
            span: Span::new(grid.offset(y, x), grid.offset(y2, x2 + 1)),
        });
    }
    Some(GridTable { rows })
}

/// A cell to be drawn; `text` is Haddock markup.
pub(crate) struct DrawnCell {
    pub colspan: usize,
    pub rowspan: usize,
    pub text: String,
}

/// Bounds the memory that a column span from an untrusted document can claim.
const MAX_COLSPAN: usize = 1000;

struct Placed<'a> {
    y: usize,
    x: usize,
    rows: usize,
    columns: usize,
    lines: Vec<&'a str>,
}

/// Draw a grid table. The first `header` rows form the header. Also returns
/// whether the cells are as given.
///
/// Cells are placed as in HTML: each takes the first free column of its row.
/// Spans that would overlap another cell or leave the header or body are
/// shortened, and gaps are filled with empty cells.
pub(crate) fn draw(rows: &[Vec<DrawnCell>], header: usize) -> (Vec<String>, bool) {
    let mut exact = true;
    let mut cells: Vec<Placed> = Vec::new();
    // For each column, the first row in which it is free.
    let mut free: Vec<usize> = Vec::new();
    for (y, row) in rows.iter().enumerate() {
        let limit = if y < header { header } else { rows.len() };
        let mut x = 0;
        for cell in row {
            while free.get(x).is_some_and(|&row| row > y) {
                x += 1;
            }
            let columns = (0..cell.colspan.clamp(1, MAX_COLSPAN))
                .take_while(|i| free.get(x + i).is_none_or(|&row| row <= y))
                .count();
            let height = cell.rowspan.clamp(1, limit - y);
            exact &= columns == cell.colspan && height == cell.rowspan;
            if free.len() < x + columns {
                free.resize(x + columns, 0);
            }
            free[x..x + columns].fill(y + height);
            cells.push(Placed {
                y,
                x,
                rows: height,
                columns,
                lines: cell.text.lines().collect(),
            });
            x += columns;
        }
    }
    let width = free.len();
    if width == 0 {
        return (Vec::new(), false);
    }
    let mut taken = vec![false; width * rows.len()];
    for cell in &cells {
        for y in cell.y..cell.y + cell.rows {
            taken[y * width + cell.x..][..cell.columns].fill(true);
        }
    }
    exact &= !taken.contains(&false);
    for (i, _) in taken.iter().enumerate().filter(|(_, taken)| !**taken) {
        cells.push(Placed {
            y: i / width,
            x: i % width,
            rows: 1,
            columns: 1,
            lines: Vec::new(),
        });
    }

    let mut widths = vec![3; width];
    let mut heights = vec![1; rows.len()];
    // A span of `n` tracks also covers the `n - 1` borders between them.
    let widen = |tracks: &mut [usize], needed: usize| {
        let available = tracks.iter().sum::<usize>() + tracks.len() - 1;
        if let Some(last) = tracks.last_mut() {
            *last += needed.saturating_sub(available);
        }
    };
    cells.sort_by_key(|cell| (cell.columns, cell.rows));
    for cell in &cells {
        let text = cell.lines.iter().map(|line| line.chars().count()).max();
        widen(
            &mut widths[cell.x..cell.x + cell.columns],
            text.unwrap_or(0) + 2,
        );
        widen(&mut heights[cell.y..cell.y + cell.rows], cell.lines.len());
    }

    let borders = |tracks: &[usize]| {
        let mut at = 0;
        let mut borders = vec![0];
        for track in tracks {
            at += track + 1;
            borders.push(at);
        }
        borders
    };
    let xs = borders(&widths);
    // If every line of a cell has a `|` or `+` where a border between spanned
    // columns would be, that would split the cell. An empty line prevents it.
    for cell in &cells {
        let height = heights[cell.y..cell.y + cell.rows].iter().sum::<usize>() + cell.rows - 1;
        if cell.columns == 1 || cell.lines.len() != height {
            continue;
        }
        let lines: Vec<Vec<char>> = cell.lines.iter().map(|l| l.chars().collect()).collect();
        let splits = |&border: &usize| {
            let at = border - xs[cell.x] - 2;
            lines
                .iter()
                .all(|line| matches!(line.get(at), Some('|' | '+')))
        };
        if xs[cell.x + 1..cell.x + cell.columns].iter().any(splits) {
            heights[cell.y + cell.rows - 1] += 1;
        }
    }
    let ys = borders(&heights);
    let mut canvas = vec![vec![' '; xs[width] + 1]; ys[rows.len()] + 1];
    for cell in &cells {
        let (top, bottom) = (ys[cell.y], ys[cell.y + cell.rows]);
        let (left, right) = (xs[cell.x], xs[cell.x + cell.columns]);
        for y in [top, bottom] {
            for c in &mut canvas[y][left + 1..right] {
                *c = if matches!(c, '+' | '|') { '+' } else { '-' };
            }
        }
        for row in &mut canvas[top + 1..bottom] {
            for x in [left, right] {
                row[x] = if matches!(row[x], '+' | '-') {
                    '+'
                } else {
                    '|'
                };
            }
        }
        for (y, x) in [(top, left), (top, right), (bottom, left), (bottom, right)] {
            canvas[y][x] = '+';
        }
        for (line, row) in cell.lines.iter().zip(&mut canvas[top + 1..bottom]) {
            for (c, slot) in line.chars().zip(&mut row[left + 2..right]) {
                *slot = c;
            }
        }
    }
    if header > 0 {
        for c in &mut canvas[ys[header]] {
            if *c == '-' {
                *c = '=';
            }
        }
    }
    let lines = canvas
        .into_iter()
        .map(|row| row.into_iter().collect())
        .collect();
    (lines, exact)
}
