//! Builds the AST.

use std::borrow::Cow;

use crate::ast::*;
use crate::sink::Sink;

/// Builds the AST as constructs are reported.
#[derive(Default)]
pub(crate) struct Builder {
    /// Unfinished nodes, outermost first. Each becomes part of the one before when it ends.
    open: Vec<Node>,
    blocks: Vec<Block>,
    #[cfg(feature = "reader-ast")]
    pub(crate) diagnostics: Vec<Diagnostic>,
}

/// A node, or a part of one that is not a node by itself.
enum Node {
    Block(Block),
    Inline(Inline),
    /// The argument of a block command.
    Argument(Vec<Inline>),
    ListItem(ListItem),
    DefinitionItem(DefinitionItem),
    DefinitionTerm(DefinitionTerm),
    Row(TableRow),
    Cell(TableCell),
}

impl Node {
    /// Where text in the node goes; `None` if the node holds blocks.
    fn inlines(&mut self) -> Option<&mut Vec<Inline>> {
        match self {
            Node::Block(
                Block::Heading { inlines, .. }
                | Block::Paragraph { inlines, .. }
                | Block::Preformatted { inlines, .. }
                | Block::TextLine { inlines, .. }
                | Block::MenuEntry {
                    description: inlines,
                    ..
                },
            )
            | Node::Argument(inlines)
            | Node::DefinitionTerm(DefinitionTerm { inlines, .. })
            | Node::Inline(
                Inline::Styled {
                    children: inlines, ..
                }
                | Inline::Accent {
                    children: inlines, ..
                }
                | Inline::Group {
                    children: inlines, ..
                }
                | Inline::TextLine {
                    children: inlines, ..
                }
                | Inline::Unknown {
                    children: Some(inlines),
                    ..
                },
            ) => Some(inlines),
            Node::Inline(Inline::Command { args, .. }) => args.last_mut(),
            _ => None,
        }
    }

    fn blocks(&mut self) -> Option<&mut Vec<Block>> {
        match self {
            Node::Block(
                Block::Environment {
                    children: blocks, ..
                }
                | Block::List { lead: blocks, .. }
                | Block::DefinitionList { lead: blocks, .. }
                | Block::Table { lead: blocks, .. },
            )
            | Node::Inline(Inline::Note {
                children: blocks, ..
            })
            | Node::ListItem(ListItem {
                children: blocks, ..
            })
            | Node::DefinitionItem(DefinitionItem {
                children: blocks, ..
            })
            | Node::Cell(TableCell {
                children: blocks, ..
            }) => Some(blocks),
            _ => None,
        }
    }

    fn span(&mut self) -> Option<&mut Span> {
        match self {
            Node::Block(
                Block::Heading { span, .. }
                | Block::Paragraph { span, .. }
                | Block::Preformatted { span, .. }
                | Block::Environment { span, .. }
                | Block::List { span, .. }
                | Block::DefinitionList { span, .. }
                | Block::Table { span, .. }
                | Block::MenuEntry { span, .. }
                | Block::RawBlock { span, .. }
                | Block::Conditional { span, .. }
                | Block::Directive { span, .. }
                | Block::TextLine { span, .. },
            )
            | Node::Inline(
                Inline::Text(_, span)
                | Inline::Styled { span, .. }
                | Inline::Command { span, .. }
                | Inline::Note { span, .. }
                | Inline::Accent { span, .. }
                | Inline::Symbol(_, span)
                | Inline::Verb { span, .. }
                | Inline::Raw { span, .. }
                | Inline::Group { span, .. }
                | Inline::Unknown { span, .. }
                | Inline::Directive { span, .. }
                | Inline::Conditional { span, .. }
                | Inline::TextLine { span, .. }
                | Inline::LineBreak { span }
                | Inline::SoftBreak { span },
            )
            | Node::ListItem(ListItem { span, .. })
            | Node::DefinitionItem(DefinitionItem { span, .. })
            | Node::DefinitionTerm(DefinitionTerm { span, .. })
            | Node::Row(TableRow { span, .. })
            | Node::Cell(TableCell { span, .. }) => Some(span),
            Node::Argument(_) => None,
        }
    }
}

impl Builder {
    pub(crate) fn finish(mut self, span: Span) -> TexinfoDoc {
        while !self.open.is_empty() {
            self.end(span);
        }
        TexinfoDoc {
            blocks: std::mem::take(&mut self.blocks),
            span,
        }
    }

    /// The unfinished text, if that is what is innermost.
    fn inlines(&mut self) -> Option<&mut Vec<Inline>> {
        self.open.last_mut().and_then(Node::inlines)
    }

    fn inline(&mut self, inline: Inline) {
        if let Some(inlines) = self.inlines() {
            inlines.push(inline);
        }
    }

    fn block(&mut self, block: Block) {
        match self.open.last_mut() {
            Some(node) => {
                if let Some(blocks) = node.blocks() {
                    blocks.push(block);
                }
            }
            None => self.blocks.push(block),
        }
    }

    fn open_block(&mut self, block: Block) {
        self.open.push(Node::Block(block));
    }

    fn open_inline(&mut self, inline: Inline) {
        self.open.push(Node::Inline(inline));
    }

    /// Finish the innermost node, whose closing syntax is at `closing`.
    fn end(&mut self, closing: Span) {
        let Some(mut node) = self.open.pop() else {
            return;
        };
        if let Some(span) = node.span() {
            span.end = closing.end;
        }
        match (node, self.open.last_mut()) {
            (Node::Block(block), _) => self.block(block),
            (Node::Inline(inline), _) => self.inline(inline),
            (Node::Argument(inlines), Some(Node::Block(Block::Environment { argument, .. }))) => {
                *argument = inlines;
            }
            (Node::ListItem(item), Some(Node::Block(Block::List { items, .. }))) => {
                items.push(item);
            }
            (
                Node::DefinitionItem(item),
                Some(Node::Block(Block::DefinitionList { items, .. })),
            ) => items.push(item),
            (Node::DefinitionTerm(term), Some(Node::DefinitionItem(item))) => {
                item.terms.push(term);
            }
            (Node::Row(row), Some(Node::Block(Block::Table { rows, .. }))) => rows.push(row),
            (Node::Cell(cell), Some(Node::Row(row))) => row.cells.push(cell),
            _ => {}
        }
    }
}

macro_rules! ends {
    ($($method:ident)*) => {
        $(fn $method(&mut self, span: Span) {
            self.end(span);
        })*
    };
}

impl<'a> Sink<'a> for Builder {
    fn start_heading(&mut self, level: u8, kind: HeadingKind, span: Span) {
        self.open_block(Block::Heading {
            level,
            kind,
            inlines: Vec::new(),
            span,
        });
    }

    fn start_paragraph(&mut self, span: Span) {
        let inlines = Vec::new();
        self.open_block(Block::Paragraph { inlines, span });
    }

    fn start_preformatted(&mut self, span: Span) {
        let inlines = Vec::new();
        self.open_block(Block::Preformatted { inlines, span });
    }

    fn start_environment(&mut self, command: Environment, span: Span) {
        self.open_block(Block::Environment {
            command,
            argument: Vec::new(),
            children: Vec::new(),
            span,
        });
    }

    fn start_argument(&mut self, _span: Span) {
        self.open.push(Node::Argument(Vec::new()));
    }

    fn start_list(&mut self, ordered: bool, marker: Option<Cow<'a, str>>, span: Span) {
        self.open_block(Block::List {
            ordered,
            marker: marker.map(Cow::into_owned),
            lead: Vec::new(),
            items: Vec::new(),
            span,
        });
    }

    fn start_list_item(&mut self, span: Span) {
        let children = Vec::new();
        self.open.push(Node::ListItem(ListItem { children, span }));
    }

    fn start_definition_list(&mut self, command: TableCommand, format: Cow<'a, str>, span: Span) {
        self.open_block(Block::DefinitionList {
            command,
            format: format.into_owned(),
            lead: Vec::new(),
            items: Vec::new(),
            span,
        });
    }

    fn start_definition_item(&mut self, span: Span) {
        self.open.push(Node::DefinitionItem(DefinitionItem {
            terms: Vec::new(),
            children: Vec::new(),
            span,
        }));
    }

    fn start_definition_term(&mut self, itemx: bool, span: Span) {
        // Until the last term, the blocks in an item stand between its terms.
        let before = match self.open.last_mut() {
            Some(Node::DefinitionItem(item)) => std::mem::take(&mut item.children),
            _ => Vec::new(),
        };
        self.open.push(Node::DefinitionTerm(DefinitionTerm {
            itemx,
            before,
            inlines: Vec::new(),
            span,
        }));
    }

    fn start_table(&mut self, columns: Cow<'a, str>, span: Span) {
        self.open_block(Block::Table {
            columns: columns.into_owned(),
            lead: Vec::new(),
            rows: Vec::new(),
            span,
        });
    }

    fn start_table_row(&mut self, is_header: bool, span: Span) {
        self.open.push(Node::Row(TableRow {
            is_header,
            cells: Vec::new(),
            span,
        }));
    }

    fn start_table_cell(&mut self, span: Span) {
        let children = Vec::new();
        self.open.push(Node::Cell(TableCell { children, span }));
    }

    fn start_menu_entry(
        &mut self,
        name: Option<Cow<'a, str>>,
        node: Cow<'a, str>,
        separator: Cow<'a, str>,
        span: Span,
    ) {
        self.open_block(Block::MenuEntry {
            name: name.map(Cow::into_owned),
            node: node.into_owned(),
            separator: separator.into_owned(),
            description: Vec::new(),
            span,
        });
    }

    fn start_raw_block(&mut self, command: RawCommand, argument: Cow<'a, str>, span: Span) {
        self.open_block(Block::RawBlock {
            command,
            argument: argument.into_owned(),
            content: String::new(),
            span,
        });
    }

    fn raw_text(&mut self, text: Cow<'a, str>, _span: Span) {
        if let Some(Node::Block(Block::RawBlock { content, .. })) = self.open.last_mut() {
            content.push_str(&text);
        }
    }

    fn conditional(&mut self, command: Conditional, argument: Option<Cow<'a, str>>, span: Span) {
        let argument = argument.map(Cow::into_owned);
        if let Some(inlines) = self.inlines() {
            inlines.push(Inline::Conditional {
                command,
                argument,
                span,
            });
        } else {
            self.block(Block::Conditional {
                command,
                argument,
                span,
            });
        }
    }

    fn directive(&mut self, name: Cow<'a, str>, argument: Cow<'a, str>, span: Span) {
        let (name, argument) = (name.into_owned(), argument.into_owned());
        if let Some(inlines) = self.inlines() {
            inlines.push(Inline::Directive {
                name,
                argument,
                span,
            });
        } else {
            self.block(Block::Directive {
                name,
                argument,
                span,
            });
        }
    }

    fn start_text_line(&mut self, command: Cow<'a, str>, span: Span) {
        let command = command.into_owned();
        if self.inlines().is_some() {
            self.open_inline(Inline::TextLine {
                command,
                children: Vec::new(),
                span,
            });
        } else {
            self.open_block(Block::TextLine {
                command,
                inlines: Vec::new(),
                span,
            });
        }
    }

    fn text(&mut self, text: Cow<'a, str>, span: Span) {
        let Some(inlines) = self.inlines() else {
            return;
        };
        if let Some(Inline::Text(last, last_span)) = inlines.last_mut() {
            last.push_str(&text);
            last_span.end = span.end;
        } else {
            inlines.push(Inline::Text(text.into_owned(), span));
        }
    }

    fn soft_break(&mut self, span: Span) {
        self.inline(Inline::SoftBreak { span });
    }

    fn line_break(&mut self, span: Span) {
        self.inline(Inline::LineBreak { span });
    }

    fn start_styled(&mut self, style: Style, span: Span) {
        self.open_inline(Inline::Styled {
            style,
            children: Vec::new(),
            span,
        });
    }

    fn start_command(&mut self, command: ArgCommand, span: Span) {
        self.open_inline(Inline::Command {
            command,
            args: vec![Vec::new()],
            span,
        });
    }

    fn next_argument(&mut self, _span: Span) {
        if let Some(Node::Inline(Inline::Command { args, .. })) = self.open.last_mut() {
            args.push(Vec::new());
        }
    }

    fn start_note(&mut self, command: NoteCommand, span: Span) {
        self.open_inline(Inline::Note {
            command,
            children: Vec::new(),
            span,
        });
    }

    fn start_accent(&mut self, accent: Accent, braced: bool, span: Span) {
        self.open_inline(Inline::Accent {
            accent,
            braced,
            children: Vec::new(),
            span,
        });
    }

    fn start_group(&mut self, span: Span) {
        let children = Vec::new();
        self.open_inline(Inline::Group { children, span });
    }

    fn start_unknown(&mut self, name: Cow<'a, str>, braced: bool, span: Span) {
        let node = Inline::Unknown {
            name: name.into_owned(),
            children: braced.then(Vec::new),
            span,
        };
        if braced {
            self.open_inline(node);
        } else {
            self.inline(node);
        }
    }

    fn symbol(&mut self, kind: SymbolKind, span: Span) {
        self.inline(Inline::Symbol(kind, span));
    }

    fn verb(&mut self, delimiter: char, content: Cow<'a, str>, span: Span) {
        self.inline(Inline::Verb {
            delimiter,
            content: content.into_owned(),
            span,
        });
    }

    fn raw(&mut self, command: RawInlineCommand, content: Cow<'a, str>, span: Span) {
        self.inline(Inline::Raw {
            command,
            content: content.into_owned(),
            span,
        });
    }

    ends! {
        end_heading end_paragraph end_preformatted end_environment end_argument end_list
        end_list_item end_definition_list end_definition_item end_definition_term end_table
        end_table_row end_table_cell end_menu_entry end_raw_block end_text_line end_styled
        end_command end_note end_accent end_group end_unknown
    }

    #[cfg(feature = "reader-ast")]
    fn diagnostic(&mut self, code: &'static str, message: &str, span: Span) {
        self.diagnostics.push(
            Diagnostic::new(Severity::Warning, message)
                .with_span(span)
                .with_code(code),
        );
    }
}
