//! `parse`: builds the AST directly from the units of [`crate::block`].

use std::ops::Range;

use crate::ast::*;
use crate::block::{Blocks, Unit, UnitKind, Window, place_item};
use crate::inline::{Construct, Scanner, Style};
use crate::text::Run;

/// Parse a ZimWiki string into a [`ZimwikiDoc`].
pub fn parse(input: &str) -> (ZimwikiDoc, Vec<Diagnostic>) {
    parse_bytes(input.as_bytes())
}

pub(crate) fn parse_bytes(input: &[u8]) -> (ZimwikiDoc, Vec<Diagnostic>) {
    let mut blocks = Blocks::default();
    let mut tree = TreeBuilder::default();
    let window = Window {
        bytes: input,
        base: 0,
        is_last: true,
    };
    while let Some(unit) = blocks.next(window) {
        tree.unit(unit);
    }
    tree.finish(input.len(), blocks.diagnostics)
}

/// An open list. The item being read is the last one.
struct OpenList {
    ordered: bool,
    /// Indentation of its items in the input.
    level: usize,
    indent: usize,
    items: Vec<ListItem>,
    start: usize,
}

/// Assembles units into a document. `lists` and an open paragraph or table at
/// the end of `blocks` exclude each other.
#[derive(Default)]
pub(crate) struct TreeBuilder {
    headers: Vec<Header>,
    blocks: Vec<Block>,
    lists: Vec<OpenList>,
    /// Whether the next line can continue the last block, a paragraph.
    in_paragraph: bool,
    diagnostics: Vec<Diagnostic>,
}

impl TreeBuilder {
    pub fn unit(&mut self, unit: Unit<'_>) {
        let span = unit.span;
        let continues = std::mem::take(&mut self.in_paragraph);
        if !matches!(unit.kind, UnitKind::Item { .. }) {
            self.close_lists(self.lists.len());
        }
        match unit.kind {
            UnitKind::Blank => {}
            UnitKind::Header { name, value } => self.headers.push(Header {
                name,
                value: value.into_owned(),
                span,
            }),
            UnitKind::Heading { level, content } => {
                let inlines = self.inlines(&content);
                self.blocks.push(Block::Heading {
                    level,
                    inlines,
                    span,
                });
            }
            UnitKind::Rule => self.blocks.push(Block::HorizontalRule { span }),
            UnitKind::Code { indent, content } => self.blocks.push(Block::CodeBlock {
                indent,
                content: content.into_owned(),
                span,
            }),
            UnitKind::Object {
                indent,
                object_type,
                params,
                content,
            } => self.blocks.push(Block::Object {
                indent,
                object_type,
                params,
                content: content.into_owned(),
                span,
            }),
            UnitKind::TableStart {
                columns,
                header,
                header_span,
            } => {
                let cells = header
                    .into_iter()
                    .map(|cell| TableCell {
                        inlines: plain_text(&cell.content),
                        span: cell.span,
                    })
                    .collect();
                self.blocks.push(Block::Table {
                    columns,
                    rows: vec![TableRow {
                        cells,
                        span: header_span,
                    }],
                    span,
                });
            }
            UnitKind::TableRow { cells } => {
                let cells = cells
                    .into_iter()
                    .map(|cell| TableCell {
                        inlines: self.inlines(&cell.content),
                        span: cell.span,
                    })
                    .collect();
                if let Some(Block::Table {
                    rows, span: table, ..
                }) = self.blocks.last_mut()
                {
                    rows.push(TableRow { cells, span });
                    table.end = span.end;
                }
            }
            UnitKind::Line { indent, content } => {
                let line = self.inlines(&content);
                self.in_paragraph = true;
                if continues
                    && let Some(Block::Paragraph {
                        indent: open,
                        inlines,
                        span: paragraph,
                    }) = self.blocks.last_mut()
                    && *open == indent
                {
                    inlines.push(Inline::LineBreak {
                        span: Span::new(paragraph.end, span.start),
                    });
                    inlines.extend(line);
                    paragraph.end = span.end;
                } else {
                    self.blocks.push(Block::Paragraph {
                        indent,
                        inlines: line,
                        span,
                    });
                }
            }
            UnitKind::Item {
                indent,
                marker,
                content,
            } => {
                let ordered = marker.is_ordered();
                let levels = self.lists.iter().map(|list| (list.level, list.ordered));
                let placement = place_item(levels, indent, ordered);
                self.close_lists(placement.close);
                if placement.open {
                    self.lists.push(OpenList {
                        ordered,
                        level: indent,
                        indent: if self.lists.is_empty() { indent } else { 0 },
                        items: Vec::new(),
                        start: span.start,
                    });
                }
                let inlines = self.inlines(&content);
                let mut children = Vec::new();
                if !inlines.is_empty() {
                    children.push(Block::Paragraph {
                        indent: 0,
                        inlines,
                        span: content.span(&(0..content.len())),
                    });
                }
                if let Some(list) = self.lists.last_mut() {
                    list.items.push(ListItem {
                        marker,
                        children,
                        span,
                    });
                }
            }
        }
    }

    pub fn finish(
        mut self,
        input_len: usize,
        mut diagnostics: Vec<Diagnostic>,
    ) -> (ZimwikiDoc, Vec<Diagnostic>) {
        self.close_lists(self.lists.len());
        diagnostics.append(&mut self.diagnostics);
        diagnostics.sort_by_key(|diagnostic| diagnostic.span.start);
        let doc = ZimwikiDoc {
            headers: self.headers,
            blocks: self.blocks,
            span: Span::new(0, input_len),
        };
        (doc, diagnostics)
    }

    fn close_lists(&mut self, count: usize) {
        for _ in 0..count {
            let Some(list) = self.lists.pop() else {
                return;
            };
            let end = list.items.last().map_or(list.start, |item| item.span.end);
            let block = Block::List {
                ordered: list.ordered,
                indent: list.indent,
                items: list.items,
                span: Span::new(list.start, end),
            };
            match self.lists.last_mut().and_then(|list| list.items.last_mut()) {
                Some(parent) => {
                    parent.children.push(block);
                    parent.span.end = end;
                }
                None => self.blocks.push(block),
            }
        }
    }

    fn inlines(&mut self, run: &Run<'_>) -> Vec<Inline> {
        if run.as_str().contains(char::REPLACEMENT_CHARACTER) {
            self.replacements(run);
        }
        let mut scanner = Scanner::new(run.as_str());
        let mut inlines = Vec::new();
        for line in run.lines() {
            if line.start > 0 {
                inlines.push(line_break(run, line.start));
            }
            collect(&mut scanner, run, &line, false, &mut inlines);
        }
        for link in &scanner.empty_links {
            self.diagnostics.push(
                Diagnostic::new(Severity::Warning, "link has no target; read as text")
                    .with_span(run.span(link))
                    .with_code("zimwiki::empty-link"),
            );
        }
        inlines
    }

    fn replacements(&mut self, run: &Run<'_>) {
        for (at, c) in run.as_str().match_indices(char::REPLACEMENT_CHARACTER) {
            let span = run.span(&(at..at + c.len()));
            if span.end - span.start < c.len() {
                self.diagnostics.push(
                    Diagnostic::new(Severity::Warning, "invalid UTF-8 replaced by U+FFFD")
                        .with_span(span)
                        .with_code("zimwiki::invalid-utf8"),
                );
            }
        }
    }
}

/// The newline before `at`.
fn line_break(run: &Run<'_>, at: usize) -> Inline {
    Inline::LineBreak {
        span: run.span(&(at - 1..at)),
    }
}

fn text(run: &Run<'_>, range: Range<usize>) -> Inline {
    let span = run.span(&range);
    Inline::Text(run.slice(range).into_owned(), span)
}

fn plain_text(run: &Run<'_>) -> Vec<Inline> {
    let mut inlines = Vec::new();
    for line in run.lines() {
        if line.start > 0 {
            inlines.push(line_break(run, line.start));
        }
        if !line.is_empty() {
            inlines.push(text(run, line));
        }
    }
    inlines
}

fn collect(
    scanner: &mut Scanner<'_>,
    run: &Run<'_>,
    region: &Range<usize>,
    in_label: bool,
    inlines: &mut Vec<Inline>,
) {
    let mut pos = region.start;
    while let Some((range, construct)) = scanner.next(pos, region, in_label) {
        if pos < range.start {
            inlines.push(text(run, pos..range.start));
        }
        pos = range.end;
        let span = run.span(&range);
        let string = |range: Range<usize>| run.slice(range).into_owned();
        inlines.push(match construct {
            Construct::Styled(style, content) => {
                let mut children = Vec::new();
                collect(scanner, run, &content, in_label, &mut children);
                match style {
                    Style::Bold => Inline::Bold(children, span),
                    Style::Italic => Inline::Italic(children, span),
                    Style::Underline => Inline::Underline(children, span),
                    Style::Strikethrough => Inline::Strikethrough(children, span),
                    Style::Subscript => Inline::Subscript(children, span),
                    Style::Superscript => Inline::Superscript(children, span),
                }
            }
            Construct::Code(content) => Inline::Code(string(content), span),
            Construct::Link { url, label } => {
                let mut children = Vec::new();
                if let Some(label) = label {
                    collect(scanner, run, &label, true, &mut children);
                }
                Inline::Link {
                    url: string(url),
                    children,
                    autolink: false,
                    span,
                }
            }
            Construct::Autolink => Inline::Link {
                url: string(range),
                children: Vec::new(),
                autolink: true,
                span,
            },
            Construct::Image { url, options, alt } => Inline::Image {
                url: string(url),
                options: options.map(string),
                alt: alt.map(string),
                span,
            },
            Construct::Anchor(name) => Inline::Anchor {
                name: string(name),
                span,
            },
            Construct::Tag(name) => Inline::Tag {
                name: string(name),
                span,
            },
        });
    }
    if pos < region.end {
        inlines.push(text(run, pos..region.end));
    }
}
