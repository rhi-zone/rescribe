//! AST reader: builds the tree directly from the block and inline scanners.

use std::collections::VecDeque;
use std::ops::Range;

use crate::ast::{
    Block, DefinitionItem, Diagnostic, HaddockDoc, Inline, ListItem, ListMarker, Span, TableCell,
    TableRow,
};
use crate::block::{BlockTok, ListKind, Machine};
use crate::inline::{Container, InlineTok, Scanner, sole_code};
use crate::source::{Lines, SourceMap, Src, example_result, join_lines};
use crate::table::GridTable;

/// Parse Haddock markup.
pub fn parse(input: &str) -> (HaddockDoc, Vec<Diagnostic>) {
    parse_with(input, Builder::default())
}

/// Like [`parse`], with each line and each line break of the source as a text of
/// its own, so that they have their own spans.
#[cfg(feature = "rescribe")]
pub(crate) fn parse_split_lines(input: &str) -> (HaddockDoc, Vec<Diagnostic>) {
    let builder = Builder {
        split_lines: true,
        ..Builder::default()
    };
    parse_with(input, builder)
}

fn parse_with(input: &str, mut builder: Builder) -> (HaddockDoc, Vec<Diagnostic>) {
    let src = Src {
        text: input,
        base: 0,
    };
    let mut machine = Machine::new();
    for line in Lines::new(input) {
        machine.line(src, line);
        builder.consume(src, &mut machine.out);
    }
    machine.finish(src);
    builder.consume(src, &mut machine.out);
    let doc = HaddockDoc {
        blocks: builder.blocks,
        span: Span::new(0, input.len()),
    };
    (doc, machine.diagnostics)
}

/// Parse bytes. Invalid UTF-8 is replaced by U+FFFD; spans refer to `input`.
pub fn parse_bytes(input: &[u8]) -> (HaddockDoc, Vec<Diagnostic>) {
    if let Ok(text) = std::str::from_utf8(input) {
        return parse(text);
    }
    let mut text = String::with_capacity(input.len());
    // (offset in `text`, offset in `input`) of each piece.
    let mut pieces = Vec::new();
    let mut at = 0;
    for chunk in input.utf8_chunks() {
        pieces.push((text.len(), at));
        text.push_str(chunk.valid());
        at += chunk.valid().len();
        if !chunk.invalid().is_empty() {
            pieces.push((text.len(), at));
            text.push(char::REPLACEMENT_CHARACTER);
            at += chunk.invalid().len();
        }
    }
    pieces.push((text.len(), at));
    let offset = |offset: usize| {
        let (from, to) = pieces[pieces.partition_point(|p| p.0 <= offset) - 1];
        to + (offset - from)
    };
    let span = |span: Span| Span::new(offset(span.start), offset(span.end));
    let (mut doc, mut diagnostics) = parse(&text);
    doc.map_spans(&span);
    for diagnostic in &mut diagnostics {
        diagnostic.span = span(diagnostic.span);
    }
    (doc, diagnostics)
}

/// Parse the inline markup of a single passage.
pub fn parse_inlines(input: &str) -> Vec<Inline> {
    Builder::default().inlines(
        Src {
            text: input,
            base: 0,
        },
        &[Span::new(0, input.len())],
    )
}

enum Frame {
    List {
        start: usize,
        items: Vec<ListItem>,
        definitions: Vec<DefinitionItem>,
    },
    Item {
        marker: ListMarker,
        start: usize,
        outer: Vec<Block>,
    },
    Definition {
        term: Vec<Inline>,
        term_span: Span,
        colon: bool,
        start: usize,
        outer: Vec<Block>,
    },
}

#[derive(Default)]
struct Builder {
    /// Blocks of the innermost open item, or of the document.
    blocks: Vec<Block>,
    stack: Vec<Frame>,
    split_lines: bool,
}

impl Builder {
    fn consume(&mut self, src: Src, toks: &mut VecDeque<BlockTok>) {
        while let Some(tok) = toks.pop_front() {
            self.token(src, tok);
        }
    }

    fn token(&mut self, src: Src, tok: BlockTok) {
        let block = match tok {
            BlockTok::OpenList { start, .. } => {
                self.stack.push(Frame::List {
                    start,
                    items: Vec::new(),
                    definitions: Vec::new(),
                });
                return;
            }
            BlockTok::OpenItem { marker, start } => {
                self.stack.push(Frame::Item {
                    marker,
                    start,
                    outer: std::mem::take(&mut self.blocks),
                });
                return;
            }
            BlockTok::OpenDefinition { term, colon, start } => {
                self.stack.push(Frame::Definition {
                    term: self.inlines(src, &[term]),
                    term_span: Span::new(start, term.end + 1 + usize::from(colon)),
                    colon,
                    start,
                    outer: std::mem::take(&mut self.blocks),
                });
                return;
            }
            BlockTok::CloseItem { end, .. } => {
                self.close_item(end);
                return;
            }
            BlockTok::CloseList { kind, end } => {
                let Some(Frame::List {
                    start,
                    items,
                    definitions,
                }) = self.stack.pop()
                else {
                    return;
                };
                let span = Span::new(start, end);
                match kind {
                    ListKind::Unordered => Block::UnorderedList { items, span },
                    ListKind::Ordered => Block::OrderedList { items, span },
                    ListKind::Definition => Block::DefinitionList {
                        items: definitions,
                        span,
                    },
                }
            }
            BlockTok::Paragraph(lines) => {
                let (text, map) = join_lines(src, &lines);
                let span = map.span(0, text.len());
                match sole_code(&text) {
                    Some(range) => Block::AtCodeBlock {
                        inlines: self.scan(&text, range, &map),
                        fenced: false,
                        span,
                    },
                    None => Block::Paragraph {
                        inlines: self.scan(&text, 0..text.len(), &map),
                        span,
                    },
                }
            }
            BlockTok::Description(lines) => {
                let (text, map) = join_lines(src, &lines);
                Block::Paragraph {
                    inlines: self.scan(&text, 0..text.len(), &map),
                    span: map.span(0, text.len()),
                }
            }
            BlockTok::Heading { level, title, span } => Block::Heading {
                level,
                inlines: self.inlines(src, &[title]),
                span,
            },
            BlockTok::Fenced { lines, span } => Block::AtCodeBlock {
                inlines: self.inlines(src, &lines),
                fenced: true,
                span,
            },
            BlockTok::BirdTracks { lines, span } => Block::CodeBlock {
                content: join_lines(src, &lines).0.into_owned(),
                span,
            },
            BlockTok::Example {
                expression,
                result,
                span,
            } => Block::DocTest {
                expression: src.get(expression).to_string(),
                result: example_result(src, &result),
                span,
            },
            BlockTok::Property { content, span } => Block::Property {
                content: src.get(content).to_string(),
                span,
            },
            BlockTok::Since { version, span } => Block::Since {
                version: src.get(version).to_string(),
                span,
            },
            BlockTok::Table { table, span } => self.table(src, table, span),
        };
        self.blocks.push(block);
    }

    fn close_item(&mut self, end: usize) {
        let frame = self.stack.pop();
        let Some(Frame::List {
            items, definitions, ..
        }) = self.stack.last_mut()
        else {
            return;
        };
        match frame {
            Some(Frame::Item {
                marker,
                start,
                outer,
            }) => items.push(ListItem {
                marker,
                blocks: std::mem::replace(&mut self.blocks, outer),
                span: Span::new(start, end),
            }),
            Some(Frame::Definition {
                term,
                term_span,
                colon,
                start,
                outer,
            }) => definitions.push(DefinitionItem {
                term,
                term_span,
                colon,
                blocks: std::mem::replace(&mut self.blocks, outer),
                span: Span::new(start, end),
            }),
            _ => {}
        }
    }

    fn table(&self, src: Src, table: GridTable, span: Span) -> Block {
        let mut header = Vec::new();
        let mut body = Vec::new();
        for row in table.rows {
            let cells = row
                .cells
                .into_iter()
                .map(|cell| TableCell {
                    inlines: self.inlines(src, &cell.lines),
                    colspan: cell.colspan,
                    rowspan: cell.rowspan,
                    span: cell.span,
                })
                .collect();
            let rows = if row.header { &mut header } else { &mut body };
            rows.push(TableRow {
                cells,
                span: row.span,
            });
        }
        Block::Table { header, body, span }
    }

    fn inlines(&self, src: Src, lines: &[Span]) -> Vec<Inline> {
        let (text, map) = join_lines(src, lines);
        self.scan(&text, 0..text.len(), &map)
    }

    fn scan(&self, text: &str, range: Range<usize>, map: &SourceMap) -> Vec<Inline> {
        let mut reader = Reader {
            text,
            scanner: Scanner::new(range),
            queue: VecDeque::new(),
            split_lines: self.split_lines,
        };
        reader.inlines(map).0
    }
}

struct Reader<'t> {
    text: &'t str,
    scanner: Scanner,
    queue: VecDeque<InlineTok<'t>>,
    split_lines: bool,
}

impl<'t> Reader<'t> {
    fn next(&mut self) -> Option<InlineTok<'t>> {
        if self.queue.is_empty() {
            self.scanner.advance(self.text, &mut self.queue);
        }
        self.queue.pop_front()
    }

    /// Read up to the end of the innermost container; returns that end too.
    fn inlines(&mut self, map: &SourceMap) -> (Vec<Inline>, usize) {
        let mut out = Vec::new();
        while let Some(tok) = self.next() {
            out.push(match tok {
                InlineTok::Close { end, .. } => return (out, end),
                InlineTok::Open { container, start } => {
                    let (children, end) = self.inlines(map);
                    let span = map.span(start, end);
                    match container {
                        Container::Code => Inline::Code(children, span),
                        Container::Strong => Inline::Strong(children, span),
                        Container::Emphasis => Inline::Emphasis(children, span),
                        Container::Link { url, syntax } => Inline::Link {
                            url,
                            label: children,
                            syntax,
                            span,
                        },
                        Container::Image { url, syntax } => Inline::Image {
                            url,
                            alt: children,
                            syntax,
                            span,
                        },
                        Container::ModuleLink { module, labeled } => Inline::ModuleLink {
                            module,
                            label: labeled.then_some(children),
                            span,
                        },
                    }
                }
                InlineTok::Text(text, range) if self.split_lines => {
                    split_lines(&self.text[range.clone()], &text, range.start, map, &mut out);
                    continue;
                }
                InlineTok::Text(text, range) => {
                    Inline::Text(text.into_owned(), map.span(range.start, range.end))
                }
                InlineTok::Identifier(identifier, range) => Inline::Identifier {
                    namespace: identifier.namespace,
                    open: identifier.open,
                    name: identifier.name.to_string(),
                    close: identifier.close,
                    span: map.span(range.start, range.end),
                },
                InlineTok::Anchor(name, range) => {
                    Inline::Anchor(name.to_string(), map.span(range.start, range.end))
                }
                InlineTok::MathInline(tex, range) => {
                    Inline::MathInline(tex.to_string(), map.span(range.start, range.end))
                }
                InlineTok::MathDisplay(tex, range) => {
                    Inline::MathDisplay(tex.to_string(), map.span(range.start, range.end))
                }
            });
        }
        (out, self.text.len())
    }
}

/// Push a text line by line. `raw` is its source, at `offset` in the passage.
fn split_lines(raw: &str, text: &str, offset: usize, map: &SourceMap, out: &mut Vec<Inline>) {
    if raw.matches('\n').count() != text.matches('\n').count() {
        // Line breaks written as character references.
        out.push(Inline::Text(
            text.to_string(),
            map.span(offset, offset + raw.len()),
        ));
        return;
    }
    let mut at = offset;
    for (i, (raw, line)) in raw.split('\n').zip(text.split('\n')).enumerate() {
        if i > 0 {
            out.push(Inline::Text("\n".to_string(), map.span(at - 1, at)));
        }
        if !line.is_empty() {
            out.push(Inline::Text(line.to_string(), map.span(at, at + raw.len())));
        }
        at += raw.len() + 1;
    }
}
