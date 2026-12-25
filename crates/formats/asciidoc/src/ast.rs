//! AsciiDoc AST types.

pub use rescribe_format_api::{Diagnostic, Severity, Span};
use std::collections::HashMap;
use std::sync::Arc;

/// A parsed AsciiDoc document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AsciiDoc {
    pub blocks: Vec<Block>,
    pub span: Span,
}

impl AsciiDoc {
    /// Return a copy of this document with all spans zeroed.
    pub fn strip_spans(&self) -> Self {
        let mut doc = self.clone();
        doc.span = Span::NONE;
        clear_blocks(&mut doc.blocks);
        doc
    }

    /// The document attributes in effect at the end of the document: each
    /// name's last [`Block::Attribute`] entry, without the names that entry unset.
    pub fn attributes(&self) -> HashMap<String, String> {
        fn collect(blocks: &[Block], out: &mut HashMap<String, String>) {
            for block in blocks {
                match block {
                    Block::Attribute { name, value, .. } => match value {
                        Some(value) => {
                            out.insert(name.clone(), value.clone());
                        }
                        None => {
                            out.remove(name);
                        }
                    },
                    Block::Blockquote { children, .. } | Block::Div { children, .. } => {
                        collect(children, out)
                    }
                    Block::List { items, .. } => {
                        for item in items {
                            collect(&item.blocks, out);
                        }
                    }
                    Block::DefinitionList { items, .. } => {
                        for desc in items.iter().filter_map(|item| item.desc.as_ref()) {
                            collect(&desc.blocks, out);
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut out = HashMap::new();
        collect(&self.blocks, &mut out);
        out
    }
}

// ── Block metadata ────────────────────────────────────────────────────────────

/// The metadata lines above a block (`.Title`, `[style#id.role%option,…]`,
/// `[[id]]`), or `None` when there are none.
///
/// Attributes that a block variant has a field for (language, attribution,
/// admonition kind, math flavor) are in that field and not repeated here.
pub type Attrs = Option<Box<BlockAttrs>>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlockAttrs {
    /// Source of the `.Title` line; [`crate::parse_inline_content`] parses it.
    pub title: Option<String>,
    /// First positional attribute, without its `#id.role%option` shorthand.
    pub style: Option<String>,
    pub id: Option<String>,
    pub roles: Vec<String>,
    pub options: Vec<String>,
    /// Positional and named attributes that have no field above.
    pub rest: AttrList,
}

impl BlockAttrs {
    pub fn is_empty(&self) -> bool {
        self == &BlockAttrs::default()
    }

    pub fn has_option(&self, option: &str) -> bool {
        self.options.iter().any(|o| o == option)
    }
}

/// Attributes inside a macro's brackets or a block attribute line.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AttrList {
    pub positional: Vec<String>,
    pub named: Vec<(String, String)>,
}

impl AttrList {
    pub fn is_empty(&self) -> bool {
        self.positional.is_empty() && self.named.is_empty()
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.named
            .iter()
            .rev()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub(crate) fn take(&mut self, name: &str) -> Option<String> {
        let at = self.named.iter().rposition(|(key, _)| key == name)?;
        Some(self.named.remove(at).1)
    }
}

/// How the extent of a block is marked in the source.
#[derive(Debug, Clone, PartialEq)]
pub enum BlockForm {
    /// Between two delimiter lines, e.g. `----` or `====`.
    Delimited(String),
    /// A paragraph turned into this block by its style, e.g. `[quote]`.
    Paragraph,
    /// A paragraph with a prefix: `NOTE: ` or `// `.
    Prefixed,
    /// A literal paragraph; the string is the indentation all its lines share.
    Indented(String),
    /// A Markdown quote: every line starts with `>`.
    Markdown,
    /// A paragraph between double quotes, with a `-- ` line for the attribution.
    Quoted,
}

// ── Block ─────────────────────────────────────────────────────────────────────

/// Block-level element.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Paragraph {
        inlines: Vec<Inline>,
        attrs: Attrs,
        span: Span,
    },
    /// `level` is the number of marker characters: 1 for `= Title`.
    Heading {
        level: usize,
        inlines: Vec<Inline>,
        marker: HeadingMarker,
        attrs: Attrs,
        span: Span,
    },
    /// The line after the document title.
    Author {
        text: String,
        span: Span,
    },
    /// The line after the author line.
    Revision {
        text: String,
        span: Span,
    },
    /// Listing, source or literal block. Callout marks stay in `content`.
    CodeBlock {
        content: String,
        language: Option<String>,
        /// A literal block rather than a listing.
        literal: bool,
        form: BlockForm,
        attrs: Attrs,
        span: Span,
    },
    Blockquote {
        children: Vec<Block>,
        attribution: Option<String>,
        /// Source of the quote, the attribute after the attribution.
        citation: Option<String>,
        /// Line breaks and spaces in the text are significant.
        verse: bool,
        form: BlockForm,
        attrs: Attrs,
        span: Span,
    },
    List {
        ordered: bool,
        /// Marker of the first item: `*`, `**`, `-`, `.`, `4.`, `a.`, `i)`,
        /// or `<1>` for a callout list.
        marker: String,
        items: Vec<ListItem>,
        attrs: Attrs,
        span: Span,
    },
    DefinitionList {
        /// `::`, `:::`, `::::` or `;;`.
        marker: String,
        items: Vec<DefinitionItem>,
        attrs: Attrs,
        span: Span,
    },
    HorizontalRule {
        marker: String,
        attrs: Attrs,
        span: Span,
    },
    PageBreak {
        attrs: Attrs,
        span: Span,
    },
    /// `image::target[…]`
    Figure {
        image: ImageData,
        attrs: Attrs,
        span: Span,
    },
    /// `video::`, `audio::` or `toc::`; `text` is the source between the brackets.
    Macro {
        name: String,
        target: String,
        text: String,
        attrs: Attrs,
        span: Span,
    },
    /// Example, sidebar, open or admonition block.
    Div {
        kind: DivKind,
        children: Vec<Block>,
        form: BlockForm,
        attrs: Attrs,
        span: Span,
    },
    /// Passthrough block. The parser's `format` is always `html`; `asciidoc`
    /// makes the writer copy `content` to the output.
    RawBlock {
        format: String,
        content: String,
        form: BlockForm,
        attrs: Attrs,
        span: Span,
    },
    MathBlock {
        content: String,
        /// `stem`, `latexmath` or `asciimath`; `None` is written as `stem`.
        flavor: Option<String>,
        form: BlockForm,
        attrs: Attrs,
        span: Span,
    },
    Table {
        rows: Vec<TableRow>,
        /// `|===`, `!===`, `,===` or `:===`, possibly with more `=`.
        delimiter: String,
        attrs: Attrs,
        span: Span,
    },
    Comment {
        text: String,
        form: BlockForm,
        attrs: Attrs,
        span: Span,
    },
    /// Preprocessor directive (`include`, `ifdef`, `ifndef`, `ifeval`,
    /// `endif`). Not evaluated: what a conditional encloses follows as
    /// ordinary blocks.
    Directive {
        name: String,
        target: String,
        text: String,
        span: Span,
    },
    /// Document attribute entry; `value` is `None` for `:!name:`.
    Attribute {
        name: String,
        value: Option<String>,
        span: Span,
    },
    /// Metadata lines with no block after them.
    OrphanAttributes {
        source: String,
        span: Span,
    },
}

impl Block {
    pub fn span(&self) -> Span {
        match self {
            Block::Paragraph { span, .. }
            | Block::Heading { span, .. }
            | Block::Author { span, .. }
            | Block::Revision { span, .. }
            | Block::CodeBlock { span, .. }
            | Block::Blockquote { span, .. }
            | Block::List { span, .. }
            | Block::DefinitionList { span, .. }
            | Block::HorizontalRule { span, .. }
            | Block::PageBreak { span, .. }
            | Block::Figure { span, .. }
            | Block::Macro { span, .. }
            | Block::Div { span, .. }
            | Block::RawBlock { span, .. }
            | Block::MathBlock { span, .. }
            | Block::Table { span, .. }
            | Block::Comment { span, .. }
            | Block::Directive { span, .. }
            | Block::Attribute { span, .. }
            | Block::OrphanAttributes { span, .. } => *span,
        }
    }

    pub(crate) fn span_mut(&mut self) -> &mut Span {
        match self {
            Block::Paragraph { span, .. }
            | Block::Heading { span, .. }
            | Block::Author { span, .. }
            | Block::Revision { span, .. }
            | Block::CodeBlock { span, .. }
            | Block::Blockquote { span, .. }
            | Block::List { span, .. }
            | Block::DefinitionList { span, .. }
            | Block::HorizontalRule { span, .. }
            | Block::PageBreak { span, .. }
            | Block::Figure { span, .. }
            | Block::Macro { span, .. }
            | Block::Div { span, .. }
            | Block::RawBlock { span, .. }
            | Block::MathBlock { span, .. }
            | Block::Table { span, .. }
            | Block::Comment { span, .. }
            | Block::Directive { span, .. }
            | Block::Attribute { span, .. }
            | Block::OrphanAttributes { span, .. } => span,
        }
    }

    /// Return a copy of this block with all spans zeroed.
    pub fn strip_spans(&self) -> Self {
        let mut block = self.clone();
        clear_blocks(std::slice::from_mut(&mut block));
        block
    }
}

fn clear_blocks(blocks: &mut [Block]) {
    for block in blocks {
        *block.span_mut() = Span::NONE;
        match block {
            Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => {
                clear_inlines(inlines)
            }
            Block::Blockquote { children, .. } | Block::Div { children, .. } => {
                clear_blocks(children)
            }
            Block::List { items, .. } => {
                for item in items {
                    item.span = Span::NONE;
                    clear_blocks(&mut item.blocks);
                }
            }
            Block::DefinitionList { items, .. } => {
                for item in items {
                    item.span = Span::NONE;
                    for term in &mut item.terms {
                        term.span = Span::NONE;
                        clear_inlines(&mut term.inlines);
                    }
                    if let Some(desc) = &mut item.desc {
                        desc.span = Span::NONE;
                        clear_blocks(&mut desc.blocks);
                    }
                }
            }
            Block::Table { rows, .. } => {
                for row in rows {
                    row.span = Span::NONE;
                    for cell in &mut row.cells {
                        cell.span = Span::NONE;
                        clear_inlines(&mut cell.inlines);
                        clear_blocks(&mut cell.blocks);
                    }
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum HeadingMarker {
    /// `== Title`
    #[default]
    Equals,
    /// `## Title`
    Hash,
    /// A title line underlined with `=`, `-`, `~`, `^` or `+`.
    Underline,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DivKind {
    Example,
    Sidebar,
    Open,
    /// `NOTE`, `TIP`, `IMPORTANT`, `WARNING` or `CAUTION`.
    Admonition(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ListItem {
    pub blocks: Vec<Block>,
    /// Checklist state (`[x]` or `[ ]`), if the item has one.
    pub checked: Option<bool>,
    pub span: Span,
}

/// Terms and the description they share.
#[derive(Debug, Clone, PartialEq)]
pub struct DefinitionItem {
    pub terms: Vec<DefinitionTerm>,
    pub desc: Option<DefinitionDesc>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DefinitionTerm {
    pub inlines: Vec<Inline>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DefinitionDesc {
    pub blocks: Vec<Block>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableRow {
    pub cells: Vec<TableCell>,
    pub is_header: bool,
    pub span: Span,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TableCell {
    pub spec: CellSpec,
    /// Content of every cell but those with the AsciiDoc style.
    pub inlines: Vec<Inline>,
    /// Content of a cell whose own or column style is `a`.
    pub blocks: Vec<Block>,
    pub span: Span,
}

/// The specifier in front of a cell's separator, e.g. `2.3+^.>s`.
#[derive(Debug, Clone, PartialEq)]
pub struct CellSpec {
    pub colspan: usize,
    pub rowspan: usize,
    /// `<`, `^` or `>`.
    pub halign: Option<char>,
    /// `<`, `^` or `>`.
    pub valign: Option<char>,
    /// `a`, `d`, `e`, `h`, `l`, `m`, `s` or `v`.
    pub style: Option<char>,
}

impl Default for CellSpec {
    fn default() -> Self {
        CellSpec {
            colspan: 1,
            rowspan: 1,
            halign: None,
            valign: None,
            style: None,
        }
    }
}

// ── Inline ────────────────────────────────────────────────────────────────────

/// How formatting is marked.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mark {
    /// Unconstrained: the marker is doubled, as in `**b**old`.
    pub double: bool,
    /// Source between the brackets in front of the marker, as in `[.role]#text#`.
    pub attrs: Option<String>,
}

impl Mark {
    /// Id and roles in `attrs`.
    pub fn id_and_roles(&self) -> (Option<String>, Vec<String>) {
        crate::attrs::mark_attrs(self.attrs.as_deref().unwrap_or(""))
    }

    /// The `attrs` for an id and roles.
    pub fn attrs_for(id: Option<&str>, roles: &[String]) -> Option<String> {
        Some(crate::attrs::mark_source(id, roles)).filter(|attrs| !attrs.is_empty())
    }
}

/// Inline element.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    Text {
        text: String,
        span: Span,
    },
    Strong(Vec<Inline>, Mark, Span),
    Emphasis(Vec<Inline>, Mark, Span),
    Code(Vec<Inline>, Mark, Span),
    Superscript(Vec<Inline>, Mark, Span),
    Subscript(Vec<Inline>, Mark, Span),
    /// `#text#` without attributes.
    Highlight(Vec<Inline>, Mark, Span),
    /// `[.line-through]#text#`; that spelling leaves `Mark::attrs` empty.
    Strikeout(Vec<Inline>, Mark, Span),
    /// `[.underline]#text#`; that spelling leaves `Mark::attrs` empty.
    Underline(Vec<Inline>, Mark, Span),
    /// `[.small-caps]#text#`; that spelling leaves `Mark::attrs` empty.
    SmallCaps(Vec<Inline>, Mark, Span),
    /// `[attrs]#text#` with any other attributes.
    Styled(Vec<Inline>, Mark, Span),
    /// `` "`text`" `` or `` '`text`' ``
    Quoted {
        quote_type: QuoteType,
        children: Vec<Inline>,
        mark: Mark,
        span: Span,
    },
    Link {
        /// Target as written; for cross references the id or `file#id`.
        url: String,
        /// `url` with its attribute references replaced, if it has any.
        resolved: Option<String>,
        /// Empty when the source gives no text.
        children: Vec<Inline>,
        /// Window (`window=_blank`, or a `^` after the text).
        target: Option<String>,
        form: LinkForm,
        attrs: AttrList,
        span: Span,
    },
    Image(ImageData, Span),
    LineBreak {
        span: Span,
    },
    SoftBreak {
        span: Span,
    },
    /// `footnote:id[]`
    FootnoteRef {
        label: String,
        span: Span,
    },
    /// `footnote:[text]` or `footnote:id[text]`
    FootnoteDef {
        label: Option<String>,
        children: Vec<Inline>,
        span: Span,
    },
    MathInline {
        content: String,
        /// `stem`, `latexmath` or `asciimath`; `None` is written as `stem`.
        flavor: Option<String>,
        span: Span,
    },
    /// The parser only produces this inside a passthrough, with format `html`.
    /// The writer copies content of format `asciidoc` to the output.
    RawInline {
        format: String,
        content: String,
        span: Span,
    },
    /// Content exempt from inline parsing.
    Passthrough {
        content: String,
        form: PassForm,
        /// What `content` means after the substitutions of [`PassForm::Macro`];
        /// empty if there are none.
        children: Vec<Inline>,
        span: Span,
    },
    Anchor {
        id: String,
        reftext: Option<String>,
        form: AnchorForm,
        span: Span,
    },
    /// `{name}`, for a name defined at this point of the document. A reference
    /// to an undefined name is text, as Asciidoctor renders it.
    ///
    /// `{counter:name}`, `{counter2:name}` and `{set:name:value}` are not
    /// evaluated; their value is their source.
    AttributeRef {
        name: String,
        value: Arc<str>,
        /// The value as parsed for macros and character replacements, without
        /// spans; empty if it is only text.
        content: Arc<[Inline]>,
        span: Span,
    },
    /// A character replacement: `(C)`, `--`, `...`, `->`, `&amp;`.
    Symbol {
        source: String,
        text: String,
        span: Span,
    },
    /// `((term))` if visible, `(((primary,secondary,tertiary)))` if not.
    IndexTerm {
        terms: Vec<String>,
        visible: bool,
        span: Span,
    },
    /// `kbd`, `btn`, `menu`, `icon`, `indexterm` or `indexterm2`; `text` is
    /// the source between the brackets.
    Macro {
        name: String,
        target: String,
        text: String,
        span: Span,
    },
    /// A `//` line inside a paragraph, including its line end.
    Comment {
        text: String,
        span: Span,
    },
    /// A preprocessor directive line inside a paragraph, including its line end.
    Directive {
        name: String,
        target: String,
        text: String,
        span: Span,
    },
}

impl Inline {
    pub fn span(&self) -> Span {
        match self {
            Inline::Strong(_, _, span)
            | Inline::Emphasis(_, _, span)
            | Inline::Code(_, _, span)
            | Inline::Superscript(_, _, span)
            | Inline::Subscript(_, _, span)
            | Inline::Highlight(_, _, span)
            | Inline::Strikeout(_, _, span)
            | Inline::Underline(_, _, span)
            | Inline::SmallCaps(_, _, span)
            | Inline::Styled(_, _, span)
            | Inline::Image(_, span)
            | Inline::Text { span, .. }
            | Inline::Quoted { span, .. }
            | Inline::Link { span, .. }
            | Inline::LineBreak { span }
            | Inline::SoftBreak { span }
            | Inline::FootnoteRef { span, .. }
            | Inline::FootnoteDef { span, .. }
            | Inline::MathInline { span, .. }
            | Inline::RawInline { span, .. }
            | Inline::Passthrough { span, .. }
            | Inline::Anchor { span, .. }
            | Inline::AttributeRef { span, .. }
            | Inline::Symbol { span, .. }
            | Inline::IndexTerm { span, .. }
            | Inline::Macro { span, .. }
            | Inline::Comment { span, .. }
            | Inline::Directive { span, .. } => *span,
        }
    }

    pub(crate) fn span_mut(&mut self) -> &mut Span {
        match self {
            Inline::Strong(_, _, span)
            | Inline::Emphasis(_, _, span)
            | Inline::Code(_, _, span)
            | Inline::Superscript(_, _, span)
            | Inline::Subscript(_, _, span)
            | Inline::Highlight(_, _, span)
            | Inline::Strikeout(_, _, span)
            | Inline::Underline(_, _, span)
            | Inline::SmallCaps(_, _, span)
            | Inline::Styled(_, _, span)
            | Inline::Image(_, span)
            | Inline::Text { span, .. }
            | Inline::Quoted { span, .. }
            | Inline::Link { span, .. }
            | Inline::LineBreak { span }
            | Inline::SoftBreak { span }
            | Inline::FootnoteRef { span, .. }
            | Inline::FootnoteDef { span, .. }
            | Inline::MathInline { span, .. }
            | Inline::RawInline { span, .. }
            | Inline::Passthrough { span, .. }
            | Inline::Anchor { span, .. }
            | Inline::AttributeRef { span, .. }
            | Inline::Symbol { span, .. }
            | Inline::IndexTerm { span, .. }
            | Inline::Macro { span, .. }
            | Inline::Comment { span, .. }
            | Inline::Directive { span, .. } => span,
        }
    }

    /// The elements inside this one, if it is a container.
    pub fn children(&self) -> &[Inline] {
        match self {
            Inline::Strong(children, ..)
            | Inline::Emphasis(children, ..)
            | Inline::Code(children, ..)
            | Inline::Superscript(children, ..)
            | Inline::Subscript(children, ..)
            | Inline::Highlight(children, ..)
            | Inline::Strikeout(children, ..)
            | Inline::Underline(children, ..)
            | Inline::SmallCaps(children, ..)
            | Inline::Styled(children, ..)
            | Inline::Quoted { children, .. }
            | Inline::Link { children, .. }
            | Inline::FootnoteDef { children, .. }
            | Inline::Passthrough { children, .. } => children,
            _ => &[],
        }
    }

    pub(crate) fn children_mut(&mut self) -> Option<&mut Vec<Inline>> {
        match self {
            Inline::Strong(children, ..)
            | Inline::Emphasis(children, ..)
            | Inline::Code(children, ..)
            | Inline::Superscript(children, ..)
            | Inline::Subscript(children, ..)
            | Inline::Highlight(children, ..)
            | Inline::Strikeout(children, ..)
            | Inline::Underline(children, ..)
            | Inline::SmallCaps(children, ..)
            | Inline::Styled(children, ..)
            | Inline::Quoted { children, .. }
            | Inline::Link { children, .. }
            | Inline::FootnoteDef { children, .. }
            | Inline::Passthrough { children, .. } => Some(children),
            _ => None,
        }
    }

    /// Return a copy of this element with all spans zeroed.
    pub fn strip_spans(&self) -> Self {
        let mut inline = self.clone();
        clear_inlines(std::slice::from_mut(&mut inline));
        inline
    }
}

fn clear_inlines(inlines: &mut [Inline]) {
    for inline in inlines {
        *inline.span_mut() = Span::NONE;
        if let Some(children) = inline.children_mut() {
            clear_inlines(children);
        }
    }
}

/// An image macro's target and attributes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImageData {
    pub url: String,
    /// `url` with its attribute references replaced, if it has any.
    pub resolved: Option<String>,
    pub alt: Option<String>,
    pub width: Option<String>,
    pub height: Option<String>,
    /// Attributes other than alt, width and height.
    pub attrs: AttrList,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum QuoteType {
    Single,
    Double,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LinkForm {
    /// `link:target[text]`
    Macro,
    /// `https://example.org[text]`
    Url,
    /// `https://example.org`
    Bare,
    /// `<https://example.org>`
    Angle,
    /// `mailto:address[text]`; `url` is the address.
    Mailto,
    /// `user@example.org`; `url` is the address.
    Email,
    /// `<<id,text>>`
    Xref,
    /// `xref:id[text]`
    XrefMacro,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PassForm {
    /// `+text+`: literal text.
    Plus,
    /// `++text++`: literal text.
    DoublePlus,
    /// `$$text$$`: literal text.
    Dollars,
    /// `+++text+++`: raw output.
    TriplePlus,
    /// `pass:subs[text]`: raw output after the named substitutions.
    Macro(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AnchorForm {
    /// `[[id]]`
    Brackets,
    /// `[[[id]]]`, a bibliography entry
    Bibliography,
    /// `anchor:id[]`
    Macro,
}

// ── Source ────────────────────────────────────────────────────────────────────

impl Block {
    /// Source of a block macro, directive or orphaned attribute lines; `None`
    /// for other blocks.
    pub fn source(&self) -> Option<String> {
        match self {
            Block::Macro {
                name, target, text, ..
            }
            | Block::Directive {
                name, target, text, ..
            } => Some(macro_source(name, "::", target, text)),
            Block::OrphanAttributes { source, .. } => Some(source.clone()),
            _ => None,
        }
    }
}

impl Inline {
    /// Source of an element that stands for other text or for none; `None` for
    /// text and for markup around content.
    pub fn source(&self) -> Option<String> {
        match self {
            Inline::Symbol { source, .. } => Some(source.clone()),
            Inline::AttributeRef { name, .. } => Some(format!("{{{name}}}")),
            Inline::Passthrough { content, form, .. } => Some(passthrough_source(content, form)),
            Inline::IndexTerm { terms, visible, .. } => Some(index_term_source(terms, *visible)),
            Inline::Macro {
                name, target, text, ..
            } => Some(macro_source(name, ":", target, text)),
            Inline::Directive {
                name, target, text, ..
            } => Some(macro_source(name, "::", target, text)),
            _ => None,
        }
    }
}

pub(crate) fn macro_source(name: &str, colons: &str, target: &str, text: &str) -> String {
    format!("{name}{colons}{target}[{text}]")
}

pub(crate) fn index_term_source(terms: &[String], visible: bool) -> String {
    let terms = terms.join(",");
    if visible {
        format!("(({terms}))")
    } else {
        format!("((({terms})))")
    }
}

pub(crate) fn passthrough_source(content: &str, form: &PassForm) -> String {
    match form {
        PassForm::Plus => format!("+{content}+"),
        PassForm::DoublePlus => format!("++{content}++"),
        PassForm::Dollars => format!("$${content}$$"),
        PassForm::TriplePlus => format!("+++{content}+++"),
        PassForm::Macro(subs) => format!("pass:{subs}[{}]", content.replace(']', "\\]")),
    }
}
