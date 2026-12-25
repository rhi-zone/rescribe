//! The parser's output side: what it tells about a document, and the builder
//! that assembles that into a tree.

use crate::ast::{Block, Color, Font, Span, TableRow};

/// Receives a document from the parser, in document order. Containers are
/// opened and closed; what the parser has to hold back until it is complete (a
/// paragraph, a table row) arrives as a whole.
pub(crate) trait Sink {
    /// Called once, before anything else, with what the document's header
    /// declares.
    fn start(&mut self, fonts: Vec<Font>, colors: Vec<Color>, prolog: String);
    fn start_list(&mut self, ordered: bool, start: usize);
    fn start_item(&mut self);
    fn end_item(&mut self);
    fn end_list(&mut self, end: usize);
    fn start_table(&mut self, start: usize);
    fn row(&mut self, row: TableRow);
    fn end_table(&mut self, end: usize);
    /// A paragraph, heading or raw block.
    fn block(&mut self, block: Block);
    /// Called once, after everything else.
    fn end(&mut self);
}

#[derive(Default)]
pub(crate) struct TreeBuilder {
    blocks: Vec<Block>,
    lists: Vec<OpenList>,
    table: Option<(usize, Vec<TableRow>)>,
}

struct OpenList {
    ordered: bool,
    start: usize,
    items: Vec<Vec<Block>>,
}

impl TreeBuilder {
    pub(crate) fn is_empty(&self) -> bool {
        self.blocks.is_empty() && self.lists.is_empty() && self.table.is_none()
    }

    pub(crate) fn finish(self) -> Vec<Block> {
        self.blocks
    }
}

impl Sink for TreeBuilder {
    fn start(&mut self, _: Vec<Font>, _: Vec<Color>, _: String) {}

    fn start_list(&mut self, ordered: bool, start: usize) {
        self.lists.push(OpenList {
            ordered,
            start,
            items: Vec::new(),
        });
    }

    fn start_item(&mut self) {
        if let Some(list) = self.lists.last_mut() {
            list.items.push(Vec::new());
        }
    }

    fn end_item(&mut self) {}

    fn end_list(&mut self, end: usize) {
        if let Some(list) = self.lists.pop() {
            self.block(Block::List {
                ordered: list.ordered,
                items: list.items,
                span: Span::new(list.start, end),
            });
        }
    }

    fn start_table(&mut self, start: usize) {
        self.table = Some((start, Vec::new()));
    }

    fn row(&mut self, row: TableRow) {
        if let Some((_, rows)) = &mut self.table {
            rows.push(row);
        }
    }

    fn end_table(&mut self, end: usize) {
        if let Some((start, rows)) = self.table.take() {
            self.block(Block::Table {
                rows,
                span: Span::new(start, end),
            });
        }
    }

    fn block(&mut self, block: Block) {
        match self.lists.last_mut().and_then(|l| l.items.last_mut()) {
            Some(item) => item.push(block),
            None => self.blocks.push(block),
        }
    }

    fn end(&mut self) {}
}

/// What a paragraph's numbering properties say about its place in a list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Marker {
    pub(crate) level: u8,
    pub(crate) ordered: bool,
    /// `\lsN`, or `None` for numbering given by `{\*\pn …}`.
    pub(crate) ls: Option<i32>,
    /// The paragraph belongs to the item before it.
    pub(crate) continues: bool,
}

/// The lists open around the current position, outermost first.
#[derive(Default)]
pub(crate) struct Lists {
    open: Vec<Marker>,
    /// End of the last block placed in them.
    end: usize,
}

impl Lists {
    /// Opens and closes lists so that the next block lands where `marker` says.
    pub(crate) fn place(
        &mut self,
        marker: Option<Marker>,
        start: usize,
        end: usize,
        out: &mut dyn Sink,
    ) {
        let Some(marker) = marker else {
            self.close_all(out);
            return;
        };
        if marker.continues {
            while self.open.len() > 1 && self.open.last().is_some_and(|l| l.level > marker.level) {
                self.close_one(out);
            }
            self.end = end;
            return;
        }
        while let Some(top) = self.open.last() {
            let same =
                top.level == marker.level && top.ordered == marker.ordered && top.ls == marker.ls;
            if same || top.level < marker.level {
                break;
            }
            self.close_one(out);
        }
        if self.open.last().is_some_and(|l| l.level == marker.level) {
            out.end_item();
        } else {
            out.start_list(marker.ordered, start);
            self.open.push(marker);
        }
        out.start_item();
        self.end = end;
    }

    pub(crate) fn close_all(&mut self, out: &mut dyn Sink) {
        while !self.open.is_empty() {
            self.close_one(out);
        }
    }

    fn close_one(&mut self, out: &mut dyn Sink) {
        self.open.pop();
        out.end_item();
        out.end_list(self.end);
    }
}
