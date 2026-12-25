//! Translation between [`ManDoc`](crate::ManDoc) and rescribe's `Document`.
//!
//! What has no counterpart in the standard node kinds is kept in properties
//! named `man:*` and in `raw_block`/`raw_inline` nodes with the format `man`.
//! Small text (`.SM`, `.SB`), `.OP` and the command of `.SY` are `span`s with
//! `man:macro`, and `.MR` is a link to `man:page(section)`, as in groff.
//! Which of several equivalent notations the source used (`.B` or `\fB`,
//! `\(co` or `©`) is not carried over.

/// Paragraph macro (`P`, `LP`, `HP`, `IP`, `SY`) if it isn't `.PP`; `EX` on code
/// blocks; the macro of a span.
const MACRO: &str = "man:macro";
const INDENT: &str = "man:indent";
const MARKER: &str = "man:marker";
/// On a block other than a paragraph: the paragraph macro right before it, which
/// sets the space above it and the indentation.
const PARAGRAPH_MACRO: &str = "man:paragraph_macro";
const PARAGRAPH_INDENT: &str = "man:paragraph_indent";
/// On a comment: it's a hint which preprocessors the page needs.
const HINT: &str = "man:hint";
/// In the metadata: how many of the document's children come before `.TH`.
const HEADER_INDEX: &str = "man:header_index";
/// Node kind of comments, shared with other formats.
const COMMENT: &str = "comment";
const FORMAT: &str = "man";

/// The text in a tree of nodes.
#[cfg(any(feature = "reader-ast", feature = "writer-builder"))]
fn plain_text(nodes: &[rescribe_core::Node], out: &mut String) {
    for node in nodes {
        if let Some(text) = node.props.get_str(rescribe_std::prop::CONTENT) {
            out.push_str(text);
        }
        plain_text(&node.children, out);
    }
}

#[cfg(all(feature = "reader-ast", feature = "rescribe"))]
mod read {
    use super::*;
    use crate::ast::*;
    use crate::escape::has_effect;
    use crate::parse::Marker;
    use rescribe_core::{
        ConversionResult, Document, FidelityWarning, Node, ParseError, Properties,
        Severity as Loss, WarningKind,
    };
    use rescribe_std::{node, prop};

    /// Parse man page source into a document.
    pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
        let (man, diagnostics) = crate::parse::parse(input);
        let mut reader = Reader::default();
        reader.warnings.extend(diagnostics.into_iter().map(problem));
        let (before, after) = man.blocks.split_at(man.header_index.min(man.blocks.len()));
        let mut children = reader.blocks(before);
        let header_index = children.len();
        children.extend(reader.blocks(after));

        let mut metadata = Properties::new();
        if header_index > 0 {
            metadata.set(HEADER_INDEX, header_index as i64);
        }
        for (key, value) in [
            ("title", man.title),
            ("section", man.section),
            ("date", man.date),
            ("source", man.source),
            ("manual", man.manual),
        ] {
            if let Some(value) = value {
                metadata.set(key, value);
            }
        }
        if !man.extra.is_empty() {
            reader.lost(man.span, "arguments of .TH past the fifth");
        }
        let doc = Document {
            content: Node::new(node::DOCUMENT).children(children),
            resources: Default::default(),
            metadata,
            source: None,
        };
        Ok(ConversionResult::with_warnings(doc, reader.warnings))
    }

    #[derive(Default)]
    struct Reader {
        warnings: Vec<FidelityWarning>,
    }

    /// Something wrong with the source, which the parser made the best of.
    fn problem(diagnostic: Diagnostic) -> FidelityWarning {
        let severity = match diagnostic.severity {
            Severity::Info => Loss::Info,
            Severity::Warning => Loss::Minor,
            Severity::Error => Loss::Error,
        };
        let kind = WarningKind::FeatureLost(diagnostic.code.to_string());
        FidelityWarning::new(severity, kind, diagnostic.message).at(rescribe_core::Span {
            start: diagnostic.span.start,
            end: diagnostic.span.end,
        })
    }

    fn at(node: Node, span: Span) -> Node {
        node.span(rescribe_core::Span {
            start: span.start,
            end: span.end,
        })
    }

    fn with(node: Node, key: &str, value: &Option<String>) -> Node {
        match value {
            Some(value) => node.prop(key, value.clone()),
            None => node,
        }
    }

    fn raw(kind: &str, source: &str) -> Node {
        Node::new(kind)
            .prop(prop::FORMAT, FORMAT)
            .prop(prop::CONTENT, source)
    }

    impl Reader {
        fn lost(&mut self, span: Span, what: &str) {
            self.warnings.push(
                FidelityWarning::new(Loss::Minor, WarningKind::FeatureLost(what.into()), what).at(
                    rescribe_core::Span {
                        start: span.start,
                        end: span.end,
                    },
                ),
            );
        }

        fn blocks(&mut self, blocks: &[Block]) -> Vec<Node> {
            let mut nodes = Vec::new();
            let mut paragraph = None;
            for block in blocks {
                match block {
                    Block::Paragraph {
                        form,
                        indent,
                        inlines,
                        ..
                    } if inlines.is_empty() => {
                        paragraph = form.name().map(|name| (name, indent));
                        continue;
                    }
                    Block::IndentedParagraph {
                        indent, inlines, ..
                    } if inlines.is_empty() => {
                        paragraph = Some(("IP", indent));
                        continue;
                    }
                    Block::Paragraph { .. }
                    | Block::IndentedParagraph { .. }
                    | Block::Heading { .. } => paragraph = None,
                    _ => {}
                }
                let mut node = self.block(block);
                if let Some((name, indent)) = paragraph.take() {
                    node = with(node.prop(PARAGRAPH_MACRO, name), PARAGRAPH_INDENT, indent);
                }
                nodes.push(node);
            }
            nodes
        }

        fn block(&mut self, block: &Block) -> Node {
            let (node, span) = match block {
                Block::Heading {
                    level,
                    inlines,
                    span,
                } => (
                    Node::new(node::HEADING)
                        .prop(prop::LEVEL, i64::from(*level))
                        .children(self.inlines(inlines)),
                    span,
                ),
                Block::Paragraph {
                    form,
                    indent,
                    inlines,
                    span,
                } => {
                    let mut node = Node::new(node::PARAGRAPH).children(self.inlines(inlines));
                    if let Some(name) = form.name().filter(|&name| name != "PP") {
                        node = node.prop(MACRO, name);
                    }
                    (with(node, INDENT, indent), span)
                }
                Block::IndentedParagraph {
                    indent,
                    inlines,
                    span,
                } => {
                    let node = Node::new(node::PARAGRAPH)
                        .prop(MACRO, "IP")
                        .children(self.inlines(inlines));
                    (with(node, INDENT, indent), span)
                }
                Block::CodeBlock { inlines, span } => (self.code_block(inlines), span),
                Block::ExampleBlock { inlines, span } => {
                    (self.code_block(inlines).prop(MACRO, "EX"), span)
                }
                Block::Synopsis { inlines, span } => {
                    let node = Node::new(node::PARAGRAPH).prop(MACRO, "SY");
                    (node.children(self.inlines(inlines)), span)
                }
                Block::Inset {
                    indent,
                    blocks,
                    span,
                } => {
                    let node = Node::new(node::BLOCKQUOTE).children(self.blocks(blocks));
                    (with(node, INDENT, indent), span)
                }
                Block::List {
                    ordered,
                    items,
                    span,
                } => {
                    let mut node = Node::new(node::LIST).prop(prop::ORDERED, *ordered);
                    if let Some(Marker::Number { number, .. }) =
                        items.first().and_then(|item| Marker::new(&item.marker))
                    {
                        node = node.prop(prop::START, i64::from(number));
                    }
                    for item in items {
                        let child = Node::new(node::LIST_ITEM)
                            .prop(MARKER, item.marker.clone())
                            .children(self.blocks(&item.blocks));
                        node = node.child(at(with(child, INDENT, &item.indent), item.span));
                    }
                    (node, span)
                }
                Block::DefinitionList { items, span } => {
                    let mut node = Node::new(node::DEFINITION_LIST);
                    for item in items {
                        for term in &item.terms {
                            let child = Node::new(node::DEFINITION_TERM)
                                .children(self.inlines(&term.inlines));
                            node = node.child(at(with(child, INDENT, &item.indent), term.span));
                        }
                        let desc =
                            Node::new(node::DEFINITION_DESC).children(self.blocks(&item.blocks));
                        node = node.child(at(desc, item.span));
                    }
                    (node, span)
                }
                Block::VerticalSpace { distance, span } => {
                    let source = match distance {
                        Some(distance) => format!(".sp {distance}"),
                        None => ".sp".to_string(),
                    };
                    (raw(node::RAW_BLOCK, &source), span)
                }
                Block::HorizontalRule { span } => (Node::new(node::HORIZONTAL_RULE), span),
                Block::Comment { text, hint, span } => {
                    let node = Node::new(COMMENT).prop(prop::CONTENT, text.clone());
                    (if *hint { node.prop(HINT, true) } else { node }, span)
                }
                Block::Raw { source, span } => (raw(node::RAW_BLOCK, source), span),
            };
            at(node, *span)
        }

        fn code_block(&mut self, inlines: &[Inline]) -> Node {
            let mut text = String::new();
            self.plain_text(inlines, &mut text);
            Node::new(node::CODE_BLOCK).prop(prop::CONTENT, text)
        }

        /// The text of a display, which a code block can't have markup in.
        fn plain_text(&mut self, inlines: &[Inline], out: &mut String) {
            for inline in inlines {
                match inline {
                    Inline::Text(text, _) | Inline::Code(text, _) => out.push_str(text),
                    Inline::Escape { source, text, span } => {
                        out.push_str(text);
                        if text.is_empty() && has_effect(source) {
                            self.lost(*span, "escape sequence in a code block");
                        }
                    }
                    Inline::Bold(children, span)
                    | Inline::Italic(children, span)
                    | Inline::Superscript(children, span)
                    | Inline::Subscript(children, span) => {
                        self.lost(*span, "style in a code block");
                        self.plain_text(children, out);
                    }
                    Inline::Link {
                        children,
                        trailing,
                        span,
                        ..
                    } => {
                        self.lost(*span, "link in a code block");
                        self.plain_text(children, out);
                        self.plain_text(trailing, out);
                    }
                    Inline::Macro { name, args, span } => {
                        self.lost(*span, "macro in a code block");
                        for part in macro_parts(*name, args) {
                            match part {
                                Part::Text(text) => out.push_str(text),
                                Part::Arg(arg) => self.plain_text(arg, out),
                            }
                        }
                    }
                    Inline::SoftBreak(_) | Inline::LineBreak(_) => out.push('\n'),
                    Inline::LineJoin(_) => {}
                    Inline::Comment { span, .. } => self.lost(*span, "comment in a code block"),
                    Inline::Raw { source, span } => match blank_lines(source) {
                        Some(n) => out.extend(std::iter::repeat_n('\n', n)),
                        None => self.lost(*span, "request in a code block"),
                    },
                }
            }
        }

        fn inlines(&mut self, inlines: &[Inline]) -> Vec<Node> {
            let mut out = Out::default();
            self.push_inlines(inlines, &mut out);
            out.finish()
        }

        fn push_inlines(&mut self, inlines: &[Inline], out: &mut Out) {
            for (i, inline) in inlines.iter().enumerate() {
                let (node, span) = match inline {
                    Inline::Text(text, span) => {
                        out.text(text, *span);
                        continue;
                    }
                    Inline::Escape { source, text, span } => {
                        if !text.is_empty() {
                            out.text(text, *span);
                            continue;
                        }
                        if !has_effect(source) {
                            continue;
                        }
                        (raw(node::RAW_INLINE, source), span)
                    }
                    Inline::Bold(children, span) => (self.styled(node::STRONG, children), span),
                    Inline::Italic(children, span) => (self.styled(node::EMPHASIS, children), span),
                    Inline::Superscript(children, span) => {
                        (self.styled(node::SUPERSCRIPT, children), span)
                    }
                    Inline::Subscript(children, span) => {
                        (self.styled(node::SUBSCRIPT, children), span)
                    }
                    Inline::Code(text, span) => (
                        Node::new(node::CODE).prop(prop::CONTENT, text.clone()),
                        span,
                    ),
                    Inline::Link {
                        form,
                        url,
                        children,
                        trailing,
                        span,
                    } => {
                        let mut link = self.styled(node::LINK, children);
                        if children.is_empty() {
                            // The URL is printed if there's no text.
                            link = link.child(at(
                                Node::new(node::TEXT).prop(prop::CONTENT, url.clone()),
                                *span,
                            ));
                        }
                        let url = match form {
                            LinkForm::Mt => format!("mailto:{url}"),
                            _ => url.clone(),
                        };
                        out.push(at(link.prop(prop::URL, url), *span));
                        self.push_inlines(trailing, out);
                        continue;
                    }
                    Inline::Macro { name, args, span } => {
                        self.push_macro(*name, args, *span, out);
                        continue;
                    }
                    Inline::SoftBreak(span) => {
                        // A line that starts with a space starts a new output line.
                        let breaks = matches!(
                            inlines.get(i + 1),
                            Some(Inline::Text(text, _)) if text.starts_with(' ')
                        );
                        let kind = if breaks {
                            node::LINE_BREAK
                        } else {
                            node::SOFT_BREAK
                        };
                        (Node::new(kind), span)
                    }
                    Inline::LineBreak(span) => (Node::new(node::LINE_BREAK), span),
                    Inline::LineJoin(_) => continue,
                    Inline::Comment { text, span, .. } => {
                        (Node::new(COMMENT).prop(prop::CONTENT, text.clone()), span)
                    }
                    Inline::Raw { source, span } => (raw(node::RAW_INLINE, source), span),
                };
                out.push(at(node, *span));
            }
        }

        fn push_macro(
            &mut self,
            name: InlineMacro,
            args: &[Vec<Inline>],
            span: Span,
            out: &mut Out,
        ) {
            let mut content = Out::default();
            // What follows a man page reference isn't part of the link.
            let (args, trailing) = match name {
                InlineMacro::Mr => args.split_at(args.len().min(2)),
                _ => (args, &args[..0]),
            };
            for part in macro_parts(name, args) {
                match part {
                    Part::Text(text) => content.text(text, span),
                    Part::Arg(arg) => self.push_inlines(arg, &mut content),
                }
            }
            let children = content.finish();
            match name {
                InlineMacro::Mr => {
                    let mut url = "man:".to_string();
                    plain_text(&children, &mut url);
                    out.push(at(
                        Node::new(node::LINK)
                            .prop(prop::URL, url)
                            .children(children),
                        span,
                    ));
                }
                InlineMacro::Sm | InlineMacro::Sb | InlineMacro::Op | InlineMacro::Sy => {
                    out.push(at(
                        Node::new(node::SPAN)
                            .prop(MACRO, name.name())
                            .children(children),
                        span,
                    ));
                }
                _ => out.append(children),
            }
            for arg in trailing {
                self.push_inlines(arg, out);
            }
        }

        fn styled(&mut self, kind: &str, children: &[Inline]) -> Node {
            Node::new(kind).children(self.inlines(children))
        }
    }

    enum Part<'a> {
        Text(&'static str),
        Arg(&'a [Inline]),
    }

    /// The arguments of a macro with the text it puts around them.
    fn macro_parts(name: InlineMacro, args: &[Vec<Inline>]) -> Vec<Part<'_>> {
        let mut parts = Vec::new();
        for (i, arg) in args.iter().enumerate() {
            match (name, i) {
                (InlineMacro::Op, 0) => parts.push(Part::Text("[")),
                (InlineMacro::Op, _) => parts.push(Part::Text(" ")),
                (InlineMacro::Mr, 1) => parts.push(Part::Text("(")),
                _ => {}
            }
            parts.push(Part::Arg(arg));
            if (name, i) == (InlineMacro::Mr, 1) {
                parts.push(Part::Text(")"));
            }
        }
        if name == InlineMacro::Op {
            parts.push(Part::Text("]"));
        }
        parts
    }

    /// Inline nodes, with text and characters written as escapes in one text node.
    #[derive(Default)]
    struct Out {
        nodes: Vec<Node>,
        text: String,
        span: Span,
    }

    impl Out {
        fn text(&mut self, text: &str, span: Span) {
            if self.text.is_empty() {
                self.span = span;
            }
            self.span.end = span.end;
            self.text.push_str(text);
        }

        fn push(&mut self, node: Node) {
            self.end_text();
            self.nodes.push(node);
        }

        /// Add nodes made by another `Out`.
        fn append(&mut self, nodes: Vec<Node>) {
            for node in nodes {
                match (
                    node.kind.as_str(),
                    node.props.get_str(prop::CONTENT),
                    &node.span,
                ) {
                    (node::TEXT, Some(text), Some(span)) => {
                        self.text(text, Span::new(span.start, span.end));
                    }
                    _ => self.push(node),
                }
            }
        }

        fn end_text(&mut self) {
            if !self.text.is_empty() {
                let text = std::mem::take(&mut self.text);
                self.nodes.push(at(
                    Node::new(node::TEXT).prop(prop::CONTENT, text),
                    self.span,
                ));
            }
        }

        fn finish(mut self) -> Vec<Node> {
            self.end_text();
            self.nodes
        }
    }

    /// How many blank lines a request makes where lines aren't filled, if it's
    /// a `.sp` that does nothing else.
    fn blank_lines(source: &str) -> Option<usize> {
        let distance = source.strip_prefix(".sp")?;
        match distance.trim() {
            "" => Some(1),
            distance => distance
                .strip_suffix('v')
                .unwrap_or(distance)
                .parse::<u8>()
                .ok()
                .map(usize::from),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn children(input: &str) -> Vec<Node> {
            parse(input).unwrap().value.content.children
        }

        fn kinds(nodes: &[Node]) -> Vec<&str> {
            nodes.iter().map(|n| n.kind.as_str()).collect()
        }

        #[test]
        fn title_is_metadata() {
            let doc = parse(".TH TEST 1 \"2024-01-01\" \"Version 1.0\"")
                .unwrap()
                .value;
            assert_eq!(doc.metadata.get_str("title"), Some("TEST"));
            assert_eq!(doc.metadata.get_str("section"), Some("1"));
            assert!(doc.content.children.is_empty());
        }

        #[test]
        fn text_and_character_escapes_merge() {
            let nodes = children(".SH NAME\ntest \\- a test\n");
            assert_eq!(kinds(&nodes), ["heading", "paragraph"]);
            assert_eq!(kinds(&nodes[1].children), ["text"]);
            assert_eq!(
                nodes[1].children[0].props.get_str(prop::CONTENT),
                Some("test - a test")
            );
        }

        #[test]
        fn font_macros_are_inline() {
            let nodes = children("see\n.BR ls (1),\nand\n.I more\n");
            assert_eq!(
                kinds(&nodes[0].children),
                [
                    "text",
                    "soft_break",
                    "strong",
                    "text",
                    "soft_break",
                    "text",
                    "soft_break",
                    "emphasis"
                ]
            );
        }

        #[test]
        fn styles_lost_in_code_blocks_are_reported() {
            assert!(parse(".nf\na \\fBb\\fR\n.fi\n").unwrap().has_warnings());
        }
    }
}

#[cfg(all(feature = "writer-builder", feature = "rescribe"))]
mod write {
    use super::*;
    use crate::ast::*;
    use rescribe_core::{
        ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node,
        Severity as Loss, WarningKind,
    };
    use rescribe_std::{node, prop};

    /// Emit a document as man page source.
    pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        emit_with_options(doc, &EmitOptions::default())
    }

    /// Emit a document as man page source with custom options.
    pub fn emit_with_options(
        doc: &Document,
        _options: &EmitOptions,
    ) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        let field = |key: &str| {
            let prefixed = format!("man:{key}");
            doc.metadata
                .get_str(key)
                .or_else(|| doc.metadata.get_str(&prefixed))
                .map(str::to_string)
        };
        let mut writer = Lowering::default();
        let children = &doc.content.children;
        let before = doc.metadata.get_int(HEADER_INDEX).unwrap_or(0);
        let (before, after) =
            children.split_at(usize::try_from(before).unwrap_or(0).min(children.len()));
        let mut blocks = writer.blocks(before);
        let header_index = blocks.len();
        blocks.extend(writer.blocks(after));
        let man = ManDoc {
            title: field("title"),
            section: field("section"),
            date: field("date"),
            source: field("source"),
            manual: field("manual"),
            header_index,
            blocks,
            ..ManDoc::default()
        };
        Ok(ConversionResult::with_warnings(
            crate::emit::emit(&man),
            writer.warnings,
        ))
    }

    #[derive(Default)]
    struct Lowering {
        /// In a construct limited to one line of source.
        one_line: bool,
        warnings: Vec<FidelityWarning>,
    }

    fn string(node: &Node, key: &str) -> String {
        node.props.get_str(key).unwrap_or_default().to_string()
    }

    fn optional(node: &Node, key: &str) -> Option<String> {
        node.props.get_str(key).map(str::to_string)
    }

    fn is_inline(node: &Node) -> bool {
        matches!(
            node.kind.as_str(),
            node::TEXT
                | node::STRONG
                | node::EMPHASIS
                | node::UNDERLINE
                | node::STRIKEOUT
                | node::CODE
                | node::LINK
                | node::IMAGE
                | node::SUPERSCRIPT
                | node::SUBSCRIPT
                | node::LINE_BREAK
                | node::SOFT_BREAK
                | node::SPAN
                | node::RAW_INLINE
                | node::FOOTNOTE_REF
        )
    }

    fn is_man(node: &Node) -> bool {
        node.props.get_str(prop::FORMAT) == Some(FORMAT)
    }

    fn paragraph(inlines: Vec<Inline>) -> Block {
        Block::Paragraph {
            form: ParagraphForm::Pp,
            indent: None,
            inlines,
            span: Span::NONE,
        }
    }

    /// A paragraph macro whose only purpose is what it does to the next block.
    fn empty_paragraph(name: &str, indent: Option<String>) -> Block {
        let inlines = Vec::new();
        let span = Span::NONE;
        let form = match name {
            "IP" => {
                return Block::IndentedParagraph {
                    indent,
                    inlines,
                    span,
                };
            }
            "P" => ParagraphForm::P,
            "LP" => ParagraphForm::Lp,
            "HP" => ParagraphForm::Hp,
            _ => ParagraphForm::Pp,
        };
        Block::Paragraph {
            form,
            indent,
            inlines,
            span,
        }
    }

    /// The lines of a display.
    fn code_lines(node: &Node) -> Vec<Inline> {
        let content = string(node, prop::CONTENT);
        let mut inlines = Vec::new();
        for (i, line) in content.lines().enumerate() {
            if i > 0 {
                inlines.push(Inline::SoftBreak(Span::NONE));
            }
            inlines.extend(Inline::from_plain_text(line));
        }
        inlines
    }

    impl Lowering {
        fn unsupported(&mut self, node: &Node) {
            let kind = node.kind.as_str();
            self.warnings.push(FidelityWarning::new(
                Loss::Major,
                WarningKind::UnsupportedNode(kind.to_string()),
                format!("man pages have no {kind}; only its text was kept"),
            ));
        }

        fn lost(&mut self, what: &str, message: &str) {
            self.warnings.push(FidelityWarning::new(
                Loss::Minor,
                WarningKind::Simplified(what.into()),
                message,
            ));
        }

        /// Blocks, with loose inline nodes gathered into paragraphs.
        fn blocks(&mut self, nodes: &[Node]) -> Vec<Block> {
            let mut out = Vec::new();
            for group in nodes.chunk_by(|a, b| is_inline(a) && is_inline(b)) {
                if is_inline(&group[0]) {
                    let inlines = self.inlines(group);
                    if !inlines.is_empty() {
                        out.push(paragraph(inlines));
                    }
                } else {
                    self.block(&group[0], &mut out);
                }
            }
            out
        }

        /// Like [`Self::blocks`], for the content of a list item, where a `.PP`
        /// would end the list.
        fn item_blocks(&mut self, nodes: &[Node]) -> Vec<Block> {
            let mut blocks = self.blocks(nodes);
            blocks.retain(|b| !matches!(b, Block::Paragraph { inlines, .. } if inlines.is_empty()));
            for block in &mut blocks {
                match block {
                    Block::Paragraph { form, indent, .. } => {
                        *form = ParagraphForm::Implicit;
                        *indent = None;
                    }
                    // Without an inset its items would be items of the outer list.
                    Block::List { .. } | Block::DefinitionList { .. } => {
                        let list = std::mem::replace(block, paragraph(Vec::new()));
                        *block = Block::Inset {
                            indent: None,
                            blocks: vec![list],
                            span: Span::NONE,
                        };
                    }
                    _ => {}
                }
            }
            blocks
        }

        fn block(&mut self, node: &Node, out: &mut Vec<Block>) {
            let span = Span::NONE;
            if let Some(name) = node.props.get_str(PARAGRAPH_MACRO) {
                out.push(empty_paragraph(name, optional(node, PARAGRAPH_INDENT)));
            }
            let block = match node.kind.as_str() {
                node::HEADING => {
                    let level = node.props.get_int(prop::LEVEL).unwrap_or(1);
                    if level > 2 {
                        self.warnings.push(FidelityWarning::new(
                            Loss::Minor,
                            WarningKind::Simplified("heading".into()),
                            format!("heading of level {level} written as .SS"),
                        ));
                    }
                    Block::Heading {
                        level: if level > 1 { 2 } else { 1 },
                        inlines: self.one_line(&node.children),
                        span,
                    }
                }
                node::PARAGRAPH => {
                    let inlines = self.inlines(&node.children);
                    let indent = optional(node, INDENT);
                    let form = match node.props.get_str(MACRO) {
                        Some("P") => ParagraphForm::P,
                        Some("LP") => ParagraphForm::Lp,
                        Some("HP") => ParagraphForm::Hp,
                        Some("SY") => {
                            if let Some(Inline::Macro {
                                name: InlineMacro::Sy,
                                ..
                            }) = inlines.first()
                            {
                                return out.push(Block::Synopsis { inlines, span });
                            }
                            self.lost("synopsis", ".SY without a command written as a paragraph");
                            ParagraphForm::Pp
                        }
                        Some("IP") => {
                            return out.push(Block::IndentedParagraph {
                                indent,
                                inlines,
                                span,
                            });
                        }
                        _ => ParagraphForm::Pp,
                    };
                    Block::Paragraph {
                        form,
                        indent,
                        inlines,
                        span,
                    }
                }
                node::CODE_BLOCK => {
                    if let Some(language) = node.props.get_str(prop::LANGUAGE) {
                        self.warnings.push(FidelityWarning::new(
                            Loss::Minor,
                            WarningKind::UnsupportedProperty(prop::LANGUAGE.into()),
                            format!("code block language {language} not written"),
                        ));
                    }
                    let inlines = code_lines(node);
                    if node.props.get_str(MACRO) == Some("EX") {
                        Block::ExampleBlock { inlines, span }
                    } else {
                        Block::CodeBlock { inlines, span }
                    }
                }
                node::BLOCKQUOTE => Block::Inset {
                    indent: optional(node, INDENT),
                    blocks: self.blocks(&node.children),
                    span,
                },
                node::LIST => self.list(node),
                node::DEFINITION_LIST => self.definition_list(node),
                node::HORIZONTAL_RULE => {
                    out.push(Block::VerticalSpace {
                        distance: None,
                        span,
                    });
                    Block::HorizontalRule { span }
                }
                node::RAW_BLOCK if is_man(node) => Block::Raw {
                    source: string(node, prop::CONTENT),
                    span,
                },
                COMMENT => Block::Comment {
                    text: string(node, prop::CONTENT),
                    hint: node.props.get_bool(HINT).unwrap_or(false),
                    span,
                },
                node::DIV | node::DOCUMENT => return out.extend(self.blocks(&node.children)),
                _ => {
                    self.unsupported(node);
                    if let Some(text) = node.props.get_str(prop::CONTENT) {
                        out.push(paragraph(Inline::from_plain_text(text)));
                    }
                    return out.extend(self.blocks(&node.children));
                }
            };
            out.push(block);
        }

        fn list(&mut self, node: &Node) -> Block {
            let ordered = node.props.get_bool(prop::ORDERED).unwrap_or(false);
            let start = node.props.get_int(prop::START).unwrap_or(1);
            let items = (start..)
                .zip(&node.children)
                .map(|(number, item)| ListItem {
                    marker: optional(item, MARKER).unwrap_or_else(|| {
                        if ordered {
                            format!("{number}.")
                        } else {
                            "\\(bu".to_string()
                        }
                    }),
                    indent: optional(item, INDENT),
                    blocks: self.item_blocks(&item.children),
                    span: Span::NONE,
                })
                .collect();
            Block::List {
                ordered,
                items,
                span: Span::NONE,
            }
        }

        fn definition_list(&mut self, node: &Node) -> Block {
            let mut items: Vec<DefinitionItem> = Vec::new();
            let mut in_terms = false;
            for child in &node.children {
                let is_term = child.kind.as_str() == node::DEFINITION_TERM;
                if items.is_empty() || is_term && !in_terms {
                    items.push(DefinitionItem {
                        indent: optional(child, INDENT),
                        ..DefinitionItem::default()
                    });
                }
                in_terms = is_term;
                let Some(item) = items.last_mut() else {
                    continue;
                };
                if is_term {
                    item.terms.push(DefinitionTerm {
                        inlines: self.one_line(&child.children),
                        span: Span::NONE,
                    });
                } else {
                    item.blocks.extend(self.item_blocks(&child.children));
                }
            }
            Block::DefinitionList {
                items,
                span: Span::NONE,
            }
        }

        fn inlines(&mut self, nodes: &[Node]) -> Vec<Inline> {
            let mut out = Vec::new();
            for node in nodes {
                self.inline(node, &mut out);
            }
            own_lines(out)
        }

        /// Inlines of a heading or a tag.
        fn one_line(&mut self, nodes: &[Node]) -> Vec<Inline> {
            let outer = std::mem::replace(&mut self.one_line, true);
            let inlines = self.inlines(nodes);
            self.one_line = outer;
            inlines
        }

        fn inline(&mut self, node: &Node, out: &mut Vec<Inline>) {
            let span = Span::NONE;
            let inline = match node.kind.as_str() {
                node::TEXT => {
                    return out.extend(Inline::from_plain_text(&string(node, prop::CONTENT)));
                }
                node::STRONG => Inline::Bold(self.inlines(&node.children), span),
                node::EMPHASIS => Inline::Italic(self.inlines(&node.children), span),
                node::UNDERLINE => {
                    self.warnings.push(FidelityWarning::new(
                        Loss::Minor,
                        WarningKind::Simplified("underline".into()),
                        "underline written as italic",
                    ));
                    Inline::Italic(self.inlines(&node.children), span)
                }
                node::SUPERSCRIPT => Inline::Superscript(self.inlines(&node.children), span),
                node::SUBSCRIPT => Inline::Subscript(self.inlines(&node.children), span),
                node::CODE => Inline::Code(string(node, prop::CONTENT), span),
                node::LINK => {
                    let url = string(node, prop::URL);
                    let (form, url) = match url.strip_prefix("mailto:") {
                        Some(address) => (LinkForm::Mt, address.to_string()),
                        None => (LinkForm::Ur, url),
                    };
                    // The URL is printed if there's no text.
                    let children = if self_text(node) == Some(url.as_str()) {
                        Vec::new()
                    } else {
                        self.inlines(&node.children)
                    };
                    let mut text = String::new();
                    plain_text(&node.children, &mut text);
                    if form == LinkForm::Ur && url.strip_prefix("man:") == Some(&text) {
                        if self.one_line {
                            return out.extend(children);
                        }
                        out.push(reference(&text));
                        return;
                    }
                    if self.one_line {
                        self.warnings.push(FidelityWarning::new(
                            Loss::Minor,
                            WarningKind::Simplified("link".into()),
                            "link in a heading or tag written as text",
                        ));
                        if !children.is_empty() {
                            out.extend(children);
                            out.push(Inline::Text(" ".to_string(), span));
                        }
                        return out.extend(Inline::from_plain_text(&format!("<{url}>")));
                    }
                    Inline::Link {
                        form,
                        url,
                        children,
                        trailing: Vec::new(),
                        span,
                    }
                }
                node::IMAGE => {
                    self.unsupported(node);
                    let alt = string(node, prop::ALT);
                    let label = if alt.is_empty() {
                        string(node, prop::URL)
                    } else {
                        alt
                    };
                    return out.extend(Inline::from_plain_text(&format!("[Image: {label}]")));
                }
                node::LINE_BREAK if self.one_line => Inline::Text(" ".to_string(), span),
                node::LINE_BREAK => Inline::LineBreak(span),
                node::SOFT_BREAK => Inline::SoftBreak(span),
                node::SPAN => {
                    let name = node.props.get_str(MACRO).and_then(InlineMacro::from_name);
                    let Some(name) = name else {
                        return out.extend(self.inlines(&node.children));
                    };
                    let in_line = self.one_line;
                    let mut children = self.one_line(&node.children);
                    let args = match name {
                        InlineMacro::Sm | InlineMacro::Sb => vec![children],
                        InlineMacro::Sy if children.len() == 2 => {
                            let suffix = children.split_off(1);
                            vec![children, suffix]
                        }
                        InlineMacro::Sy => vec![children],
                        InlineMacro::Op => match option(children) {
                            Ok(args) => args,
                            Err(children) => {
                                self.lost("span", ".OP with other content written as text");
                                return out.extend(children);
                            }
                        },
                        _ => return out.extend(children),
                    };
                    if in_line {
                        self.lost("span", "macro in a heading or tag written as text");
                        for (part, text) in args.into_iter().zip(["", " "]) {
                            if name == InlineMacro::Op {
                                out.push(Inline::Text(
                                    if text.is_empty() { "[" } else { " " }.into(),
                                    span,
                                ));
                            }
                            out.extend(part);
                        }
                        if name == InlineMacro::Op {
                            out.push(Inline::Text("]".to_string(), span));
                        }
                        return;
                    }
                    Inline::Macro { name, args, span }
                }
                node::RAW_INLINE if is_man(node) => {
                    let source = string(node, prop::CONTENT);
                    if source.starts_with('\\') {
                        Inline::Escape {
                            source,
                            text: String::new(),
                            span,
                        }
                    } else {
                        Inline::Raw { source, span }
                    }
                }
                COMMENT => Inline::Comment {
                    text: string(node, prop::CONTENT),
                    own_line: true,
                    span,
                },
                _ => {
                    self.unsupported(node);
                    if let Some(text) = node.props.get_str(prop::CONTENT) {
                        out.extend(Inline::from_plain_text(text));
                    }
                    return out.extend(self.inlines(&node.children));
                }
            };
            out.push(inline);
        }
    }

    /// Links and macros take up whole lines. Make sure that there's a space on
    /// either side only if there was one, and put the text right after a link or a
    /// man page reference into the argument for it.
    fn own_lines(inlines: Vec<Inline>) -> Vec<Inline> {
        let mut out: Vec<Inline> = Vec::with_capacity(inlines.len());
        for inline in inlines {
            let has_own_line =
                |inline: &Inline| matches!(inline, Inline::Link { .. } | Inline::Macro { .. });
            if out.last().is_some_and(has_own_line) {
                match inline {
                    Inline::SoftBreak(_) | Inline::LineBreak(_) => {}
                    Inline::Text(text, span) if text.contains(' ') => {
                        let (first, rest) = text.split_once(' ').unwrap_or((&text, ""));
                        if !first.is_empty() {
                            append(&mut out, Inline::Text(first.to_string(), span));
                        }
                        // What was appended to is still last if it took the text.
                        if out.last().is_some_and(has_own_line) {
                            out.push(Inline::SoftBreak(span));
                            let rest = rest.trim_start_matches(' ');
                            if !rest.is_empty() {
                                out.push(Inline::Text(rest.to_string(), span));
                            }
                        } else {
                            out.push(Inline::Text(format!(" {rest}"), span));
                        }
                        continue;
                    }
                    _ => {
                        append(&mut out, inline);
                        continue;
                    }
                }
            } else if has_own_line(&inline) {
                match out.last_mut() {
                    None | Some(Inline::SoftBreak(_) | Inline::LineBreak(_)) => {}
                    Some(Inline::Text(text, _)) if text.ends_with(' ') => {
                        text.truncate(text.trim_end_matches(' ').len());
                        if text.is_empty() {
                            out.pop();
                        }
                        if !out.is_empty() {
                            out.push(Inline::SoftBreak(Span::NONE));
                        }
                    }
                    Some(_) => out.push(Inline::LineJoin(Span::NONE)),
                }
            }
            out.push(inline);
        }
        out
    }

    /// Add what comes right after the link or macro that's last in `out`.
    fn append(out: &mut Vec<Inline>, inline: Inline) {
        let is_text = matches!(inline, Inline::Text(..) | Inline::Escape { .. });
        match out.last_mut() {
            Some(Inline::Link { trailing, .. }) if is_text => trailing.push(inline),
            Some(Inline::Macro {
                name: InlineMacro::Mr,
                args,
                ..
            }) if is_text && args.len() >= 2 => match args.get_mut(2) {
                Some(trailing) => trailing.push(inline),
                None => args.push(vec![inline]),
            },
            // `.SY` puts a space after the command in any case.
            Some(Inline::Macro {
                name: InlineMacro::Sy,
                ..
            }) => out.extend([Inline::SoftBreak(Span::NONE), inline]),
            _ => out.extend([Inline::LineJoin(Span::NONE), inline]),
        }
    }

    /// The call for `page(section)` or `page`.
    fn reference(text: &str) -> Inline {
        let span = Span::NONE;
        let (page, section) = match text.strip_suffix(')').and_then(|t| t.rsplit_once('(')) {
            Some((page, section)) => (page, Some(section)),
            None => (text, None),
        };
        let mut args = vec![vec![Inline::Italic(Inline::from_plain_text(page), span)]];
        args.extend(section.map(Inline::from_plain_text));
        Inline::Macro {
            name: InlineMacro::Mr,
            args,
            span,
        }
    }

    /// The arguments of `.OP` that print `inlines`, or `inlines` if there are none.
    fn option(mut inlines: Vec<Inline>) -> Result<Vec<Vec<Inline>>, Vec<Inline>> {
        let is_text = |inline: &Inline, s: &str| matches!(inline, Inline::Text(t, _) if t == s);
        match inlines.as_slice() {
            [open, Inline::Bold(..), close] if is_text(open, "[") && is_text(close, "]") => {
                Ok(vec![vec![inlines.swap_remove(1)]])
            }
            [open, Inline::Bold(..), space, Inline::Italic(..), close]
                if is_text(open, "[") && is_text(space, " ") && is_text(close, "]") =>
            {
                let argument = inlines.swap_remove(3);
                Ok(vec![vec![inlines.swap_remove(1)], vec![argument]])
            }
            _ => Err(inlines),
        }
    }

    /// The text of a node with a single text child.
    fn self_text(node: &Node) -> Option<&str> {
        match node.children.as_slice() {
            [child] if child.kind.as_str() == node::TEXT => child.props.get_str(prop::CONTENT),
            _ => None,
        }
    }
}

#[cfg(all(
    test,
    feature = "reader-ast",
    feature = "writer-builder",
    feature = "rescribe"
))]
mod tests {
    use super::*;

    /// Read and write source.
    fn through(input: &str) -> String {
        let doc = parse(input).unwrap().value;
        String::from_utf8(emit(&doc).unwrap().value).unwrap()
    }

    #[test]
    fn a_page_keeps_its_structure() {
        for source in [
            "'\\\" t\n.\\\" license\n.TH A 1\n.TS\nl.\nx\n.TE\n",
            ".PP\nsee\n.MR ls 1 ,\nand\n.MR cp\n",
            ".PP\n.SM small\ntext\n.SM a\\c\nb\n",
            ".PP\n.SB small\n",
            ".SY ls\n.OP \\-a\n.OP \\-w cols\nfile\n.YS\n",
            ".IP\n.nf\ncode\n.fi\n",
            ".PP\n.nf\ncode\n.fi\n",
            ".LP\n.RS 4\n.PP\nx\n.RE\n",
        ] {
            assert_eq!(through(source), source);
        }
    }

    #[test]
    fn text_of_macros_in_a_display_is_kept() {
        let doc = parse(".nf\na\n.IP foo 4\nbar\n.sp\nbaz\n.fi\n").unwrap();
        assert!(!doc.has_warnings());
        let mut text = String::new();
        plain_text(&doc.value.content.children, &mut text);
        assert_eq!(text, "afoobar\n\nbaz");
    }

    #[test]
    fn problems_in_the_source_are_warnings() {
        for source in [".ig\nfoo\n", "\\*[nope]\n", "\\[nope]\n", ".RE\n"] {
            assert!(parse(source).unwrap().has_warnings(), "{source:?}");
        }
    }
}

#[cfg(all(feature = "reader-ast", feature = "rescribe"))]
pub use read::parse;
#[cfg(all(feature = "writer-builder", feature = "rescribe"))]
pub use write::{emit, emit_with_options};
