//! Builds the AST from what the parser reports.

use std::borrow::Cow;

use crate::ast::*;
use crate::sink::{Display, Sink, StyleKind, Title};

/// An open construct that contains blocks or items.
enum Container {
    Inset(Option<String>, Vec<Block>),
    List(bool, Vec<ListItem>),
    ListItem(ListItem),
    Definitions(Vec<DefinitionItem>),
    Definition(DefinitionItem),
}

#[derive(Default)]
pub(crate) struct TreeBuilder {
    doc: ManDoc,
    containers: Vec<Container>,
    /// Of the open heading or paragraph. There's only one at a time.
    level: u8,
    form: ParagraphForm,
    indent: Option<String>,
    /// The open link. Links don't nest.
    link: Option<(LinkForm, String)>,
    trailing: Vec<Inline>,
    macros: Vec<(InlineMacro, Vec<Vec<Inline>>)>,
    /// The content of the open constructs that contain inlines, innermost last.
    inlines: Vec<Vec<Inline>>,
}

fn string(s: Option<Cow<'_, str>>) -> Option<String> {
    s.map(Cow::into_owned)
}

impl TreeBuilder {
    pub(crate) fn into_doc(mut self, len: usize) -> ManDoc {
        self.doc.span = Span::new(0, len);
        self.doc
    }

    fn block(&mut self, block: Block) {
        match self.containers.last_mut() {
            Some(Container::Inset(_, blocks)) => blocks.push(block),
            Some(Container::ListItem(item)) => item.blocks.push(block),
            Some(Container::Definition(item)) => item.blocks.push(block),
            _ => self.doc.blocks.push(block),
        }
    }

    fn inline(&mut self, inline: Inline) {
        if let Some(inlines) = self.inlines.last_mut() {
            inlines.push(inline);
        }
    }

    fn open(&mut self) {
        self.inlines.push(Vec::new());
    }

    fn close(&mut self) -> Vec<Inline> {
        self.inlines.pop().unwrap_or_default()
    }
}

impl<'a> Sink<'a> for TreeBuilder {
    fn title(&mut self, title: Title<'a>, _: Span) {
        let [title_, section, date, source, manual] = title.fields.map(string);
        self.doc.title = title_;
        self.doc.section = section;
        self.doc.date = date;
        self.doc.source = source;
        self.doc.manual = manual;
        self.doc.extra = title.extra.into_iter().map(Cow::into_owned).collect();
        self.doc.header_index = self.doc.blocks.len();
    }

    fn start_heading(&mut self, level: u8) {
        self.level = level;
        self.open();
    }

    fn end_heading(&mut self, span: Span) {
        let inlines = self.close();
        self.block(Block::Heading {
            level: self.level,
            inlines,
            span,
        });
    }

    fn start_paragraph(&mut self, form: ParagraphForm, indent: Option<Cow<'a, str>>) {
        self.form = form;
        self.indent = string(indent);
        self.open();
    }

    fn end_paragraph(&mut self, span: Span) {
        let inlines = self.close();
        let indent = self.indent.take();
        self.block(Block::Paragraph {
            form: self.form,
            indent,
            inlines,
            span,
        });
    }

    fn start_indented(&mut self, indent: Option<Cow<'a, str>>) {
        self.indent = string(indent);
        self.open();
    }

    fn end_indented(&mut self, span: Span) {
        let inlines = self.close();
        let indent = self.indent.take();
        self.block(Block::IndentedParagraph {
            indent,
            inlines,
            span,
        });
    }

    fn start_display(&mut self, _: Display) {
        self.open();
    }

    fn end_display(&mut self, kind: Display, span: Span) {
        let inlines = self.close();
        self.block(match kind {
            Display::Code => Block::CodeBlock { inlines, span },
            Display::Example => Block::ExampleBlock { inlines, span },
        });
    }

    fn start_synopsis(&mut self) {
        self.open();
    }

    fn end_synopsis(&mut self, span: Span) {
        let inlines = self.close();
        self.block(Block::Synopsis { inlines, span });
    }

    fn start_inset(&mut self, indent: Option<Cow<'a, str>>) {
        self.containers
            .push(Container::Inset(string(indent), Vec::new()));
    }

    fn end_inset(&mut self, span: Span) {
        if let Some(Container::Inset(indent, blocks)) = self.containers.pop() {
            self.block(Block::Inset {
                indent,
                blocks,
                span,
            });
        }
    }

    fn start_list(&mut self, ordered: bool) {
        self.containers.push(Container::List(ordered, Vec::new()));
    }

    fn end_list(&mut self, span: Span) {
        if let Some(Container::List(ordered, items)) = self.containers.pop() {
            self.block(Block::List {
                ordered,
                items,
                span,
            });
        }
    }

    fn start_list_item(&mut self, marker: Cow<'a, str>, indent: Option<Cow<'a, str>>) {
        self.containers.push(Container::ListItem(ListItem {
            marker: marker.into_owned(),
            indent: string(indent),
            ..ListItem::default()
        }));
    }

    fn end_list_item(&mut self, span: Span) {
        if let Some(Container::ListItem(item)) = self.containers.pop()
            && let Some(Container::List(_, items)) = self.containers.last_mut()
        {
            items.push(ListItem { span, ..item });
        }
    }

    fn start_definitions(&mut self) {
        self.containers.push(Container::Definitions(Vec::new()));
    }

    fn end_definitions(&mut self, span: Span) {
        if let Some(Container::Definitions(items)) = self.containers.pop() {
            self.block(Block::DefinitionList { items, span });
        }
    }

    fn start_definition(&mut self, form: TagForm, indent: Option<Cow<'a, str>>) {
        self.containers.push(Container::Definition(DefinitionItem {
            form,
            indent: string(indent),
            ..DefinitionItem::default()
        }));
    }

    fn end_definition(&mut self, span: Span) {
        if let Some(Container::Definition(item)) = self.containers.pop()
            && let Some(Container::Definitions(items)) = self.containers.last_mut()
        {
            items.push(DefinitionItem { span, ..item });
        }
    }

    fn start_term(&mut self) {
        self.open();
    }

    fn end_term(&mut self, span: Span) {
        let inlines = self.close();
        if let Some(Container::Definition(item)) = self.containers.last_mut() {
            item.terms.push(DefinitionTerm { inlines, span });
        }
    }

    fn vertical_space(&mut self, distance: Option<Cow<'a, str>>, span: Span) {
        let distance = string(distance);
        self.block(Block::VerticalSpace { distance, span });
    }

    fn rule(&mut self, span: Span) {
        self.block(Block::HorizontalRule { span });
    }

    fn comment(&mut self, text: Cow<'a, str>, hint: bool, span: Span) {
        let text = text.into_owned();
        self.block(Block::Comment { text, hint, span });
    }

    fn raw_block(&mut self, source: Cow<'a, str>, span: Span) {
        let source = source.into_owned();
        self.block(Block::Raw { source, span });
    }

    fn text(&mut self, text: Cow<'a, str>, span: Span) {
        self.inline(Inline::Text(text.into_owned(), span));
    }

    fn code(&mut self, text: Cow<'a, str>, span: Span) {
        self.inline(Inline::Code(text.into_owned(), span));
    }

    fn escape(&mut self, source: Cow<'a, str>, text: Cow<'a, str>, span: Span) {
        self.inline(Inline::Escape {
            source: source.into_owned(),
            text: text.into_owned(),
            span,
        });
    }

    fn start_style(&mut self, _: StyleKind) {
        self.open();
    }

    fn end_style(&mut self, kind: StyleKind, span: Span) {
        let children = self.close();
        self.inline(match kind {
            StyleKind::Superscript => Inline::Superscript(children, span),
            StyleKind::Subscript => Inline::Subscript(children, span),
            StyleKind::Bold => Inline::Bold(children, span),
            StyleKind::Italic => Inline::Italic(children, span),
        });
    }

    fn start_link(&mut self, form: LinkForm, url: Cow<'a, str>) {
        self.link = Some((form, url.into_owned()));
        self.open();
    }

    fn start_trailing(&mut self) {
        self.open();
    }

    fn end_trailing(&mut self) {
        self.trailing = self.close();
    }

    fn end_link(&mut self, span: Span) {
        let children = self.close();
        if let Some((form, url)) = self.link.take() {
            let trailing = std::mem::take(&mut self.trailing);
            self.inline(Inline::Link {
                form,
                url,
                children,
                trailing,
                span,
            });
        }
    }

    fn start_macro(&mut self, name: InlineMacro) {
        self.macros.push((name, Vec::new()));
    }

    fn start_macro_arg(&mut self) {
        self.open();
    }

    fn end_macro_arg(&mut self) {
        let arg = self.close();
        if let Some((_, args)) = self.macros.last_mut() {
            args.push(arg);
        }
    }

    fn end_macro(&mut self, span: Span) {
        if let Some((name, args)) = self.macros.pop() {
            self.inline(Inline::Macro { name, args, span });
        }
    }

    fn soft_break(&mut self, span: Span) {
        self.inline(Inline::SoftBreak(span));
    }

    fn line_break(&mut self, span: Span) {
        self.inline(Inline::LineBreak(span));
    }

    fn line_join(&mut self, span: Span) {
        self.inline(Inline::LineJoin(span));
    }

    fn inline_comment(&mut self, text: Cow<'a, str>, own_line: bool, span: Span) {
        let text = text.into_owned();
        self.inline(Inline::Comment {
            text,
            own_line,
            span,
        });
    }

    fn raw_inline(&mut self, source: Cow<'a, str>, span: Span) {
        let source = source.into_owned();
        self.inline(Inline::Raw { source, span });
    }
}
