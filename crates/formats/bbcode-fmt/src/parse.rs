//! Full-tree parsing.

use std::borrow::Cow;

use crate::ast::*;
#[cfg(feature = "reader-ast")]
use crate::machine::{Machine, Step};
use crate::machine::{Node, Sink};
#[cfg(feature = "reader-ast")]
use crate::syntax::Window;
use crate::syntax::{BlockKind, FormatKind, Problem, UriKind, VerbatimKind};

#[cfg(feature = "reader-ast")]
pub(crate) fn parse(input: &[u8]) -> (BbcodeDoc, Vec<Diagnostic>) {
    let win = Window::whole(input);
    let mut machine = Machine::new();
    let mut tree = TreeBuilder::default();
    while machine.step(&win, &mut tree) == Step::Progress {}
    tree.finish(input.len())
}

/// Parse a BBCode string into a [`BbcodeDoc`]. Always succeeds.
#[cfg(feature = "reader-ast")]
pub fn parse_str(input: &str) -> (BbcodeDoc, Vec<Diagnostic>) {
    parse(input.as_bytes())
}

/// Children of an open node. Only the list matching the node's kind is used.
#[derive(Default)]
struct Children {
    blocks: Vec<Block>,
    inlines: Vec<Inline>,
    items: Vec<ListItem>,
    rows: Vec<TableRow>,
    cells: Vec<TableCell>,
}

struct OpenNode {
    detail: u8,
    tag: Tag,
    start: usize,
    /// What the parent has so far.
    siblings: Children,
}

/// Builds the AST from the bottom up as nodes close.
#[derive(Default)]
pub(crate) struct TreeBuilder {
    /// Children of the document or of the innermost open node.
    current: Children,
    stack: Vec<OpenNode>,
    diagnostics: Vec<Diagnostic>,
}

impl TreeBuilder {
    pub fn finish(self, input_len: usize) -> (BbcodeDoc, Vec<Diagnostic>) {
        let doc = BbcodeDoc {
            blocks: self.current.blocks,
            span: Span::new(0, input_len),
        };
        (doc, self.diagnostics)
    }

    fn close_block(
        &mut self,
        kind: BlockKind,
        detail: u8,
        tag: Tag,
        children: Children,
        span: Span,
    ) {
        let inlines = children.inlines;
        let child_blocks = children.blocks;
        let block = match kind {
            BlockKind::Quote => Block::Blockquote {
                tag,
                children: child_blocks,
                span,
            },
            BlockKind::List => Block::List {
                tag,
                items: children.items,
                span,
            },
            BlockKind::Table => Block::Table {
                tag,
                rows: children.rows,
                span,
            },
            BlockKind::Heading => Block::Heading {
                level: detail,
                tag,
                children: inlines,
                span,
            },
            BlockKind::Align(kind) => Block::Alignment {
                kind,
                tag,
                children: child_blocks,
                span,
            },
            BlockKind::Spoiler => Block::Spoiler {
                tag,
                children: child_blocks,
                span,
            },
            BlockKind::Indent => Block::Indent {
                tag,
                children: child_blocks,
                span,
            },
            BlockKind::Item => {
                self.current.items.push(ListItem {
                    tag,
                    children: child_blocks,
                    span,
                });
                return;
            }
            BlockKind::Row => {
                self.current.rows.push(TableRow {
                    tag,
                    cells: children.cells,
                    span,
                });
                return;
            }
            BlockKind::Cell => {
                self.current.cells.push(TableCell {
                    is_header: detail == 1,
                    tag,
                    children: child_blocks,
                    span,
                });
                return;
            }
        };
        self.current.blocks.push(block);
    }
}

impl<'s> Sink<'s> for TreeBuilder {
    fn open(&mut self, _: Node, detail: u8, tag: Tag, start: usize) {
        let siblings = std::mem::take(&mut self.current);
        self.stack.push(OpenNode {
            detail,
            tag,
            start,
            siblings,
        });
    }

    fn close(&mut self, node: Node, end: usize) {
        let Some(OpenNode {
            detail,
            tag,
            start,
            siblings,
        }) = self.stack.pop()
        else {
            return;
        };
        let children = std::mem::replace(&mut self.current, siblings);
        let span = Span::new(start, end);
        match node {
            Node::Paragraph => self.current.blocks.push(Block::Paragraph {
                inlines: children.inlines,
                span,
            }),
            Node::Block(kind) => self.close_block(kind, detail, tag, children, span),
            Node::Format(kind) => {
                let inline = format_node(kind, tag, children.inlines, span);
                self.current.inlines.push(inline);
            }
        }
    }

    fn text(&mut self, text: Cow<'s, str>, span: Span) {
        let text = Inline::Text(text.into_owned(), span);
        self.current.inlines.push(text);
    }

    fn line_break(&mut self, span: Span) {
        self.current.inlines.push(Inline::LineBreak(span));
    }

    fn blank_lines(&mut self, count: usize, span: Span) {
        let blank = Block::BlankLines { count, span };
        self.current.blocks.push(blank);
    }

    fn rule(&mut self, tag: Tag, has_end_tag: bool, span: Span) {
        self.current.blocks.push(Block::HorizontalRule {
            tag,
            has_end_tag,
            span,
        });
    }

    fn verbatim(&mut self, kind: VerbatimKind, tag: Tag, content: Cow<'s, str>, span: Span) {
        let content = content.into_owned();
        match kind {
            VerbatimKind::Code => {
                let block = Block::CodeBlock { tag, content, span };
                self.current.blocks.push(block);
            }
            VerbatimKind::Pre => {
                let block = Block::Preformatted { tag, content, span };
                self.current.blocks.push(block);
            }
            VerbatimKind::InlineCode => {
                let inline = Inline::Code { tag, content, span };
                self.current.inlines.push(inline);
            }
            VerbatimKind::Noparse => {
                let inline = Inline::Noparse { tag, content, span };
                self.current.inlines.push(inline);
            }
        }
    }

    fn uri(&mut self, kind: UriKind, tag: Tag, content: Option<Cow<'s, str>>, span: Span) {
        let content = content.map(Cow::into_owned);
        self.current.inlines.push(match kind {
            UriKind::Url => Inline::BareLink {
                tag,
                url: content.unwrap_or_default(),
                span,
            },
            UriKind::Email => Inline::BareEmail {
                tag,
                addr: content.unwrap_or_default(),
                span,
            },
            UriKind::Image => Inline::Image {
                tag,
                url: content,
                span,
            },
            UriKind::Media(name) => Inline::Media {
                name: Cow::Borrowed(name),
                tag,
                content: content.unwrap_or_default(),
                span,
            },
        });
    }

    fn problem(&mut self, problem: &'static Problem, span: Span) {
        let severity = if problem.is_info {
            Severity::Info
        } else {
            Severity::Warning
        };
        self.diagnostics.push(
            Diagnostic::new(severity, problem.message)
                .with_span(span)
                .with_code(problem.code),
        );
    }
}

pub(crate) fn format_node(kind: FormatKind, tag: Tag, children: Vec<Inline>, span: Span) -> Inline {
    match kind {
        FormatKind::Bold => Inline::Bold {
            tag,
            children,
            span,
        },
        FormatKind::Italic => Inline::Italic {
            tag,
            children,
            span,
        },
        FormatKind::Underline => Inline::Underline {
            tag,
            children,
            span,
        },
        FormatKind::Strikethrough => Inline::Strikethrough {
            tag,
            children,
            span,
        },
        FormatKind::Subscript => Inline::Subscript {
            tag,
            children,
            span,
        },
        FormatKind::Superscript => Inline::Superscript {
            tag,
            children,
            span,
        },
        FormatKind::Link => Inline::Link {
            tag,
            children,
            span,
        },
        FormatKind::Email => Inline::Email {
            tag,
            children,
            span,
        },
        FormatKind::Color => Inline::Color {
            tag,
            children,
            span,
        },
        FormatKind::Size => Inline::Size {
            tag,
            children,
            span,
        },
        FormatKind::Font => Inline::Font {
            tag,
            children,
            span,
        },
        FormatKind::Other(name) => Inline::Span {
            name: Cow::Borrowed(name),
            tag,
            children,
            span,
        },
    }
}
