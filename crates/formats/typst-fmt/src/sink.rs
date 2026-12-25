//! The constructs of a document in reading order, one method each. The
//! readers' walker and the traversal of an AST report to a [`Sink`]; the tree
//! builder, the event APIs and the writer implement it.

use std::borrow::Cow;

use crate::ast::{
    Block, BlockKind, Comment, DefinitionItem, Image, Inline, InlineKind, LinkForm, ListItem,
    RowKind, Span, TableCell, TableRow, TypstDoc,
};

type Str<'a> = Cow<'a, str>;

/// The span of a start is that of the construct as far as known; the span of
/// its [`end`](Sink::end) covers all of it. See [`crate::ast`] for the
/// parameters.
pub(crate) trait Sink<'a> {
    /// End the innermost construct that was started.
    fn end(&mut self, span: Span);

    fn start_document(&mut self, span: Span);
    fn start_paragraph(&mut self, span: Span);
    fn start_heading(&mut self, level: usize, span: Span);
    fn start_list(&mut self, ordered: bool, tight: bool, span: Span);
    fn start_list_item(&mut self, number: Option<u64>, span: Span);
    fn start_definition_list(&mut self, tight: bool, span: Span);
    fn start_term(&mut self, span: Span);
    fn start_desc(&mut self, span: Span);
    fn start_quote(&mut self, args: Option<Str<'a>>, span: Span);
    fn start_table(
        &mut self,
        columns: usize,
        tracks: Option<Str<'a>>,
        args: Option<Str<'a>>,
        span: Span,
    );
    fn start_table_row(&mut self, kind: RowKind, span: Span);
    fn start_table_cell(
        &mut self,
        colspan: usize,
        rowspan: usize,
        args: Option<Str<'a>>,
        span: Span,
    );
    fn start_figure(&mut self, content: bool, args: Option<Str<'a>>, span: Span);
    fn start_caption(&mut self, span: Span);
    fn start_call(&mut self, name: Str<'a>, args: Option<Str<'a>>, span: Span);

    fn start_strong(&mut self, call: bool, span: Span);
    fn start_emph(&mut self, call: bool, span: Span);
    fn start_underline(&mut self, span: Span);
    fn start_strike(&mut self, span: Span);
    fn start_subscript(&mut self, span: Span);
    fn start_superscript(&mut self, span: Span);
    fn start_small_caps(&mut self, span: Span);
    fn start_footnote(&mut self, span: Span);
    fn start_link(&mut self, url: Str<'a>, form: LinkForm, span: Span);
    fn start_ref(&mut self, target: Str<'a>, supplement: bool, span: Span);

    fn code_block(&mut self, lang: Option<Str<'a>>, content: Str<'a>, fence: usize, span: Span);
    fn list_comment(&mut self, text: Str<'a>, span: Span);
    fn horizontal_rule(&mut self, span: Span);
    fn image(&mut self, url: Str<'a>, alt: Option<Str<'a>>, args: Option<Str<'a>>, span: Span);
    fn label(&mut self, name: Str<'a>, span: Span);
    fn comment(&mut self, text: Str<'a>, span: Span);
    fn raw(&mut self, source: Str<'a>, span: Span);

    fn text(&mut self, text: Str<'a>, span: Span);
    fn code(&mut self, lang: Option<Str<'a>>, content: Str<'a>, fence: usize, span: Span);
    fn line_break(&mut self, span: Span);
    fn soft_break(&mut self, span: Span);
    fn parbreak(&mut self, span: Span);
    fn math_inline(&mut self, source: Str<'a>, span: Span);
    fn math_display(&mut self, source: Str<'a>, span: Span);
    fn smart_quote(&mut self, double: bool, span: Span);
    fn shorthand(&mut self, source: Str<'a>, span: Span);
}

fn opt(s: &Option<String>) -> Option<Cow<'_, str>> {
    s.as_deref().map(Cow::Borrowed)
}

enum Step<'a> {
    Blocks(std::slice::Iter<'a, Block>),
    Inlines(std::slice::Iter<'a, Inline>),
    Items(std::slice::Iter<'a, ListItem>),
    Definitions(std::slice::Iter<'a, DefinitionItem>),
    Rows(std::slice::Iter<'a, TableRow>),
    Cells(std::slice::Iter<'a, TableCell>),
    Comments(std::slice::Iter<'a, Comment>),
    Desc(&'a DefinitionItem),
    Caption(&'a [Inline]),
    End(Span),
}

/// Reports the constructs of an AST to `sink`, without recursion since the
/// caller may have nested them to any depth.
pub(crate) fn visit<'a, S: Sink<'a>>(doc: &'a TypstDoc, sink: &mut S) {
    sink.start_document(doc.span);
    let mut stack = vec![Step::End(doc.span), Step::Blocks(doc.blocks.iter())];
    while let Some(step) = stack.last_mut() {
        match step {
            Step::Blocks(it) => {
                if let Some(b) = it.next() {
                    block(b, sink, &mut stack);
                    continue;
                }
            }
            Step::Inlines(it) => {
                if let Some(i) = it.next() {
                    inline(i, sink, &mut stack);
                    continue;
                }
            }
            Step::Items(it) => {
                if let Some(item) = it.next() {
                    sink.start_list_item(item.number, item.span);
                    stack.push(Step::Comments(item.trailing_comments.iter()));
                    stack.push(Step::End(item.span));
                    stack.push(Step::Blocks(item.blocks.iter()));
                    continue;
                }
            }
            Step::Definitions(it) => {
                if let Some(item) = it.next() {
                    sink.start_term(item.span);
                    stack.push(Step::Comments(item.trailing_comments.iter()));
                    stack.push(Step::Desc(item));
                    stack.push(Step::End(item.span));
                    stack.push(Step::Inlines(item.term.iter()));
                    continue;
                }
            }
            Step::Rows(it) => {
                if let Some(row) = it.next() {
                    sink.start_table_row(row.kind, row.span);
                    stack.push(Step::End(row.span));
                    stack.push(Step::Cells(row.cells.iter()));
                    continue;
                }
            }
            Step::Cells(it) => {
                if let Some(cell) = it.next() {
                    sink.start_table_cell(cell.colspan, cell.rowspan, opt(&cell.args), cell.span);
                    stack.push(Step::End(cell.span));
                    stack.push(Step::Inlines(cell.content.iter()));
                    continue;
                }
            }
            Step::Comments(comments) => {
                for c in comments {
                    sink.list_comment((&c.text).into(), c.span);
                }
            }
            Step::Desc(item) => {
                let item = *item;
                sink.start_desc(item.span);
                *step = Step::End(item.span);
                stack.push(Step::Inlines(item.desc.iter()));
                continue;
            }
            Step::Caption(caption) => {
                let caption = *caption;
                sink.start_caption(Span::NONE);
                *step = Step::End(Span::NONE);
                stack.push(Step::Inlines(caption.iter()));
                continue;
            }
            Step::End(span) => sink.end(*span),
        }
        stack.pop();
    }
}

fn block<'a, S: Sink<'a>>(block: &'a Block, sink: &mut S, stack: &mut Vec<Step<'a>>) {
    let span = block.span;
    let content = match &block.kind {
        BlockKind::Paragraph(body) => {
            sink.start_paragraph(span);
            Step::Inlines(body.iter())
        }
        BlockKind::Heading { level, body } => {
            sink.start_heading(*level, span);
            Step::Inlines(body.iter())
        }
        BlockKind::List {
            ordered,
            tight,
            items,
        } => {
            sink.start_list(*ordered, *tight, span);
            Step::Items(items.iter())
        }
        BlockKind::DefinitionList { tight, items } => {
            sink.start_definition_list(*tight, span);
            Step::Definitions(items.iter())
        }
        BlockKind::Quote { args, body } => {
            sink.start_quote(opt(args), span);
            Step::Blocks(body.iter())
        }
        BlockKind::Table(table) => {
            sink.start_table(table.columns, opt(&table.tracks), opt(&table.args), span);
            Step::Rows(table.rows.iter())
        }
        BlockKind::Figure(figure) => {
            sink.start_figure(figure.content, opt(&figure.args), span);
            stack.push(Step::End(span));
            stack.extend(figure.caption.as_deref().map(Step::Caption));
            stack.push(Step::Blocks(figure.body.iter()));
            return;
        }
        BlockKind::Call { name, args, body } => {
            sink.start_call(name.into(), opt(args), span);
            Step::Blocks(body.iter())
        }
        BlockKind::CodeBlock {
            lang,
            content,
            fence,
        } => return sink.code_block(opt(lang), content.into(), *fence, span),
        BlockKind::HorizontalRule => return sink.horizontal_rule(span),
        BlockKind::Image(i) => return image(i, span, sink),
        BlockKind::Label(s) => return sink.label(s.into(), span),
        BlockKind::Comment(s) => return sink.comment(s.into(), span),
        BlockKind::Raw(s) => return sink.raw(s.into(), span),
    };
    stack.push(Step::End(span));
    stack.push(content);
}

fn image<'a, S: Sink<'a>>(image: &'a Image, span: Span, sink: &mut S) {
    sink.image((&image.url).into(), opt(&image.alt), opt(&image.args), span);
}

fn inline<'a, S: Sink<'a>>(inline: &'a Inline, sink: &mut S, stack: &mut Vec<Step<'a>>) {
    let span = inline.span;
    let body = match &inline.kind {
        InlineKind::Strong { call, body } => {
            sink.start_strong(*call, span);
            body
        }
        InlineKind::Emph { call, body } => {
            sink.start_emph(*call, span);
            body
        }
        InlineKind::Underline(body) => {
            sink.start_underline(span);
            body
        }
        InlineKind::Strike(body) => {
            sink.start_strike(span);
            body
        }
        InlineKind::Subscript(body) => {
            sink.start_subscript(span);
            body
        }
        InlineKind::Superscript(body) => {
            sink.start_superscript(span);
            body
        }
        InlineKind::SmallCaps(body) => {
            sink.start_small_caps(span);
            body
        }
        InlineKind::Footnote(body) => {
            sink.start_footnote(span);
            body
        }
        InlineKind::Link { url, form, body } => {
            sink.start_link(url.into(), *form, span);
            body
        }
        InlineKind::Call { name, args, body } => {
            sink.start_call(name.into(), opt(args), span);
            body
        }
        InlineKind::Ref { target, supplement } => {
            sink.start_ref(target.into(), supplement.is_some(), span);
            stack.push(Step::End(span));
            stack.extend(supplement.as_ref().map(|s| Step::Inlines(s.iter())));
            return;
        }
        InlineKind::Block(b) => return block(b, sink, stack),
        InlineKind::Text(s) => return sink.text(s.into(), span),
        InlineKind::Code {
            lang,
            content,
            fence,
        } => return sink.code(opt(lang), content.into(), *fence, span),
        InlineKind::Image(i) => return image(i, span, sink),
        InlineKind::LineBreak => return sink.line_break(span),
        InlineKind::SoftBreak => return sink.soft_break(span),
        InlineKind::Parbreak => return sink.parbreak(span),
        InlineKind::MathInline(s) => return sink.math_inline(s.into(), span),
        InlineKind::MathDisplay(s) => return sink.math_display(s.into(), span),
        InlineKind::SmartQuote { double } => return sink.smart_quote(*double, span),
        InlineKind::Shorthand(s) => return sink.shorthand(s.into(), span),
        InlineKind::Label(s) => return sink.label(s.into(), span),
        InlineKind::Comment(s) => return sink.comment(s.into(), span),
        InlineKind::Raw(s) => return sink.raw(s.into(), span),
    };
    stack.push(Step::End(span));
    stack.push(Step::Inlines(body.iter()));
}
