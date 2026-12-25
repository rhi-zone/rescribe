//! MultiMarkdown AST reader.
//!
//! `commonmark-fmt` parses what is CommonMark. [`Converter`] takes its tree apart
//! while building this crate's, and passes the inlines of each leaf through a
//! [`Recognizer`], which finds MultiMarkdown's constructs. No step recurses, so
//! nesting depth is no concern.

use std::borrow::Cow;
use std::vec::IntoIter;

use commonmark_fmt::{
    Block as CmBlock, CmDoc, DefinitionListItem, Inline as CmInline, ListItem, StrikethroughMarker,
    TableRow,
};
use rescribe_format_api::Parse as _;

use crate::ast::*;
use crate::mask::{self, Mask};
use crate::metadata;
use crate::recognize::{Class, Recognizer, Sink};

/// Parse from bytes. Bytes that are not UTF-8 become U+FFFD, with a diagnostic
/// for each run; spans still refer to `input`.
pub(crate) fn parse(input: &[u8]) -> (MmdDoc, Vec<Diagnostic>) {
    let found = metadata::extract(input);
    let mut diagnostics = Vec::new();
    let mut pos = 0;
    for chunk in input[..found.end].utf8_chunks() {
        pos += chunk.valid().len();
        if !chunk.invalid().is_empty() {
            let end = pos + chunk.invalid().len();
            diagnostics.push(warning(
                Span::new(pos, end),
                "multimarkdown::invalid-utf8",
                "invalid UTF-8 replaced with U+FFFD",
            ));
            pos = end;
        }
    }

    let body = &input[found.end..];
    let base = found.end;
    let masked = mask::mask(body);
    let (text, mask) = match &masked {
        Some(masked) => (masked.text.as_slice(), masked.mask),
        None => (body, Mask::default()),
    };
    if masked.as_ref().is_some_and(|m| m.incomplete) {
        diagnostics.push(warning(
            Span::new(base, input.len()),
            "multimarkdown::ambiguous-escapes",
            "too many rare characters are in use to tell all escaped characters from syntax",
        ));
    }
    let (mut cm, cm_diagnostics) = CmDoc::parse(text);
    diagnostics.extend(cm_diagnostics.into_iter().map(|mut d| {
        d.span = shift(d.span, base);
        d.message = mask.restore(d.message.into(), true).into_owned();
        d
    }));

    let mut converter = Converter {
        mask,
        source: text,
        base,
        recognizer: Recognizer::new(mask, Some(text)),
        tree: Tree {
            base,
            ..Tree::default()
        },
        diagnostics,
    };
    let blocks = converter.convert(std::mem::take(&mut cm.blocks));
    let mut diagnostics = converter.diagnostics;
    diagnostics.sort_by_key(|d| d.span.start);

    let restore = |text: &mut String, verbatim| {
        *text = mask
            .restore(std::mem::take(text).into(), verbatim)
            .into_owned();
    };
    let mut link_defs = std::mem::take(&mut cm.link_defs);
    for def in &mut link_defs {
        restore(&mut def.label, true);
        restore(&mut def.url, false);
        if let Some(title) = &mut def.title {
            restore(title, false);
        }
        def.span = shift(def.span, base);
    }
    let front_matter = cm.frontmatter.take().map(|mut front_matter| {
        restore(&mut front_matter.content, true);
        front_matter
    });
    let doc = MmdDoc {
        metadata: found.entries,
        metadata_style: found.style,
        front_matter,
        blocks,
        link_defs,
    };
    (doc, diagnostics)
}

/// Parse from a `&str`.
pub fn parse_str(input: &str) -> (MmdDoc, Vec<Diagnostic>) {
    parse(input.as_bytes())
}

fn warning(span: Span, code: &'static str, message: &str) -> Diagnostic {
    Diagnostic {
        span,
        severity: Severity::Warning,
        message: message.to_string(),
        code,
    }
}

fn shift(span: Span, by: usize) -> Span {
    Span::new(span.start + by, span.end + by)
}

// ── Blocks ───────────────────────────────────────────────────────────────────

struct Converter<'a> {
    mask: Mask,
    /// What the spans of CommonMark's nodes refer to.
    source: &'a [u8],
    /// What to add to those spans.
    base: usize,
    recognizer: Recognizer<'a, Node>,
    tree: Tree,
    diagnostics: Vec<Diagnostic>,
}

/// A sequence of blocks being converted, and what it is the content of.
struct Frame {
    rest: IntoIter<CmBlock>,
    done: Vec<MmdBlock>,
    parent: Parent,
}

enum Parent {
    Document,
    Blockquote(Span),
    Footnote { label: String, span: Span },
    Item(OpenList, Option<bool>, Span),
    Definition(OpenDefinitions),
}

struct OpenList {
    kind: ListKind,
    tight: bool,
    span: Span,
    rest: IntoIter<ListItem>,
    done: Vec<MmdListItem>,
}

struct OpenDefinitions {
    tight: bool,
    span: Span,
    rest: IntoIter<DefinitionListItem>,
    /// The definitions of the last term that are left.
    definitions: IntoIter<Vec<CmBlock>>,
    done: Vec<MmdDefinitionListItem>,
}

/// Either content to go on with, or the block that is complete.
type Step = Result<Frame, MmdBlock>;

impl Converter<'_> {
    fn convert(&mut self, blocks: Vec<CmBlock>) -> Vec<MmdBlock> {
        let frame = |blocks: Vec<CmBlock>, parent| Frame {
            rest: blocks.into_iter(),
            done: Vec::new(),
            parent,
        };
        let mut frames = Vec::new();
        let mut top = frame(blocks, Parent::Document);
        loop {
            let step = match top.rest.next() {
                Some(CmBlock::Blockquote { blocks, span }) => {
                    let parent = Parent::Blockquote(self.span(span));
                    Ok(frame(blocks, parent))
                }
                Some(CmBlock::FootnoteDefinition {
                    label,
                    blocks,
                    span,
                }) => {
                    let label = self.restore(label, true);
                    let span = self.span(span);
                    Ok(frame(blocks, Parent::Footnote { label, span }))
                }
                Some(CmBlock::List {
                    kind,
                    items,
                    tight,
                    span,
                }) => self.next_item(OpenList {
                    kind,
                    tight,
                    span: self.span(span),
                    rest: items.into_iter(),
                    done: Vec::new(),
                }),
                Some(CmBlock::DefinitionList { items, tight, span }) => {
                    self.next_definition(OpenDefinitions {
                        tight,
                        span: self.span(span),
                        rest: items.into_iter(),
                        definitions: Vec::new().into_iter(),
                        done: Vec::new(),
                    })
                }
                Some(leaf) => {
                    self.leaf(leaf, &mut top.done);
                    continue;
                }
                None => {
                    let blocks = top.done;
                    let step = match top.parent {
                        Parent::Document => return blocks,
                        Parent::Blockquote(span) => Err(MmdBlock::Blockquote { blocks, span }),
                        Parent::Footnote { label, span } => Err(MmdBlock::FootnoteDefinition {
                            label,
                            blocks,
                            span,
                        }),
                        Parent::Item(mut list, checked, span) => {
                            list.done.push(MmdListItem {
                                blocks,
                                span,
                                checked,
                            });
                            self.next_item(list)
                        }
                        Parent::Definition(mut list) => {
                            if let Some(item) = list.done.last_mut() {
                                item.definitions.push(blocks);
                            }
                            self.next_definition(list)
                        }
                    };
                    let Some(outer) = frames.pop() else {
                        return Vec::new();
                    };
                    top = outer;
                    step
                }
            };
            match step {
                Ok(inner) => frames.push(std::mem::replace(&mut top, inner)),
                Err(block) => top.done.push(block),
            }
        }
    }

    fn next_item(&mut self, mut list: OpenList) -> Step {
        match list.rest.next() {
            Some(item) => {
                let span = self.span(item.span);
                Ok(Frame {
                    rest: item.blocks.into_iter(),
                    done: Vec::new(),
                    parent: Parent::Item(list, item.checked, span),
                })
            }
            None => Err(MmdBlock::List {
                kind: list.kind,
                items: list.done,
                tight: list.tight,
                span: list.span,
            }),
        }
    }

    fn next_definition(&mut self, mut list: OpenDefinitions) -> Step {
        loop {
            if let Some(blocks) = list.definitions.next() {
                return Ok(Frame {
                    rest: blocks.into_iter(),
                    done: Vec::new(),
                    parent: Parent::Definition(list),
                });
            }
            let Some(item) = list.rest.next() else {
                return Err(MmdBlock::DefinitionList {
                    items: list.done,
                    tight: list.tight,
                    span: list.span,
                });
            };
            list.definitions = item.definitions.into_iter();
            list.done.push(MmdDefinitionListItem {
                term: self.inlines(item.term),
                definitions: Vec::new(),
                span: self.span(item.span),
            });
        }
    }

    /// Convert a block without blocks in it. One paragraph can become several.
    fn leaf(&mut self, block: CmBlock, out: &mut Vec<MmdBlock>) {
        out.push(match block {
            CmBlock::Paragraph { inlines, span } => {
                self.tokens(inlines);
                self.recognizer.paragraph(span, &mut self.tree);
                return out.append(&mut self.tree.blocks);
            }
            CmBlock::Heading {
                level,
                style,
                inlines,
                span,
            } => {
                self.tokens(inlines);
                self.recognizer.heading(level, style, span, &mut self.tree);
                return out.append(&mut self.tree.blocks);
            }
            CmBlock::CodeBlock {
                language,
                content,
                style,
                span,
            } => {
                let span = self.span(span);
                if style == CodeBlockStyle::Indented
                    && let Some(MmdBlock::NoteDefinition { .. }) = out.last()
                {
                    self.diagnostics.push(warning(
                        span,
                        "multimarkdown::definition-continuation",
                        "definitions of several paragraphs are not supported; read as code",
                    ));
                }
                MmdBlock::CodeBlock {
                    language: language.map(|l| self.restore(l, false)),
                    content: self.restore(content, true),
                    style,
                    span,
                }
            }
            CmBlock::HtmlBlock { content, span } => MmdBlock::HtmlBlock {
                content: self.restore(content, true),
                span: self.span(span),
            },
            CmBlock::ThematicBreak { marker, span } => MmdBlock::ThematicBreak {
                marker,
                span: self.span(span),
            },
            CmBlock::Table {
                alignments,
                head,
                rows,
                span,
            } => {
                if let Some(last) = rows.last() {
                    self.check_caption(last);
                }
                MmdBlock::Table {
                    alignments,
                    head: self.row(head),
                    rows: rows.into_iter().map(|row| self.row(row)).collect(),
                    span: self.span(span),
                }
            }
            // `convert` handles these.
            CmBlock::Blockquote { .. }
            | CmBlock::List { .. }
            | CmBlock::FootnoteDefinition { .. }
            | CmBlock::DefinitionList { .. } => return,
        });
    }

    /// A `[caption]` line right after a table is a row to CommonMark.
    fn check_caption(&mut self, row: &TableRow) {
        let line = self.row_source(row);
        if line.starts_with(b"[") && line.ends_with(b"]") && !line.contains(&b'|') {
            self.diagnostics.push(warning(
                self.span(row.span),
                "multimarkdown::table-caption",
                "table captions are not supported; read as a row",
            ));
        }
    }

    fn row_source(&self, row: &TableRow) -> &[u8] {
        self.source
            .get(row.span.start..row.span.end)
            .unwrap_or_default()
            .trim_ascii()
    }

    fn row(&mut self, row: TableRow) -> MmdTableRow {
        let span = self.span(row.span);
        let line = self.row_source(&row);
        let spanning =
            (1..line.len()).any(|i| line[i - 1..=i] == *b"||" && (i < 2 || line[i - 2] != b'\\'));
        if spanning {
            self.diagnostics.push(warning(
                span,
                "multimarkdown::spanning-cell",
                "cells that span columns are not supported; read as separate cells",
            ));
        }
        MmdTableRow {
            cells: row
                .cells
                .into_iter()
                .map(|cell| MmdTableCell {
                    inlines: self.inlines(cell.inlines),
                    span: self.span(cell.span),
                })
                .collect(),
            span,
        }
    }

    // ── Inlines ──────────────────────────────────────────────────────────────

    fn inlines(&mut self, inlines: Vec<CmInline>) -> Vec<MmdInline> {
        self.tokens(inlines);
        self.recognizer.inlines(&mut self.tree);
        std::mem::take(&mut self.tree.inlines)
    }

    /// Give the inlines of a leaf to the recognizer.
    fn tokens(&mut self, inlines: Vec<CmInline>) {
        let mut stack = vec![(inlines.into_iter(), Class::End)];
        while let Some((iter, end)) = stack.last_mut() {
            let Some(inline) = iter.next() else {
                let end = *end;
                stack.pop();
                if !stack.is_empty() {
                    self.recognizer.node(Node::End, end, Span::NONE);
                }
                continue;
            };
            if let Some((children, end)) = self.token(inline) {
                stack.push((children.into_iter(), end));
            }
        }
    }

    /// Give an inline, or its start, to the recognizer. Returns what it contains
    /// and the class of its end.
    fn token(&mut self, inline: CmInline) -> Option<(Vec<CmInline>, Class)> {
        let (container, class, span, children, end) = match inline {
            CmInline::Emphasis {
                marker,
                inlines,
                span,
            } => (
                Container::Emphasis(marker),
                Class::Start,
                span,
                inlines,
                Class::End,
            ),
            CmInline::Strong {
                marker,
                inlines,
                span,
            } => (
                Container::Strong(marker),
                Class::Start,
                span,
                inlines,
                Class::End,
            ),
            CmInline::Strikethrough {
                marker,
                inlines,
                span,
            } => (
                match marker {
                    StrikethroughMarker::Single => Container::Subscript(ScriptStyle::Delimited),
                    StrikethroughMarker::Double => Container::Strikethrough,
                },
                Class::Start,
                span,
                inlines,
                Class::End,
            ),
            CmInline::Link {
                inlines,
                url,
                title,
                kind,
                span,
            } => {
                let autolink = kind == LinkKind::Autolink;
                let target = self.target(url, title, kind);
                (
                    Container::Link(target),
                    Class::StartLink { autolink },
                    span,
                    inlines,
                    Class::EndLink,
                )
            }
            CmInline::Image {
                inlines,
                url,
                title,
                kind,
                span,
            } => {
                let target = self.target(url, title, kind);
                (
                    Container::Image(target),
                    Class::StartImage,
                    span,
                    inlines,
                    Class::EndImage,
                )
            }
            CmInline::Text { content, span } => {
                self.recognizer.text(content.into(), span);
                return None;
            }
            inline => {
                let (node, class, span) = self.childless(inline);
                self.recognizer.node(Node::Inline(node), class, span);
                return None;
            }
        };
        self.recognizer.node(Node::Start(container), class, span);
        Some((children, end))
    }

    /// Convert an inline other than text that has no inlines in it. The result
    /// has the shifted span; the one returned with it is as it was.
    fn childless(&self, inline: CmInline) -> (MmdInline, Class, Span) {
        let mut class = Class::Other;
        let (node, raw) = match inline {
            CmInline::SoftBreak { span } => {
                class = Class::Break;
                let node = MmdInline::SoftBreak {
                    span: self.span(span),
                };
                (node, span)
            }
            CmInline::HardBreak { style, span } => {
                class = Class::Break;
                let node = MmdInline::HardBreak {
                    style,
                    span: self.span(span),
                };
                (node, span)
            }
            CmInline::Code { content, span } => (
                MmdInline::Code {
                    content: self.restore(content, true),
                    span: self.span(span),
                },
                span,
            ),
            CmInline::HtmlInline { content, span } => (
                MmdInline::HtmlInline {
                    content: self.restore(content, true),
                    span: self.span(span),
                },
                span,
            ),
            CmInline::FootnoteReference { label, span } => {
                class = Class::FootnoteReference;
                let node = MmdInline::FootnoteReference {
                    label: self.restore(label, true),
                    span: self.span(span),
                };
                (node, span)
            }
            CmInline::InlineMath { source, span } => (
                MmdInline::InlineMath {
                    source: self.restore(source, true),
                    style: MathStyle::Dollars,
                    span: self.span(span),
                },
                span,
            ),
            CmInline::DisplayMath { source, span } => {
                let (display, content, style) = match self.mask.math(&source) {
                    Some((display, content)) => {
                        (display, content.to_string(), MathStyle::Backslashes)
                    }
                    None => (true, source, MathStyle::Dollars),
                };
                let source = self.restore(content, true);
                let shifted = self.span(span);
                let node = if display {
                    MmdInline::DisplayMath {
                        source,
                        style,
                        span: shifted,
                    }
                } else {
                    MmdInline::InlineMath {
                        source,
                        style,
                        span: shifted,
                    }
                };
                (node, span)
            }
            // `token` handles these.
            CmInline::Text { content, span } => (
                MmdInline::Text {
                    content: self.restore(content, false),
                    span: self.span(span),
                },
                span,
            ),
            CmInline::Emphasis { span, .. }
            | CmInline::Strong { span, .. }
            | CmInline::Strikethrough { span, .. }
            | CmInline::Link { span, .. }
            | CmInline::Image { span, .. } => (MmdInline::SoftBreak { span }, span),
        };
        (node, class, raw)
    }

    fn target(&self, url: String, title: Option<String>, kind: LinkKind) -> Target {
        Target {
            url: self.restore(url, kind == LinkKind::Autolink),
            title: title.map(|t| self.restore(t, false)),
            kind: kind.map(|l| self.restore(l, true)),
        }
    }

    fn restore(&self, text: String, verbatim: bool) -> String {
        self.mask.restore(text.into(), verbatim).into_owned()
    }

    fn span(&self, span: Span) -> Span {
        shift(span, self.base)
    }
}

/// What passes through the recognizer.
enum Node {
    Inline(MmdInline),
    Start(Container),
    End,
}

/// An inline that has inlines in it, without them.
enum Container {
    Emphasis(EmphasisMarker),
    Strong(EmphasisMarker),
    Strikethrough,
    Superscript(ScriptStyle),
    Subscript(ScriptStyle),
    Link(Target),
    Image(Target),
    Citation { label: String },
    Note(NoteKind),
    CrossReference { collapsed: bool },
}

struct Target {
    url: String,
    title: Option<String>,
    kind: LinkKind,
}

impl Container {
    fn with(self, inlines: Vec<MmdInline>, span: Span) -> MmdInline {
        match self {
            Container::Emphasis(marker) => MmdInline::Emphasis {
                marker,
                inlines,
                span,
            },
            Container::Strong(marker) => MmdInline::Strong {
                marker,
                inlines,
                span,
            },
            Container::Strikethrough => MmdInline::Strikethrough { inlines, span },
            Container::Superscript(style) => MmdInline::Superscript {
                style,
                inlines,
                span,
            },
            Container::Subscript(style) => MmdInline::Subscript {
                style,
                inlines,
                span,
            },
            Container::Link(Target { url, title, kind }) => MmdInline::Link {
                inlines,
                url,
                title,
                kind,
                span,
            },
            Container::Image(Target { url, title, kind }) => MmdInline::Image {
                inlines,
                url,
                title,
                kind,
                span,
            },
            Container::Citation { label } => MmdInline::Citation {
                locator: inlines,
                label,
                span,
            },
            Container::Note(kind) => MmdInline::Note {
                kind,
                inlines,
                span,
            },
            Container::CrossReference { collapsed } => MmdInline::CrossReference {
                inlines,
                collapsed,
                span,
            },
        }
    }
}

/// Makes nodes of what the recognizer finds in a leaf.
#[derive(Default)]
struct Tree {
    /// What to add to spans.
    base: usize,
    /// The paragraphs, definitions or heading that are complete.
    blocks: Vec<MmdBlock>,
    /// The start of the open one of these, and its span.
    leaf: Option<(Leaf, Span)>,
    /// Inlines of the innermost open construct.
    inlines: Vec<MmdInline>,
    /// Open constructs, and the inlines before each.
    stack: Vec<(Container, Span, Vec<MmdInline>)>,
}

enum Leaf {
    Paragraph,
    Heading {
        level: u8,
        style: HeadingStyle,
        anchor: Option<String>,
    },
    NoteDefinition {
        kind: NoteKind,
        label: String,
    },
}

impl Tree {
    fn open(&mut self, container: Container, span: Span) {
        let before = std::mem::take(&mut self.inlines);
        self.stack.push((container, shift(span, self.base), before));
    }

    fn close(&mut self) {
        if let Some((container, span, before)) = self.stack.pop() {
            let inlines = std::mem::replace(&mut self.inlines, before);
            self.inlines.push(container.with(inlines, span));
        }
    }

    fn open_leaf(&mut self, leaf: Leaf, span: Span) {
        self.leaf = Some((leaf, shift(span, self.base)));
    }

    fn close_leaf(&mut self) {
        let inlines = std::mem::take(&mut self.inlines);
        let Some((leaf, span)) = self.leaf.take() else {
            return;
        };
        self.blocks.push(match leaf {
            Leaf::Paragraph => MmdBlock::Paragraph { inlines, span },
            Leaf::Heading {
                level,
                style,
                anchor,
            } => MmdBlock::Heading {
                level,
                style,
                inlines,
                anchor,
                span,
            },
            Leaf::NoteDefinition { kind, label } => MmdBlock::NoteDefinition {
                kind,
                label,
                content: inlines,
                span,
            },
        });
    }
}

impl<'a> Sink<'a> for Tree {
    type Node = Node;

    fn node(&mut self, node: Node, span: Span) {
        match node {
            Node::Inline(inline) => self.inlines.push(inline),
            Node::Start(container) => self.open(container, span),
            Node::End => self.close(),
        }
    }

    fn text(&mut self, text: Cow<'a, str>, span: Span) {
        self.inlines.push(MmdInline::Text {
            content: text.into_owned(),
            span: shift(span, self.base),
        });
    }

    fn start_paragraph(&mut self, span: Span) {
        self.open_leaf(Leaf::Paragraph, span);
    }

    fn end_paragraph(&mut self) {
        self.close_leaf();
    }

    fn start_heading(
        &mut self,
        level: u8,
        style: HeadingStyle,
        anchor: Option<String>,
        span: Span,
    ) {
        let leaf = Leaf::Heading {
            level,
            style,
            anchor,
        };
        self.open_leaf(leaf, span);
    }

    fn end_heading(&mut self, _: u8) {
        self.close_leaf();
    }

    fn start_note_definition(&mut self, kind: NoteKind, label: String, span: Span) {
        self.open_leaf(Leaf::NoteDefinition { kind, label }, span);
    }

    fn end_note_definition(&mut self) {
        self.close_leaf();
    }

    fn start_citation(&mut self, label: String, span: Span) {
        self.open(Container::Citation { label }, span);
    }

    fn end_citation(&mut self) {
        self.close();
    }

    fn start_note(&mut self, kind: NoteKind, span: Span) {
        self.open(Container::Note(kind), span);
    }

    fn end_note(&mut self) {
        self.close();
    }

    fn start_cross_reference(&mut self, collapsed: bool, span: Span) {
        self.open(Container::CrossReference { collapsed }, span);
    }

    fn end_cross_reference(&mut self) {
        self.close();
    }

    fn start_superscript(&mut self, style: ScriptStyle, span: Span) {
        self.open(Container::Superscript(style), span);
    }

    fn end_superscript(&mut self) {
        self.close();
    }

    fn start_subscript(&mut self, style: ScriptStyle, span: Span) {
        self.open(Container::Subscript(style), span);
    }

    fn end_subscript(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(inlines: &[MmdInline]) -> String {
        plain_text(inlines)
    }

    #[test]
    fn spans() {
        let input = "Title: x\n\n\\*a [p. 1][#b] c^2^ [d]\ne\n[#f]: g\n";
        let (doc, diagnostics) = parse_str(input);
        assert!(diagnostics.is_empty());
        let source = |span: Span| &input[span.start..span.end];
        assert_eq!(source(doc.metadata[0].span), "Title: x");
        let [
            MmdBlock::Paragraph { inlines, span },
            MmdBlock::NoteDefinition {
                label,
                content,
                span: def_span,
                ..
            },
        ] = doc.blocks.as_slice()
        else {
            panic!("{doc:?}");
        };
        assert_eq!(source(*span), "\\*a [p. 1][#b] c^2^ [d]\ne");
        assert_eq!(source(*def_span).trim_end(), "[#f]: g");
        assert_eq!((label.as_str(), text(content).as_str()), ("f", "g"));
        let spans: Vec<_> = inlines
            .iter()
            .filter_map(|i| match i {
                MmdInline::Citation { span, .. }
                | MmdInline::Superscript { span, .. }
                | MmdInline::CrossReference { span, .. } => Some(source(*span)),
                _ => None,
            })
            .collect();
        assert_eq!(spans, ["[p. 1][#b]", "^2^", "[d]"]);
    }

    #[test]
    fn one_word_definitions_are_not_link_definitions() {
        let (doc, _) = parse_str("[p][#a]\n\n[#a]: Smith\n\n[b]: /c\n");
        assert!(matches!(
            doc.blocks.as_slice(),
            [MmdBlock::Paragraph { .. }, MmdBlock::NoteDefinition { .. }]
        ));
        assert_eq!(doc.link_defs.len(), 1);
    }

    #[test]
    fn front_matter_is_kept() {
        let (doc, _) = parse_str("---\n- a:\n- b\n---\n\nc\n");
        assert!(doc.metadata.is_empty());
        assert_eq!(doc.front_matter.as_ref().unwrap().content, "- a:\n- b\n");
        let (doc, _) = parse_str("Title: x\n\n---\na\n---\n");
        assert!(doc.front_matter.is_none());
        assert_eq!(doc.blocks.len(), 2);
    }

    #[test]
    fn invalid_utf8() {
        let (doc, diagnostics) = parse(b"T: \xff\n\na \xff [b]\n");
        assert_eq!(doc.metadata[0].value, "\u{fffd}");
        let spans: Vec<_> = diagnostics.iter().map(|d| d.span).collect();
        assert_eq!(spans, [Span::new(3, 4), Span::new(8, 9)]);
    }

    #[test]
    fn unsupported_constructs_are_reported() {
        let codes = |input: &str| {
            let (_, diagnostics) = parse_str(input);
            diagnostics.iter().map(|d| d.code).collect::<Vec<_>>()
        };
        let table = "| a | b |\n|---|---|\n";
        assert_eq!(
            codes(&format!("{table}| c ||\n")),
            ["multimarkdown::spanning-cell"]
        );
        assert_eq!(
            codes(&format!("{table}| c | d |\n[Caption]\n")),
            ["multimarkdown::table-caption"]
        );
        assert_eq!(
            codes("[#a]: b\n\n    c\n"),
            ["multimarkdown::definition-continuation"]
        );
        assert!(codes(&format!("{table}| c | |\n| \\|| [d] |\n")).is_empty());
    }

    #[test]
    fn diagnostics_quote_the_source() {
        let (_, diagnostics) = parse_str("[a\\]b]: /1\n\n[a\\]b]: /2\n");
        assert_eq!(diagnostics.len(), 1);
        assert!(diagnostics[0].message.contains("[a\\]b]"));
    }

    #[test]
    fn spans_of_masked_brackets() {
        let input = "[#a]: b [\\#c] \\\\(d\\\\)\n";
        let (doc, _) = parse_str(input);
        let [MmdBlock::NoteDefinition { content, .. }] = doc.blocks.as_slice() else {
            panic!("{doc:?}");
        };
        let spans: Vec<_> = content
            .iter()
            .map(|i| match i {
                MmdInline::Text { span, .. }
                | MmdInline::CrossReference { span, .. }
                | MmdInline::InlineMath { span, .. } => &input[span.start..span.end],
                _ => panic!("{i:?}"),
            })
            .collect();
        assert_eq!(spans, ["b ", "[\\#c]", " ", "\\\\(d\\\\)"]);
    }

    #[test]
    fn deep_nesting() {
        for input in [">", "[", "[a ", "*a ", "[a](", "^[", "- "] {
            let (doc, _) = parse_str(&input.repeat(10_000));
            assert_eq!(doc.blocks.len(), 1, "{input:?}");
        }
    }
}
