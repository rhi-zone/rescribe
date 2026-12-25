//! Conversion between [`AsciiDoc`](crate::AsciiDoc) and rescribe's `Document`.
//!
//! Constructs map to the standard node kinds. What has no counterpart there is
//! kept so that the writer can restore it:
//!
//! - `id`, `role` and `title` (as source) of a block are properties of its node.
//! - Other attributes are `asciidoc:attr:NAME`, or `asciidoc:attr:N` by position.
//! - `asciidoc:form`, `asciidoc:marker` and `asciidoc:source` record which of
//!   several notations the source uses.
//! - Example, sidebar, open and admonition blocks are `div` nodes with a `class`.
//! - UI macros, concealed index terms and preprocessor directives are raw nodes
//!   of format `asciidoc`.
//! - Attribute entries are document metadata; an unset attribute's name starts
//!   with `!`.

const ATTR: &str = "asciidoc:attr:";
const STYLE: &str = "asciidoc:style";
const OPTIONS: &str = "asciidoc:options";
const FORM: &str = "asciidoc:form";
const MARKER: &str = "asciidoc:marker";
const SOURCE: &str = "asciidoc:source";
const MARK: &str = "asciidoc:mark";
const DOUBLE: &str = "asciidoc:double";
const PASS: &str = "asciidoc:pass";
const TARGET: &str = "asciidoc:target";
const LITERAL: &str = "asciidoc:literal";
const VERSE: &str = "asciidoc:verse";
const CITATION: &str = "asciidoc:citation";
const VALIGN: &str = "asciidoc:valign";
const CHECKED: &str = "asciidoc:checked";
const ANONYMOUS: &str = "asciidoc:anonymous";
const DIRECTIVE: &str = "asciidoc:directive";
const AUTHOR_LINE: &str = "asciidoc:author-line";
const REVISION_LINE: &str = "asciidoc:revision-line";
const LIST_STYLE: &str = "list:style";
const COMMENT: &str = "comment";

/// The style that a list has because of its marker.
fn marker_style(marker: &str) -> Option<&'static str> {
    use crate::block::ListKind;
    match crate::block::ordered_kind(marker)? {
        ListKind::LowerAlpha => Some("loweralpha"),
        ListKind::UpperAlpha => Some("upperalpha"),
        ListKind::LowerRoman => Some("lowerroman"),
        ListKind::UpperRoman => Some("upperroman"),
        _ => None,
    }
}

#[cfg(feature = "reader-ast")]
mod read {
    use super::*;
    use crate::*;
    use rescribe_core::{
        ConversionResult, Document, FidelityWarning, ParseError, ParseOptions, Properties,
        Severity as Loss, WarningKind,
    };
    use rescribe_std::{Node, node, prop};

    /// Parse AsciiDoc text into a rescribe Document.
    pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
        parse_with_options(input, &ParseOptions::default())
    }

    /// Parse AsciiDoc with custom options.
    pub fn parse_with_options(
        input: &str,
        _options: &ParseOptions,
    ) -> Result<ConversionResult<Document>, ParseError> {
        let (ast, diagnostics) = crate::parse_str(input);
        let mut reader = Reader {
            metadata: Properties::new(),
            warnings: diagnostics
                .into_iter()
                .map(|d| simplified(Loss::Minor, "asciidoc", d.message))
                .collect(),
            footnotes: 0,
        };
        let root = Node::new(node::DOCUMENT).children(reader.blocks(&ast.blocks));
        let doc = Document::new()
            .with_content(root)
            .with_metadata(reader.metadata);
        Ok(ConversionResult::with_warnings(doc, reader.warnings))
    }

    fn simplified(loss: Loss, what: &str, message: impl Into<String>) -> FidelityWarning {
        FidelityWarning::new(loss, WarningKind::Simplified(what.to_string()), message)
    }

    struct Reader {
        metadata: Properties,
        warnings: Vec<FidelityWarning>,
        footnotes: usize,
    }

    fn list_props(mut n: Node, list: &AttrList, offset: usize) -> Node {
        for (index, value) in list.positional.iter().enumerate() {
            n = n.prop(format!("{ATTR}{}", index + offset), value.clone());
        }
        for (name, value) in &list.named {
            n = n.prop(format!("{ATTR}{name}"), value.clone());
        }
        n
    }

    fn with_attrs(mut n: Node, attrs: &Attrs) -> Node {
        let Some(attrs) = attrs else {
            return n;
        };
        for (name, value) in [
            (prop::ID, &attrs.id),
            (prop::TITLE, &attrs.title),
            (STYLE, &attrs.style),
        ] {
            if let Some(value) = value {
                n = n.prop(name, value.clone());
            }
        }
        if !attrs.roles.is_empty() {
            n = n.prop("role", attrs.roles.join(" "));
        }
        if !attrs.options.is_empty() {
            n = n.prop(OPTIONS, attrs.options.join(","));
        }
        list_props(n, &attrs.rest, 2)
    }

    fn with_form(n: Node, form: &BlockForm) -> Node {
        match form {
            BlockForm::Delimited(delimiter) => n.prop(FORM, delimiter.clone()),
            BlockForm::Paragraph => n.prop(FORM, "paragraph"),
            BlockForm::Prefixed => n.prop(FORM, "prefixed"),
            BlockForm::Indented(indent) => n.prop(FORM, indent.clone()),
            BlockForm::Markdown => n.prop(FORM, "markdown"),
            BlockForm::Quoted => n.prop(FORM, "quoted"),
        }
    }

    fn text(content: impl Into<String>) -> Node {
        Node::new(node::TEXT).prop(prop::CONTENT, content.into())
    }

    fn raw(kind: &str, format: &str, content: impl Into<String>) -> Node {
        Node::new(kind)
            .prop(prop::FORMAT, format)
            .prop(prop::CONTENT, content.into())
    }

    impl Reader {
        fn blocks(&mut self, blocks: &[Block]) -> Vec<Node> {
            blocks.iter().filter_map(|b| self.block(b)).collect()
        }

        fn set_metadata(&mut self, name: &str, value: &str) {
            match name.strip_prefix('!') {
                Some(set) => self.metadata.remove(set),
                None => self.metadata.remove(&format!("!{name}")),
            };
            if self.metadata.get_str(name).is_some_and(|old| old != value) {
                self.warnings.push(simplified(
                    Loss::Minor,
                    name,
                    format!("only the last value of the attribute {name} is kept"),
                ));
            }
            self.metadata.set(name, value);
        }

        fn unevaluated(&mut self, name: &str) {
            self.warnings.push(FidelityWarning::new(
                Loss::Major,
                WarningKind::FeatureLost(name.to_string()),
                format!("the {name} directive is not evaluated"),
            ));
        }

        /// The nodes inside a block that is one node with its content below it.
        fn content(&mut self, block: &Block) -> Vec<Node> {
            match block {
                Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => {
                    self.inlines(inlines)
                }
                Block::Blockquote { children, .. } | Block::Div { children, .. } => {
                    self.blocks(children)
                }
                Block::List { items, .. } => self.items(items),
                Block::DefinitionList { items, .. } => self.definitions(items),
                Block::Table { rows, .. } => rows.iter().map(|row| self.row(row)).collect(),
                _ => Vec::new(),
            }
        }

        fn block(&mut self, block: &Block) -> Option<Node> {
            // Before the match below, whose stack frame is large.
            let children = self.content(block);
            self.node(block, children)
        }

        fn node(&mut self, block: &Block, content: Vec<Node>) -> Option<Node> {
            Some(match block {
                Block::Paragraph { attrs, .. } => {
                    with_attrs(Node::new(node::PARAGRAPH).children(content), attrs)
                }
                Block::Heading {
                    level,
                    marker,
                    attrs,
                    ..
                } => {
                    let mut n = Node::new(node::HEADING)
                        .prop(prop::LEVEL, *level as i64)
                        .children(content);
                    match marker {
                        HeadingMarker::Equals => {}
                        HeadingMarker::Hash => n = n.prop(MARKER, "#"),
                        HeadingMarker::Underline => n = n.prop(MARKER, "underline"),
                    }
                    with_attrs(n, attrs)
                }
                Block::Author { text, .. } => {
                    self.set_metadata(AUTHOR_LINE, text);
                    return None;
                }
                Block::Revision { text, .. } => {
                    self.set_metadata(REVISION_LINE, text);
                    return None;
                }
                Block::Attribute { name, value, .. } => {
                    match value {
                        Some(value) => self.set_metadata(name, value),
                        None => self.set_metadata(&format!("!{name}"), ""),
                    }
                    return None;
                }
                Block::CodeBlock {
                    content: code,
                    language,
                    literal,
                    form,
                    attrs,
                    ..
                } => {
                    let mut n = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, code.clone());
                    if let Some(language) = language {
                        n = n.prop(prop::LANGUAGE, language.clone());
                    }
                    if *literal {
                        n = n.prop(LITERAL, true);
                    }
                    with_attrs(with_form(n, form), attrs)
                }
                Block::Blockquote {
                    attribution,
                    citation,
                    verse,
                    form,
                    attrs,
                    ..
                } => {
                    let mut n = Node::new(node::BLOCKQUOTE).children(content);
                    if let Some(attribution) = attribution {
                        n = n.prop("attribution", attribution.clone());
                    }
                    if let Some(citation) = citation {
                        n = n.prop(CITATION, citation.clone());
                    }
                    if *verse {
                        n = n.prop(VERSE, true);
                    }
                    with_attrs(with_form(n, form), attrs)
                }
                Block::List {
                    ordered,
                    marker,
                    attrs,
                    ..
                } => list(*ordered, marker, content, attrs),
                Block::DefinitionList { marker, attrs, .. } => {
                    let n = Node::new(node::DEFINITION_LIST)
                        .prop(MARKER, marker.clone())
                        .children(content);
                    with_attrs(n, attrs)
                }
                Block::HorizontalRule { marker, attrs, .. } => {
                    let n = Node::new(node::HORIZONTAL_RULE).prop(MARKER, marker.clone());
                    with_attrs(n, attrs)
                }
                Block::PageBreak { attrs, .. } => {
                    with_attrs(Node::new(node::DIV).prop("class", "page-break"), attrs)
                }
                Block::Figure { image, attrs, .. } => {
                    with_attrs(Node::new(node::FIGURE).children([image_node(image)]), attrs)
                }
                Block::Macro { attrs, .. } => {
                    with_attrs(raw(node::RAW_BLOCK, "asciidoc", block.source()?), attrs)
                }
                Block::Div {
                    kind, form, attrs, ..
                } => {
                    let class = match kind {
                        DivKind::Example => "example".to_string(),
                        DivKind::Sidebar => "sidebar".to_string(),
                        DivKind::Open => "open".to_string(),
                        DivKind::Admonition(name) => format!("admonition {}", name.to_lowercase()),
                    };
                    let n = Node::new(node::DIV).prop("class", class).children(content);
                    with_attrs(with_form(n, form), attrs)
                }
                Block::RawBlock {
                    format,
                    content: source,
                    form,
                    attrs,
                    ..
                } => {
                    let n = raw(node::RAW_BLOCK, format, source.clone());
                    with_attrs(with_form(n, form), attrs)
                }
                Block::MathBlock {
                    content: source,
                    flavor,
                    form,
                    attrs,
                    ..
                } => {
                    let mut n = Node::new("math_block").prop("math:source", source.clone());
                    if let Some(flavor) = flavor {
                        n = n.prop("math:flavor", flavor.clone());
                    }
                    with_attrs(with_form(n, form), attrs)
                }
                Block::Table {
                    delimiter, attrs, ..
                } => {
                    let n = Node::new(node::TABLE)
                        .prop(FORM, delimiter.clone())
                        .children(content);
                    with_attrs(n, attrs)
                }
                Block::Comment {
                    text, form, attrs, ..
                } => {
                    let format = attrs.as_ref().and_then(|a| a.rest.get(prop::FORMAT));
                    match format {
                        // How the writer keeps raw content that isn't HTML.
                        Some(format) => raw(node::RAW_BLOCK, format, text.clone()),
                        None => {
                            let n = Node::new(COMMENT).prop(prop::CONTENT, text.clone());
                            with_attrs(with_form(n, form), attrs)
                        }
                    }
                }
                Block::Directive { name, .. } => {
                    self.unevaluated(name);
                    raw(node::RAW_BLOCK, "asciidoc", block.source()?).prop(DIRECTIVE, true)
                }
                Block::OrphanAttributes { source, .. } => {
                    raw(node::RAW_BLOCK, "asciidoc", source.clone())
                }
            })
        }

        fn items(&mut self, items: &[ListItem]) -> Vec<Node> {
            let mut out = Vec::new();
            for item in items {
                let mut n = Node::new(node::LIST_ITEM).children(self.blocks(&item.blocks));
                if let Some(checked) = item.checked {
                    n = n.prop(CHECKED, checked).prop(prop::CHECKED, checked);
                }
                out.push(n);
            }
            out
        }

        fn definitions(&mut self, items: &[DefinitionItem]) -> Vec<Node> {
            let mut out = Vec::new();
            for item in items {
                for term in &item.terms {
                    let term = self.inlines(&term.inlines);
                    out.push(Node::new(node::DEFINITION_TERM).children(term));
                }
                if let Some(desc) = &item.desc {
                    let desc = match desc.blocks.as_slice() {
                        [
                            Block::Paragraph {
                                inlines,
                                attrs: None,
                                ..
                            },
                        ] => self.inlines(inlines),
                        blocks => self.blocks(blocks),
                    };
                    out.push(Node::new(node::DEFINITION_DESC).children(desc));
                }
            }
            out
        }

        fn row(&mut self, row: &TableRow) -> Node {
            let mut cells = Vec::new();
            for cell in &row.cells {
                let children = if cell.blocks.is_empty() {
                    self.inlines(&cell.inlines)
                } else {
                    self.blocks(&cell.blocks)
                };
                let mut n = Node::new(node::TABLE_CELL).children(children);
                if cell.spec.colspan > 1 {
                    n = n.prop(prop::COLSPAN, cell.spec.colspan as i64);
                }
                if cell.spec.rowspan > 1 {
                    n = n.prop(prop::ROWSPAN, cell.spec.rowspan as i64);
                }
                if let Some(align) = cell.spec.halign {
                    let align = match align {
                        '<' => "left",
                        '^' => "center",
                        _ => "right",
                    };
                    n = n.prop(prop::ALIGN, align);
                }
                if let Some(align) = cell.spec.valign {
                    n = n.prop(VALIGN, align.to_string());
                }
                if let Some(style) = cell.spec.style {
                    n = n.prop(STYLE, style.to_string());
                }
                cells.push(n);
            }
            Node::new(if row.is_header {
                node::TABLE_HEADER
            } else {
                node::TABLE_ROW
            })
            .children(cells)
        }

        // ── Inlines ───────────────────────────────────────────────────────────

        fn inlines(&mut self, inlines: &[Inline]) -> Vec<Node> {
            let mut out = Vec::new();
            for inline in inlines {
                self.inline(inline, &mut out);
            }
            out
        }

        /// The node for formatting, without its children.
        fn formatting(inline: &Inline) -> Option<Node> {
            let (n, mark) = match inline {
                Inline::Strong(_, mark, _) => (Node::new(node::STRONG), mark),
                Inline::Emphasis(_, mark, _) => (Node::new(node::EMPHASIS), mark),
                Inline::Superscript(_, mark, _) => (Node::new(node::SUPERSCRIPT), mark),
                Inline::Subscript(_, mark, _) => (Node::new(node::SUBSCRIPT), mark),
                Inline::Strikeout(_, mark, _) => (Node::new(node::STRIKEOUT), mark),
                Inline::Underline(_, mark, _) => (Node::new(node::UNDERLINE), mark),
                Inline::SmallCaps(_, mark, _) => (Node::new(node::SMALL_CAPS), mark),
                Inline::Highlight(_, mark, _) => {
                    (Node::new(node::SPAN).prop("class", "highlight"), mark)
                }
                Inline::Styled(_, mark, _) => {
                    let (id, roles) = mark.id_and_roles();
                    let mut n = Node::new(node::SPAN);
                    if let Some(id) = id {
                        n = n.prop(prop::ID, id);
                    }
                    if !roles.is_empty() {
                        n = n.prop("class", roles.join(" "));
                    }
                    (n, mark)
                }
                Inline::Quoted {
                    quote_type, mark, ..
                } => {
                    let quote_type = match quote_type {
                        QuoteType::Single => "single",
                        QuoteType::Double => "double",
                    };
                    let n = Node::new(node::QUOTED).prop(prop::QUOTE_TYPE, quote_type);
                    (n, mark)
                }
                _ => return None,
            };
            Some(with_mark(n, mark))
        }

        /// Code nodes have no children, so formatting inside code becomes
        /// formatting around it.
        fn code(&mut self, inlines: &[Inline], mark: &Mark, out: &mut Vec<Node>) {
            fn flush(content: &mut String, mark: &Mark, out: &mut Vec<Node>) {
                if !content.is_empty() {
                    let n = Node::new(node::CODE).prop(prop::CONTENT, std::mem::take(content));
                    out.push(with_mark(n, mark));
                }
            }
            let mut content = String::new();
            for inline in inlines {
                match inline {
                    Inline::Text { .. }
                    | Inline::Symbol { .. }
                    | Inline::AttributeRef { .. }
                    | Inline::SoftBreak { .. }
                    | Inline::Passthrough {
                        form: PassForm::Plus | PassForm::DoublePlus | PassForm::Dollars,
                        ..
                    } => {
                        let text = crate::tree::plain_text(std::slice::from_ref(inline));
                        content.push_str(&text.replace('\n', " "));
                    }
                    _ => {
                        flush(&mut content, mark, out);
                        match Self::formatting(inline) {
                            Some(n) => {
                                let mut children = Vec::new();
                                self.code(inline.children(), mark, &mut children);
                                out.push(n.children(children));
                            }
                            None => self.inline(inline, out),
                        }
                    }
                }
            }
            flush(&mut content, mark, out);
        }

        fn inline(&mut self, inline: &Inline, out: &mut Vec<Node>) {
            if let Some(n) = Self::formatting(inline) {
                let children = self.inlines(inline.children());
                out.push(n.children(children));
                return;
            }
            self.element(inline, out);
        }

        /// A node that has content of its own, and `source` for writing it.
        fn sourced(&mut self, content: &[Inline], source: String) -> Node {
            let mut children = self.inlines(content);
            match children.pop() {
                Some(only) if children.is_empty() && only.props.get(SOURCE).is_none() => {
                    only.prop(SOURCE, source)
                }
                last => {
                    children.extend(last);
                    Node::new(node::SPAN)
                        .prop(SOURCE, source)
                        .children(children)
                }
            }
        }

        fn element(&mut self, inline: &Inline, out: &mut Vec<Node>) {
            let source = || inline.source().unwrap_or_default();
            let node = match inline {
                Inline::Text { text: content, .. } => text(content.clone()),
                Inline::Code(children, mark, _) => return self.code(children, mark, out),
                Inline::Link { .. } => self.link(inline),
                Inline::Image(image, _) => image_node(image),
                Inline::LineBreak { .. } => Node::new(node::LINE_BREAK),
                Inline::SoftBreak { .. } => Node::new(node::SOFT_BREAK),
                Inline::FootnoteRef { label, .. } => {
                    Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, label.clone())
                }
                Inline::FootnoteDef {
                    label, children, ..
                } => {
                    self.footnotes += 1;
                    let name = match label {
                        Some(label) => label.clone(),
                        None => format!("fn{}", self.footnotes),
                    };
                    out.push(Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, name.clone()));
                    let n = Node::new(node::FOOTNOTE_DEF)
                        .prop(prop::LABEL, name)
                        .children(self.inlines(children));
                    match label {
                        Some(_) => n,
                        None => n.prop(ANONYMOUS, true),
                    }
                }
                Inline::MathInline {
                    content, flavor, ..
                } => {
                    let n = Node::new("math_inline").prop("math:source", content.clone());
                    match flavor {
                        Some(flavor) => n.prop("math:flavor", flavor.clone()),
                        None => n,
                    }
                }
                Inline::RawInline {
                    format, content, ..
                } => raw(node::RAW_INLINE, format, content.clone()),
                Inline::Passthrough {
                    content,
                    form,
                    children,
                    ..
                } => match form {
                    PassForm::Plus => text(content.clone()).prop(PASS, "+"),
                    PassForm::DoublePlus => text(content.clone()).prop(PASS, "++"),
                    PassForm::Dollars => text(content.clone()).prop(PASS, "$$"),
                    PassForm::TriplePlus => {
                        raw(node::RAW_INLINE, "html", content.clone()).prop(PASS, "+++")
                    }
                    PassForm::Macro(subs) if subs.is_empty() => {
                        raw(node::RAW_INLINE, "html", content.clone()).prop(PASS, "pass:")
                    }
                    PassForm::Macro(_) => self.sourced(children, source()),
                },
                Inline::Anchor {
                    id, reftext, form, ..
                } => {
                    let mut n = Node::new(node::SPAN).prop(prop::ID, id.clone());
                    if let Some(reftext) = reftext {
                        n = n.prop(prop::TITLE, reftext.clone());
                    }
                    n.prop(
                        FORM,
                        match form {
                            AnchorForm::Brackets => "anchor",
                            AnchorForm::Bibliography => "bibliography",
                            AnchorForm::Macro => "anchor-macro",
                        },
                    )
                }
                // Counters and `{set:…}`, which are not evaluated.
                Inline::AttributeRef { name, .. } if name.contains(':') => {
                    raw(node::RAW_INLINE, "asciidoc", source())
                }
                Inline::AttributeRef { value, content, .. } if content.is_empty() => {
                    text(value.to_string()).prop(SOURCE, source())
                }
                Inline::AttributeRef { content, .. } => self.sourced(content, source()),
                Inline::Symbol {
                    source,
                    text: content,
                    ..
                } => text(content.clone()).prop(SOURCE, source.clone()),
                Inline::IndexTerm {
                    terms,
                    visible: true,
                    ..
                } => text(terms.join(",")).prop(SOURCE, source()),
                Inline::IndexTerm { .. } | Inline::Macro { .. } => {
                    raw(node::RAW_INLINE, "asciidoc", source())
                }
                Inline::Comment { text, .. } => {
                    Node::new(COMMENT).prop(prop::CONTENT, text.clone())
                }
                Inline::Directive { name, .. } => {
                    self.unevaluated(name);
                    raw(node::RAW_INLINE, "asciidoc", source()).prop(DIRECTIVE, true)
                }
                _ => return,
            };
            out.push(node);
        }

        fn link(&mut self, link: &Inline) -> Node {
            let Inline::Link {
                url,
                resolved,
                children,
                target,
                form,
                attrs,
                ..
            } = link
            else {
                return text("");
            };
            let shown = resolved.as_ref().unwrap_or(url);
            let is_document = shown.contains('#') || shown.ends_with(".adoc");
            let (form, prefix) = match form {
                LinkForm::Macro => ("macro", ""),
                LinkForm::Url => ("url", ""),
                LinkForm::Bare => ("bare", ""),
                LinkForm::Angle => ("angle", ""),
                LinkForm::Mailto => ("mailto", "mailto:"),
                LinkForm::Email => ("email", "mailto:"),
                LinkForm::Xref if is_document => ("xref", ""),
                LinkForm::XrefMacro if is_document => ("xref-macro", ""),
                LinkForm::Xref => ("xref", "#"),
                LinkForm::XrefMacro => ("xref-macro", "#"),
            };
            let children = if children.is_empty() {
                vec![text(shown.clone())]
            } else {
                self.inlines(children)
            };
            let mut n = Node::new(node::LINK)
                .prop(prop::URL, format!("{prefix}{shown}"))
                .prop(FORM, form)
                .children(children);
            if resolved.is_some() {
                n = n.prop(TARGET, url.clone());
            }
            if let Some(target) = target {
                n = n.prop("target", target.clone());
            }
            list_props(n, attrs, 2)
        }
    }

    fn list(ordered: bool, marker: &str, items: Vec<Node>, attrs: &Attrs) -> Node {
        let mut n = Node::new(node::LIST)
            .prop(prop::ORDERED, ordered)
            .prop(MARKER, marker)
            .children(items);
        let mut attrs = attrs.clone();
        let mut start = marker.trim_end_matches('.').parse::<i64>().ok();
        let mut style = marker_style(marker).map(str::to_string);
        if let Some(attrs) = &mut attrs {
            if attrs.style.is_some() {
                style.clone_from(&attrs.style);
            }
            if let Some(value) = attrs.rest.get(prop::START).and_then(|v| v.parse().ok()) {
                attrs.rest.take(prop::START);
                start = Some(value);
            }
        }
        if let Some(style) = style {
            n = n.prop(LIST_STYLE, style);
        }
        if let Some(start) = start.filter(|&start| start != 1) {
            n = n.prop(prop::START, start);
        }
        with_attrs(n, &attrs)
    }

    fn with_mark(mut n: Node, mark: &Mark) -> Node {
        if mark.double {
            n = n.prop(DOUBLE, true);
        }
        match &mark.attrs {
            Some(attrs) => n.prop(MARK, attrs.clone()),
            None => n,
        }
    }

    fn image_node(image: &ImageData) -> Node {
        let url = image.resolved.as_ref().unwrap_or(&image.url);
        let mut n = Node::new(node::IMAGE).prop(prop::URL, url.clone());
        if image.resolved.is_some() {
            n = n.prop(TARGET, image.url.clone());
        }
        for (name, value) in [
            (prop::ALT, &image.alt),
            ("width", &image.width),
            ("height", &image.height),
        ] {
            if let Some(value) = value {
                n = n.prop(name, value.clone());
            }
        }
        list_props(n, &image.attrs, 4)
    }
}

#[cfg(feature = "writer-builder")]
mod write {
    use super::*;
    use crate::*;
    use rescribe_core::{
        ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue,
        Properties, Severity as Loss, WarningKind,
    };
    use rescribe_std::{node, prop};
    use std::collections::{HashMap, HashSet};

    /// Emit a document as AsciiDoc.
    pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        emit_with_options(doc, &EmitOptions::default())
    }

    /// Emit a document as AsciiDoc with custom options.
    pub fn emit_with_options(
        doc: &Document,
        _options: &EmitOptions,
    ) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        let mut translator = Translator::default();
        translator.collect_footnotes(&doc.content);
        let ast = translator.document(doc);
        let (out, losses) = crate::emit_with_diagnostics(&ast);
        for loss in losses {
            let kind = WarningKind::Simplified("asciidoc".to_string());
            translator.warn(Loss::Minor, kind, loss.message);
        }
        Ok(ConversionResult::with_warnings(out, translator.warnings))
    }

    const NONE: Span = Span::NONE;

    #[derive(Default)]
    struct Translator<'d> {
        warnings: Vec<FidelityWarning>,
        warned: HashSet<String>,
        footnotes: HashMap<&'d str, &'d Node>,
        referenced: HashSet<&'d str>,
        written: HashSet<&'d str>,
    }

    fn string(n: &Node, name: &str) -> Option<String> {
        match n.props.get(name)? {
            PropValue::String(value) => Some(value.clone()),
            PropValue::Int(value) => Some(value.to_string()),
            PropValue::Float(value) => Some(value.to_string()),
            PropValue::Bool(value) => Some(value.to_string()),
            PropValue::List(_) | PropValue::Map(_) => None,
        }
    }

    fn content(n: &Node) -> String {
        string(n, prop::CONTENT).unwrap_or_default()
    }

    fn attr_list(n: &Node, offset: usize) -> AttrList {
        let mut out = AttrList::default();
        for (name, _) in n.props.iter() {
            let (Some(key), Some(value)) = (name.strip_prefix(ATTR), string(n, name)) else {
                continue;
            };
            match key.parse::<usize>() {
                Ok(index) if (offset..offset + 100).contains(&index) => {
                    let index = index - offset;
                    if out.positional.len() <= index {
                        out.positional.resize(index + 1, String::new());
                    }
                    out.positional[index] = value;
                }
                _ => out.named.push((key.to_string(), value)),
            }
        }
        // Properties have no order.
        out.named.sort();
        out
    }

    /// The metadata by name, but each attribute after those that its value
    /// refers to, because references are replaced where a value is defined.
    fn metadata_in_order(metadata: &Properties) -> Vec<(&String, &PropValue)> {
        fn visit<'m>(
            name: &'m String,
            metadata: &'m Properties,
            known: &HashMap<String, &'m String>,
            seen: &mut HashSet<&'m String>,
            out: &mut Vec<(&'m String, &'m PropValue)>,
        ) {
            let Some(value) = metadata.get(name).filter(|_| seen.insert(name)) else {
                return;
            };
            if let PropValue::String(text) = value {
                let references = text
                    .split('{')
                    .skip(1)
                    .filter_map(|part| part.split_once('}'));
                for (reference, _) in references {
                    if let Some(other) = known.get(&reference.to_lowercase()) {
                        visit(other, metadata, known, seen, out);
                    }
                }
            }
            out.push((name, value));
        }
        let mut names: Vec<&String> = metadata.iter().map(|(name, _)| name).collect();
        names.sort();
        let known = names
            .iter()
            .map(|name| (name.to_lowercase(), *name))
            .collect();
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for name in names {
            visit(name, metadata, &known, &mut seen, &mut out);
        }
        out
    }

    fn block_attrs(n: &Node) -> BlockAttrs {
        let words = |name: &str| -> Vec<String> {
            let value = string(n, name).unwrap_or_default();
            value.split_ascii_whitespace().map(str::to_string).collect()
        };
        let mut roles = words("role");
        roles.extend(words(prop::CLASSES));
        BlockAttrs {
            title: string(n, prop::TITLE),
            style: string(n, STYLE),
            id: string(n, prop::ID),
            roles,
            options: string(n, OPTIONS)
                .map(|options| options.split(',').map(str::to_string).collect())
                .unwrap_or_default(),
            rest: attr_list(n, 2),
        }
    }

    fn boxed(attrs: BlockAttrs) -> Attrs {
        (!attrs.is_empty()).then(|| Box::new(attrs))
    }

    fn attrs_of(n: &Node) -> Attrs {
        boxed(block_attrs(n))
    }

    fn form_of(n: &Node, default: &str) -> BlockForm {
        match string(n, FORM).as_deref() {
            Some("paragraph") => BlockForm::Paragraph,
            Some("prefixed") => BlockForm::Prefixed,
            Some("markdown") => BlockForm::Markdown,
            Some("quoted") => BlockForm::Quoted,
            Some(form) if form.trim_ascii().is_empty() => BlockForm::Indented(form.to_string()),
            Some(form) => BlockForm::Delimited(form.to_string()),
            None => BlockForm::Delimited(default.to_string()),
        }
    }

    fn mark_of(n: &Node) -> Mark {
        Mark {
            double: n.props.get_bool(DOUBLE).unwrap_or(false),
            attrs: string(n, MARK),
        }
    }

    fn is_inline(n: &Node) -> bool {
        matches!(
            n.kind.as_str(),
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

    fn paragraph(inlines: Vec<Inline>) -> Block {
        Block::Paragraph {
            inlines,
            attrs: None,
            span: NONE,
        }
    }

    fn text(text: String) -> Inline {
        Inline::Text { text, span: NONE }
    }

    /// AsciiDoc's name for a list style.
    fn list_style(style: &str) -> Option<&'static str> {
        let name: String = style.chars().filter(char::is_ascii_alphabetic).collect();
        const STYLES: [&str; 11] = [
            "arabic",
            "decimal",
            "loweralpha",
            "upperalpha",
            "lowerroman",
            "upperroman",
            "lowergreek",
            "square",
            "circle",
            "disc",
            "none",
        ];
        STYLES
            .into_iter()
            .find(|known| name.eq_ignore_ascii_case(known))
    }

    impl<'d> Translator<'d> {
        fn warn(&mut self, loss: Loss, kind: WarningKind, message: String) {
            if self.warned.insert(message.clone()) {
                self.warnings
                    .push(FidelityWarning::new(loss, kind, message));
            }
        }

        /// Warn about properties of `n` that the output doesn't show.
        fn check_props(&mut self, n: &Node, known: &[&str]) {
            for (name, _) in n.props.iter() {
                let kept = name.starts_with("asciidoc:")
                    || known.contains(&name.as_str())
                    || matches!(name.as_str(), prop::CONTENT | prop::TIGHT);
                if !kept {
                    self.warn(
                        Loss::Minor,
                        WarningKind::UnsupportedProperty(name.clone()),
                        format!("property {name} of {} is not written", n.kind.as_str()),
                    );
                }
            }
        }

        fn unsupported(&mut self, n: &Node, message: &str) {
            let kind = n.kind.as_str().to_string();
            let message = format!("{kind}: {message}");
            self.warn(Loss::Major, WarningKind::UnsupportedNode(kind), message);
        }

        fn collect_footnotes(&mut self, n: &'d Node) {
            if let Some(label) = n.props.get_str(prop::LABEL) {
                match n.kind.as_str() {
                    node::FOOTNOTE_DEF => {
                        self.footnotes.entry(label).or_insert(n);
                    }
                    node::FOOTNOTE_REF => {
                        self.referenced.insert(label);
                    }
                    _ => {}
                }
            }
            for child in &n.children {
                self.collect_footnotes(child);
            }
        }

        fn document(&mut self, doc: &'d Document) -> AsciiDoc {
            let mut blocks = self.blocks(&doc.content.children);
            let has_title = matches!(blocks.first(), Some(Block::Heading { level: 1, .. }));
            let mut header = Vec::new();
            for (name, line) in [(AUTHOR_LINE, true), (REVISION_LINE, false)] {
                let Some(value) = doc.metadata.get_str(name) else {
                    continue;
                };
                let text = value.to_string();
                if has_title && (line || !header.is_empty()) {
                    header.push(if line {
                        Block::Author { text, span: NONE }
                    } else {
                        Block::Revision { text, span: NONE }
                    });
                } else {
                    let name = if line { "author" } else { "revnumber" };
                    header.push(Block::Attribute {
                        name: name.to_string(),
                        value: Some(text),
                        span: NONE,
                    });
                }
            }
            self.metadata(&doc.metadata, &mut header);
            let at = usize::from(has_title);
            blocks.splice(at..at, header);
            AsciiDoc { blocks, span: NONE }
        }

        fn metadata(&mut self, metadata: &Properties, header: &mut Vec<Block>) {
            for (name, value) in metadata_in_order(metadata) {
                if name == AUTHOR_LINE || name == REVISION_LINE {
                    continue;
                }
                let (name, value) = match (name.strip_prefix('!'), value) {
                    (Some(name), _) => (name, None),
                    (None, PropValue::String(value)) => (name.as_str(), Some(value.clone())),
                    (None, PropValue::Int(value)) => (name.as_str(), Some(value.to_string())),
                    (None, PropValue::Float(value)) => (name.as_str(), Some(value.to_string())),
                    (None, PropValue::Bool(true)) => (name.as_str(), Some(String::new())),
                    (None, PropValue::Bool(false)) => (name.as_str(), None),
                    (None, PropValue::List(_) | PropValue::Map(_)) => {
                        self.warn(
                            Loss::Major,
                            WarningKind::UnsupportedProperty(name.clone()),
                            format!("metadata {name} is not a single value"),
                        );
                        continue;
                    }
                };
                let valid = !name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
                    && !name.starts_with('-');
                let name = if valid {
                    name.to_string()
                } else {
                    let fixed: String = name
                        .chars()
                        .map(|c| if c.is_alphanumeric() { c } else { '_' })
                        .collect();
                    self.warn(
                        Loss::Minor,
                        WarningKind::Simplified(name.to_string()),
                        format!("metadata {name} is written as {fixed}"),
                    );
                    fixed
                };
                header.push(Block::Attribute {
                    name,
                    value,
                    span: NONE,
                });
            }
        }

        // ── Blocks ────────────────────────────────────────────────────────────

        /// Runs of inline nodes among `nodes` become paragraphs.
        fn blocks(&mut self, nodes: &'d [Node]) -> Vec<Block> {
            let mut out = Vec::new();
            let mut at = 0;
            while at < nodes.len() {
                let run = nodes[at..]
                    .iter()
                    .enumerate()
                    .take_while(|(index, n)| match n.kind.as_str() {
                        node::FOOTNOTE_DEF => self.is_referenced(n),
                        // Block comments have a form.
                        COMMENT => *index > 0 && n.props.get(FORM).is_none(),
                        _ => is_inline(n),
                    })
                    .count();
                if run > 0 {
                    let inlines = self.inlines(&nodes[at..at + run]);
                    if !inlines.is_empty() {
                        out.push(paragraph(inlines));
                    }
                    at += run;
                } else {
                    self.block(&nodes[at], &mut out);
                    at += 1;
                }
            }
            out
        }

        fn is_referenced(&self, n: &Node) -> bool {
            n.props
                .get_str(prop::LABEL)
                .is_some_and(|label| self.referenced.contains(label))
        }

        fn block(&mut self, n: &'d Node, out: &mut Vec<Block>) {
            match n.kind.as_str() {
                node::LIST => {
                    let items = self.items(n);
                    self.check_block(n, &LIST_PROPS);
                    out.push(list(n, items));
                }
                node::DEFINITION_LIST => {
                    let list = self.definition_list(n);
                    self.check_block(n, &[]);
                    out.push(list);
                }
                node::TABLE => self.table(n, out),
                node::FIGURE => self.figure(n, out),
                node::DOCUMENT => out.extend(self.blocks(&n.children)),
                node::FOOTNOTE_DEF if self.is_referenced(n) => {}
                node::PARAGRAPH | node::HEADING => {
                    let inlines = self.inlines(&n.children);
                    self.leaf(n, inlines, Vec::new(), out);
                }
                node::BLOCKQUOTE | node::DIV | "admonition" => {
                    let children = self.blocks(&n.children);
                    self.leaf(n, Vec::new(), children, out);
                }
                node::CODE_BLOCK
                | node::HORIZONTAL_RULE
                | node::RAW_BLOCK
                | "math_block"
                | "math_display"
                | COMMENT => self.leaf(n, Vec::new(), Vec::new(), out),
                _ => {
                    let before = out.len();
                    out.extend(self.blocks(&n.children));
                    let own = content(n);
                    if out.len() == before && !own.is_empty() {
                        out.push(paragraph(vec![text(own)]));
                    }
                    self.unsupported(n, "only the content is written");
                }
            }
        }

        fn check_block(&mut self, n: &Node, known: &[&str]) {
            let mut all = vec![prop::ID, prop::TITLE, "role", prop::CLASSES];
            all.extend(known);
            self.check_props(n, &all);
        }

        /// The block for `n`, whose content is already converted. This is apart
        /// from the recursion because its stack frame is large.
        fn leaf(
            &mut self,
            n: &Node,
            inlines: Vec<Inline>,
            children: Vec<Block>,
            out: &mut Vec<Block>,
        ) {
            let mut known = Vec::new();
            let block = match n.kind.as_str() {
                node::PARAGRAPH => Block::Paragraph {
                    inlines,
                    attrs: attrs_of(n),
                    span: NONE,
                },
                node::HEADING => {
                    known.push(prop::LEVEL);
                    let level = n.props.get_int(prop::LEVEL).unwrap_or(1).max(1) as usize;
                    if level > 6 {
                        self.unsupported(n, "levels above 6 are written as 6");
                    }
                    Block::Heading {
                        level: level.min(6),
                        inlines,
                        marker: match n.props.get_str(MARKER) {
                            Some("#") => HeadingMarker::Hash,
                            Some("underline") => HeadingMarker::Underline,
                            _ => HeadingMarker::Equals,
                        },
                        attrs: attrs_of(n),
                        span: NONE,
                    }
                }
                node::CODE_BLOCK => {
                    known.push(prop::LANGUAGE);
                    let literal = n.props.get_bool(LITERAL).unwrap_or(false);
                    Block::CodeBlock {
                        content: content(n),
                        language: string(n, prop::LANGUAGE).filter(|l| !l.is_empty()),
                        literal,
                        form: form_of(n, if literal { "...." } else { "----" }),
                        attrs: attrs_of(n),
                        span: NONE,
                    }
                }
                node::BLOCKQUOTE => {
                    known.push("attribution");
                    Block::Blockquote {
                        children,
                        attribution: string(n, "attribution"),
                        citation: string(n, CITATION),
                        verse: n.props.get_bool(VERSE).unwrap_or(false),
                        form: form_of(n, "____"),
                        attrs: attrs_of(n),
                        span: NONE,
                    }
                }
                node::HORIZONTAL_RULE => Block::HorizontalRule {
                    marker: string(n, MARKER).unwrap_or_else(|| "'''".to_string()),
                    attrs: attrs_of(n),
                    span: NONE,
                },
                node::DIV | "admonition" => {
                    known.extend(["class", "admonition_type"]);
                    self.div(n, children)
                }
                node::RAW_BLOCK => {
                    known.push(prop::FORMAT);
                    self.raw_block(n)
                }
                "math_block" | "math_display" => {
                    known.extend(["math:source", "math:flavor"]);
                    let Some(source) = string(n, "math:source") else {
                        self.unsupported(n, "math without source is dropped");
                        return;
                    };
                    Block::MathBlock {
                        content: source,
                        flavor: self.math_flavor(n),
                        form: form_of(n, "++++"),
                        attrs: attrs_of(n),
                        span: NONE,
                    }
                }
                _ => Block::Comment {
                    text: content(n),
                    form: form_of(n, "////"),
                    attrs: attrs_of(n),
                    span: NONE,
                },
            };
            self.check_block(n, &known);
            out.push(block);
        }

        fn math_flavor(&mut self, n: &Node) -> Option<String> {
            let flavor = string(n, "math:flavor")?;
            Some(match flavor.as_str() {
                "stem" | "latexmath" | "asciimath" => flavor,
                "latex" | "tex" => "latexmath".to_string(),
                other => {
                    let message = format!("math in {other} is written as stem");
                    self.warn(Loss::Major, WarningKind::Simplified(other.into()), message);
                    "stem".to_string()
                }
            })
        }

        fn items(&mut self, n: &'d Node) -> Vec<ListItem> {
            let mut items = Vec::new();
            for child in &n.children {
                let (blocks, checked) = if child.kind.as_str() == node::LIST_ITEM {
                    self.check_props(child, &[prop::CHECKED]);
                    let checked = child.props.get_bool(prop::CHECKED);
                    let checked = checked.or(child.props.get_bool(CHECKED));
                    (self.blocks(&child.children), checked)
                } else {
                    (self.blocks(std::slice::from_ref(child)), None)
                };
                items.push(ListItem {
                    blocks,
                    checked,
                    span: NONE,
                });
            }
            items
        }

        fn definition_list(&mut self, n: &'d Node) -> Block {
            let mut items: Vec<DefinitionItem> = Vec::new();
            for child in &n.children {
                self.check_props(child, &[]);
                if child.kind.as_str() == node::DEFINITION_TERM {
                    let term = DefinitionTerm {
                        inlines: self.inlines(&child.children),
                        span: NONE,
                    };
                    match items.last_mut().filter(|item| item.desc.is_none()) {
                        Some(item) => item.terms.push(term),
                        None => items.push(DefinitionItem {
                            terms: vec![term],
                            desc: None,
                            span: NONE,
                        }),
                    }
                    continue;
                }
                let blocks = if child.kind.as_str() == node::DEFINITION_DESC {
                    self.blocks(&child.children)
                } else {
                    self.blocks(std::slice::from_ref(child))
                };
                if items.is_empty() {
                    items.push(DefinitionItem {
                        terms: vec![DefinitionTerm {
                            inlines: Vec::new(),
                            span: NONE,
                        }],
                        desc: None,
                        span: NONE,
                    });
                }
                if let Some(item) = items.last_mut() {
                    let desc = item.desc.get_or_insert(DefinitionDesc {
                        blocks: Vec::new(),
                        span: NONE,
                    });
                    desc.blocks.extend(blocks);
                }
            }
            Block::DefinitionList {
                marker: string(n, MARKER).unwrap_or_else(|| "::".to_string()),
                items,
                attrs: attrs_of(n),
                span: NONE,
            }
        }

        fn figure(&mut self, n: &'d Node, out: &mut Vec<Block>) {
            self.check_props(n, &[prop::ID, prop::TITLE, "role", prop::CLASSES]);
            let mut attrs = block_attrs(n);
            let (captions, rest): (Vec<&Node>, Vec<&Node>) = n
                .children
                .iter()
                .partition(|child| child.kind.as_str() == node::CAPTION);
            self.caption(&captions, &mut attrs);
            if let [image] = rest.as_slice()
                && image.kind.as_str() == node::IMAGE
            {
                out.push(Block::Figure {
                    image: self.image(image),
                    attrs: boxed(attrs),
                    span: NONE,
                });
                return;
            }
            let mut children = Vec::new();
            for child in rest {
                children.extend(self.blocks(std::slice::from_ref(child)));
            }
            out.push(Block::Div {
                kind: DivKind::Example,
                children,
                form: BlockForm::Delimited("====".to_string()),
                attrs: boxed(attrs),
                span: NONE,
            });
        }

        fn caption(&mut self, captions: &[&'d Node], attrs: &mut BlockAttrs) {
            for caption in captions {
                let inlines = self.inlines(&caption.children);
                if !inlines.iter().all(|i| matches!(i, Inline::Text { .. })) {
                    self.unsupported(caption, "formatting is dropped");
                }
                attrs.title = Some(crate::tree::plain_text(&inlines));
            }
        }

        fn div(&mut self, n: &Node, children: Vec<Block>) -> Block {
            let class = string(n, "class").unwrap_or_default();
            let mut attrs = block_attrs(n);
            if class == "page-break" && n.children.is_empty() {
                return Block::PageBreak {
                    attrs: boxed(attrs),
                    span: NONE,
                };
            }
            let admonition = if n.kind.as_str() == "admonition" {
                Some(string(n, "admonition_type").unwrap_or_else(|| "note".to_string()))
            } else {
                class.strip_prefix("admonition ").map(str::to_string)
            };
            let (kind, delimiter) = match (admonition, class.as_str()) {
                (Some(name), _) => {
                    let mut name = name.to_uppercase();
                    if !crate::block::is_admonition(&name) {
                        attrs.roles.push(name.to_lowercase());
                        self.unsupported(n, "unknown admonition is written as a note");
                        name = "NOTE".to_string();
                    }
                    (DivKind::Admonition(name), "====")
                }
                (None, "example") => (DivKind::Example, "===="),
                (None, "sidebar") => (DivKind::Sidebar, "****"),
                (None, "open") => (DivKind::Open, "--"),
                (None, class) => {
                    let roles = class.split_ascii_whitespace().map(str::to_string);
                    attrs.roles.extend(roles);
                    (DivKind::Open, "--")
                }
            };
            Block::Div {
                kind,
                children,
                form: form_of(n, delimiter),
                attrs: boxed(attrs),
                span: NONE,
            }
        }

        fn raw_block(&mut self, n: &Node) -> Block {
            let format = string(n, prop::FORMAT).unwrap_or_else(|| "asciidoc".to_string());
            let content = content(n);
            if n.props.get(DIRECTIVE).is_some()
                && let Some((name, target, text)) = crate::block::parse_directive(&content)
            {
                return Block::Directive {
                    name: name.to_string(),
                    target: target.to_string(),
                    text: text.to_string(),
                    span: NONE,
                };
            }
            let mut attrs = block_attrs(n);
            if format == "html" || format == "asciidoc" {
                return Block::RawBlock {
                    format,
                    content,
                    form: form_of(n, "++++"),
                    attrs: boxed(attrs),
                    span: NONE,
                };
            }
            let message = format!("raw {format} is written as a comment");
            self.warn(
                Loss::Major,
                WarningKind::UnsupportedNode(format.clone()),
                message,
            );
            attrs.rest.named.push((prop::FORMAT.to_string(), format));
            Block::Comment {
                text: content,
                form: BlockForm::Delimited("////".to_string()),
                attrs: boxed(attrs),
                span: NONE,
            }
        }

        // ── Tables ────────────────────────────────────────────────────────────

        fn table(&mut self, n: &'d Node, out: &mut Vec<Block>) {
            self.check_props(n, &[prop::ID, prop::TITLE, "role", prop::CLASSES]);
            let mut attrs = block_attrs(n);
            let captions: Vec<&Node> = n
                .children
                .iter()
                .filter(|child| child.kind.as_str() == node::CAPTION)
                .collect();
            self.caption(&captions, &mut attrs);
            let mut rows = Vec::new();
            for child in &n.children {
                match child.kind.as_str() {
                    node::CAPTION => {}
                    node::TABLE_HEAD => self.rows(&child.children, true, &mut rows),
                    node::TABLE_BODY => self.rows(&child.children, false, &mut rows),
                    node::TABLE_FOOT => {
                        self.rows(&child.children, false, &mut rows);
                        if !attrs.has_option("footer") {
                            attrs.options.push("footer".to_string());
                        }
                    }
                    _ => self.rows(std::slice::from_ref(child), false, &mut rows),
                }
            }
            out.push(Block::Table {
                rows,
                delimiter: string(n, FORM).unwrap_or_else(|| "|===".to_string()),
                attrs: boxed(attrs),
                span: NONE,
            });
        }

        fn rows(&mut self, nodes: &'d [Node], in_head: bool, out: &mut Vec<TableRow>) {
            for row in nodes {
                let is_header = in_head || row.kind.as_str() == node::TABLE_HEADER;
                if !matches!(row.kind.as_str(), node::TABLE_ROW | node::TABLE_HEADER) {
                    self.unsupported(row, "not a table row; written as one");
                }
                let first = out.is_empty();
                let mut cells = Vec::new();
                for cell in &row.children {
                    let mut cell = self.cell(cell);
                    if is_header && !first && cell.spec.style.is_none() {
                        // Only the first row can be a header row.
                        cell.spec.style = Some('h');
                    }
                    cells.push(cell);
                }
                out.push(TableRow {
                    cells,
                    is_header: is_header && first,
                    span: NONE,
                });
            }
        }

        fn cell(&mut self, n: &'d Node) -> TableCell {
            self.check_props(n, &[prop::COLSPAN, prop::ROWSPAN, prop::ALIGN]);
            let count = |name| n.props.get_int(name).unwrap_or(1).max(1) as usize;
            let letter = |name| string(n, name).and_then(|value| value.chars().next());
            let mut cell = TableCell {
                spec: CellSpec {
                    colspan: count(prop::COLSPAN),
                    rowspan: count(prop::ROWSPAN),
                    halign: match n.props.get_str(prop::ALIGN) {
                        Some("left") => Some('<'),
                        Some("center") => Some('^'),
                        Some("right") => Some('>'),
                        _ => None,
                    },
                    valign: letter(VALIGN),
                    style: letter(STYLE),
                },
                ..TableCell::default()
            };
            let mut blocks = self.blocks(&n.children);
            match blocks.as_mut_slice() {
                [
                    Block::Paragraph {
                        inlines,
                        attrs: None,
                        ..
                    },
                ] if cell.spec.style != Some('a') => cell.inlines = std::mem::take(inlines),
                _ => cell.blocks = blocks,
            }
            cell
        }

        // ── Inlines ───────────────────────────────────────────────────────────

        fn inlines(&mut self, nodes: &'d [Node]) -> Vec<Inline> {
            let mut out = Vec::new();
            for n in nodes {
                self.inline(n, &mut out);
            }
            out
        }

        fn image(&mut self, n: &Node) -> ImageData {
            self.check_props(n, &[prop::URL, prop::ALT, "width", "height", prop::TITLE]);
            let mut attrs = attr_list(n, 4);
            if let Some(title) = string(n, prop::TITLE) {
                attrs.named.push((prop::TITLE.to_string(), title));
            }
            ImageData {
                url: string(n, TARGET)
                    .or(string(n, prop::URL))
                    .unwrap_or_default(),
                resolved: None,
                alt: string(n, prop::ALT),
                width: string(n, "width"),
                height: string(n, "height"),
                attrs,
            }
        }

        fn footnote(&mut self, n: &'d Node) -> Inline {
            let label = n.props.get_str(prop::LABEL).unwrap_or("");
            match self.footnotes.get(label).copied() {
                Some(definition) if self.written.insert(label) => {
                    let anonymous = definition.props.get_bool(ANONYMOUS).unwrap_or(false);
                    Inline::FootnoteDef {
                        label: (!anonymous).then(|| label.to_string()),
                        children: self.inlines(&definition.children),
                        span: NONE,
                    }
                }
                _ => Inline::FootnoteRef {
                    label: label.to_string(),
                    span: NONE,
                },
            }
        }

        fn inline(&mut self, n: &'d Node, out: &mut Vec<Inline>) {
            if n.kind.as_str() == node::PARAGRAPH {
                // A block in inline context, such as a footnote's paragraphs.
                if !out.is_empty() {
                    out.push(text(" ".to_string()));
                }
                out.extend(self.inlines(&n.children));
                return;
            }
            if n.kind.as_str() == node::FOOTNOTE_REF {
                let footnote = self.footnote(n);
                self.check_props(n, &[prop::LABEL]);
                out.push(footnote);
                return;
            }
            let children = self.inlines(&n.children);
            match string(n, SOURCE).filter(|_| n.kind.as_str() != node::TEXT) {
                None => self.element(n, children, out),
                Some(source) => {
                    let mut content = Vec::new();
                    self.element(n, children, &mut content);
                    out.push(sourced(source, content));
                }
            }
        }

        /// The element for `n`, whose content is already converted.
        fn element(&mut self, n: &'d Node, children: Vec<Inline>, out: &mut Vec<Inline>) {
            let mark = mark_of(n);
            let mut known = Vec::new();
            let inline = match n.kind.as_str() {
                node::TEXT => {
                    let content = content(n);
                    let form = match n.props.get_str(PASS) {
                        Some("+") => Some(PassForm::Plus),
                        Some("++") => Some(PassForm::DoublePlus),
                        Some("$$") => Some(PassForm::Dollars),
                        _ => None,
                    };
                    match (string(n, SOURCE), form) {
                        (Some(source), _) => Inline::Symbol {
                            source,
                            text: content,
                            span: NONE,
                        },
                        (None, Some(form)) => Inline::Passthrough {
                            content,
                            form,
                            children: Vec::new(),
                            span: NONE,
                        },
                        (None, None) => text(content),
                    }
                }
                node::EMPHASIS => Inline::Emphasis(children, mark, NONE),
                node::STRONG => Inline::Strong(children, mark, NONE),
                node::STRIKEOUT => Inline::Strikeout(children, mark, NONE),
                node::UNDERLINE => Inline::Underline(children, mark, NONE),
                node::SUBSCRIPT => Inline::Subscript(children, mark, NONE),
                node::SUPERSCRIPT => Inline::Superscript(children, mark, NONE),
                node::SMALL_CAPS => Inline::SmallCaps(children, mark, NONE),
                node::CODE => {
                    let children = if n.children.is_empty() {
                        vec![text(content(n))]
                    } else {
                        children
                    };
                    Inline::Code(children, mark, NONE)
                }
                node::QUOTED => {
                    known.push(prop::QUOTE_TYPE);
                    Inline::Quoted {
                        quote_type: match n.props.get_str(prop::QUOTE_TYPE) {
                            Some("single") => QuoteType::Single,
                            _ => QuoteType::Double,
                        },
                        children,
                        mark,
                        span: NONE,
                    }
                }
                node::LINK => {
                    known.extend([prop::URL, prop::TITLE, "target"]);
                    link(n, children)
                }
                node::IMAGE => Inline::Image(self.image(n), NONE),
                node::LINE_BREAK => Inline::LineBreak { span: NONE },
                node::SOFT_BREAK => Inline::SoftBreak { span: NONE },
                node::FOOTNOTE_DEF if self.is_referenced(n) => return,
                node::SPAN => {
                    known.extend([prop::ID, "class", prop::TITLE, "role", prop::CLASSES]);
                    self.check_props(n, &known);
                    return span(n, mark, children, out);
                }
                node::RAW_INLINE => {
                    known.push(prop::FORMAT);
                    match self.raw_inline(n) {
                        Some(inline) => inline,
                        None => return,
                    }
                }
                "math_inline" => {
                    known.extend(["math:source", "math:flavor"]);
                    Inline::MathInline {
                        content: string(n, "math:source").unwrap_or_default(),
                        flavor: self.math_flavor(n),
                        span: NONE,
                    }
                }
                COMMENT => Inline::Comment {
                    text: content(n),
                    span: NONE,
                },
                _ => {
                    self.unsupported(n, "only the content is written");
                    let own = content(n);
                    if n.children.is_empty() && !own.is_empty() {
                        out.push(text(own));
                    }
                    out.extend(children);
                    return;
                }
            };
            self.check_props(n, &known);
            out.push(inline);
        }

        fn raw_inline(&mut self, n: &Node) -> Option<Inline> {
            let format = string(n, prop::FORMAT).unwrap_or_else(|| "asciidoc".to_string());
            let content = content(n);
            if n.props.get(DIRECTIVE).is_some()
                && let Some((name, target, text)) = crate::block::parse_directive(&content)
            {
                return Some(Inline::Directive {
                    name: name.to_string(),
                    target: target.to_string(),
                    text: text.to_string(),
                    span: NONE,
                });
            }
            match format.as_str() {
                "asciidoc" => Some(Inline::RawInline {
                    format,
                    content,
                    span: NONE,
                }),
                "html" => {
                    let form = match n.props.get_str(PASS) {
                        Some("pass:") => PassForm::Macro(String::new()),
                        _ => PassForm::TriplePlus,
                    };
                    Some(Inline::Passthrough {
                        content,
                        form,
                        children: Vec::new(),
                        span: NONE,
                    })
                }
                _ => {
                    let message = format!("inline raw {format} is dropped");
                    self.warn(Loss::Major, WarningKind::UnsupportedNode(format), message);
                    None
                }
            }
        }
    }

    /// An attribute reference or `pass` macro that stands for `content`.
    fn sourced(source: String, content: Vec<Inline>) -> Inline {
        match source.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            Some(name) => Inline::AttributeRef {
                name: name.to_string(),
                value: crate::tree::plain_text(&content).into(),
                content: content.into(),
                span: NONE,
            },
            None => Inline::RawInline {
                format: "asciidoc".to_string(),
                content: source,
                span: NONE,
            },
        }
    }

    const LIST_PROPS: [&str; 4] = [prop::ORDERED, prop::START, LIST_STYLE, prop::LIST_STYLE];

    fn list(n: &Node, items: Vec<ListItem>) -> Block {
        let ordered = n.props.get_bool(prop::ORDERED).unwrap_or(false);
        let marker = string(n, MARKER).unwrap_or_default();
        let mut attrs = block_attrs(n);
        let style = string(n, LIST_STYLE).or(string(n, prop::LIST_STYLE));
        if let Some(style) = style {
            let style = list_style(&style).map(str::to_string).unwrap_or(style);
            if attrs.style.is_some() || marker_style(&marker) != Some(style.as_str()) {
                attrs.style = Some(style);
            }
        }
        let is_numbered = marker.starts_with(|c: char| c.is_ascii_digit());
        if let Some(start) = n.props.get_int(prop::START)
            && ordered
            && start != 1
            && !is_numbered
        {
            let named = &mut attrs.rest.named;
            named.push((prop::START.to_string(), start.to_string()));
        }
        Block::List {
            ordered,
            marker,
            items,
            attrs: boxed(attrs),
            span: NONE,
        }
    }

    fn span(n: &Node, mark: Mark, children: Vec<Inline>, out: &mut Vec<Inline>) {
        let id = string(n, prop::ID);
        if let Some(id) = id.clone().filter(|_| n.children.is_empty()) {
            out.push(Inline::Anchor {
                id,
                reftext: string(n, prop::TITLE),
                form: match n.props.get_str(FORM) {
                    Some("bibliography") => AnchorForm::Bibliography,
                    Some("anchor-macro") => AnchorForm::Macro,
                    _ => AnchorForm::Brackets,
                },
                span: NONE,
            });
            return;
        }
        let class = string(n, "class").unwrap_or_default();
        if class == "highlight" && id.is_none() {
            out.push(Inline::Highlight(children, mark, NONE));
            return;
        }
        let roles: Vec<String> = [class, string(n, "role").unwrap_or_default()]
            .iter()
            .flat_map(|names| names.split_ascii_whitespace())
            .map(str::to_string)
            .collect();
        let attrs = mark
            .attrs
            .or_else(|| Mark::attrs_for(id.as_deref(), &roles));
        if attrs.is_none() {
            out.extend(children);
            return;
        }
        let double = mark.double;
        out.push(Inline::Styled(children, Mark { double, attrs }, NONE));
    }

    fn link(n: &Node, mut children: Vec<Inline>) -> Inline {
        let full = string(n, prop::URL).unwrap_or_default();
        let form = match n.props.get_str(FORM) {
            Some("macro") => LinkForm::Macro,
            Some("url") => LinkForm::Url,
            Some("bare") => LinkForm::Bare,
            Some("angle") => LinkForm::Angle,
            Some("mailto") => LinkForm::Mailto,
            Some("email") => LinkForm::Email,
            Some("xref") => LinkForm::Xref,
            Some("xref-macro") => LinkForm::XrefMacro,
            _ if full.starts_with('#') => LinkForm::Xref,
            _ if full.starts_with("mailto:") => LinkForm::Mailto,
            _ if ["https://", "http://", "ftp://", "irc://"]
                .iter()
                .any(|scheme| full.starts_with(scheme)) =>
            {
                LinkForm::Url
            }
            _ => LinkForm::Macro,
        };
        let shown = match form {
            LinkForm::Xref | LinkForm::XrefMacro => full.strip_prefix('#').unwrap_or(&full),
            LinkForm::Mailto | LinkForm::Email => full.strip_prefix("mailto:").unwrap_or(&full),
            _ => &full,
        }
        .to_string();
        let is_default =
            matches!(children.as_slice(), [Inline::Text { text, .. }] if *text == shown);
        if is_default {
            children.clear();
        }
        let form = match form {
            LinkForm::Bare | LinkForm::Angle if !children.is_empty() => LinkForm::Url,
            LinkForm::Email if !children.is_empty() => LinkForm::Mailto,
            form => form,
        };
        let mut attrs = attr_list(n, 2);
        if let Some(title) = string(n, prop::TITLE) {
            attrs.named.push((prop::TITLE.to_string(), title));
        }
        Inline::Link {
            url: string(n, TARGET).unwrap_or(shown),
            resolved: None,
            children,
            target: string(n, "target"),
            form,
            attrs,
            span: NONE,
        }
    }
}

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};

#[cfg(all(test, feature = "reader-ast", feature = "writer-builder"))]
mod tests {
    use super::*;
    use rescribe_std::Node;
    use rescribe_std::builder::doc;

    #[test]
    fn source_survives_the_document() {
        for source in [
            "= Title\nJane Doe\n:toc:\n\n[#a.b]\n== Section\n\nText *b* `c` (C).\n",
            "[start=3]\n. a\n.. b\n+\npara\n\n* [x] c\n",
            "a:: b\nc::\n+\n----\nd\n----\n",
            ".T\n[source,rust,linenums]\n----\nx\n----\n\n[quote,A,B]\n____\nq\n____\n",
            "[cols=\"1,2a\"]\n|===\n|a |b\n\n2+^|c\n|===\n",
            "link:x[t,window=_blank] <<id>> footnote:[n] https://a.org +++<b>+++ kbd:[A]\n",
            "ifdef::x[]\n\n// c\n\n<<<\n\n[NOTE]\n====\nn\n====\n\nTIP: t\n",
            ":u: https://a.org\n:v: 1\n\nlink:{v}[t] {u}[t] {u}/x[t] {u} image:{v}[]\n",
            "pass:c[<b>] pass:q[*w*] pass:[<i>] {counter:n} ((t)) (((a,b)))\n",
            "a:: b\n// c\nd\n\n[#i.r]#x# [.p.q]#y# don't\n",
            "a. x\n\n[NOTE]\n* y\n\n> q\n> -- A, B\n\n\"q\"\n-- A\n",
        ] {
            let parsed = parse(source).expect("parsing doesn't fail").value;
            let out = emit(&parsed).expect("writing doesn't fail").value;
            let out = String::from_utf8(out).expect("output is UTF-8");
            assert_eq!(
                crate::parse_str(&out).0.strip_spans(),
                crate::parse_str(source).0.strip_spans(),
                "{source:?} -> {out:?}"
            );
        }
    }

    #[test]
    fn losses_of_the_writer_are_warnings() {
        let open = Node::new("div")
            .prop("class", "open")
            .child(Node::new("paragraph").child(Node::new("text").prop("content", "x")));
        let mut document = doc(|d| d);
        document.content.children = vec![Node::new("div").prop("class", "open").child(open)];
        let result = emit(&document).expect("writing doesn't fail");
        assert_eq!(result.warnings.len(), 1);
    }

    #[test]
    fn heading_levels_match() {
        let document = doc(|d| d.heading(1, |h| h.text("Title")));
        let out = emit(&document).expect("writing doesn't fail").value;
        assert_eq!(out, b"= Title\n");
    }

    #[test]
    fn unknown_properties_are_reported() {
        let mut document = doc(|d| d.para(|p| p.text("x")));
        document.content.children[0].props.set("style:color", "red");
        let result = emit(&document).expect("writing doesn't fail");
        assert_eq!(result.warnings.len(), 1);
    }
}
