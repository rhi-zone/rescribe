use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, Properties,
    Severity, Span, WarningKind,
};
use rescribe_std::{node, prop};

use super::*;
use crate::*;

/// Parse Muse markup.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse Muse markup with custom options.
pub fn parse_with_options(
    input: &str,
    _options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    let (muse, diagnostics) = crate::parse::parse(input.as_bytes());
    // `desc` is what Muse calls the description.
    let has_description = muse.directive("description").is_some();
    let key = |name: &str| match name {
        "desc" if !has_description => "description".to_owned(),
        name => name.to_owned(),
    };
    let mut metadata = Properties::new();
    let mut warnings: Vec<_> = diagnostics
        .into_iter()
        .map(|d| warning(d.code, d.message, d.span))
        .collect();
    for d in &muse.directives {
        if metadata.contains(&d.name) || metadata.contains(&key(&d.name)) {
            warnings.push(warning(
                "muse::repeated-directive",
                format!("#{} was set before; the earlier value is dropped", d.name),
                d.span,
            ));
        }
        metadata.set(key(&d.name), d.value.clone());
    }
    let root = Node::new(node::DOCUMENT).children(blocks(&muse.blocks));
    let doc = Document::new().with_content(root).with_metadata(metadata);
    Ok(ConversionResult::with_warnings(doc, warnings))
}

fn warning(code: &str, message: String, span: crate::Span) -> FidelityWarning {
    let kind = WarningKind::Simplified(code.to_string());
    FidelityWarning::new(Severity::Minor, kind, message).at(core_span(span))
}

fn core_span(span: crate::Span) -> Span {
    Span {
        start: span.start,
        end: span.end,
    }
}

fn blocks(list: &[Block]) -> Vec<Node> {
    list.iter().map(|b| block(b, 0)).collect()
}

/// `indent` is what a list is indented by without saying so.
fn with_indent(node: Node, actual: usize, indent: usize) -> Node {
    if actual == indent {
        node
    } else {
        node.prop(INDENT, actual as i64)
    }
}

fn opt(node: Node, key: &str, value: Option<&str>) -> Node {
    match value {
        Some(v) => node.prop(key, v),
        None => node,
    }
}

fn aligned(align: &str, children: &[Block], syntax: BlockSyntax) -> Node {
    let node = Node::new(node::DIV).prop(prop::STYLE_ALIGN, align);
    indented(node.children(blocks(children)), syntax)
}

fn indented(node: Node, syntax: BlockSyntax) -> Node {
    opt(
        node,
        SYNTAX,
        (syntax == BlockSyntax::Indent).then_some("indent"),
    )
}

fn block(b: &Block, list_indent: usize) -> Node {
    let (node, span) = match b {
        Block::Paragraph { inlines: i, span } => {
            (Node::new(node::PARAGRAPH).children(inlines(i)), span)
        }
        Block::Heading {
            level,
            anchor,
            inlines: i,
            span,
        } => {
            let mut n = Node::new(node::HEADING).prop(prop::LEVEL, i64::from(*level));
            if let Some(a) = anchor {
                n = n.prop(prop::ID, a.name.clone());
                if a.below {
                    n = n.prop(ANCHOR, "below");
                }
            }
            (n.children(inlines(i)), span)
        }
        Block::CodeBlock {
            content,
            syntax,
            span,
        } => {
            let n = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content.clone());
            let braces = *syntax == CodeBlockSyntax::Braces;
            (opt(n, SYNTAX, braces.then_some("braces")), span)
        }
        Block::SrcBlock {
            lang,
            content,
            span,
        } => {
            let n = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content.clone());
            let n = match lang {
                Some(lang) => n.prop(prop::LANGUAGE, lang.clone()),
                None => n.prop(SYNTAX, "src"),
            };
            (n, span)
        }
        Block::Blockquote {
            children,
            syntax,
            span,
        } => {
            let n = Node::new(node::BLOCKQUOTE).children(blocks(children));
            (indented(n, *syntax), span)
        }
        Block::CenteredBlock {
            children,
            syntax,
            span,
        } => (aligned("center", children, *syntax), span),
        Block::RightBlock {
            children,
            syntax,
            span,
        } => (aligned("right", children, *syntax), span),
        Block::Region {
            kind,
            children,
            span,
        } => {
            let mut n = Node::new(node::DIV);
            match kind {
                RegionKind::Biblio => n = n.prop(prop::CLASSES, "biblio"),
                RegionKind::Play => n = n.prop(prop::CLASSES, "play"),
                RegionKind::Language(code) => n = n.prop(LANG, code.clone()),
                RegionKind::RightToLeft => n = n.prop(DIR, "rtl"),
                RegionKind::LeftToRight => n = n.prop(DIR, "ltr"),
                RegionKind::Div(attrs) => {
                    n = n.prop(SYNTAX, "div");
                    for (key, value) in attrs {
                        n = match key.as_str() {
                            "id" => n.prop(prop::ID, value.clone()),
                            "class" => n.prop(prop::CLASSES, value.clone()),
                            _ => n.prop(format!("html:{key}"), value.clone()),
                        };
                    }
                }
            }
            (n.children(blocks(children)), span)
        }
        Block::List {
            kind,
            indent,
            items,
            span,
        } => {
            let mut n = Node::new(node::LIST).prop(prop::ORDERED, *kind != ListKind::Bullet);
            if let ListKind::Ordered { style, start } = kind {
                if *start != 1 {
                    n = n.prop(prop::START, i64::from(*start));
                }
                let style = match style {
                    NumberStyle::Decimal => None,
                    NumberStyle::LowerAlpha => Some("lower-alpha"),
                    NumberStyle::UpperAlpha => Some("upper-alpha"),
                    NumberStyle::LowerRoman => Some("lower-roman"),
                    NumberStyle::UpperRoman => Some("upper-roman"),
                };
                n = opt(n, prop::LIST_STYLE, style);
            }
            let nested = nested_indent(*kind);
            let items = items.iter().map(|item| {
                Node::new(node::LIST_ITEM)
                    .children(item.children.iter().map(|b| block(b, nested)))
                    .span(core_span(item.span))
            });
            (with_indent(n.children(items), *indent, list_indent), span)
        }
        Block::DefinitionList {
            indent,
            items,
            span,
        } => {
            let mut children = Vec::new();
            for item in items {
                children.push(Node::new(node::DEFINITION_TERM).children(inlines(&item.term)));
                for d in &item.descriptions {
                    children.push(Node::new(node::DEFINITION_DESC).children(blocks(d)));
                }
            }
            let n = Node::new(node::DEFINITION_LIST).children(children);
            (with_indent(n, *indent, list_indent), span)
        }
        Block::HorizontalRule { span } => (Node::new(node::HORIZONTAL_RULE), span),
        Block::PageBreak { span } => (
            Node::new(node::DIV).prop(prop::LAYOUT_PAGE_BREAK, true),
            span,
        ),
        Block::Verse {
            lines,
            syntax,
            span,
        } => {
            let n = Node::new(node::BLOCKQUOTE)
                .prop(BLOCK_TYPE, "verse")
                .children(stanzas(lines));
            let marker = *syntax == VerseSyntax::Marker;
            (opt(n, SYNTAX, marker.then_some("marker")), span)
        }
        Block::LiteralBlock {
            style,
            exact,
            content,
            span,
        } => {
            let n = Node::new(node::RAW_BLOCK).prop(prop::CONTENT, content.clone());
            let n = if *exact { n.prop(EXACT, true) } else { n };
            (opt(n, prop::FORMAT, style.as_deref()), span)
        }
        Block::Comment {
            content,
            syntax,
            span,
        } => {
            let n = raw(node::RAW_BLOCK, "comment", content);
            let line = *syntax == CommentSyntax::Line;
            (opt(n, SYNTAX, line.then_some("line")), span)
        }
        Block::GridTable { content, span } => (raw(node::RAW_BLOCK, "grid-table", content), span),
        Block::Evaluated { source, span } => (raw(node::RAW_BLOCK, "evaluated", source), span),
        Block::Table { rows, span } => (table(rows), span),
        Block::FootnoteDef {
            label,
            secondary,
            children,
            span,
        } => {
            let n = Node::new(node::FOOTNOTE_DEF).children(blocks(children));
            (note(n, label, *secondary), span)
        }
    };
    node.span(core_span(*span))
}

fn raw(node: &str, kind: &str, content: &str) -> Node {
    Node::new(node)
        .prop(prop::FORMAT, "muse")
        .prop(RAW, kind)
        .prop(prop::CONTENT, content)
}

fn note(node: Node, label: &str, secondary: bool) -> Node {
    if secondary {
        node.prop(prop::LABEL, format!("{{{label}}}"))
            .prop(SECONDARY, true)
    } else {
        node.prop(prop::LABEL, label)
    }
}

/// A paragraph per stanza, with no-break spaces for indentation. Extra blank
/// lines become empty paragraphs.
fn stanzas(lines: &[VerseLine]) -> Vec<Node> {
    lines
        .split(|line| line.inlines.is_empty())
        .map(|stanza| {
            let mut children = Vec::new();
            for (i, line) in stanza.iter().enumerate() {
                if i > 0 {
                    children.push(Node::new(node::LINE_BREAK));
                }
                if line.indent > 0 {
                    children.push(text(&"\u{a0}".repeat(line.indent)));
                }
                children.extend(inlines(&line.inlines));
            }
            Node::new(node::PARAGRAPH).children(children)
        })
        .collect()
}

fn table(rows: &[TableRow]) -> Node {
    let mut children = Vec::new();
    let mut rules = 0;
    let mut alignment: Option<&[ColumnAlign]> = None;
    let mut above = None;
    for row in rows {
        match &row.kind {
            RowKind::Rule => {
                rules += 1;
                continue;
            }
            RowKind::Alignment(columns) => {
                alignment = Some(columns);
                above = Some(columns);
                continue;
            }
            _ => {}
        }
        let content = row.cells.iter().map(|c| inlines(&c.inlines));
        let mut n = if row.kind == RowKind::Caption {
            Node::new(node::CAPTION).children(content.flatten())
        } else {
            let kind = match row.kind {
                RowKind::Header => node::TABLE_HEADER,
                _ => node::TABLE_CELL,
            };
            let cells = content.enumerate().map(|(i, content)| {
                let align = match alignment.and_then(|a| a.get(i)) {
                    Some(ColumnAlign::Left) => Some("left"),
                    Some(ColumnAlign::Right) => Some("right"),
                    Some(ColumnAlign::Center) => Some("center"),
                    _ => None,
                };
                opt(Node::new(kind).children(content), prop::STYLE_ALIGN, align)
            });
            let footer = row.kind == RowKind::Footer;
            opt(
                Node::new(node::TABLE_ROW).children(cells),
                ROW,
                footer.then_some("footer"),
            )
        };
        if let Some(columns) = above.take() {
            n = n.prop(ALIGNMENT, alignment_names(columns));
        }
        if rules > 0 {
            n = n.prop(RULES, rules);
            rules = 0;
        }
        children.push(n.span(core_span(row.span)));
    }
    let mut n = Node::new(node::TABLE);
    if rules > 0 {
        n = n.prop(RULES, rules);
    }
    if let Some(columns) = above {
        n = n.prop(ALIGNMENT, alignment_names(columns));
    }
    n.children(children)
}

fn alignment_names(columns: &[ColumnAlign]) -> String {
    let names: Vec<_> = columns
        .iter()
        .map(|c| match c {
            ColumnAlign::Unspecified => "none".to_owned(),
            ColumnAlign::Left => "left".to_owned(),
            ColumnAlign::Right => "right".to_owned(),
            ColumnAlign::Center => "center".to_owned(),
            ColumnAlign::Width(percent) => percent.to_string(),
        })
        .collect();
    names.join(",")
}

fn text(s: &str) -> Node {
    Node::new(node::TEXT).prop(prop::CONTENT, s)
}

fn inlines(list: &[Inline]) -> Vec<Node> {
    list.iter().map(inline).collect()
}

fn tagged(node: Node, syntax: MarkupSyntax) -> Node {
    opt(node, SYNTAX, (syntax == MarkupSyntax::Tag).then_some("tag"))
}

fn plain_text(list: &[Inline]) -> String {
    list.iter()
        .map(|i| match i {
            Inline::Text(s, _) | Inline::Code(s, _, _) | Inline::Math(s, _) => s.clone(),
            Inline::SoftBreak(_) | Inline::LineBreak(_) => " ".into(),
            Inline::NonBreakingSpace(_) => "\u{a0}".into(),
            Inline::Ruby { base, .. } => base.clone(),
            Inline::Bold(c, _, _)
            | Inline::Italic(c, _, _)
            | Inline::Underline(c, _)
            | Inline::Strikethrough(c, _)
            | Inline::Superscript(c, _)
            | Inline::Subscript(c, _)
            | Inline::Span { children: c, .. }
            | Inline::Link { children: c, .. }
            | Inline::Image { children: c, .. } => plain_text(c),
            Inline::Cite { content, .. } => content.clone(),
            Inline::FootnoteRef { .. }
            | Inline::Anchor { .. }
            | Inline::Literal { .. }
            | Inline::Evaluated { .. } => String::new(),
        })
        .collect()
}

fn inline(i: &Inline) -> Node {
    let (node, span) = match i {
        Inline::Text(s, span) => (text(s), span),
        Inline::SoftBreak(span) => (Node::new(node::SOFT_BREAK), span),
        Inline::NonBreakingSpace(span) => (text("\u{a0}").prop(SPAN, "nbsp"), span),
        Inline::LineBreak(span) => (Node::new(node::LINE_BREAK), span),
        Inline::Bold(c, syntax, span) => (
            tagged(Node::new(node::STRONG).children(inlines(c)), *syntax),
            span,
        ),
        Inline::Italic(c, syntax, span) => (
            tagged(Node::new(node::EMPHASIS).children(inlines(c)), *syntax),
            span,
        ),
        Inline::Code(s, syntax, span) => (
            tagged(
                Node::new(node::CODE).prop(prop::CONTENT, s.clone()),
                *syntax,
            ),
            span,
        ),
        Inline::Underline(c, span) => (Node::new(node::UNDERLINE).children(inlines(c)), span),
        Inline::Strikethrough(c, span) => (Node::new(node::STRIKEOUT).children(inlines(c)), span),
        Inline::Superscript(c, span) => (Node::new(node::SUPERSCRIPT).children(inlines(c)), span),
        Inline::Subscript(c, span) => (Node::new(node::SUBSCRIPT).children(inlines(c)), span),
        Inline::Link {
            url,
            children,
            span,
        } => {
            let n = Node::new(node::LINK).prop(prop::URL, url.clone());
            let n = if children.is_empty() {
                n.prop(SYNTAX, "bare").child(text(url))
            } else {
                n.children(inlines(children))
            };
            (n, span)
        }
        Inline::Image {
            src,
            options,
            children,
            span,
        } => {
            let mut n = Node::new(node::IMAGE).prop(prop::URL, src.clone());
            if !children.is_empty() {
                n = n.prop(prop::ALT, plain_text(children));
            }
            if !matches!(children[..], [] | [Inline::Text(..)]) {
                n = n.children(inlines(children));
            }
            (opt(n, OPTIONS, options.as_deref()), span)
        }
        Inline::FootnoteRef {
            label,
            secondary,
            span,
        } => (note(Node::new(node::FOOTNOTE_REF), label, *secondary), span),
        Inline::Anchor { name, span } => (Node::new(node::SPAN).prop(prop::ID, name.clone()), span),
        Inline::Span {
            kind,
            children,
            span,
        } => {
            let n = match kind {
                SpanKind::SmallCaps => Node::new(node::SMALL_CAPS),
                SpanKind::SansSerif => Node::new(node::SPAN)
                    .prop(SPAN, "sans-serif")
                    .prop(prop::STYLE_FONT, "sans-serif"),
                SpanKind::Class(name) => Node::new(node::SPAN).prop(prop::CLASSES, name.clone()),
                SpanKind::Language(code) => Node::new(node::SPAN).prop(LANG, code.clone()),
                SpanKind::RightToLeft => Node::new(node::SPAN).prop(DIR, "rtl"),
                SpanKind::LeftToRight => Node::new(node::SPAN).prop(DIR, "ltr"),
            };
            (n.children(inlines(children)), span)
        }
        Inline::Ruby {
            base,
            text: t,
            span,
        } => (
            Node::new(node::SPAN)
                .prop(RUBY, t.clone())
                .child(text(base)),
            span,
        ),
        Inline::Math(s, span) => (Node::new(MATH).prop(MATH_SOURCE, s.clone()), span),
        Inline::Literal {
            style,
            exact,
            content,
            span,
        } => {
            let n = Node::new(node::RAW_INLINE).prop(prop::CONTENT, content.clone());
            let n = if *exact { n.prop(EXACT, true) } else { n };
            (opt(n, prop::FORMAT, style.as_deref()), span)
        }
        Inline::Evaluated { source, span } => (raw(node::RAW_INLINE, "evaluated", source), span),
        Inline::Cite {
            kind,
            content,
            span,
        } => {
            let n = Node::new(node::CITE).child(text(content));
            (opt(n, CITE_TYPE, kind.as_deref()), span)
        }
    };
    node.span(core_span(*span))
}
