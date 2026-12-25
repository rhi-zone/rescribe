//! CommonMark parser: builds the [`CmDoc`] AST from pulldown-cmark's events.

use std::ops::Range;

use pulldown_cmark::{CowStr, Event, Tag};

use crate::ast::*;
use crate::source::{self, Piece, Source, Target};

/// Parse with all extensions that are compiled in.
pub(crate) fn parse(input: &[u8]) -> (CmDoc, Vec<Diagnostic>) {
    parse_with(input, Extensions::COMPILED)
}

/// Parse, recognizing only the given extensions. The syntax of others is text.
///
/// There is a diagnostic for each extension that is not compiled in, and those
/// of [`parse_str`]. Bytes that are not UTF-8 become U+FFFD, with a diagnostic
/// for each run; spans still refer to `input`.
pub fn parse_with(input: &[u8], extensions: Extensions) -> (CmDoc, Vec<Diagnostic>) {
    let mut diagnostics = extensions.missing();
    if let Ok(text) = std::str::from_utf8(input) {
        let (doc, more) = build(text, Offsets::default(), extensions);
        diagnostics.extend(more);
        return (doc, diagnostics);
    }
    let mut text = String::with_capacity(input.len());
    let mut offsets = Offsets::default();
    let mut pos = 0;
    for chunk in input.utf8_chunks() {
        text.push_str(chunk.valid());
        pos += chunk.valid().len();
        if !chunk.invalid().is_empty() {
            let start = pos;
            pos += chunk.invalid().len();
            text.push(char::REPLACEMENT_CHARACTER);
            offsets.shifts.push((text.len(), text.len() - pos));
            diagnostics.push(Diagnostic {
                span: Span::new(start, pos),
                severity: Severity::Warning,
                message: "invalid UTF-8 replaced with U+FFFD".to_string(),
                code: "commonmark::invalid-utf8",
            });
        }
    }
    let (doc, more) = build(&text, offsets, extensions);
    diagnostics.extend(more);
    diagnostics.sort_by_key(|d| d.span.start);
    (doc, diagnostics)
}

/// Parse from a `&str`, skipping the UTF-8 check.
///
/// Every string is valid CommonMark, so the diagnostics are only about table
/// cells beyond the number of columns, which the spec says to ignore.
pub fn parse_str(input: &str) -> (CmDoc, Vec<Diagnostic>) {
    build(input, Offsets::default(), Extensions::COMPILED)
}

/// Maps offsets in the text given to pulldown-cmark to offsets in the input.
#[derive(Default)]
struct Offsets {
    /// Length of the front matter split off the text.
    base: usize,
    /// `(offset, n)`: from `offset` on, replacement characters have made the
    /// text `n` bytes longer than the input.
    shifts: Vec<(usize, usize)>,
}

impl Offsets {
    fn span(&self, range: Range<usize>) -> Span {
        Span::new(self.at(range.start), self.at(range.end))
    }

    fn at(&self, offset: usize) -> usize {
        let offset = offset + self.base;
        match self.shifts.partition_point(|&(from, _)| from <= offset) {
            0 => offset,
            n => offset - self.shifts[n - 1].1,
        }
    }
}

/// An open construct. `tag` says which; `children` holds what it can contain.
struct Frame<'a> {
    tag: Tag<'a>,
    start: usize,
    children: Children,
    #[cfg(feature = "task-lists")]
    checked: Option<bool>,
}

enum Children {
    Blocks(Vec<Block>),
    Inlines(Vec<Inline>),
    Text(String),
    Items(Vec<ListItem>),
    /// The head row comes first.
    #[cfg(feature = "tables")]
    Rows(Vec<TableRow>),
    #[cfg(feature = "tables")]
    Cells(Vec<TableCell>),
    #[cfg(feature = "definition-lists")]
    Definitions(Vec<DefinitionListItem>),
}

impl Children {
    fn of(tag: &Tag<'_>) -> Children {
        match tag {
            Tag::BlockQuote(_)
            | Tag::Item
            | Tag::FootnoteDefinition(_)
            | Tag::DefinitionListDefinition => Children::Blocks(Vec::new()),
            Tag::CodeBlock(_) | Tag::HtmlBlock => Children::Text(String::new()),
            Tag::List(_) => Children::Items(Vec::new()),
            #[cfg(feature = "tables")]
            Tag::Table(_) => Children::Rows(Vec::new()),
            #[cfg(feature = "tables")]
            Tag::TableHead | Tag::TableRow => Children::Cells(Vec::new()),
            #[cfg(feature = "definition-lists")]
            Tag::DefinitionList => Children::Definitions(Vec::new()),
            _ => Children::Inlines(Vec::new()),
        }
    }
}

struct Builder<'a> {
    text: &'a str,
    offsets: Offsets,
    blocks: Vec<Block>,
    stack: Vec<Frame<'a>>,
    /// Where the last table cell ended.
    #[cfg(feature = "tables")]
    cell_end: usize,
    link_defs: Vec<LinkDef>,
    /// Whether each open list is tight, as far as known.
    lists: Vec<bool>,
    diagnostics: Vec<Diagnostic>,
}

fn build(
    input: &str,
    #[allow(unused_mut)] mut offsets: Offsets,
    extensions: Extensions,
) -> (CmDoc, Vec<Diagnostic>) {
    #[cfg(feature = "frontmatter")]
    let (input, frontmatter) = match source::split_front_matter(input, extensions) {
        Some(raw) => {
            let fm = FrontMatter {
                kind: raw.kind,
                content: raw.content.into_owned(),
                span: offsets.span(0..raw.end),
            };
            offsets.base = raw.end;
            (&input[raw.end..], Some(fm))
        }
        None => (input, None),
    };

    let mut builder = Builder {
        text: input,
        offsets,
        blocks: Vec::new(),
        stack: Vec::new(),
        #[cfg(feature = "tables")]
        cell_end: 0,
        link_defs: Vec::new(),
        lists: Vec::new(),
        diagnostics: Vec::new(),
    };
    for (step, piece) in Source::new(input, extensions) {
        if let Some(end) = step.ends_paragraph {
            builder.close(end);
        }
        if let (Some(tight), Some(list)) = (step.tight, builder.lists.last_mut()) {
            *list = tight;
        }
        let (event, range) = match piece {
            Piece::Event(event, range) => (event, range),
            Piece::LinkDef(def) => {
                let span = builder.offsets.span(def.span.start..def.span.end);
                builder.link_defs.push(LinkDef { span, ..def });
                continue;
            }
        };
        if step.starts_paragraph {
            let start = match event {
                Event::Text(_) => escape_start(input, range.start),
                _ => range.start,
            };
            builder.open(Tag::Paragraph, start);
        }
        builder.event(event, range);
    }

    let Builder {
        blocks,
        link_defs,
        diagnostics,
        ..
    } = builder;
    let doc = CmDoc {
        blocks,
        link_defs,
        #[cfg(feature = "frontmatter")]
        frontmatter,
    };
    (doc, diagnostics)
}

/// pulldown-cmark leaves the backslash out of an escaped character's range.
/// Only valid where text begins, so that the backslash can't belong to an
/// earlier `\\`.
fn escape_start(text: &str, start: usize) -> usize {
    match text.as_bytes()[..start] {
        [.., b'\\'] => start - 1,
        _ => start,
    }
}

impl<'a> Builder<'a> {
    /// pulldown-cmark drops cells beyond the number of columns, leaving their
    /// source after the last cell but inside the row.
    #[cfg(feature = "tables")]
    fn extra_cells(&mut self, last_cell_end: usize, row_end: usize) {
        let rest = self.text.get(last_cell_end..row_end).unwrap_or_default();
        let is_border = |c: char| c == '|' || c.is_whitespace();
        let content = rest.trim_start_matches(is_border);
        if !content.is_empty() {
            let start = row_end - content.len();
            let end = start + content.trim_end_matches(is_border).len();
            self.diagnostics.push(Diagnostic {
                span: self.offsets.span(start..end),
                severity: Severity::Warning,
                message: "ignored: the row has more cells than the table has columns".to_string(),
                code: "commonmark::extra-table-cells",
            });
        }
    }

    fn event(&mut self, event: Event<'a>, range: Range<usize>) {
        let span = self.offsets.span(range.clone());
        match event {
            Event::Start(tag) => {
                if matches!(tag, Tag::List(_) | Tag::DefinitionList) {
                    self.lists.push(true);
                }
                self.open(tag, range.start);
            }
            Event::End(_) => self.close(range.end),
            Event::Text(text) => self.content(text, range),
            Event::Html(html) => self.content(html, range),
            Event::Code(content) => self.inline(Inline::Code {
                content: content.into_string(),
                span,
            }),
            Event::InlineHtml(content) => self.inline(Inline::HtmlInline {
                content: content.into_string(),
                span,
            }),
            Event::SoftBreak => self.inline(Inline::SoftBreak { span }),
            Event::HardBreak => self.inline(Inline::HardBreak {
                style: source::hard_break_style(self.text, range.start),
                span,
            }),
            Event::Rule => self.block(Block::ThematicBreak {
                marker: source::thematic_break_marker(self.text, range.start),
                span,
            }),
            // A loose item's marker arrives inside its first paragraph.
            #[cfg(feature = "task-lists")]
            Event::TaskListMarker(checked) => {
                if let Some(item) = self
                    .stack
                    .iter_mut()
                    .rev()
                    .take(2)
                    .find(|f| matches!(f.tag, Tag::Item))
                {
                    item.checked = Some(checked);
                }
            }
            #[cfg(feature = "footnotes")]
            Event::FootnoteReference(label) => self.inline(Inline::FootnoteReference {
                label: label.into_string(),
                span,
            }),
            #[cfg(feature = "math")]
            Event::InlineMath(source) => self.inline(Inline::InlineMath {
                source: source.into_string(),
                span,
            }),
            #[cfg(feature = "math")]
            Event::DisplayMath(source) => self.inline(Inline::DisplayMath {
                source: source.into_string(),
                span,
            }),
            // Constructs whose feature is off, which pulldown-cmark then
            // doesn't recognize either.
            #[allow(unreachable_patterns)]
            _ => {}
        }
    }

    fn open(&mut self, tag: Tag<'a>, start: usize) {
        self.stack.push(Frame {
            children: Children::of(&tag),
            tag,
            start,
            #[cfg(feature = "task-lists")]
            checked: None,
        });
    }

    fn close(&mut self, end: usize) {
        let Some(Frame {
            tag,
            start,
            children,
            #[cfg(feature = "task-lists")]
            checked,
        }) = self.stack.pop()
        else {
            return;
        };
        let span = self.offsets.span(start..end);
        match (tag, children) {
            (Tag::Paragraph, Children::Inlines(inlines)) => {
                self.block(Block::Paragraph { inlines, span })
            }
            (Tag::Heading { level, .. }, Children::Inlines(inlines)) => {
                let level = level as u8;
                self.block(Block::Heading {
                    level,
                    style: source::heading_style(self.text, start..end),
                    inlines,
                    span,
                })
            }
            (Tag::CodeBlock(kind), Children::Text(content)) => {
                let (style, info) = source::code_block(self.text, start, kind);
                self.block(Block::CodeBlock {
                    language: info.map(|i| i.into_owned()),
                    content: end_line(content),
                    style,
                    span,
                })
            }
            (Tag::HtmlBlock, Children::Text(content)) => self.block(Block::HtmlBlock {
                content: end_line(content),
                span,
            }),
            (Tag::BlockQuote(_), Children::Blocks(blocks)) => {
                self.block(Block::Blockquote { blocks, span })
            }
            (Tag::List(first), Children::Items(items)) => {
                let tight = self.lists.pop().unwrap_or(true);
                self.block(Block::List {
                    kind: source::list_kind(self.text, start, first),
                    items,
                    tight,
                    span,
                })
            }
            (Tag::Item, Children::Blocks(blocks)) => {
                let number = source::item_number(self.text, start);
                if let Some(Children::Items(items)) = self.parent() {
                    items.push(ListItem {
                        blocks,
                        span,
                        number,
                        #[cfg(feature = "task-lists")]
                        checked,
                    });
                }
            }
            (Tag::Emphasis, Children::Inlines(inlines)) => self.inline(Inline::Emphasis {
                marker: source::emphasis_marker(self.text, start),
                inlines,
                span,
            }),
            (Tag::Strong, Children::Inlines(inlines)) => self.inline(Inline::Strong {
                marker: source::emphasis_marker(self.text, start),
                inlines,
                span,
            }),
            #[cfg(feature = "strikethrough")]
            (Tag::Strikethrough, Children::Inlines(inlines)) => {
                self.inline(Inline::Strikethrough {
                    marker: source::strikethrough_marker(self.text, start),
                    inlines,
                    span,
                })
            }
            (
                Tag::Link {
                    link_type,
                    dest_url,
                    title,
                    id,
                },
                Children::Inlines(inlines),
            ) => {
                let Target { url, title, kind } = source::target(link_type, dest_url, title, id);
                self.inline(Inline::Link {
                    inlines,
                    url: url.into_owned(),
                    title: title.map(|t| t.into_owned()),
                    kind: kind.map(|l| l.into_owned()),
                    span,
                })
            }
            (
                Tag::Image {
                    link_type,
                    dest_url,
                    title,
                    id,
                },
                Children::Inlines(inlines),
            ) => {
                let Target { url, title, kind } = source::target(link_type, dest_url, title, id);
                self.inline(Inline::Image {
                    inlines,
                    url: url.into_owned(),
                    title: title.map(|t| t.into_owned()),
                    kind: kind.map(|l| l.into_owned()),
                    span,
                })
            }
            #[cfg(feature = "tables")]
            (Tag::Table(alignments), Children::Rows(rows)) => {
                let mut rows = rows.into_iter();
                let head = rows.next().unwrap_or(TableRow {
                    cells: Vec::new(),
                    span,
                });
                self.block(Block::Table {
                    alignments: alignments.iter().map(source::column_alignment).collect(),
                    head,
                    rows: rows.collect(),
                    span,
                })
            }
            #[cfg(feature = "tables")]
            (Tag::TableHead | Tag::TableRow, Children::Cells(cells)) => {
                self.extra_cells(self.cell_end, end);
                if let Some(Children::Rows(rows)) = self.parent() {
                    rows.push(TableRow { cells, span });
                }
            }
            #[cfg(feature = "tables")]
            (Tag::TableCell, Children::Inlines(inlines)) => {
                self.cell_end = end;
                if let Some(Children::Cells(cells)) = self.parent() {
                    cells.push(TableCell { inlines, span });
                }
            }
            #[cfg(feature = "footnotes")]
            (Tag::FootnoteDefinition(label), Children::Blocks(blocks)) => {
                self.block(Block::FootnoteDefinition {
                    label: label.into_string(),
                    blocks,
                    span,
                })
            }
            #[cfg(feature = "definition-lists")]
            (Tag::DefinitionList, Children::Definitions(items)) => {
                let tight = self.lists.pop().unwrap_or(true);
                self.block(Block::DefinitionList { items, tight, span })
            }
            #[cfg(feature = "definition-lists")]
            (Tag::DefinitionListTitle, Children::Inlines(term)) => {
                if let Some(Children::Definitions(items)) = self.parent() {
                    items.push(DefinitionListItem {
                        term,
                        definitions: Vec::new(),
                        span,
                    });
                }
            }
            #[cfg(feature = "definition-lists")]
            (Tag::DefinitionListDefinition, Children::Blocks(blocks)) => {
                if let Some(Children::Definitions(items)) = self.parent()
                    && let Some(item) = items.last_mut()
                {
                    item.definitions.push(blocks);
                    item.span.end = span.end;
                }
            }
            _ => {}
        }
    }

    fn parent(&mut self) -> Option<&mut Children> {
        self.stack.last_mut().map(|f| &mut f.children)
    }

    fn block(&mut self, block: Block) {
        match self.parent() {
            Some(Children::Blocks(blocks)) => blocks.push(block),
            _ => self.blocks.push(block),
        }
    }

    /// Text or HTML, which is the content of a leaf block or an inline.
    fn content(&mut self, content: CowStr<'a>, range: Range<usize>) {
        let end = self.offsets.at(range.end);
        match self.parent() {
            Some(Children::Text(text)) => text.push_str(&content),
            Some(Children::Inlines(inlines)) => {
                // One run of text can arrive in pieces, e.g. around escapes.
                if let Some(Inline::Text { content: run, span }) = inlines.last_mut() {
                    run.push_str(&content);
                    span.end = end;
                } else {
                    let start = escape_start(self.text, range.start);
                    self.inline(Inline::Text {
                        content: content.into_string(),
                        span: self.offsets.span(start..range.end),
                    });
                }
            }
            _ => {}
        }
    }

    fn inline(&mut self, inline: Inline) {
        if let Some(Children::Inlines(inlines)) = self.parent() {
            inlines.push(inline);
        }
    }
}

/// The last line of the input may lack a line ending, which the spec treats as
/// if it were there.
fn end_line(mut content: String) -> String {
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_paragraph() {
        let (doc, diags) = parse(b"Hello, world!");
        assert!(diags.is_empty());
        assert_eq!(doc.blocks.len(), 1);
        assert!(matches!(&doc.blocks[0], Block::Paragraph { .. }));
    }

    /// The source, URL and title of every link definition.
    fn definitions(input: &str) -> Vec<(&str, &str, String, Option<String>)> {
        let (doc, diagnostics) = parse_str(input);
        assert!(diagnostics.is_empty());
        let mut defs = doc.link_defs.clone();
        assert!(defs.is_sorted_by_key(|d| d.span.start));
        defs.drain(..)
            .map(|d| {
                let source = &input[d.span.start..d.span.end];
                let label = &source[1..source.find(']').unwrap()];
                (source, label, d.url, d.title)
            })
            .collect()
    }

    #[test]
    fn repeated_link_definitions() {
        let short = |input| -> Vec<_> {
            let defs = definitions(input).into_iter();
            defs.map(|(source, _, url, _)| (source.to_string(), url))
                .collect()
        };
        let def = |source: &str, url: &str| (source.to_string(), url.to_string());
        assert_eq!(
            short("[a]\n\n[a]: /1\n[A]: </2 x> \"t\"\n[b]: /3\n[a]:\n/4\n"),
            [
                def("[a]: /1", "/1"),
                def("[A]: </2 x> \"t\"", "/2 x"),
                def("[b]: /3", "/3"),
                def("[a]:\n/4", "/4"),
            ]
        );
        assert_eq!(
            short("[a]: /1\n\n- [a]: /2\n- b\n\n> c\n>\n> [a]: /3\n\n# d\n"),
            [
                def("[a]: /1", "/1"),
                def("[a]: /2", "/2"),
                def("[a]: /3", "/3"),
            ]
        );
        let titled = definitions("[a]: /1\n\n> [a]: /2 't\n> [a]: u'\n");
        assert_eq!(titled[1].3.as_deref(), Some("t\n[a]: u"));
        // Not definitions.
        assert_eq!(
            definitions("[a]: /1 '\n[a]: /2'\n\n```\n[a]: /3\n```\n\nb\n[a]: /4\n").len(),
            1
        );
        assert_eq!(definitions("[a]: /1\n\n- b\n  [a]: /2\n").len(), 1);
        #[cfg(feature = "definition-lists")]
        assert_eq!(definitions("[a]: /1\n\nb\n: c\n  [a]: /2\n: d\n").len(), 1);
    }

    #[test]
    fn labels_with_other_whitespace_differ() {
        let (doc, diagnostics) = parse_str("[a b]: /1\n[a\u{a0}b]: /2\n");
        assert_eq!(doc.link_defs.len(), 2);
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn item_numbers() {
        let numbers = |input| {
            let (doc, diagnostics) = parse_str(input);
            assert!(diagnostics.is_empty());
            let Block::List { items, .. } = &doc.blocks[0] else {
                panic!("expected list");
            };
            let numbers = items.iter().map(|i| i.number.map(|n| (n.value, n.digits)));
            numbers.collect::<Vec<_>>()
        };
        assert_eq!(
            numbers("1. a\n1. b\n09. c\n"),
            [Some((1, 1)), Some((1, 1)), Some((9, 2))]
        );
        assert_eq!(numbers("- a\n"), [None]);
    }

    /// Input that needs an extension, what the output only has with it, whether it
    /// is compiled in, and how to switch it off.
    type ExtensionCase = (&'static str, &'static str, bool, fn(&mut Extensions));

    const EXTENSIONS: [ExtensionCase; 7] = {
        const ALL: Extensions = Extensions::COMPILED;
        [
            ("| a |\n|---|\n", "Table", ALL.tables, |e| e.tables = false),
            ("- [x] a\n", "checked: Some", ALL.task_lists, |e| {
                e.task_lists = false
            }),
            ("~~a~~\n", "Strikethrough", ALL.strikethrough, |e| {
                e.strikethrough = false
            }),
            ("---\na: b\n---\n", "FrontMatter", ALL.front_matter, |e| {
                e.front_matter = false
            }),
            ("[^1]\n\n[^1]: a\n", "Footnote", ALL.footnotes, |e| {
                e.footnotes = false
            }),
            ("a\n: b\n", "DefinitionList", ALL.definition_lists, |e| {
                e.definition_lists = false
            }),
            ("$a$ $$b$$\n", "Math", ALL.math, |e| e.math = false),
        ]
    };

    #[test]
    fn extensions_can_be_switched_off() {
        for (input, name, compiled, switch_off) in EXTENSIONS {
            let all = Extensions::COMPILED;
            let mut others = all;
            switch_off(&mut others);
            for (extensions, expected) in [(all, compiled), (others, false)] {
                let (doc, diagnostics) = parse_with(input.as_bytes(), extensions);
                assert!(diagnostics.is_empty());
                assert_eq!(format!("{doc:?}").contains(name), expected, "{input:?}");
            }
        }
    }

    #[test]
    #[cfg(feature = "reader-batch")]
    fn extensions_can_be_switched_off_for_events() {
        use crate::{OwnedEvent, StreamingParser, events::events_with};

        for (input, name, compiled, switch_off) in EXTENSIONS {
            let all = Extensions::COMPILED;
            let mut others = all;
            switch_off(&mut others);
            for (extensions, expected) in [(all, compiled), (others, false)] {
                let events = events_with(input.as_bytes(), extensions).unwrap();
                let events: Vec<_> = events.map(|e| e.into_owned()).collect();
                assert_eq!(format!("{events:?}").contains(name), expected, "{input:?}");

                let mut streamed = Vec::new();
                let mut parser =
                    StreamingParser::with_extensions(|e: OwnedEvent| streamed.push(e), extensions);
                parser.feed(input.as_bytes());
                parser.finish();
                assert_eq!(streamed, events);
            }
        }
    }

    #[test]
    fn missing_extensions_are_reported() {
        let all = Extensions {
            tables: true,
            task_lists: true,
            strikethrough: true,
            front_matter: true,
            footnotes: true,
            definition_lists: true,
            math: true,
        };
        let (_, diagnostics) = parse_with(b"a\n", all);
        let missing = EXTENSIONS.iter().filter(|e| !e.2).count();
        assert_eq!(diagnostics.len(), missing);
        assert!(
            diagnostics
                .iter()
                .all(|d| d.code == "commonmark::missing-extension")
        );
        assert!(parse_with(b"a\n", Extensions::NONE).1.is_empty());
    }

    /// The marker, span and tightness of every list, outermost first.
    fn lists(input: &str) -> Vec<(char, &str, bool)> {
        fn walk<'a>(input: &'a str, blocks: &[Block], out: &mut Vec<(char, &'a str, bool)>) {
            for block in blocks {
                match block {
                    Block::List {
                        kind,
                        items,
                        tight,
                        span,
                    } => {
                        let marker = match kind {
                            ListKind::Unordered { marker } => *marker,
                            ListKind::Ordered {
                                marker: OrderedMarker::Period,
                                ..
                            } => '.',
                            ListKind::Ordered {
                                marker: OrderedMarker::Paren,
                                ..
                            } => ')',
                        };
                        assert_eq!(items[0].span.start, span.start);
                        out.push((marker, input[span.start..span.end].trim_end(), *tight));
                        for item in items {
                            walk(input, &item.blocks, out);
                        }
                    }
                    Block::Blockquote { blocks, .. } => walk(input, blocks, out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(input, &parse_str(input).0.blocks, &mut out);
        out
    }

    #[test]
    fn list_markers_after_tabs() {
        assert_eq!(
            lists("* a\n\t* b\n"),
            [('*', "* a\n\t* b", true), ('*', "* b", true)]
        );
        assert_eq!(lists("- a\n\t+ b\n")[1], ('+', "+ b", true));
        assert_eq!(lists("- a\n\t1) b\n")[1], (')', "1) b", true));
        assert_eq!(lists(">\t* a\n"), [('*', "* a", true)]);
        assert_eq!(lists("  * a\n"), [('*', "* a", true)]);
    }

    #[test]
    fn tightness_with_tabs() {
        let tight = |input| lists(input).iter().map(|l| l.2).collect::<Vec<_>>();
        assert_eq!(tight("x\n\n- # a\n\t- b\n- c\n"), [true, true]);
        assert_eq!(tight("- # a\n\n\t- # b\n"), [false, true]);
    }

    #[test]
    fn tightness_ignores_blank_lines_inside_blocks() {
        let tight = |input| lists(input).iter().map(|l| l.2).collect::<Vec<_>>();
        assert_eq!(tight("- ```\n  code\n\n- b\n"), [true]);
        assert_eq!(tight("- <!--\n\n- # b\n"), [true]);
        assert_eq!(tight("- > # a\n  >\n- # b\n"), [true]);
        assert_eq!(tight("- <div>\n\n- # b\n"), [false]);
    }

    #[test]
    fn tightness_counts_link_definitions() {
        let tight = |input| lists(input).iter().map(|l| l.2).collect::<Vec<_>>();
        assert_eq!(tight("- # a\n\n  [r]: /u\n- # d\n"), [false]);
        assert_eq!(tight("- # a\n  [r]: /u\n- # d\n"), [true]);
        assert_eq!(tight("- [r]: /u\n\n  # a\n"), [false]);
    }

    #[test]
    #[cfg(feature = "tables")]
    fn extra_table_cells() {
        let input = "| a | b |\n|---|---|\n| c | d | e | f |\n| g |\n| h | i |\n";
        let (_, diagnostics) = parse_str(input);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, "commonmark::extra-table-cells");
        let span = diagnostics[0].span;
        assert_eq!(&input[span.start..span.end], "e | f");
    }

    #[test]
    fn test_heading() {
        let (doc, diags) = parse(b"# Heading 1\n\n## Heading 2\n");
        assert!(diags.is_empty());
        assert_eq!(doc.blocks.len(), 2);
        assert!(matches!(&doc.blocks[0], Block::Heading { level: 1, .. }));
        assert!(matches!(&doc.blocks[1], Block::Heading { level: 2, .. }));
    }

    #[test]
    fn test_emphasis_and_strong() {
        let (doc, diags) = parse(b"*em* and **strong**");
        assert!(diags.is_empty());
        if let Block::Paragraph { inlines, .. } = &doc.blocks[0] {
            assert!(inlines.iter().any(|i| matches!(i, Inline::Emphasis { .. })));
            assert!(inlines.iter().any(|i| matches!(i, Inline::Strong { .. })));
        } else {
            panic!("expected paragraph");
        }
    }

    #[test]
    fn test_code_block() {
        let (doc, diags) = parse(b"```rust\nfn main() {}\n```\n");
        assert!(diags.is_empty());
        assert!(matches!(
            &doc.blocks[0],
            Block::CodeBlock { language: Some(lang), content, .. }
            if lang == "rust" && content == "fn main() {}\n"
        ));
    }

    #[test]
    fn test_unordered_list() {
        let (doc, diags) = parse(b"- one\n- two\n- three\n");
        assert!(diags.is_empty());
        assert!(matches!(
            &doc.blocks[0],
            Block::List {
                kind: ListKind::Unordered { .. },
                ..
            }
        ));
        if let Block::List { items, .. } = &doc.blocks[0] {
            assert_eq!(items.len(), 3);
        }
    }

    #[test]
    fn test_ordered_list() {
        let (doc, diags) = parse(b"1. first\n2. second\n");
        assert!(diags.is_empty());
        assert!(matches!(
            &doc.blocks[0],
            Block::List {
                kind: ListKind::Ordered { start: 1, .. },
                ..
            }
        ));
    }

    #[test]
    fn test_blockquote() {
        let (doc, diags) = parse(b"> A quoted paragraph.\n");
        assert!(diags.is_empty());
        assert!(matches!(&doc.blocks[0], Block::Blockquote { .. }));
    }

    #[test]
    fn test_thematic_break() {
        let (doc, diags) = parse(b"---\n");
        assert!(diags.is_empty());
        assert!(matches!(&doc.blocks[0], Block::ThematicBreak { .. }));
    }

    #[test]
    fn test_link() {
        let (doc, diags) = parse(b"[text](https://example.com)\n");
        assert!(diags.is_empty());
        if let Block::Paragraph { inlines, .. } = &doc.blocks[0] {
            assert!(inlines.iter().any(|i| matches!(i, Inline::Link { .. })));
        }
    }

    #[test]
    fn test_image() {
        let (doc, diags) = parse(b"![alt text](img.png)\n");
        assert!(diags.is_empty());
        if let Block::Paragraph { inlines, .. } = &doc.blocks[0] {
            assert!(inlines.iter().any(
                |i| matches!(i, Inline::Image { inlines, .. } if plain_text(inlines) == "alt text")
            ));
        }
    }

    #[test]
    fn test_html_block() {
        let (doc, diags) = parse(b"<div>\ncontent\n</div>\n");
        assert!(diags.is_empty());
        assert!(matches!(&doc.blocks[0], Block::HtmlBlock { .. }));
    }

    #[test]
    fn test_inline_html() {
        let (doc, diags) = parse(b"text <em>inline</em> html\n");
        assert!(diags.is_empty());
        if let Block::Paragraph { inlines, .. } = &doc.blocks[0] {
            assert!(
                inlines
                    .iter()
                    .any(|i| matches!(i, Inline::HtmlInline { .. }))
            );
        }
    }

    #[test]
    fn test_invalid_utf8() {
        let (doc, diags) = parse(b"a\xff *b*\n");
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code, "commonmark::invalid-utf8");
        assert_eq!(diags[0].span, Span::new(1, 2));
        let Block::Paragraph { inlines, .. } = &doc.blocks[0] else {
            panic!("expected paragraph");
        };
        assert!(matches!(&inlines[0], Inline::Text { content, .. } if content == "a\u{fffd} "));
        assert!(matches!(&inlines[1], Inline::Emphasis { span, .. } if *span == Span::new(3, 6)));
    }

    #[test]
    fn test_link_def() {
        let (doc, diags) = parse(b"[link][ref]\n\n[ref]: https://example.com\n");
        assert!(diags.is_empty());
        assert_eq!(doc.link_defs.len(), 1);
        assert_eq!(doc.link_defs[0].url, "https://example.com");
    }

    #[test]
    fn test_strip_spans() {
        let (doc, _) = parse(b"# Hello\n\nA paragraph.\n");
        let stripped = doc.strip_spans();
        for block in &stripped.blocks {
            match block {
                Block::Heading { span, .. } | Block::Paragraph { span, .. } => {
                    assert_eq!(*span, Span::NONE);
                }
                _ => {}
            }
        }
    }

    #[test]
    fn test_loose_list() {
        // A blank line between items makes a loose list.
        let (doc, _) = parse(b"- item one\n\n- item two\n");
        if let Block::List { tight, .. } = &doc.blocks[0] {
            assert!(!tight, "list with blank-separated items should be loose");
        } else {
            panic!("expected list");
        }
    }

    #[test]
    fn test_tight_list() {
        let (doc, _) = parse(b"- item one\n- item two\n");
        if let Block::List { tight, .. } = &doc.blocks[0] {
            assert!(*tight, "list without blank lines should be tight");
        } else {
            panic!("expected list");
        }
    }

    #[test]
    #[cfg(feature = "strikethrough")]
    fn test_gfm_strikethrough() {
        let (doc, diags) = parse(b"~~deleted~~\n");
        assert!(diags.is_empty());
        if let Block::Paragraph { inlines, .. } = &doc.blocks[0] {
            assert!(
                inlines
                    .iter()
                    .any(|i| matches!(i, Inline::Strikethrough { .. }))
            );
        }
    }

    #[test]
    #[cfg(not(feature = "strikethrough"))]
    fn test_no_strikethrough_by_default() {
        // Without the `strikethrough` feature, `~~text~~` is plain CommonMark
        // (tildes are literal characters), matching the CommonMark spec.
        let (doc, diags) = parse(b"~~deleted~~\n");
        assert!(diags.is_empty());
        if let Block::Paragraph { inlines, .. } = &doc.blocks[0] {
            assert!(
                inlines
                    .iter()
                    .any(|i| matches!(i, Inline::Text { content, .. } if content.contains("~~")))
            );
        }
    }

    #[test]
    #[cfg(feature = "frontmatter")]
    fn test_yaml_frontmatter() {
        let (doc, diags) = parse(b"---\ntitle: X\n---\n\nbody\n");
        assert!(diags.is_empty());
        let fm = doc.frontmatter.as_ref().expect("expected frontmatter");
        assert_eq!(fm.kind, FrontMatterKind::Yaml);
        assert_eq!(fm.content.trim(), "title: X");
        // No bogus ThematicBreak/Heading in the body.
        assert_eq!(doc.blocks.len(), 1);
        assert!(matches!(&doc.blocks[0], Block::Paragraph { .. }));
    }

    #[test]
    #[cfg(feature = "frontmatter")]
    fn test_toml_frontmatter() {
        let (doc, diags) = parse(b"+++\ntitle = \"X\"\n+++\n\nbody\n");
        assert!(diags.is_empty());
        let fm = doc.frontmatter.as_ref().expect("expected frontmatter");
        assert_eq!(fm.kind, FrontMatterKind::Toml);
        assert_eq!(fm.content.trim(), "title = \"X\"");
        assert_eq!(doc.blocks.len(), 1);
    }

    #[test]
    #[cfg(feature = "tables")]
    fn test_table() {
        let (doc, diags) = parse(b"| a | b |\n|---|---|\n| 1 | 2 |\n");
        assert!(diags.is_empty());
        assert!(matches!(&doc.blocks[0], Block::Table { .. }));
        if let Block::Table {
            head,
            rows,
            alignments,
            ..
        } = &doc.blocks[0]
        {
            assert_eq!(alignments.len(), 2);
            assert_eq!(head.cells.len(), 2);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].cells.len(), 2);
        }
    }

    #[test]
    #[cfg(feature = "footnotes")]
    fn test_footnote() {
        let (doc, diags) = parse(b"Text.[^1]\n\n[^1]: A note.\n");
        assert!(diags.is_empty());
        if let Block::Paragraph { inlines, .. } = &doc.blocks[0] {
            assert!(
                inlines
                    .iter()
                    .any(|i| matches!(i, Inline::FootnoteReference { label, .. } if label == "1"))
            );
        } else {
            panic!("expected paragraph");
        }
        assert!(matches!(
            &doc.blocks[1],
            Block::FootnoteDefinition { label, .. } if label == "1"
        ));
        if let Block::FootnoteDefinition { blocks, .. } = &doc.blocks[1] {
            assert_eq!(blocks.len(), 1);
            assert!(matches!(&blocks[0], Block::Paragraph { .. }));
        }
    }

    #[test]
    #[cfg(feature = "definition-lists")]
    fn test_definition_list_tight() {
        let (doc, diags) = parse(b"apple\n:   red fruit\n\norange\n:   orange fruit\n");
        assert!(diags.is_empty());
        assert!(matches!(
            &doc.blocks[0],
            Block::DefinitionList { tight: true, .. }
        ));
        if let Block::DefinitionList { items, .. } = &doc.blocks[0] {
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].definitions.len(), 1);
            assert_eq!(items[0].definitions[0].len(), 1);
            assert!(matches!(
                &items[0].definitions[0][0],
                Block::Paragraph { .. }
            ));
        }
    }

    #[test]
    #[cfg(feature = "definition-lists")]
    fn test_definition_list_loose() {
        let (doc, diags) = parse(b"apple\n\n:   red fruit\n\norange\n\n:   orange fruit\n");
        assert!(diags.is_empty());
        assert!(matches!(
            &doc.blocks[0],
            Block::DefinitionList { tight: false, .. }
        ));
    }

    #[test]
    #[cfg(feature = "definition-lists")]
    fn test_definition_list_multi_def() {
        let (doc, diags) = parse(b"apple\n:   red fruit\n:   computer company\n");
        assert!(diags.is_empty());
        if let Block::DefinitionList { items, .. } = &doc.blocks[0] {
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].definitions.len(), 2);
        } else {
            panic!("expected definition list");
        }
    }

    #[test]
    #[cfg(feature = "math")]
    fn test_inline_math() {
        let (doc, diags) = parse(b"Euler's identity: $e^{i\\pi}+1=0$\n");
        assert!(diags.is_empty());
        if let Block::Paragraph { inlines, .. } = &doc.blocks[0] {
            assert!(inlines.iter().any(
                |i| matches!(i, Inline::InlineMath { source, .. } if source == "e^{i\\pi}+1=0")
            ));
        } else {
            panic!("expected paragraph");
        }
    }

    #[test]
    #[cfg(feature = "math")]
    fn test_display_math() {
        let (doc, diags) = parse(b"$$a^2+b^2=c^2$$\n");
        assert!(diags.is_empty());
        if let Block::Paragraph { inlines, .. } = &doc.blocks[0] {
            assert!(inlines.iter().any(
                |i| matches!(i, Inline::DisplayMath { source, .. } if source == "a^2+b^2=c^2")
            ));
        } else {
            panic!("expected paragraph");
        }
    }

    #[test]
    #[cfg(feature = "task-lists")]
    fn test_task_list() {
        let (doc, diags) = parse(b"- [ ] todo\n- [x] done\n");
        assert!(diags.is_empty());
        if let Block::List { items, .. } = &doc.blocks[0] {
            assert_eq!(items[0].checked, Some(false));
            assert_eq!(items[1].checked, Some(true));
        } else {
            panic!("expected list");
        }
    }

    fn list_kinds(input: &str) -> Vec<ListKind> {
        let (doc, _) = parse_str(input);
        doc.blocks
            .iter()
            .filter_map(|b| match b {
                Block::List { kind, .. } => Some(*kind),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn list_markers() {
        assert_eq!(
            list_kinds("* a\n+ b\n- c\n\n 3) d\n\n4. e\n"),
            [
                ListKind::Unordered { marker: '*' },
                ListKind::Unordered { marker: '+' },
                ListKind::Unordered { marker: '-' },
                ListKind::Ordered {
                    start: 3,
                    marker: OrderedMarker::Paren
                },
                ListKind::Ordered {
                    start: 4,
                    marker: OrderedMarker::Period
                },
            ]
        );
    }

    #[test]
    fn tightness_without_paragraphs() {
        let tight = |input: &str| match &parse_str(input).0.blocks[0] {
            Block::List { tight, .. } => *tight,
            other => panic!("expected list, got {other:?}"),
        };
        assert!(tight("- # a\n- # b\n"));
        assert!(!tight("- # a\n\n- # b\n"));
        assert!(!tight("- > a\n\n  > b\n"));
        assert!(tight("- # a\n  >\n  # b\n"));
    }

    #[test]
    fn heading_styles() {
        let style = |input: &str| match &parse_str(input).0.blocks[0] {
            Block::Heading { style, .. } => *style,
            other => panic!("expected heading, got {other:?}"),
        };
        assert_eq!(style("# a\n"), HeadingStyle::Atx);
        assert_eq!(style("#\n"), HeadingStyle::Atx);
        assert_eq!(style("a\nb\n===\n"), HeadingStyle::Setext);
        assert_eq!(style("#a\n===\n"), HeadingStyle::Setext);
    }

    #[test]
    fn link_kinds() {
        let (doc, _) = parse_str(
            "[a][L\\*] [L\\*][] [L\\*] <http://x> <a@b.c>\n\n[L\\*]: /u 't'\n[l\\*]: /ignored\n",
        );
        let Block::Paragraph { inlines, .. } = &doc.blocks[0] else {
            panic!("expected paragraph");
        };
        let kinds: Vec<_> = inlines
            .iter()
            .filter_map(|i| match i {
                Inline::Link { kind, .. } => Some(kind.clone()),
                _ => None,
            })
            .collect();
        let label = "L\\*".to_string();
        assert_eq!(
            kinds,
            [
                LinkKind::Full {
                    label: label.clone()
                },
                LinkKind::Collapsed {
                    label: label.clone()
                },
                LinkKind::Shortcut { label },
                LinkKind::Autolink,
                LinkKind::Autolink,
            ]
        );
        assert_eq!(doc.link_defs.len(), 2);
        assert_eq!(doc.link_defs[0].url, "/u");
    }

    #[test]
    fn setext_heading_starting_with_a_hash() {
        let (doc, _) = parse_str("[r]: /u\n    # x\n===\n");
        assert!(matches!(
            doc.blocks[0],
            Block::Heading {
                level: 1,
                style: HeadingStyle::Setext,
                ..
            }
        ));
    }

    #[test]
    fn image_description_keeps_markup() {
        let (doc, _) = parse_str("![a *b* `c`](x)\n");
        let Block::Paragraph { inlines, .. } = &doc.blocks[0] else {
            panic!("expected paragraph");
        };
        let [Inline::Image { inlines, .. }] = inlines.as_slice() else {
            panic!("expected one image, got {inlines:?}");
        };
        assert_eq!(plain_text(inlines), "a b c");
        assert!(matches!(inlines[1], Inline::Emphasis { .. }));
    }

    #[test]
    fn escaped_text_span_includes_backslash() {
        let (doc, _) = parse_str("- \\*a\n");
        let Block::List { items, .. } = &doc.blocks[0] else {
            panic!("expected list");
        };
        let Block::Paragraph { span, .. } = &items[0].blocks[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(*span, Span::new(2, 5));
    }

    #[test]
    #[cfg(feature = "task-lists")]
    fn loose_task_list() {
        let (doc, _) = parse_str("- [x] a\n\n- [ ] b\n");
        let Block::List { items, tight, .. } = &doc.blocks[0] else {
            panic!("expected list");
        };
        assert!(!tight);
        assert_eq!(items[0].checked, Some(true));
        assert_eq!(items[1].checked, Some(false));
    }

    #[test]
    #[cfg(feature = "frontmatter")]
    fn metadata_only_at_the_start() {
        let (doc, _) = parse_str("a\n\n---\nb: c\n---\n");
        assert!(doc.frontmatter.is_none());
        assert!(matches!(doc.blocks[1], Block::ThematicBreak { .. }));
        assert!(matches!(doc.blocks[2], Block::Heading { level: 2, .. }));
    }

    #[test]
    fn deep_nesting() {
        parse_str(&">".repeat(100_000));
        parse_str(&"*a _b ".repeat(20_000));
    }
}
