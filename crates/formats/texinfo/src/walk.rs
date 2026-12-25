//! Reports an AST in document order, without recursion.

use std::borrow::Cow;
use std::slice::Iter;

use crate::ast::*;
use crate::sink::Sink;

/// Report `blocks` to `sink` as the parser would if it read them.
pub(crate) fn walk<'a, S: Sink<'a>>(blocks: &'a [Block], sink: &mut S) {
    let mut stack = vec![Step::Blocks(blocks.iter())];
    while let Some(step) = stack.pop() {
        step.take(&mut stack, sink);
    }
}

/// Work to do. An unfinished iterator goes back beneath what its next node needs.
enum Step<'a, S> {
    Blocks(Iter<'a, Block>),
    Inlines(Iter<'a, Inline>),
    ListItems(Iter<'a, ListItem>),
    DefinitionItems(Iter<'a, DefinitionItem>),
    Terms(Iter<'a, DefinitionTerm>),
    /// A term, after the blocks before it.
    Term(&'a DefinitionTerm),
    Rows(Iter<'a, TableRow>),
    Cells(Iter<'a, TableCell>),
    /// The arguments of a command after the first.
    Args(Iter<'a, Vec<Inline>>),
    /// The argument of a block command.
    Argument(&'a [Inline], Span),
    End(fn(&mut S, Span), Span),
}

impl<'a, S: Sink<'a>> Step<'a, S> {
    fn take(self, stack: &mut Vec<Self>, sink: &mut S) {
        use Step::*;
        match self {
            End(end, span) => end(sink, span),
            Blocks(mut iter) => {
                if let Some(node) = iter.next() {
                    stack.push(Blocks(iter));
                    block(node, stack, sink);
                }
            }
            Inlines(mut iter) => {
                if let Some(node) = iter.next() {
                    stack.push(Inlines(iter));
                    inline(node, stack, sink);
                }
            }
            Args(mut iter) => {
                if let Some(arg) = iter.next() {
                    sink.next_argument(Span::NONE);
                    stack.extend([Args(iter), Inlines(arg.iter())]);
                }
            }
            Argument(inlines, span) => {
                if !inlines.is_empty() {
                    sink.start_argument(span);
                    stack.extend([End(S::end_argument, span), Inlines(inlines.iter())]);
                }
            }
            ListItems(mut iter) => {
                if let Some(item) = iter.next() {
                    sink.start_list_item(item.span);
                    stack.extend([
                        ListItems(iter),
                        End(S::end_list_item, item.span),
                        Blocks(item.children.iter()),
                    ]);
                }
            }
            DefinitionItems(mut iter) => {
                if let Some(item) = iter.next() {
                    sink.start_definition_item(item.span);
                    stack.extend([
                        DefinitionItems(iter),
                        End(S::end_definition_item, item.span),
                        Blocks(item.children.iter()),
                        Terms(item.terms.iter()),
                    ]);
                }
            }
            Terms(mut iter) => {
                if let Some(term) = iter.next() {
                    stack.extend([Terms(iter), Term(term), Blocks(term.before.iter())]);
                }
            }
            Term(term) => {
                sink.start_definition_term(term.itemx, term.span);
                stack.extend([
                    End(S::end_definition_term, term.span),
                    Inlines(term.inlines.iter()),
                ]);
            }
            Rows(mut iter) => {
                if let Some(row) = iter.next() {
                    sink.start_table_row(row.is_header, row.span);
                    stack.extend([
                        Rows(iter),
                        End(S::end_table_row, row.span),
                        Cells(row.cells.iter()),
                    ]);
                }
            }
            Cells(mut iter) => {
                if let Some(cell) = iter.next() {
                    sink.start_table_cell(cell.span);
                    stack.extend([
                        Cells(iter),
                        End(S::end_table_cell, cell.span),
                        Blocks(cell.children.iter()),
                    ]);
                }
            }
        }
    }
}

fn block<'a, S: Sink<'a>>(block: &'a Block, stack: &mut Vec<Step<'a, S>>, sink: &mut S) {
    use Step::*;
    match block {
        Block::Heading {
            level,
            kind,
            inlines,
            span,
        } => {
            sink.start_heading(*level, *kind, *span);
            stack.extend([End(S::end_heading, *span), Inlines(inlines.iter())]);
        }
        Block::Paragraph { inlines, span } => {
            sink.start_paragraph(*span);
            stack.extend([End(S::end_paragraph, *span), Inlines(inlines.iter())]);
        }
        Block::Preformatted { inlines, span } => {
            sink.start_preformatted(*span);
            stack.extend([End(S::end_preformatted, *span), Inlines(inlines.iter())]);
        }
        Block::Environment {
            command,
            argument,
            children,
            span,
        } => {
            sink.start_environment(*command, *span);
            stack.extend([
                End(S::end_environment, *span),
                Blocks(children.iter()),
                Argument(argument, *span),
            ]);
        }
        Block::List {
            ordered,
            marker,
            lead,
            items,
            span,
        } => {
            sink.start_list(*ordered, marker.as_deref().map(Cow::Borrowed), *span);
            stack.extend([
                End(S::end_list, *span),
                ListItems(items.iter()),
                Blocks(lead.iter()),
            ]);
        }
        Block::DefinitionList {
            command,
            format,
            lead,
            items,
            span,
        } => {
            sink.start_definition_list(*command, Cow::Borrowed(format), *span);
            stack.extend([
                End(S::end_definition_list, *span),
                DefinitionItems(items.iter()),
                Blocks(lead.iter()),
            ]);
        }
        Block::Table {
            columns,
            lead,
            rows,
            span,
        } => {
            sink.start_table(Cow::Borrowed(columns), *span);
            stack.extend([
                End(S::end_table, *span),
                Rows(rows.iter()),
                Blocks(lead.iter()),
            ]);
        }
        Block::MenuEntry {
            name,
            node,
            separator,
            description,
            span,
        } => {
            sink.start_menu_entry(
                name.as_deref().map(Cow::Borrowed),
                Cow::Borrowed(node),
                Cow::Borrowed(separator),
                *span,
            );
            stack.extend([End(S::end_menu_entry, *span), Inlines(description.iter())]);
        }
        Block::RawBlock {
            command,
            argument,
            content,
            span,
        } => {
            sink.start_raw_block(*command, Cow::Borrowed(argument), *span);
            if !content.is_empty() {
                sink.raw_text(Cow::Borrowed(content), *span);
            }
            sink.end_raw_block(*span);
        }
        Block::Conditional {
            command,
            argument,
            span,
        } => sink.conditional(*command, argument.as_deref().map(Cow::Borrowed), *span),
        Block::Directive {
            name,
            argument,
            span,
        } => sink.directive(Cow::Borrowed(name), Cow::Borrowed(argument), *span),
        Block::TextLine {
            command,
            inlines,
            span,
        } => {
            sink.start_text_line(Cow::Borrowed(command), *span);
            stack.extend([End(S::end_text_line, *span), Inlines(inlines.iter())]);
        }
    }
}

fn inline<'a, S: Sink<'a>>(inline: &'a Inline, stack: &mut Vec<Step<'a, S>>, sink: &mut S) {
    use Step::*;
    match inline {
        Inline::Text(text, span) => sink.text(Cow::Borrowed(text), *span),
        Inline::Styled {
            style,
            children,
            span,
        } => {
            sink.start_styled(*style, *span);
            stack.extend([End(S::end_styled, *span), Inlines(children.iter())]);
        }
        Inline::Command {
            command,
            args,
            span,
        } => {
            sink.start_command(*command, *span);
            stack.push(End(S::end_command, *span));
            if let Some((first, rest)) = args.split_first() {
                stack.extend([Args(rest.iter()), Inlines(first.iter())]);
            }
        }
        Inline::Note {
            command,
            children,
            span,
        } => {
            sink.start_note(*command, *span);
            stack.extend([End(S::end_note, *span), Blocks(children.iter())]);
        }
        Inline::Accent {
            accent,
            braced,
            children,
            span,
        } => {
            sink.start_accent(*accent, *braced, *span);
            stack.extend([End(S::end_accent, *span), Inlines(children.iter())]);
        }
        Inline::Symbol(kind, span) => sink.symbol(*kind, *span),
        Inline::Verb {
            delimiter,
            content,
            span,
        } => sink.verb(*delimiter, Cow::Borrowed(content), *span),
        Inline::Raw {
            command,
            content,
            span,
        } => sink.raw(*command, Cow::Borrowed(content), *span),
        Inline::Group { children, span } => {
            sink.start_group(*span);
            stack.extend([End(S::end_group, *span), Inlines(children.iter())]);
        }
        Inline::Unknown {
            name,
            children,
            span,
        } => {
            sink.start_unknown(Cow::Borrowed(name), children.is_some(), *span);
            if let Some(children) = children {
                stack.extend([End(S::end_unknown, *span), Inlines(children.iter())]);
            }
        }
        Inline::Directive {
            name,
            argument,
            span,
        } => sink.directive(Cow::Borrowed(name), Cow::Borrowed(argument), *span),
        Inline::Conditional {
            command,
            argument,
            span,
        } => sink.conditional(*command, argument.as_deref().map(Cow::Borrowed), *span),
        Inline::TextLine {
            command,
            children,
            span,
        } => {
            sink.start_text_line(Cow::Borrowed(command), *span);
            stack.extend([End(S::end_text_line, *span), Inlines(children.iter())]);
        }
        Inline::LineBreak { span } => sink.line_break(*span),
        Inline::SoftBreak { span } => sink.soft_break(*span),
    }
}
