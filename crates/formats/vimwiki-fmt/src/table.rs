//! A table's rows with its header, alignment and spans worked out.

use crate::ast::{CellKind, ColumnAlign, TableCell, TableRow};

/// A row of cells, as [`grid`] resolves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridRow<'t> {
    /// The row is above the table's last separator.
    pub header: bool,
    pub cells: Vec<GridCell<'t>>,
}

/// A cell that is not covered by another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridCell<'t> {
    pub cell: &'t TableCell,
    /// Position in the row, counting covered cells.
    pub column: usize,
    pub colspan: usize,
    pub rowspan: usize,
    /// From the last separator.
    pub align: ColumnAlign,
    /// Set for a `>` or `\/` with no cell to extend, which then is the cell's text.
    pub literal: Option<&'static str>,
}

/// The columns of the last separator, which decides the header and the alignment.
pub fn columns(rows: &[TableRow]) -> &[ColumnAlign] {
    rows.iter()
        .rev()
        .find_map(|row| match row {
            TableRow::Separator { columns, .. } => Some(&columns[..]),
            _ => None,
        })
        .unwrap_or_default()
}

/// Resolve the rows of a table. The result is parallel to `rows`, with `None` for what is not a
/// row of cells.
pub fn grid(rows: &[TableRow]) -> Vec<Option<GridRow<'_>>> {
    // How many rows each column's `\/` markers extend the cell above them, filled bottom-up.
    let mut rowspans: Vec<Vec<usize>> = vec![Vec::new(); rows.len()];
    let mut below: Vec<usize> = Vec::new();
    for (r, row) in rows.iter().enumerate().rev() {
        let TableRow::Cells { cells, .. } = row else {
            continue;
        };
        below.resize(cells.len(), 0);
        rowspans[r] = below.iter().map(|n| n + 1).collect();
        for (n, cell) in below.iter_mut().zip(cells) {
            *n = match cell.kind {
                CellKind::SpanUp => *n + 1,
                _ => 0,
            };
        }
    }

    let last_separator = rows
        .iter()
        .rposition(|row| matches!(row, TableRow::Separator { .. }));
    let columns = columns(rows);
    let mut width_above = 0;
    let mut out = Vec::with_capacity(rows.len());
    for (r, row) in rows.iter().enumerate() {
        let TableRow::Cells { cells, .. } = row else {
            out.push(None);
            continue;
        };
        // How many `>` follow each cell.
        let mut colspans = vec![1; cells.len()];
        for c in (1..cells.len()).rev() {
            if cells[c].kind == CellKind::SpanLeft {
                colspans[c - 1] += colspans[c];
            }
        }
        let resolved = cells.iter().enumerate().filter_map(|(column, cell)| {
            let literal = match cell.kind {
                CellKind::Normal => None,
                CellKind::SpanLeft if column == 0 => Some(">"),
                CellKind::SpanUp if column >= width_above => Some("\\/"),
                _ => return None,
            };
            Some(GridCell {
                cell,
                column,
                colspan: colspans[column],
                rowspan: rowspans[r][column],
                align: columns.get(column).copied().unwrap_or(ColumnAlign::Default),
                literal,
            })
        });
        out.push(Some(GridRow {
            header: last_separator.is_some_and(|s| r < s),
            cells: resolved.collect(),
        }));
        width_above = cells.len();
    }
    out
}
