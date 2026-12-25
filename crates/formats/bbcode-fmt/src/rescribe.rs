//! AST↔`rescribe::Document` translation for BBCode.
//!
//! # Mapping
//!
//! Most blocks and inlines map onto a standard node kind. The rest:
//!
//! | BBCode | IR |
//! |---|---|
//! | quote author | `bbcode:author` on `blockquote` |
//! | `[list type= start=]` | `ordered`, `list_style` (CSS name, unless decimal), `start` |
//! | `[td colspan= rowspan= align=]` | `colspan`, `rowspan`, `style:align` |
//! | `[center]`, `[left]`, `[right]` | `div` with `style:align` |
//! | `[spoiler=title]` | `div` with `bbcode:spoiler`, `bbcode:spoiler-title` |
//! | `[pre]` | `code_block` with `bbcode:pre` |
//! | `[indent]` | `blockquote` with `bbcode:indent` |
//! | `[noparse]` | `text` with `bbcode:tag` |
//! | `[url title=]`, `[img alt= title=]` | `title`, `alt` |
//! | image size | `bbcode:width`, `bbcode:height` |
//! | `[youtube]`, `[video]`, `[media]` | `link` with `bbcode:tag` |
//! | `[highlight]`, `[thread]`, … | `span` with `bbcode:tag` |
//! | `[size=…]` | `style:size`, as written: a bare number has no known unit |
//! | blank lines beyond one | `bbcode:blank-lines-before` on the next block, or `bbcode:blank-lines-after` on the parent |
//!
//! Where the writer would choose another tag for a node than the source has,
//! `bbcode:tag` holds the name (if it is an alias) and `bbcode:attributes` what
//! follows the name, such as `=Bob post_id=1`. They are used only as long as
//! they agree with the other properties.
//!
//! The only paragraph of a list item or cell is left out, so that its inlines
//! are direct children.

use crate::Tag;
use rescribe_std::prop;

const AUTHOR: &str = "bbcode:author";
const TAG: &str = "bbcode:tag";
const ATTRIBUTES: &str = "bbcode:attributes";
const SPOILER: &str = "bbcode:spoiler";
const SPOILER_TITLE: &str = "bbcode:spoiler-title";
const PRE: &str = "bbcode:pre";
const INDENT: &str = "bbcode:indent";
const WIDTH: &str = "bbcode:width";
const HEIGHT: &str = "bbcode:height";
const END_TAG: &str = "bbcode:end-tag";
const BLANK_BEFORE: &str = "bbcode:blank-lines-before";
const BLANK_AFTER: &str = "bbcode:blank-lines-after";

const LIST_TYPES: [(&str, &str); 5] = [
    ("1", "decimal"),
    ("a", "lower-alpha"),
    ("A", "upper-alpha"),
    ("i", "lower-roman"),
    ("I", "upper-roman"),
];

// ── What tags mean ────────────────────────────────────────────────────────────
//
// For each node with arguments: its meaning, read from any form of the tag,
// and the tag the writer makes from it.

fn tag_with(value: Option<&str>) -> Tag {
    value.map(Tag::with_value).unwrap_or_default()
}

fn number(tag: &Tag, name: &str) -> Option<i64> {
    tag.attribute(name)?.parse().ok()
}

#[derive(Default, PartialEq)]
struct List {
    ordered: bool,
    style: Option<String>,
    start: Option<i64>,
}

impl List {
    fn of(tag: &Tag) -> Self {
        let style = tag
            .argument("type")
            .filter(|t| !matches!(*t, "1" | "decimal"));
        let style = style.map(|t| {
            let known = LIST_TYPES.iter().find(|(short, _)| *short == t);
            known.map_or(t, |(_, name)| name).to_owned()
        });
        List {
            ordered: tag.is_ordered_list(),
            style,
            start: number(tag, prop::START),
        }
    }

    fn tag(&self) -> Tag {
        let style = match self.style.as_deref() {
            None => self.ordered.then_some("1"),
            Some(style) => {
                let known = LIST_TYPES.iter().find(|(_, name)| *name == style);
                Some(known.map_or(style, |(short, _)| short))
            }
        };
        let tag = tag_with(style);
        match self.start {
            Some(start) => tag.with_attribute(prop::START, start.to_string()),
            None => tag,
        }
    }
}

#[derive(Default, PartialEq)]
struct Cell {
    colspan: Option<i64>,
    rowspan: Option<i64>,
    align: Option<String>,
}

impl Cell {
    fn of(tag: &Tag) -> Self {
        let span = |name| number(tag, name).filter(|n| *n != 1);
        Cell {
            colspan: span(prop::COLSPAN),
            rowspan: span(prop::ROWSPAN),
            align: tag.attribute(prop::ALIGN).map(str::to_ascii_lowercase),
        }
    }

    fn tag(&self) -> Tag {
        let mut tag = Tag::default();
        for (name, span) in [(prop::COLSPAN, self.colspan), (prop::ROWSPAN, self.rowspan)] {
            if let Some(span) = span {
                tag = tag.with_attribute(name, span.to_string());
            }
        }
        match &self.align {
            Some(align) => tag.with_attribute(prop::ALIGN, align),
            None => tag,
        }
    }
}

#[derive(Default, PartialEq)]
struct Image {
    width: Option<i64>,
    height: Option<i64>,
    alt: Option<String>,
    title: Option<String>,
}

impl Image {
    fn of(tag: &Tag) -> Self {
        let (width, height) = tag.image_size();
        let text = |name| tag.attribute(name).filter(|s| !s.is_empty());
        Image {
            width: width.map(i64::from),
            height: height.map(i64::from),
            alt: text(prop::ALT).map(str::to_owned),
            title: text(prop::TITLE).map(str::to_owned),
        }
    }

    fn tag(&self) -> Tag {
        let mut tag = Tag::default();
        for (name, size) in [("width", self.width), ("height", self.height)] {
            if let Some(size) = size {
                tag = tag.with_attribute(name, size.to_string());
            }
        }
        for (name, text) in [(prop::ALT, &self.alt), (prop::TITLE, &self.title)] {
            if let Some(text) = text {
                tag = tag.with_attribute(name, text);
            }
        }
        tag
    }
}

/// The tag of a link; `target` is `None` if the content is the target.
fn link_tag(target: Option<&str>, title: Option<&str>) -> Tag {
    let tag = tag_with(target);
    match title {
        Some(title) => tag.with_attribute(prop::TITLE, title),
        None => tag,
    }
}

fn media_url(name: &str, content: &str) -> String {
    if name == "youtube" && !content.contains("://") {
        format!("https://www.youtube.com/watch?v={content}")
    } else {
        content.to_owned()
    }
}

#[cfg(feature = "reader-ast")]
mod read {
    use super::*;
    use crate::syntax::fits_as_content;
    use crate::{AlignKind, Block, Inline, Severity, Span};
    use rescribe_core::{
        ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, WarningKind,
    };
    use rescribe_std::node;

    /// Parse BBCode markup into a document.
    pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
        parse_with_options(input, &ParseOptions::default())
    }

    /// Parse BBCode markup with options.
    pub fn parse_with_options(
        input: &str,
        _options: &ParseOptions,
    ) -> Result<ConversionResult<Document>, ParseError> {
        let (doc, diagnostics) = crate::parse(input);
        let mut reader = Reader::default();
        let content = reader.with_blocks(Node::new(node::DOCUMENT), &doc.blocks);
        let document = Document {
            content,
            resources: Default::default(),
            metadata: Default::default(),
            source: None,
        };
        let mut warnings: Vec<_> = diagnostics
            .into_iter()
            .map(|d| {
                let severity = match d.severity {
                    Severity::Info => rescribe_core::Severity::Info,
                    _ => rescribe_core::Severity::Minor,
                };
                FidelityWarning::new(
                    severity,
                    WarningKind::Simplified(d.code.to_string()),
                    d.message,
                )
                .at(ir_span(d.span))
            })
            .collect();
        warnings.extend(reader.size_without_unit.map(|span| {
            FidelityWarning::new(
                rescribe_core::Severity::Minor,
                WarningKind::Simplified("bbcode::size-without-unit".to_owned()),
                "font sizes without a unit: phpBB takes them as percentages, vBulletin as steps",
            )
            .at(ir_span(span))
        }));
        Ok(ConversionResult::with_warnings(document, warnings))
    }

    fn ir_span(span: Span) -> rescribe_core::Span {
        rescribe_core::Span {
            start: span.start,
            end: span.end,
        }
    }

    fn opt(node: Node, key: &str, value: Option<impl Into<rescribe_core::PropValue>>) -> Node {
        match value {
            Some(value) => node.prop(key, value),
            None => node,
        }
    }

    /// Record how the tag was written, unless the writer writes it like that
    /// anyway.
    fn source(node: Node, tag: &Tag, canonical: &Tag) -> Node {
        if tag == canonical {
            return node;
        }
        let arguments = tag.arguments();
        let alias = tag.alias.as_deref();
        let needed = !arguments.is_empty() || alias.is_none();
        opt(
            opt(node, TAG, alias),
            ATTRIBUTES,
            needed.then_some(arguments),
        )
    }

    fn plain(kind: &str, tag: &Tag) -> Node {
        source(Node::new(kind), tag, &Tag::default())
    }

    fn leaf(kind: &str, content: &str) -> Node {
        Node::new(kind).prop(prop::CONTENT, content)
    }

    #[derive(Default)]
    struct Reader {
        /// The first `[size]` whose value is just a number.
        size_without_unit: Option<Span>,
    }

    impl Reader {
        fn with_blocks(&mut self, parent: Node, blocks: &[Block]) -> Node {
            let mut children = Vec::new();
            let mut blank = 0;
            for block in blocks {
                if let Block::BlankLines { count, .. } = block {
                    blank += count;
                    continue;
                }
                let node = self.block(block);
                let before = (blank > 0).then_some(blank as i64);
                children.push(opt(node, BLANK_BEFORE, before));
                blank = 0;
            }
            let after = (blank > 0).then_some(blank as i64);
            opt(parent.children(children), BLANK_AFTER, after)
        }

        fn inlines(&mut self, inlines: &[Inline]) -> Vec<Node> {
            inlines.iter().map(|inline| self.inline(inline)).collect()
        }

        /// Add the children of a list item or cell.
        fn with_compact(&mut self, parent: Node, children: &[Block]) -> Node {
            match children {
                [Block::Paragraph { inlines, .. }, rest @ ..]
                    if !rest.iter().any(|b| matches!(b, Block::Paragraph { .. })) =>
                {
                    let parent = parent.children(self.inlines(inlines));
                    self.with_blocks(parent, rest)
                }
                _ => self.with_blocks(parent, children),
            }
        }

        fn block(&mut self, block: &Block) -> Node {
            let (node, span) = match block {
                Block::Paragraph { inlines, span } => (
                    Node::new(node::PARAGRAPH).children(self.inlines(inlines)),
                    span,
                ),
                // Turned into a property by `with_blocks`.
                Block::BlankLines { span, .. } => (Node::new(node::PARAGRAPH), span),
                Block::CodeBlock { tag, content, span } => {
                    let language = tag.language();
                    let n = opt(leaf(node::CODE_BLOCK, content), prop::LANGUAGE, language);
                    (source(n, tag, &tag_with(language)), span)
                }
                Block::Preformatted { tag, content, span } => {
                    let n = leaf(node::CODE_BLOCK, content).prop(PRE, true);
                    (source(n, tag, &Tag::default()), span)
                }
                Block::Blockquote {
                    tag,
                    children,
                    span,
                } => {
                    let author = tag.quote_author();
                    let n = opt(Node::new(node::BLOCKQUOTE), AUTHOR, author);
                    let n = source(n, tag, &tag_with(author));
                    (self.with_blocks(n, children), span)
                }
                Block::List { tag, items, span } => {
                    let list = List::of(tag);
                    let mut n = Node::new(node::LIST).prop(prop::ORDERED, list.ordered);
                    n = source(n, tag, &list.tag());
                    n = opt(n, prop::LIST_STYLE, list.style);
                    n = opt(n, prop::START, list.start);
                    let items = items.iter().map(|item| {
                        let n = plain(node::LIST_ITEM, &item.tag);
                        self.with_compact(n, &item.children)
                            .span(ir_span(item.span))
                    });
                    (n.children(items), span)
                }
                Block::Table { tag, rows, span } => {
                    let rows = rows.iter().map(|row| {
                        let cells = row.cells.iter().map(|cell| self.cell(cell));
                        plain(node::TABLE_ROW, &row.tag)
                            .children(cells)
                            .span(ir_span(row.span))
                    });
                    (plain(node::TABLE, tag).children(rows), span)
                }
                Block::HorizontalRule {
                    tag,
                    has_end_tag,
                    span,
                } => {
                    let n = plain(node::HORIZONTAL_RULE, tag);
                    (opt(n, END_TAG, has_end_tag.then_some(true)), span)
                }
                Block::Heading {
                    level,
                    tag,
                    children,
                    span,
                } => (
                    plain(node::HEADING, tag)
                        .prop(prop::LEVEL, i64::from(*level))
                        .children(self.inlines(children)),
                    span,
                ),
                Block::Alignment {
                    kind,
                    tag,
                    children,
                    span,
                } => {
                    let align = match kind {
                        AlignKind::Center => "center",
                        AlignKind::Left => "left",
                        AlignKind::Right => "right",
                    };
                    let n = plain(node::DIV, tag).prop(prop::STYLE_ALIGN, align);
                    (self.with_blocks(n, children), span)
                }
                Block::Spoiler {
                    tag,
                    children,
                    span,
                } => {
                    let title = tag.argument("title");
                    let n = Node::new(node::DIV).prop(SPOILER, true);
                    let n = source(opt(n, SPOILER_TITLE, title), tag, &tag_with(title));
                    (self.with_blocks(n, children), span)
                }
                Block::Indent {
                    tag,
                    children,
                    span,
                } => {
                    let n = plain(node::BLOCKQUOTE, tag).prop(INDENT, true);
                    (self.with_blocks(n, children), span)
                }
            };
            node.span(ir_span(*span))
        }

        fn cell(&mut self, cell: &crate::TableCell) -> Node {
            let kind = if cell.is_header {
                node::TABLE_HEADER
            } else {
                node::TABLE_CELL
            };
            let mut n = source(Node::new(kind), &cell.tag, &Cell::of(&cell.tag).tag());
            for name in [prop::COLSPAN, prop::ROWSPAN] {
                n = opt(n, name, number(&cell.tag, name));
            }
            n = opt(n, prop::STYLE_ALIGN, Cell::of(&cell.tag).align);
            self.with_compact(n, &cell.children)
                .span(ir_span(cell.span))
        }

        fn inline(&mut self, inline: &Inline) -> Node {
            let (kind, tag, children, span) = match inline {
                Inline::Bold {
                    tag,
                    children,
                    span,
                } => (node::STRONG, tag, children, span),
                Inline::Italic {
                    tag,
                    children,
                    span,
                } => (node::EMPHASIS, tag, children, span),
                Inline::Underline {
                    tag,
                    children,
                    span,
                } => (node::UNDERLINE, tag, children, span),
                Inline::Strikethrough {
                    tag,
                    children,
                    span,
                } => (node::STRIKEOUT, tag, children, span),
                Inline::Subscript {
                    tag,
                    children,
                    span,
                } => (node::SUBSCRIPT, tag, children, span),
                Inline::Superscript {
                    tag,
                    children,
                    span,
                } => (node::SUPERSCRIPT, tag, children, span),
                _ => return self.other_inline(inline),
            };
            plain(kind, tag)
                .children(self.inlines(children))
                .span(ir_span(*span))
        }

        fn other_inline(&mut self, inline: &Inline) -> Node {
            let (node, span) = match inline {
                Inline::Bold { span, .. }
                | Inline::Italic { span, .. }
                | Inline::Underline { span, .. }
                | Inline::Strikethrough { span, .. }
                | Inline::Subscript { span, .. }
                | Inline::Superscript { span, .. } => (self.inline(inline), span),
                Inline::Text(s, span) => (leaf(node::TEXT, s), span),
                Inline::LineBreak(span) => (Node::new(node::LINE_BREAK), span),
                Inline::Code { tag, content, span } => (
                    source(leaf(node::CODE, content), tag, &Tag::default()),
                    span,
                ),
                Inline::Noparse { tag, content, span } => {
                    let n = leaf(node::TEXT, content);
                    let n = source(n, tag, &Tag::default());
                    let name = tag.alias.as_deref().unwrap_or("noparse");
                    (n.prop(TAG, name), span)
                }
                Inline::BareLink { tag, url, span } => {
                    let title = tag.attribute(prop::TITLE);
                    let n = Node::new(node::LINK).prop(prop::URL, url.clone());
                    let n = source(opt(n, prop::TITLE, title), tag, &link_tag(None, title));
                    (n.child(leaf(node::TEXT, url)), span)
                }
                Inline::BareEmail { tag, addr, span } => {
                    let title = tag.attribute(prop::TITLE);
                    let n = Node::new(node::LINK).prop(prop::URL, format!("mailto:{addr}"));
                    let n = source(opt(n, prop::TITLE, title), tag, &link_tag(None, title));
                    (n.child(leaf(node::TEXT, addr)), span)
                }
                Inline::Link {
                    tag,
                    children,
                    span,
                } => {
                    let url = tag.argument("url").unwrap_or_default();
                    (self.link(url.to_owned(), "url", url, tag, children), span)
                }
                Inline::Email {
                    tag,
                    children,
                    span,
                } => {
                    let addr = tag.argument("email").unwrap_or_default();
                    let url = format!("mailto:{addr}");
                    (self.link(url, "email", addr, tag, children), span)
                }
                Inline::Image { tag, url, span } => {
                    let image = Image::of(tag);
                    let url = url.as_deref().or(tag.image_source()).unwrap_or_default();
                    let mut n = Node::new(node::IMAGE).prop(prop::URL, url);
                    n = source(n, tag, &image.tag());
                    n = opt(n, WIDTH, image.width);
                    n = opt(n, HEIGHT, image.height);
                    for name in [prop::ALT, prop::TITLE] {
                        n = opt(n, name, tag.attribute(name));
                    }
                    (n, span)
                }
                Inline::Media {
                    name,
                    tag,
                    content,
                    span,
                } => {
                    let n = Node::new(node::LINK).prop(prop::URL, media_url(name, content));
                    let n = source(n, tag, &Tag::default()).prop(TAG, name.as_ref());
                    (n.child(leaf(node::TEXT, content)), span)
                }
                Inline::Color {
                    tag,
                    children,
                    span,
                } => (
                    self.styled(prop::STYLE_COLOR, tag.argument("color"), tag, children),
                    span,
                ),
                Inline::Size {
                    tag,
                    children,
                    span,
                } => {
                    let size = tag.argument("size");
                    if size.is_some_and(|size| size.parse::<f64>().is_ok()) {
                        self.size_without_unit.get_or_insert(*span);
                    }
                    (self.styled(prop::STYLE_SIZE, size, tag, children), span)
                }
                Inline::Font {
                    tag,
                    children,
                    span,
                } => (
                    self.styled(prop::STYLE_FONT, tag.argument("font"), tag, children),
                    span,
                ),
                Inline::Span {
                    name,
                    tag,
                    children,
                    span,
                } => (
                    plain(node::SPAN, tag)
                        .prop(TAG, name.as_ref())
                        .children(self.inlines(children)),
                    span,
                ),
            };
            node.span(ir_span(*span))
        }

        /// A link with its target in the tag.
        fn link(
            &mut self,
            url: String,
            name: &str,
            target: &str,
            tag: &Tag,
            children: &[Inline],
        ) -> Node {
            let title = tag.attribute(prop::TITLE);
            let is_bare = matches!(children, [Inline::Text(text, _)] if text == target)
                && fits_as_content(target, name);
            let canonical = link_tag((!is_bare).then_some(target), title);
            let n = Node::new(node::LINK).prop(prop::URL, url);
            source(opt(n, prop::TITLE, title), tag, &canonical).children(self.inlines(children))
        }

        fn styled(
            &mut self,
            key: &str,
            value: Option<&str>,
            tag: &Tag,
            children: &[Inline],
        ) -> Node {
            let n = opt(Node::new(node::SPAN), key, value);
            source(n, tag, &tag_with(value)).children(self.inlines(children))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn nested_list_is_a_child_of_its_item() {
            let result = parse("[list][*]a[list][*]b[/list][/list]").unwrap();
            assert!(result.warnings.is_empty());
            let item = &result.value.content.children[0].children[0];
            let kinds: Vec<_> = item.children.iter().map(|n| n.kind.as_str()).collect();
            assert_eq!(kinds, [node::TEXT, node::LIST]);
        }

        #[test]
        fn sizes_without_a_unit_are_reported() {
            let warnings = |input| parse(input).unwrap().warnings.len();
            assert_eq!(warnings("[size=85]a[/size][size=5]a[/size]"), 1);
            assert_eq!(warnings("[size=12pt]a[/size]"), 0);
        }
    }
}

#[cfg(feature = "writer-builder")]
mod write {
    use super::*;
    use crate::syntax::{
        FormatKind, MAX_TAG_LEN, VerbatimKind, contains_closer, fits_as_content, media_name,
        span_kind,
    };
    use crate::writer::verbatim_tag;
    use crate::{AlignKind, Block, Inline, ListItem, Span, TableCell, TableRow};
    use rescribe_core::{
        ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue,
        Severity, WarningKind,
    };
    use rescribe_std::node;
    use std::borrow::Cow;

    const NONE: Span = Span::NONE;

    /// Emit a document to BBCode markup.
    pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        emit_with_options(doc, &EmitOptions::default())
    }

    /// Emit a document to BBCode markup with options.
    pub fn emit_with_options(
        doc: &Document,
        _options: &EmitOptions,
    ) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        let mut translator = Translator::default();
        if !doc.metadata.is_empty() {
            translator.lost(
                WarningKind::FeatureLost("metadata".to_owned()),
                "BBCode has no document metadata",
            );
        }
        let bbcode = crate::BbcodeDoc {
            blocks: translator.children(&doc.content),
            span: NONE,
        };
        Ok(ConversionResult::with_warnings(
            crate::emit(&bbcode).into_bytes(),
            translator.warnings,
        ))
    }

    fn string(node: &Node, key: &str) -> Option<String> {
        node.props.get_str(key).map(str::to_owned)
    }

    fn content(node: &Node) -> String {
        string(node, prop::CONTENT).unwrap_or_default()
    }

    /// The tag recorded by the reader.
    fn source(node: &Node) -> Option<Tag> {
        let alias = string(node, TAG);
        let arguments = node.props.get_str(ATTRIBUTES);
        if alias.is_none() && arguments.is_none() {
            return None;
        }
        let mut tag = Tag::from_arguments(arguments.unwrap_or_default())?;
        tag.alias = alias.map(Cow::Owned);
        Some(tag)
    }

    fn is_inline(node: &Node) -> bool {
        matches!(
            node.kind.as_str(),
            node::TEXT
                | node::EMPHASIS
                | node::STRONG
                | node::STRIKEOUT
                | node::UNDERLINE
                | node::SUBSCRIPT
                | node::SUPERSCRIPT
                | node::CODE
                | node::LINK
                | node::IMAGE
                | node::LINE_BREAK
                | node::SOFT_BREAK
                | node::SPAN
                | node::RAW_INLINE
                | node::FOOTNOTE_REF
                | node::SMALL_CAPS
                | node::ALL_CAPS
                | node::HIDDEN
                | node::QUOTED
                | node::CITE
                | "math_inline"
        )
    }

    fn align_kind(align: &str) -> Option<AlignKind> {
        match align {
            "center" => Some(AlignKind::Center),
            "left" => Some(AlignKind::Left),
            "right" => Some(AlignKind::Right),
            _ => None,
        }
    }

    /// Finds line breaks and whitespace that the reader takes as separators.
    struct Edges {
        /// Nothing but line breaks so far.
        at_start: bool,
        after_break: bool,
        has_content: bool,
        lost: bool,
        in_heading: bool,
    }

    impl Edges {
        fn are_lost(inlines: &[Inline], in_heading: bool) -> bool {
            let mut edges = Edges {
                at_start: true,
                after_break: true,
                has_content: false,
                lost: false,
                in_heading,
            };
            edges.visit(inlines);
            edges.lost || edges.after_break || !edges.has_content
        }

        fn line_break(&mut self) {
            self.lost |= self.at_start || (self.after_break && !self.in_heading);
            self.after_break = true;
        }

        fn content(&mut self) {
            self.at_start = false;
            self.after_break = false;
            self.has_content = true;
        }

        fn visit(&mut self, inlines: &[Inline]) {
            for inline in inlines {
                match inline {
                    Inline::LineBreak(_) => self.line_break(),
                    Inline::Text(text, _) => {
                        let mut previous = '\0';
                        for c in text.chars() {
                            match c {
                                '\n' if previous == '\r' => {}
                                '\n' | '\r' => self.line_break(),
                                ' ' | '\t' => {
                                    self.at_start = false;
                                    self.after_break = false;
                                }
                                _ => self.content(),
                            }
                            previous = c;
                        }
                    }
                    Inline::Bold { children, .. }
                    | Inline::Italic { children, .. }
                    | Inline::Underline { children, .. }
                    | Inline::Strikethrough { children, .. }
                    | Inline::Subscript { children, .. }
                    | Inline::Superscript { children, .. }
                    | Inline::Link { children, .. }
                    | Inline::Email { children, .. }
                    | Inline::Color { children, .. }
                    | Inline::Size { children, .. }
                    | Inline::Font { children, .. }
                    | Inline::Span { children, .. } => {
                        self.visit(children);
                        self.content();
                    }
                    Inline::BareLink { .. }
                    | Inline::BareEmail { .. }
                    | Inline::Code { .. }
                    | Inline::Noparse { .. }
                    | Inline::Image { .. }
                    | Inline::Media { .. } => self.content(),
                }
            }
        }
    }

    #[derive(Default)]
    struct Translator {
        in_link: bool,
        warnings: Vec<FidelityWarning>,
    }

    impl Translator {
        fn lost(&mut self, kind: WarningKind, message: impl Into<String>) {
            self.warnings
                .push(FidelityWarning::new(Severity::Minor, kind, message));
        }

        fn unsupported(&mut self, node: &Node) {
            let kind = node.kind.as_str();
            self.lost(
                WarningKind::UnsupportedNode(kind.to_owned()),
                format!("BBCode has no {kind}; its content is kept"),
            );
        }

        fn lost_prop(&mut self, node: &Node, key: &str) {
            self.lost(
                WarningKind::UnsupportedProperty(key.to_owned()),
                format!("BBCode can't express {key} of a {}", node.kind.as_str()),
            );
        }

        /// Report all properties but `known` and those of the reader's own.
        fn check_props(&mut self, node: &Node, known: &[&str]) {
            let own = [TAG, ATTRIBUTES, BLANK_BEFORE, BLANK_AFTER];
            for (key, _) in node.props.iter() {
                if !known.contains(&key.as_str()) && !own.contains(&key.as_str()) {
                    self.lost_prop(node, key);
                }
            }
        }

        /// The tag from the source if it still means the same as `canonical`,
        /// which is made from the other properties; otherwise `canonical`.
        fn tag<M: PartialEq>(
            &mut self,
            node: &Node,
            canonical: Tag,
            meaning: impl Fn(&Tag) -> M,
        ) -> Tag {
            let tag = match source(node) {
                Some(source) if meaning(&source) == meaning(&canonical) => source,
                Some(_) => {
                    self.lost_prop(node, ATTRIBUTES);
                    canonical
                }
                None => canonical,
            };
            self.check_length(&tag);
            tag
        }

        fn plain_tag(&mut self, node: &Node) -> Tag {
            self.tag(node, Tag::default(), |_| ())
        }

        fn check_length(&mut self, tag: &Tag) {
            if tag.arguments().len() >= MAX_TAG_LEN {
                self.lost(
                    WarningKind::Simplified("bbcode::tag-too-long".to_owned()),
                    "tags longer than 8 KiB are read back as text",
                );
            }
        }

        // ── Blocks ────────────────────────────────────────────────────────

        fn children(&mut self, node: &Node) -> Vec<Block> {
            let mut out = self.blocks(&node.children);
            push_blank_lines(&mut out, node, BLANK_AFTER);
            out
        }

        /// Translate block content. Runs of inline nodes become paragraphs.
        fn blocks(&mut self, nodes: &[Node]) -> Vec<Block> {
            let mut out = Vec::new();
            let mut run = Vec::new();
            for node in nodes {
                if is_inline(node) {
                    self.inline(node, &mut run);
                } else {
                    self.end_run(&mut out, &mut run);
                    push_blank_lines(&mut out, node, BLANK_BEFORE);
                    self.block(node, &mut out);
                }
            }
            self.end_run(&mut out, &mut run);
            out
        }

        fn end_run(&mut self, out: &mut Vec<Block>, run: &mut Vec<Inline>) {
            if !run.is_empty() {
                let paragraph = self.paragraph(std::mem::take(run));
                out.push(paragraph);
            }
        }

        fn paragraph(&mut self, inlines: Vec<Inline>) -> Block {
            self.check_edges(&inlines, false);
            Block::Paragraph {
                inlines,
                span: NONE,
            }
        }

        fn check_edges(&mut self, inlines: &[Inline], in_heading: bool) {
            if Edges::are_lost(inlines, in_heading) {
                self.lost(
                    WarningKind::Simplified("bbcode::blank-line".to_owned()),
                    "a blank line in BBCode separates paragraphs and can't be part of one",
                );
            }
        }

        fn inlines(&mut self, nodes: &[Node]) -> Vec<Inline> {
            let mut out = Vec::new();
            for node in nodes {
                self.inline(node, &mut out);
            }
            out
        }

        /// Wrap a block that has `style:align` in a block that aligns it.
        fn aligned(&mut self, node: &Node, block: Block) -> Block {
            let Some(align) = node.props.get(prop::STYLE_ALIGN) else {
                return block;
            };
            let kind = match align {
                PropValue::String(align) => align_kind(align),
                _ => None,
            };
            let Some(kind) = kind else {
                self.lost_prop(node, prop::STYLE_ALIGN);
                return block;
            };
            Block::Alignment {
                kind,
                tag: Tag::default(),
                children: vec![block],
                span: NONE,
            }
        }

        fn block(&mut self, node: &Node, out: &mut Vec<Block>) {
            let block = match node.kind.as_str() {
                node::DOCUMENT => {
                    out.extend(self.children(node));
                    return;
                }
                node::PARAGRAPH => {
                    self.check_props(node, &[prop::STYLE_ALIGN]);
                    let inlines = self.inlines(&node.children);
                    let paragraph = self.paragraph(inlines);
                    self.aligned(node, paragraph)
                }
                node::CODE_BLOCK => self.code_block(node),
                node::BLOCKQUOTE if node.props.contains(INDENT) => {
                    self.check_props(node, &[INDENT]);
                    Block::Indent {
                        tag: self.plain_tag(node),
                        children: self.children(node),
                        span: NONE,
                    }
                }
                node::BLOCKQUOTE => {
                    self.check_props(node, &[AUTHOR]);
                    let canonical = tag_with(node.props.get_str(AUTHOR));
                    let author = |tag: &Tag| tag.quote_author().map(str::to_owned);
                    Block::Blockquote {
                        tag: self.tag(node, canonical, author),
                        children: self.children(node),
                        span: NONE,
                    }
                }
                node::LIST => self.list(node),
                node::TABLE => {
                    self.check_props(node, &[]);
                    let mut rows = Vec::new();
                    self.rows(&node.children, &mut rows, out);
                    Block::Table {
                        tag: self.plain_tag(node),
                        rows,
                        span: NONE,
                    }
                }
                node::HEADING => {
                    self.check_props(node, &[prop::LEVEL, prop::STYLE_ALIGN]);
                    let level = node.props.get_int(prop::LEVEL).unwrap_or(1);
                    if !(1..=6).contains(&level) {
                        self.lost_prop(node, prop::LEVEL);
                    }
                    let children = self.inlines(&node.children);
                    self.check_edges(&children, true);
                    let heading = Block::Heading {
                        level: level.clamp(1, 6) as u8,
                        tag: self.plain_tag(node),
                        children,
                        span: NONE,
                    };
                    self.aligned(node, heading)
                }
                node::HORIZONTAL_RULE => {
                    self.check_props(node, &[END_TAG]);
                    Block::HorizontalRule {
                        tag: self.plain_tag(node),
                        has_end_tag: node.props.get_bool(END_TAG).unwrap_or(false),
                        span: NONE,
                    }
                }
                node::DIV if node.props.contains(SPOILER) => {
                    self.check_props(node, &[SPOILER, SPOILER_TITLE]);
                    let canonical = tag_with(node.props.get_str(SPOILER_TITLE));
                    let title = |tag: &Tag| tag.argument("title").map(str::to_owned);
                    Block::Spoiler {
                        tag: self.tag(node, canonical, title),
                        children: self.children(node),
                        span: NONE,
                    }
                }
                node::DIV => {
                    self.check_props(node, &[prop::STYLE_ALIGN]);
                    let align = node.props.get_str(prop::STYLE_ALIGN);
                    let Some(kind) = align.and_then(align_kind) else {
                        self.unsupported(node);
                        out.extend(self.children(node));
                        return;
                    };
                    Block::Alignment {
                        kind,
                        tag: self.plain_tag(node),
                        children: self.children(node),
                        span: NONE,
                    }
                }
                node::DEFINITION_TERM => {
                    self.unsupported(node);
                    let term = Inline::Bold {
                        tag: Tag::default(),
                        children: self.inlines(&node.children),
                        span: NONE,
                    };
                    self.paragraph(vec![term])
                }
                node::DEFINITION_DESC => {
                    self.unsupported(node);
                    Block::Indent {
                        tag: Tag::default(),
                        children: self.children(node),
                        span: NONE,
                    }
                }
                _ => {
                    self.unsupported(node);
                    if node.props.contains(prop::CONTENT) {
                        let language = node.props.get_str(prop::FORMAT);
                        out.push(self.code(tag_with(language), content(node)));
                    }
                    out.extend(self.children(node));
                    return;
                }
            };
            out.push(block);
        }

        fn code_block(&mut self, node: &Node) -> Block {
            if node.props.contains(PRE) {
                self.check_props(node, &[PRE, prop::CONTENT]);
                let (tag, content) = (self.plain_tag(node), content(node));
                self.check_verbatim(VerbatimKind::Pre, &tag, &content);
                return Block::Preformatted {
                    tag,
                    content,
                    span: NONE,
                };
            }
            self.check_props(node, &[prop::LANGUAGE, prop::CONTENT]);
            let canonical = tag_with(node.props.get_str(prop::LANGUAGE));
            let language = |tag: &Tag| tag.language().map(str::to_owned);
            let tag = self.tag(node, canonical, language);
            self.code(tag, content(node))
        }

        fn code(&mut self, tag: Tag, content: String) -> Block {
            self.check_verbatim(VerbatimKind::Code, &tag, &content);
            Block::CodeBlock {
                tag,
                content,
                span: NONE,
            }
        }

        fn check_verbatim(&mut self, kind: VerbatimKind, tag: &Tag, content: &str) {
            if verbatim_tag(kind, tag, false, content).is_none() {
                let name = kind.names()[0];
                self.lost(
                    WarningKind::FeatureLost(format!("[/{name}] in [{name}]")),
                    format!("the content has [/{name}] in it, which ends it early"),
                );
            }
        }

        fn list(&mut self, node: &Node) -> Block {
            let known = [prop::ORDERED, prop::LIST_STYLE, prop::START];
            self.check_props(node, &known);
            let mut list = List {
                ordered: node.props.get_bool(prop::ORDERED).unwrap_or(false),
                style: string(node, prop::LIST_STYLE),
                start: node.props.get_int(prop::START),
            };
            if list.tag().is_ordered_list() != list.ordered {
                self.lost_prop(node, prop::LIST_STYLE);
                list.style = None;
            }
            if list.start.is_some_and(|start| start < 0) {
                self.lost_prop(node, prop::START);
                list.start = None;
            }
            let tag = self.tag(node, list.tag(), List::of);
            let items = node
                .children
                .iter()
                .map(|child| {
                    if child.kind.as_str() == node::LIST_ITEM {
                        self.check_props(child, &[]);
                        ListItem {
                            tag: self.plain_tag(child),
                            children: self.children(child),
                            span: NONE,
                        }
                    } else {
                        ListItem {
                            children: self.blocks(std::slice::from_ref(child)),
                            ..ListItem::default()
                        }
                    }
                })
                .collect();
            Block::List {
                tag,
                items,
                span: NONE,
            }
        }

        /// Anything that isn't part of a row, such as a caption, goes `before`
        /// the table.
        fn rows(&mut self, nodes: &[Node], rows: &mut Vec<TableRow>, before: &mut Vec<Block>) {
            for node in nodes {
                match node.kind.as_str() {
                    node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT => {
                        self.check_props(node, &[]);
                        self.rows(&node.children, rows, before);
                    }
                    node::TABLE_ROW => {
                        self.check_props(node, &[]);
                        let cells = node.children.iter().map(|cell| self.cell(cell)).collect();
                        rows.push(TableRow {
                            tag: self.plain_tag(node),
                            cells,
                            span: NONE,
                        });
                    }
                    _ => {
                        self.unsupported(node);
                        before.extend(self.blocks(&node.children));
                    }
                }
            }
        }

        fn cell(&mut self, node: &Node) -> TableCell {
            let known = [prop::COLSPAN, prop::ROWSPAN, prop::STYLE_ALIGN, prop::ALIGN];
            self.check_props(node, &known);
            let span = |name| node.props.get_int(name).filter(|n| *n != 1);
            let cell = Cell {
                colspan: span(prop::COLSPAN),
                rowspan: span(prop::ROWSPAN),
                align: string(node, prop::STYLE_ALIGN).or_else(|| string(node, prop::ALIGN)),
            };
            TableCell {
                is_header: node.kind.as_str() == node::TABLE_HEADER,
                tag: self.tag(node, cell.tag(), Cell::of),
                children: self.children(node),
                span: NONE,
            }
        }

        // ── Inlines ───────────────────────────────────────────────────────

        fn inline(&mut self, node: &Node, out: &mut Vec<Inline>) {
            let kind = match node.kind.as_str() {
                node::STRONG => FormatKind::Bold,
                node::EMPHASIS => FormatKind::Italic,
                node::UNDERLINE => FormatKind::Underline,
                node::STRIKEOUT => FormatKind::Strikethrough,
                node::SUBSCRIPT => FormatKind::Subscript,
                node::SUPERSCRIPT => FormatKind::Superscript,
                _ => return self.other_inline(node, out),
            };
            self.check_props(node, &[]);
            let tag = self.plain_tag(node);
            let children = self.inlines(&node.children);
            out.push(format(kind, tag, children));
        }

        fn other_inline(&mut self, node: &Node, out: &mut Vec<Inline>) {
            let inline = match node.kind.as_str() {
                node::TEXT => {
                    self.check_props(node, &[prop::CONTENT]);
                    self.text(node)
                }
                node::CODE => {
                    self.check_props(node, &[prop::CONTENT]);
                    let (tag, content) = (self.plain_tag(node), content(node));
                    self.check_verbatim(VerbatimKind::InlineCode, &tag, &content);
                    Inline::Code {
                        tag,
                        content,
                        span: NONE,
                    }
                }
                node::LINE_BREAK => Inline::LineBreak(NONE),
                node::SOFT_BREAK => Inline::Text(" ".to_owned(), NONE),
                node::LINK => return self.link(node, out),
                node::IMAGE => self.image(node),
                node::SPAN => {
                    let children = self.inlines(&node.children);
                    out.extend(self.span(node, children));
                    return;
                }
                _ => {
                    self.unsupported(node);
                    if node.props.contains(prop::CONTENT) {
                        out.push(Inline::Text(content(node), NONE));
                    }
                    out.extend(self.inlines(&node.children));
                    return;
                }
            };
            out.push(inline);
        }

        /// Text from `[noparse]` goes back there, if it can.
        fn text(&mut self, node: &Node) -> Inline {
            let content = content(node);
            if let Some(mut tag) = source(node)
                && let Some(name) = tag.alias.take()
                && VerbatimKind::Noparse.names().contains(&name.as_ref())
                && !contains_closer(&content, &name)
            {
                tag.alias = (name != "noparse").then_some(name);
                return Inline::Noparse {
                    tag,
                    content,
                    span: NONE,
                };
            }
            Inline::Text(content, NONE)
        }

        fn image(&mut self, node: &Node) -> Inline {
            let known = [prop::URL, prop::ALT, prop::TITLE, WIDTH, HEIGHT];
            self.check_props(node, &known);
            let text = |key| string(node, key).filter(|s| !s.is_empty());
            let size = |key| {
                node.props
                    .get_int(key)
                    .filter(|n| u32::try_from(*n).is_ok())
            };
            let image = Image {
                width: size(WIDTH),
                height: size(HEIGHT),
                alt: text(prop::ALT),
                title: text(prop::TITLE),
            };
            let url = string(node, prop::URL).unwrap_or_default();
            let mut tag = self.tag(node, image.tag(), Image::of);
            let url = match tag.image_source() {
                Some(source) if source == url => None,
                Some(_) => {
                    tag = image.tag();
                    Some(url)
                }
                None => Some(url),
            };
            Inline::Image {
                tag,
                url,
                span: NONE,
            }
        }

        fn link(&mut self, node: &Node, out: &mut Vec<Inline>) {
            let url = string(node, prop::URL).unwrap_or_default();
            // The only child, if it is plain text.
            let text = match node.children.as_slice() {
                [text] if text.kind.as_str() == node::TEXT && !text.props.contains(TAG) => {
                    text.props.get_str(prop::CONTENT)
                }
                _ => None,
            };
            if let Some(name) = node.props.get_str(TAG).and_then(media_name)
                && let Some(text) = text
                && media_url(name, text) == url
            {
                self.check_props(node, &[prop::URL]);
                if !fits_as_content(text, name) {
                    self.lost(
                        WarningKind::FeatureLost(format!("content of [{name}]")),
                        format!("the content of [{name}] must be on one line"),
                    );
                }
                let mut tag = self.plain_tag(node);
                tag.alias = None;
                out.push(Inline::Media {
                    name: Cow::Borrowed(name),
                    tag,
                    content: text.to_owned(),
                    span: NONE,
                });
                return;
            }
            if self.in_link {
                self.unsupported(node);
                out.extend(self.inlines(&node.children));
                return;
            }
            self.check_props(node, &[prop::URL, prop::TITLE]);
            let (name, target) = match url.strip_prefix("mailto:") {
                Some(addr) => ("email", addr),
                None => ("url", url.as_str()),
            };
            let title = node.props.get_str(prop::TITLE);
            let can_be_bare = text == Some(target) && fits_as_content(target, name);
            let recorded = source(node).filter(|tag| {
                let same_target = match tag.argument(name) {
                    Some(recorded) => recorded == target,
                    None => can_be_bare,
                };
                same_target && tag.attribute(prop::TITLE) == title
            });
            if recorded.is_none() && source(node).is_some() {
                self.lost_prop(node, ATTRIBUTES);
            }
            let tag = recorded.unwrap_or_else(|| link_tag((!can_be_bare).then_some(target), title));
            self.check_length(&tag);
            let is_bare = tag.argument(name).is_none();
            out.push(match (name, is_bare) {
                ("url", true) => Inline::BareLink {
                    tag,
                    url: target.to_owned(),
                    span: NONE,
                },
                (_, true) => Inline::BareEmail {
                    tag,
                    addr: target.to_owned(),
                    span: NONE,
                },
                (_, false) => {
                    self.in_link = true;
                    let children = self.inlines(&node.children);
                    self.in_link = false;
                    let kind = if name == "url" {
                        FormatKind::Link
                    } else {
                        FormatKind::Email
                    };
                    format(kind, tag, children)
                }
            });
        }

        /// One tag per property, nested. A span without any known property is
        /// replaced by its children.
        fn span(&mut self, node: &Node, mut children: Vec<Inline>) -> Vec<Inline> {
            let styles = [
                (prop::STYLE_FONT, FormatKind::Font),
                (prop::STYLE_SIZE, FormatKind::Size),
                (prop::STYLE_COLOR, FormatKind::Color),
            ];
            self.check_props(node, &styles.map(|(key, _)| key));
            let tag_name = node.props.get_str(TAG);
            for (key, kind) in styles {
                let value = match node.props.get(key) {
                    Some(PropValue::String(s)) => s.clone(),
                    Some(PropValue::Int(n)) => n.to_string(),
                    Some(PropValue::Float(n)) => n.to_string(),
                    Some(_) => {
                        self.lost_prop(node, key);
                        continue;
                    }
                    None => continue,
                };
                if kind == FormatKind::Size && value.parse::<f64>().is_err() {
                    self.lost(
                        WarningKind::UnsupportedProperty(key.to_owned()),
                        format!("phpBB takes only a number as the size, not {value}"),
                    );
                }
                let canonical = Tag::with_value(value.clone());
                // With another tag or property, the recorded arguments may
                // belong to that.
                let recorded = source(node).filter(|tag| {
                    tag_name.is_none() && tag.argument(kind.name()) == Some(value.as_str())
                });
                let tag = recorded.unwrap_or(canonical);
                self.check_length(&tag);
                children = vec![format(kind, tag, children)];
            }
            match tag_name.map(|name| (name, span_kind(name))) {
                None => {}
                Some((_, Some(kind @ FormatKind::Other(_)))) => {
                    let mut tag = self.plain_tag(node);
                    tag.alias = None;
                    children = vec![format(kind, tag, children)];
                }
                Some((name, _)) => self.lost(
                    WarningKind::UnsupportedProperty(TAG.to_owned()),
                    format!("no BBCode tag [{name}] for a span"),
                ),
            }
            children
        }
    }

    fn push_blank_lines(out: &mut Vec<Block>, node: &Node, key: &str) {
        // The property can come from anywhere, so don't let it write
        // gigabytes.
        let count = node.props.get_int(key).unwrap_or(0).clamp(0, 10_000) as usize;
        if count > 0 {
            out.push(Block::BlankLines { count, span: NONE });
        }
    }

    fn format(kind: FormatKind, tag: Tag, children: Vec<Inline>) -> Inline {
        crate::parse::format_node(kind, tag, children, NONE)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use rescribe_std::builder::*;

        fn emit_str(doc: &Document) -> String {
            String::from_utf8(emit(doc).unwrap().value).unwrap()
        }

        /// The output and the properties and nodes reported as lost.
        fn emit_blocks(blocks: impl IntoIterator<Item = Node>) -> (String, Vec<String>) {
            let document = Document {
                content: Node::new(node::DOCUMENT).children(blocks),
                resources: Default::default(),
                metadata: Default::default(),
                source: None,
            };
            let result = emit(&document).unwrap();
            let lost = result.warnings.into_iter().map(|w| match w.kind {
                WarningKind::UnsupportedProperty(name)
                | WarningKind::UnsupportedNode(name)
                | WarningKind::Simplified(name)
                | WarningKind::FeatureLost(name) => name,
                WarningKind::ResourceFailed(_) => "resource".to_owned(),
            });
            (String::from_utf8(result.value).unwrap(), lost.collect())
        }

        fn text(content: &str) -> Node {
            Node::new(node::TEXT).prop(prop::CONTENT, content)
        }

        fn paragraph(child: Node) -> Node {
            Node::new(node::PARAGRAPH).child(child)
        }

        #[test]
        fn inline_markup_in_list() {
            let doc = doc(|d| d.bullet_list(|l| l.item(|i| i.text("one")).item(|i| i.text("two"))));
            assert_eq!(emit_str(&doc), "[list]\n[*]one\n[*]two\n[/list]\n\n");
        }

        #[test]
        fn properties_of_blocks() {
            let item = Node::new(node::LIST_ITEM).child(text("a"));
            let cell = Node::new(node::TABLE_CELL)
                .prop(prop::COLSPAN, 2i64)
                .prop(prop::ROWSPAN, 1i64)
                .child(text("a"));
            let row = Node::new(node::TABLE_ROW).child(cell);
            for (node, expected, lost) in [
                (
                    paragraph(text("a")).prop(prop::STYLE_ALIGN, "center"),
                    "[center]\na\n[/center]\n\n",
                    vec![],
                ),
                (
                    paragraph(text("a")).prop(prop::STYLE_ALIGN, "justify"),
                    "a\n\n",
                    vec![prop::STYLE_ALIGN],
                ),
                (
                    paragraph(text("a")).prop("html:class", "x"),
                    "a\n\n",
                    vec!["html:class"],
                ),
                (
                    Node::new(node::LIST)
                        .prop(prop::ORDERED, true)
                        .prop(prop::LIST_STYLE, "lower-alpha")
                        .prop(prop::START, 3i64)
                        .child(item.clone()),
                    "[list=a start=3]\n[*]a\n[/list]\n\n",
                    vec![],
                ),
                (
                    Node::new(node::LIST)
                        .prop(prop::ORDERED, false)
                        .prop(prop::LIST_STYLE, "lower-alpha")
                        .child(item),
                    "[list]\n[*]a\n[/list]\n\n",
                    vec![prop::LIST_STYLE],
                ),
                (
                    Node::new(node::TABLE).child(row),
                    "[table]\n[tr][td colspan=2]a[/td][/tr]\n[/table]\n\n",
                    vec![],
                ),
            ] {
                let expected_lost: Vec<_> = lost.into_iter().map(str::to_owned).collect();
                assert_eq!(
                    emit_blocks([node]),
                    (expected.to_owned(), expected_lost),
                    "{expected}"
                );
            }
        }

        #[test]
        fn what_cannot_be_written_is_reported() {
            let code = |content: &str| Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content);
            let size = |size: &str| {
                let span = Node::new(node::SPAN).prop(prop::STYLE_SIZE, size);
                paragraph(span.child(text("a")))
            };
            let line_break = || Node::new(node::LINE_BREAK);
            for (node, lost) in [
                (code("[/code]"), vec!["[/code] in [code]"]),
                // `[php]` can hold it.
                (code("[/code]").prop(prop::LANGUAGE, "php"), vec![]),
                (size("85"), vec![]),
                (size("12pt"), vec![prop::STYLE_SIZE]),
                (
                    paragraph(line_break()).child(text("a")),
                    vec!["bbcode::blank-line"],
                ),
                (
                    paragraph(text("a")).child(line_break()).child(text("b")),
                    vec![],
                ),
                (paragraph(text(" ")), vec!["bbcode::blank-line"]),
            ] {
                assert_eq!(emit_blocks([node.clone()]).1, lost, "{node:?}");
            }
        }

        #[test]
        fn image_text_and_title() {
            let image = Node::new(node::IMAGE)
                .prop(prop::URL, "u")
                .prop(prop::ALT, "an image")
                .prop(prop::TITLE, "t]");
            assert_eq!(
                emit_blocks([paragraph(image)]),
                (
                    "[img alt=an image title=\"t]\"]u[/img]\n\n".to_owned(),
                    vec![]
                )
            );
        }

        #[cfg(feature = "reader-ast")]
        #[test]
        fn dialect_constructs_survive_the_ir() {
            for input in [
                "[quote=\"A]\" post_id=1]\n[indent]\nx\n[/indent]\n[/quote]\n\n",
                "[quote=Bob;123]\nx\n[/quote]\n\n[quote author=Bob]\nx\n[/quote]\n\n",
                "[list=a]\n[*]a\n[list=disc]\n[*]b\n[/list]\n[/list]\n\n",
                "[list type=a start=2]\n[*]a\n[/list]\n\n[list=decimal]\n[*]a\n[/list]\n\n",
                "[spoiler=t]\n[pre]\np\n[/pre]\n[/spoiler]\n\n",
                "[size=5][color=red]x[/color][/size][highlight]y[/highlight][thread=4]t[/thread]\n\n",
                "[youtube]id[/youtube][video=youtube;id]http://x/[/video]\n\n",
                "[img=1x2]http://x/[/img][img width=1 height=2]u[/img][img src=x][/img]\n\n",
                "[img alt=\"a b\" title=t]u[/img][img title=t alt=a]u[/img]\n\n",
                "[noparse][b][/noparse][nobbc][i][/nobbc][strike]x[/strike][inlinecode]y[/inlinecode]\n\n",
                "[url]x[/url][url=x]x[/url][url=x title=t]y[/url][url title=t]x[/url]\n\n",
                "[email]x[/email][email=x]x[/email][email=x subject=s]y[/email]\n\n",
                "[php]\nx\n[/php]\n\n[code=php]\nx\n[/code]\n\n[code lang=php]\nx\n[/code]\n\n",
                "[h=2]a[/h]\n\n[h2]a[/h2]\n\n[hr][/hr]\n\n[hr]\n\n",
                "a\n\n\n\nb\n\n[quote]\n\n\nc\n\n\n\n[/quote]\n\n\n",
                "[table=\"width: 5\"]\n[tr][td align=center colspan=1]a[/td][th=x]b[/th][/tr]\n[/table]\n\n",
            ] {
                let doc = super::super::parse(input).unwrap().value;
                assert_eq!(emit_str(&doc), input);
            }
        }

        #[cfg(feature = "reader-ast")]
        #[test]
        fn changed_properties_replace_the_recorded_tag() {
            let mut doc = super::super::parse("[quote=A time=1]x[/quote]")
                .unwrap()
                .value;
            doc.content.children[0].props.set(AUTHOR, "B");
            let result = emit(&doc).unwrap();
            assert_eq!(result.value, b"[quote=B]\nx\n[/quote]\n\n");
            assert_eq!(result.warnings.len(), 1);
        }
    }
}

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};
