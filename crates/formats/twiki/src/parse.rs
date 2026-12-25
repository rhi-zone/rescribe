//! AST reader.

use std::borrow::Cow;

use crate::ast::*;
use crate::block::Machine;
use crate::sink::{CellFormat, HeadingFormat, Sink, SpanKind, Src};

/// Parse TWiki markup into a [`TwikiDoc`].
pub fn parse(input: &str) -> (TwikiDoc, Vec<Diagnostic>) {
    parse_bytes(input.as_bytes())
}

pub(crate) fn parse_bytes(input: &[u8]) -> (TwikiDoc, Vec<Diagnostic>) {
    let src = Src {
        buf: input,
        base: 0,
    };
    let mut machine = Machine::default();
    let mut builder = Builder::default();
    while machine.step(src, true, &mut builder) {}
    builder.finish(input.len())
}

/// Builds the tree. Each stack has one entry per open construct of its sort; constructs nest
/// properly, so the last entry always belongs to the innermost one.
#[derive(Default)]
pub(crate) struct Builder {
    /// Finished top-level blocks.
    document: Vec<Block>,
    /// Blocks of the open items, cells and quotes.
    blocks: Vec<Vec<Block>>,
    inlines: Vec<Vec<Inline>>,
    lists: Vec<Vec<ListItem>>,
    items: Vec<ListItem>,
    definition_lists: Vec<Vec<DefinitionItem>>,
    definitions: Vec<DefinitionItem>,
    tables: Vec<Vec<TableRow>>,
    rows: Vec<Vec<TableCell>>,
    quotes: Vec<String>,
    diagnostics: Vec<Diagnostic>,
}

impl Builder {
    pub fn finish(self, len: usize) -> (TwikiDoc, Vec<Diagnostic>) {
        let doc = TwikiDoc {
            blocks: self.document,
            span: Span::new(0, len),
        };
        (doc, self.diagnostics)
    }

    fn block(&mut self, block: Block) {
        self.blocks
            .last_mut()
            .unwrap_or(&mut self.document)
            .push(block);
    }

    fn inline(&mut self, inline: Inline) {
        if let Some(inlines) = self.inlines.last_mut() {
            inlines.push(inline);
        }
    }

    fn open_inlines(&mut self) {
        self.inlines.push(Vec::new());
    }

    fn close_inlines(&mut self) -> Vec<Inline> {
        self.inlines.pop().unwrap_or_default()
    }

    fn close_blocks(&mut self) -> Vec<Block> {
        self.blocks.pop().unwrap_or_default()
    }
}

impl<'a> Sink<'a> for Builder {
    fn start_paragraph(&mut self) {
        self.open_inlines();
    }
    fn end_paragraph(&mut self, span: Span) {
        let inlines = self.close_inlines();
        self.block(Block::Paragraph { inlines, span });
    }
    fn start_heading(&mut self, _format: HeadingFormat) {
        self.open_inlines();
    }
    fn end_heading(&mut self, format: HeadingFormat, span: Span) {
        let inlines = self.close_inlines();
        self.block(Block::Heading {
            level: format.level,
            no_toc: format.no_toc,
            html: format.html,
            inlines,
            span,
        });
    }
    fn start_list(&mut self, _style: ListStyle) {
        self.lists.push(Vec::new());
    }
    fn end_list(&mut self, style: ListStyle, span: Span) {
        let items = self.lists.pop().unwrap_or_default();
        self.block(Block::List { style, items, span });
    }
    fn start_list_item(&mut self, number: Option<u32>, icon: Option<Cow<'a, str>>) {
        self.items.push(ListItem {
            number,
            icon: icon.map(Cow::into_owned),
            ..ListItem::default()
        });
        self.open_inlines();
        self.blocks.push(Vec::new());
    }
    fn end_list_item(&mut self, span: Span) {
        let item = ListItem {
            inlines: self.close_inlines(),
            children: self.close_blocks(),
            span,
            ..self.items.pop().unwrap_or_default()
        };
        if let Some(items) = self.lists.last_mut() {
            items.push(item);
        }
    }
    fn start_definition_list(&mut self) {
        self.definition_lists.push(Vec::new());
    }
    fn end_definition_list(&mut self, span: Span) {
        let items = self.definition_lists.pop().unwrap_or_default();
        self.block(Block::DefinitionList { items, span });
    }
    fn start_definition_item(&mut self, legacy: bool) {
        self.definitions.push(DefinitionItem {
            legacy,
            ..DefinitionItem::default()
        });
        self.blocks.push(Vec::new());
    }
    fn end_definition_item(&mut self, span: Span) {
        let item = DefinitionItem {
            children: self.close_blocks(),
            span,
            ..self.definitions.pop().unwrap_or_default()
        };
        if let Some(items) = self.definition_lists.last_mut() {
            items.push(item);
        }
    }
    fn start_term(&mut self) {
        self.open_inlines();
    }
    fn end_term(&mut self) {
        let inlines = self.close_inlines();
        if let Some(item) = self.definitions.last_mut() {
            item.term = inlines;
        }
    }
    fn start_description(&mut self) {
        self.open_inlines();
    }
    fn end_description(&mut self) {
        let inlines = self.close_inlines();
        if let Some(item) = self.definitions.last_mut() {
            item.desc = inlines;
        }
    }
    fn start_table(&mut self) {
        self.tables.push(Vec::new());
    }
    fn end_table(&mut self, span: Span) {
        let rows = self.tables.pop().unwrap_or_default();
        self.block(Block::Table { rows, span });
    }
    fn start_row(&mut self) {
        self.rows.push(Vec::new());
    }
    fn end_row(&mut self, span: Span) {
        let cells = self.rows.pop().unwrap_or_default();
        if let Some(rows) = self.tables.last_mut() {
            rows.push(TableRow { cells, span });
        }
    }
    fn start_cell(&mut self, _format: CellFormat) {
        self.open_inlines();
        self.blocks.push(Vec::new());
    }
    fn end_cell(&mut self, format: CellFormat, span: Span) {
        let cell = TableCell {
            inlines: self.close_inlines(),
            children: self.close_blocks(),
            is_header: format.is_header,
            align: format.align,
            colspan: format.colspan,
            continues_above: format.continues_above,
            span,
        };
        if let Some(cells) = self.rows.last_mut() {
            cells.push(cell);
        }
    }
    fn start_quote(&mut self, attrs: Cow<'a, str>) {
        self.quotes.push(attrs.into_owned());
        self.blocks.push(Vec::new());
    }
    fn end_quote(&mut self, span: Span) {
        let children = self.close_blocks();
        let attrs = self.quotes.pop().unwrap_or_default();
        self.block(Block::Blockquote {
            attrs,
            children,
            span,
        });
    }
    fn code_block(&mut self, content: Cow<'a, str>, tag: CodeTag, attrs: Cow<'a, str>, span: Span) {
        self.block(Block::CodeBlock {
            content: content.into_owned(),
            tag,
            attrs: attrs.into_owned(),
            span,
        });
    }
    fn literal(&mut self, content: Cow<'a, str>, attrs: Cow<'a, str>, span: Span) {
        self.block(Block::Literal {
            content: content.into_owned(),
            attrs: attrs.into_owned(),
            span,
        });
    }
    fn comment(&mut self, content: Cow<'a, str>, span: Span) {
        let content = content.into_owned();
        self.block(Block::Comment { content, span });
    }
    fn rule(&mut self, html: bool, span: Span) {
        self.block(Block::HorizontalRule { html, span });
    }
    fn raw_block(&mut self, content: Cow<'a, str>, span: Span) {
        let content = content.into_owned();
        self.block(Block::RawBlock { content, span });
    }

    fn start_span(&mut self, _kind: SpanKind) {
        self.open_inlines();
    }
    fn end_span(&mut self, kind: SpanKind, span: Span) {
        let children = self.close_inlines();
        self.inline(match kind {
            SpanKind::Bold => Inline::Bold(children, span),
            SpanKind::Italic => Inline::Italic(children, span),
            SpanKind::BoldItalic => Inline::BoldItalic(children, span),
            SpanKind::Strikethrough => Inline::Strikethrough(children, span),
            SpanKind::Superscript => Inline::Superscript(children, span),
            SpanKind::Subscript => Inline::Subscript(children, span),
            SpanKind::Underline => Inline::Underline(children, span),
        });
    }
    fn start_element(&mut self, _tag: Cow<'a, str>, _attrs: Cow<'a, str>) {
        self.open_inlines();
    }
    fn end_element(&mut self, tag: Cow<'a, str>, attrs: Cow<'a, str>, span: Span) {
        let children = self.close_inlines();
        self.inline(Inline::Element {
            tag: tag.into_owned(),
            attrs: attrs.into_owned(),
            children,
            span,
        });
    }
    fn start_link(&mut self, _url: Cow<'a, str>) {
        self.open_inlines();
    }
    fn end_link(&mut self, url: Cow<'a, str>, span: Span) {
        let label = self.close_inlines();
        let url = url.into_owned();
        self.inline(Inline::Link { url, label, span });
    }
    fn text(&mut self, text: Cow<'a, str>, span: Span) {
        self.inline(Inline::Text(text.into_owned(), span));
    }
    fn escape(&mut self, source: Cow<'a, str>, text: Cow<'a, str>, span: Span) {
        self.inline(Inline::Escape {
            source: source.into_owned(),
            text: text.into_owned(),
            span,
        });
    }
    fn soft_break(&mut self, span: Span) {
        self.inline(Inline::SoftBreak { span });
    }
    fn line_break(&mut self, html: bool, span: Span) {
        self.inline(Inline::LineBreak { html, span });
    }
    fn code(&mut self, source: Cow<'a, str>, span: Span) {
        self.inline(Inline::Code(source.into_owned(), span));
    }
    fn bold_code(&mut self, source: Cow<'a, str>, span: Span) {
        self.inline(Inline::BoldCode(source.into_owned(), span));
    }
    fn verbatim(&mut self, content: Cow<'a, str>, tag: CodeTag, attrs: Cow<'a, str>, span: Span) {
        self.inline(Inline::Verbatim {
            content: content.into_owned(),
            tag,
            attrs: attrs.into_owned(),
            span,
        });
    }
    fn autolink(&mut self, url: Cow<'a, str>, email: bool, span: Span) {
        let url = url.into_owned();
        self.inline(Inline::Autolink { url, email, span });
    }
    fn image(&mut self, url: String, alt: String, attrs: Vec<(String, String)>, span: Span) {
        self.inline(Inline::Image {
            url,
            alt,
            attrs,
            span,
        });
    }
    fn raw_inline(&mut self, content: Cow<'a, str>, span: Span) {
        let content = content.into_owned();
        self.inline(Inline::RawInline { content, span });
    }
    fn html(&mut self, content: Cow<'a, str>, span: Span) {
        let content = content.into_owned();
        self.inline(Inline::Html { content, span });
    }
    fn wiki_word(&mut self, word: Cow<'a, str>, span: Span) {
        let word = word.into_owned();
        self.inline(Inline::WikiWord { word, span });
    }
    fn anchor(&mut self, name: Cow<'a, str>, span: Span) {
        let name = name.into_owned();
        self.inline(Inline::Anchor { name, span });
    }

    fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(input: &str) -> Vec<Block> {
        parse(input).0.strip_spans().blocks
    }

    #[test]
    fn raw_elements_start_anywhere() {
        let list = blocks("   * Ex: <verbatim>\nint *a* b;\n\n| x |\n</verbatim>\n");
        let [Block::List { items, .. }] = &list[..] else {
            panic!("{list:?}");
        };
        assert!(matches!(&items[0].inlines[..],
            [Inline::Text(..), Inline::Verbatim { content, .. }]
                if content == "int *a* b;\n\n| x |"));
        assert_eq!(blocks("a <pre>\n*b*\n\nc</pre>").len(), 1);
        assert_eq!(blocks("<script>\n a\n\n *b*\n</script>").len(), 1);
    }

    #[test]
    fn comments_and_variables_contain_blank_lines() {
        assert_eq!(blocks("text <!-- a\n\nb --> c").len(), 1);
        assert_eq!(
            blocks("%SEARCH{\"x\"\n\nformat=\"| y |\"\n}%\n"),
            [Block::RawBlock {
                content: "%SEARCH{\"x\"\n\nformat=\"| y |\"\n}%".into(),
                span: Span::NONE
            }]
        );
    }

    #[test]
    fn unfinished_constructs_are_reported() {
        let code = |input: &str| parse(input).1.first().map(|d| d.code);
        assert_eq!(code("a %A{ b"), Some("twiki::unclosed-variable"));
        assert_eq!(code("| a |>> b"), Some("twiki::unclosed-cell"));
        assert_eq!(code("a <!-- b"), Some("twiki::unclosed-tag"));
        assert_eq!(code("a <verbatim> b"), Some("twiki::unclosed-tag"));
        let far = format!("%A{{\n{}}}%\n", "line\n\n".repeat(20_000));
        assert_eq!(code(&far), Some("twiki::unclosed-variable"));
    }

    #[test]
    fn multi_line_cells_hold_blocks() {
        let table = blocks("| a |>>\n   * b\n\n| c |\n<<|\n| d |\n");
        let [Block::Table { rows, .. }] = &table[..] else {
            panic!("{table:?}");
        };
        assert_eq!(rows.len(), 2);
        assert!(matches!(
            &rows[0].cells[1].children[..],
            [Block::List { .. }, Block::Table { .. }]
        ));
    }

    #[test]
    fn html_headings_and_heading_markers() {
        assert!(matches!(
            &blocks("<h2>T</h2>")[..],
            [Block::Heading {
                level: 2,
                html: true,
                ..
            }]
        ));
        assert!(matches!(
            &blocks("---+ !! T")[..],
            [Block::Heading { no_toc: true, inlines, .. }] if inlines.len() == 1
        ));
    }
}
