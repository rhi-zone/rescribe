//! Translation between [`JiraDoc`](crate::JiraDoc) and rescribe's `Document`.
//!
//! What has no standard property is kept in `jira:` properties, so that a document read from
//! Jira is written back the same.

#[cfg(feature = "reader-ast")]
mod read {
    use crate::{Block, Inline, LinkForm, ListItem, ListMarker, Param, TableRow};
    use crate::{decode_entity, emoticon_symbol};
    use crate::{format_image_attributes, format_params, parse_str};
    use rescribe_core::{
        ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, Severity,
        WarningKind,
    };
    use rescribe_std::{node, prop};

    pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
        parse_with_options(input, &ParseOptions::default())
    }

    pub fn parse_with_options(
        input: &str,
        _options: &ParseOptions,
    ) -> Result<ConversionResult<Document>, ParseError> {
        let (doc, diagnostics) = parse_str(input);
        let mut warnings: Vec<FidelityWarning> = diagnostics
            .into_iter()
            .map(|d| {
                let kind = WarningKind::Simplified(d.code.to_string());
                FidelityWarning::new(Severity::Minor, kind, d.message)
            })
            .collect();
        let root = Node::new(node::DOCUMENT).children(blocks(&doc.blocks, &mut warnings));
        let document = Document::new().with_content(root);
        Ok(ConversionResult::with_warnings(document, warnings))
    }

    type Warnings = Vec<FidelityWarning>;

    fn with_params(n: Node, params: &[Param]) -> Node {
        if params.is_empty() {
            n
        } else {
            n.prop("jira:params", format_params(params))
        }
    }

    fn blocks(list: &[Block], w: &mut Warnings) -> Vec<Node> {
        list.iter().map(|b| block(b, w)).collect()
    }

    fn block(b: &Block, w: &mut Warnings) -> Node {
        match b {
            Block::Paragraph { inlines: i, .. } => {
                Node::new(node::PARAGRAPH).children(inlines(i, w))
            }
            Block::Heading {
                level, inlines: i, ..
            } => Node::new(node::HEADING)
                .prop(prop::LEVEL, i64::from(*level))
                .children(inlines(i, w)),
            Block::CodeBlock {
                content,
                language,
                params,
                ..
            } => {
                let n = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content.clone());
                let n = match language {
                    Some(l) => n.prop(prop::LANGUAGE, l.clone()),
                    None => n,
                };
                with_params(n, params)
            }
            Block::Noformat {
                content, params, ..
            } => with_params(
                Node::new(node::CODE_BLOCK)
                    .prop(prop::CONTENT, content.clone())
                    .prop("jira:type", "noformat"),
                params,
            ),
            Block::QuoteLine { inlines: i, .. } => Node::new(node::BLOCKQUOTE)
                .prop("jira:type", "bq")
                .children(vec![Node::new(node::PARAGRAPH).children(inlines(i, w))]),
            Block::Blockquote {
                params, children, ..
            } => with_params(Node::new(node::BLOCKQUOTE), params).children(blocks(children, w)),
            Block::Panel {
                title,
                params,
                children,
                ..
            } => {
                let n = Node::new(node::DIV).prop("jira:type", "panel");
                let n = match title {
                    Some(t) => n.prop(prop::TITLE, t.clone()),
                    None => n,
                };
                with_params(n, params).children(blocks(children, w))
            }
            Block::List { marker, items, .. } => {
                let n = Node::new(node::LIST).prop(prop::ORDERED, marker.is_ordered());
                let n = if *marker == ListMarker::Dash {
                    n.prop("jira:list-marker", "-")
                } else {
                    n
                };
                n.children(items.iter().map(|i| item(i, w)).collect::<Vec<_>>())
            }
            Block::Table { rows, .. } => {
                let mut children = Vec::new();
                for (i, r) in rows.iter().enumerate() {
                    let n = row(r, w);
                    children.push(if i == 0 && r.cells.iter().all(|c| c.is_header) {
                        Node::new(node::TABLE_HEAD).child(n)
                    } else {
                        n
                    });
                }
                Node::new(node::TABLE).children(children)
            }
            Block::HorizontalRule { .. } => Node::new(node::HORIZONTAL_RULE),
        }
    }

    fn item(i: &ListItem, w: &mut Warnings) -> Node {
        Node::new(node::LIST_ITEM).children(blocks(&i.children, w))
    }

    fn row(r: &TableRow, w: &mut Warnings) -> Node {
        let mut cells = Vec::new();
        for c in &r.cells {
            let kind = if c.is_header {
                node::TABLE_HEADER
            } else {
                node::TABLE_CELL
            };
            let children = match c.children.as_slice() {
                [Block::Paragraph { inlines: i, .. }] => inlines(i, w),
                list => blocks(list, w),
            };
            cells.push(Node::new(kind).children(children));
        }
        Node::new(node::TABLE_ROW).children(cells)
    }

    fn inlines(list: &[Inline], w: &mut Warnings) -> Vec<Node> {
        list.iter().map(|i| inline(i, w)).collect()
    }

    fn text(s: impl Into<String>) -> Node {
        Node::new(node::TEXT).prop(prop::CONTENT, s.into())
    }

    fn inline(i: &Inline, w: &mut Warnings) -> Node {
        match i {
            Inline::Text(s, _) => text(s.clone()),
            Inline::Bold(c, _) => Node::new(node::STRONG).children(inlines(c, w)),
            Inline::Italic(c, _) => Node::new(node::EMPHASIS).children(inlines(c, w)),
            Inline::Underline(c, _) => Node::new(node::UNDERLINE).children(inlines(c, w)),
            Inline::Strikethrough(c, _) => Node::new(node::STRIKEOUT).children(inlines(c, w)),
            Inline::Superscript(c, _) => Node::new(node::SUPERSCRIPT).children(inlines(c, w)),
            Inline::Subscript(c, _) => Node::new(node::SUBSCRIPT).children(inlines(c, w)),
            Inline::Citation(c, _) => Node::new(node::EMPHASIS)
                .prop("jira:type", "citation")
                .children(inlines(c, w)),
            Inline::Code(s, _) => Node::new(node::CODE).prop(prop::CONTENT, s.clone()),
            Inline::Link {
                url,
                title,
                form,
                children,
                ..
            } => {
                let n = match url.strip_prefix('^') {
                    Some(name) => Node::new(node::LINK)
                        .prop(prop::URL, name.to_string())
                        .prop("jira:type", "attachment"),
                    None => Node::new(node::LINK).prop(prop::URL, url.clone()),
                };
                let n = match title {
                    Some(t) => n.prop(prop::TITLE, t.clone()),
                    None => n,
                };
                let n = match form {
                    LinkForm::Alias => n,
                    LinkForm::Bare => n.prop("jira:link-form", "bare"),
                    LinkForm::Auto => n.prop("jira:link-form", "auto"),
                };
                n.children(inlines(children, w))
            }
            Inline::Image {
                url, attributes, ..
            } => {
                let mut n = Node::new(node::IMAGE).prop(prop::URL, url.clone());
                if !attributes.is_empty() {
                    n = n.prop("jira:attributes", format_image_attributes(attributes));
                }
                for a in attributes {
                    let value = a.value.trim_matches('"').to_string();
                    match a.name.as_deref() {
                        Some("alt") => n = n.prop(prop::ALT, value),
                        Some("title") => n = n.prop(prop::TITLE, value),
                        Some("width") => n = n.prop("width", value),
                        Some("height") => n = n.prop("height", value),
                        _ => {}
                    }
                }
                n
            }
            Inline::ColorSpan {
                color, children, ..
            } => Node::new(node::SPAN)
                .prop(prop::STYLE_COLOR, color.clone())
                .children(inlines(children, w)),
            Inline::Mention(name, _) => Node::new(node::LINK)
                .prop(prop::URL, format!("~{name}"))
                .prop("jira:type", "mention")
                .children(vec![text(format!("~{name}"))]),
            Inline::Anchor(name, _) => Node::new(node::SPAN)
                .prop(prop::ID, name.clone())
                .prop("jira:type", "anchor"),
            Inline::LineBreak(_) => Node::new(node::LINE_BREAK),
            Inline::Newline(_) => Node::new(node::LINE_BREAK).prop("jira:source", "newline"),
            Inline::EnDash(_) => text("\u{2013}").prop("jira:source", "--"),
            Inline::EmDash(_) => text("\u{2014}").prop("jira:source", "---"),
            Inline::Emoticon(s, _) => {
                text(emoticon_symbol(s).unwrap_or(s)).prop("jira:source", s.clone())
            }
            Inline::Entity(s, _) => {
                let shown = decode_entity(s).map_or_else(|| s.clone(), String::from);
                text(shown).prop("jira:source", s.clone())
            }
            Inline::Macro(s, _) => Node::new(node::RAW_INLINE)
                .prop(prop::FORMAT, "jira")
                .prop(prop::CONTENT, s.clone()),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn header_row_becomes_table_head() {
            let doc = parse("||a||b||\n|c|d|").unwrap().value;
            let table = &doc.content.children[0];
            assert_eq!(table.children[0].kind.as_str(), node::TABLE_HEAD);
            assert_eq!(table.children[1].kind.as_str(), node::TABLE_ROW);
        }

        #[test]
        fn unclosed_markup_is_a_warning() {
            for s in [
                "{quote}a",
                "{code}\na",
                "{panel:title=T}\na\n{quote}\nb",
                "{color:red}a",
                "{color:red}a\n\nb{color}",
                "a {html} b",
            ] {
                assert!(parse(s).unwrap().has_warnings(), "{s:?}");
            }
        }
    }
}

#[cfg(feature = "writer-builder")]
mod write {
    use crate::verbatim_tag;
    use crate::{Block, Inline, JiraDoc, LinkForm, ListItem, ListMarker, Param, Span};
    use crate::{TableCell, TableRow, is_link_target, parse_image_attributes, parse_params};
    use rescribe_core::{
        ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, Severity,
        WarningKind,
    };
    use rescribe_format_api::Emit;
    use rescribe_std::{node, prop};

    const S: Span = Span::NONE;

    type Warnings = Vec<FidelityWarning>;

    pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        emit_with_options(doc, &EmitOptions::default())
    }

    pub fn emit_with_options(
        doc: &Document,
        _options: &EmitOptions,
    ) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        let mut warnings = Vec::new();
        let doc = JiraDoc {
            blocks: blocks(&doc.content.children, &mut warnings),
            span: S,
        };
        Ok(ConversionResult::with_warnings(doc.emit(), warnings))
    }

    fn unsupported(n: &Node, w: &mut Warnings) {
        w.push(FidelityWarning::new(
            Severity::Major,
            WarningKind::UnsupportedNode(n.kind.as_str().to_string()),
            format!(
                "Jira has no equivalent of {}; kept its content",
                n.kind.as_str()
            ),
        ));
    }

    fn string(n: &Node, name: &str) -> Option<String> {
        n.props.get_str(name).map(str::to_string)
    }

    /// The content of a code block that is to be written with the macro `name`.
    fn code(n: &Node, name: &str, w: &mut Warnings) -> String {
        let content = string(n, prop::CONTENT).unwrap_or_default();
        if verbatim_tag(name, &content).is_none() {
            w.push(FidelityWarning::new(
                Severity::Major,
                WarningKind::FeatureLost("code block".into()),
                format!("the content has {{{name}}} in every spelling, which ends the block"),
            ));
        }
        content
    }

    fn params(n: &Node) -> Vec<Param> {
        parse_params(n.props.get_str("jira:params").unwrap_or_default())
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
                | "math_inline"
        )
    }

    /// Translate block content. Runs of inline nodes become paragraphs.
    fn blocks(nodes: &[Node], w: &mut Warnings) -> Vec<Block> {
        let mut out = Vec::new();
        for group in nodes.chunk_by(|a, b| is_inline(a) && is_inline(b)) {
            if is_inline(&group[0]) {
                out.push(Block::Paragraph {
                    inlines: inlines(group, w),
                    span: S,
                });
            } else {
                block(&group[0], w, &mut out);
            }
        }
        out
    }

    fn block(n: &Node, w: &mut Warnings, out: &mut Vec<Block>) {
        let kind = n.props.get_str("jira:type");
        let block = match n.kind.as_str() {
            node::PARAGRAPH => Block::Paragraph {
                inlines: inlines(&n.children, w),
                span: S,
            },
            node::HEADING => Block::Heading {
                level: n.props.get_int(prop::LEVEL).unwrap_or(1).clamp(1, 6) as u8,
                inlines: inlines(&n.children, w),
                span: S,
            },
            node::CODE_BLOCK if kind == Some("noformat") => Block::Noformat {
                content: code(n, "noformat", w),
                params: params(n),
                span: S,
            },
            node::CODE_BLOCK => Block::CodeBlock {
                content: code(n, "code", w),
                language: string(n, prop::LANGUAGE),
                params: params(n),
                span: S,
            },
            node::BLOCKQUOTE => match n.children.as_slice() {
                [p] if kind == Some("bq") && p.kind.as_str() == node::PARAGRAPH => {
                    Block::QuoteLine {
                        inlines: inlines(&p.children, w),
                        span: S,
                    }
                }
                children => Block::Blockquote {
                    params: params(n),
                    children: blocks(children, w),
                    span: S,
                },
            },
            node::DIV if kind == Some("panel") => Block::Panel {
                title: string(n, prop::TITLE),
                params: params(n),
                children: blocks(&n.children, w),
                span: S,
            },
            node::LIST => Block::List {
                marker: if n.props.get_bool(prop::ORDERED).unwrap_or(false) {
                    ListMarker::Hash
                } else if n.props.get_str("jira:list-marker") == Some("-") {
                    ListMarker::Dash
                } else {
                    ListMarker::Asterisk
                },
                items: n
                    .children
                    .iter()
                    .map(|c| ListItem {
                        children: blocks(&c.children, w),
                        span: S,
                    })
                    .collect(),
                span: S,
            },
            node::TABLE => {
                let mut table = Vec::new();
                rows(&n.children, w, &mut table, out);
                Block::Table {
                    rows: table,
                    span: S,
                }
            }
            node::HORIZONTAL_RULE => Block::HorizontalRule { span: S },
            node::RAW_BLOCK if n.props.get_str(prop::FORMAT) == Some("jira") => Block::Paragraph {
                inlines: vec![Inline::Macro(
                    string(n, prop::CONTENT).unwrap_or_default(),
                    S,
                )],
                span: S,
            },
            _ => {
                unsupported(n, w);
                if let Some(content) = n.props.get_str(prop::CONTENT) {
                    out.push(Block::Noformat {
                        content: content.to_string(),
                        params: Vec::new(),
                        span: S,
                    });
                }
                out.extend(blocks(&n.children, w));
                return;
            }
        };
        out.push(block);
    }

    /// Collect the rows of a table, through any head, body and foot. A caption goes before it.
    fn rows(nodes: &[Node], w: &mut Warnings, out: &mut Vec<TableRow>, before: &mut Vec<Block>) {
        for n in nodes {
            match n.kind.as_str() {
                node::TABLE_ROW => out.push(TableRow {
                    cells: n.children.iter().map(|c| cell(c, w)).collect(),
                    span: S,
                }),
                node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT => {
                    rows(&n.children, w, out, before);
                }
                _ => block(n, w, before),
            }
        }
    }

    /// Whether an inline would be written as nothing.
    fn is_blank(inline: &Inline) -> bool {
        match inline {
            Inline::Text(s, _) => s.trim_matches([' ', '\t', '\r', '\n']).is_empty(),
            Inline::Code(s, _) => s.is_empty(),
            Inline::Bold(c, _)
            | Inline::Italic(c, _)
            | Inline::Underline(c, _)
            | Inline::Strikethrough(c, _)
            | Inline::Superscript(c, _)
            | Inline::Subscript(c, _)
            | Inline::Citation(c, _) => c.iter().all(is_blank),
            _ => false,
        }
    }

    /// Remove list items without content, and lists without items. Returns whether there were
    /// any.
    fn drop_empty_items(blocks: &mut Vec<Block>) -> bool {
        let mut dropped = false;
        blocks.retain_mut(|block| {
            let Block::List { items, .. } = block else {
                return true;
            };
            items.retain_mut(|item| {
                dropped |= drop_empty_items(&mut item.children);
                let is_empty = item.children.iter().all(|b| {
                    matches!(b, Block::Paragraph { inlines, .. } if inlines.iter().all(is_blank))
                });
                dropped |= is_empty;
                !is_empty
            });
            !items.is_empty()
        });
        dropped
    }

    fn cell(n: &Node, w: &mut Warnings) -> TableCell {
        for name in [prop::COLSPAN, prop::ROWSPAN] {
            if n.props.get_int(name).is_some_and(|v| v > 1) {
                w.push(FidelityWarning::new(
                    Severity::Major,
                    WarningKind::UnsupportedProperty(name.to_string()),
                    "Jira tables have no spanning cells",
                ));
            }
        }
        let mut children = blocks(&n.children, w);
        if drop_empty_items(&mut children) {
            w.push(FidelityWarning::new(
                Severity::Minor,
                WarningKind::FeatureLost("empty list item".into()),
                "Jira has no empty list items in table cells",
            ));
        }
        TableCell {
            is_header: n.kind.as_str() == node::TABLE_HEADER,
            children,
            span: S,
        }
    }

    fn inlines(nodes: &[Node], w: &mut Warnings) -> Vec<Inline> {
        let mut out = Vec::new();
        for n in nodes {
            inline(n, w, &mut out);
        }
        // The writer needs to see text as a whole to know what to escape.
        out.dedup_by(|next, text| match (text, next) {
            (Inline::Text(text, _), Inline::Text(next, _)) => {
                text.push_str(next);
                true
            }
            _ => false,
        });
        out
    }

    fn inline(n: &Node, w: &mut Warnings, out: &mut Vec<Inline>) {
        let kind = n.props.get_str("jira:type");
        let source = n.props.get_str("jira:source");
        out.push(match n.kind.as_str() {
            node::TEXT => {
                let content = n.props.get_str(prop::CONTENT).unwrap_or_default();
                match source {
                    Some("--") if content == "\u{2013}" => Inline::EnDash(S),
                    Some("---") if content == "\u{2014}" => Inline::EmDash(S),
                    Some(s) if crate::emoticon_symbol(s) == Some(content) => {
                        Inline::Emoticon(s.to_string(), S)
                    }
                    Some(s)
                        if crate::decode_entity(s).is_some_and(|c| content == c.to_string()) =>
                    {
                        Inline::Entity(s.to_string(), S)
                    }
                    _ => Inline::Text(content.to_string(), S),
                }
            }
            node::STRONG => Inline::Bold(inlines(&n.children, w), S),
            node::EMPHASIS if kind == Some("citation") => {
                Inline::Citation(inlines(&n.children, w), S)
            }
            node::EMPHASIS => Inline::Italic(inlines(&n.children, w), S),
            node::UNDERLINE => Inline::Underline(inlines(&n.children, w), S),
            node::STRIKEOUT => Inline::Strikethrough(inlines(&n.children, w), S),
            node::SUPERSCRIPT => Inline::Superscript(inlines(&n.children, w), S),
            node::SUBSCRIPT => Inline::Subscript(inlines(&n.children, w), S),
            node::CODE => {
                let content = string(n, prop::CONTENT).unwrap_or_default();
                Inline::Code(content, S)
            }
            node::LINK => {
                let url = string(n, prop::URL).unwrap_or_default();
                if kind == Some("mention") {
                    Inline::Mention(url.trim_start_matches('~').to_string(), S)
                } else {
                    let url = match kind {
                        Some("attachment") => format!("^{url}"),
                        _ => url,
                    };
                    if !is_link_target(&url) {
                        w.push(FidelityWarning::new(
                            Severity::Major,
                            WarningKind::FeatureLost("relative link".into()),
                            format!("Jira doesn't recognize {url:?} as a link target"),
                        ));
                    }
                    Inline::Link {
                        url,
                        title: string(n, prop::TITLE),
                        form: match n.props.get_str("jira:link-form") {
                            Some("bare") => LinkForm::Bare,
                            Some("auto") => LinkForm::Auto,
                            _ => LinkForm::Alias,
                        },
                        children: inlines(&n.children, w),
                        span: S,
                    }
                }
            }
            node::IMAGE => {
                let attributes = match n.props.get_str("jira:attributes") {
                    Some(list) => parse_image_attributes(list),
                    None => [prop::ALT, prop::TITLE, "width", "height"]
                        .into_iter()
                        .filter_map(|name| {
                            let value = string(n, name)
                                .or_else(|| n.props.get_int(name).map(|v| v.to_string()))?;
                            Some(Param {
                                name: Some(name.to_string()),
                                value: if value.contains(',') {
                                    format!("\"{}\"", value.replace('"', "'"))
                                } else {
                                    value
                                },
                            })
                        })
                        .collect(),
                };
                Inline::Image {
                    url: string(n, prop::URL).unwrap_or_default(),
                    attributes,
                    span: S,
                }
            }
            node::SPAN if kind == Some("anchor") => {
                Inline::Anchor(string(n, prop::ID).unwrap_or_default(), S)
            }
            node::SPAN if n.props.get_str(prop::STYLE_COLOR).is_some() => Inline::ColorSpan {
                color: string(n, prop::STYLE_COLOR).unwrap_or_default(),
                children: inlines(&n.children, w),
                span: S,
            },
            node::LINE_BREAK if source == Some("newline") => Inline::Newline(S),
            node::LINE_BREAK => Inline::LineBreak(S),
            node::SOFT_BREAK => Inline::Text(" ".to_string(), S),
            node::RAW_INLINE if n.props.get_str(prop::FORMAT) == Some("jira") => {
                Inline::Macro(string(n, prop::CONTENT).unwrap_or_default(), S)
            }
            _ => {
                unsupported(n, w);
                if let Some(content) = n.props.get_str(prop::CONTENT) {
                    out.push(Inline::Text(content.to_string(), S));
                }
                out.extend(inlines(&n.children, w));
                return;
            }
        });
    }

    #[cfg(all(test, feature = "reader-ast"))]
    mod tests {
        use super::*;
        use rescribe_std::builder::doc;

        fn emitted(doc: &Document) -> String {
            String::from_utf8(emit(doc).unwrap().value).unwrap()
        }

        #[test]
        fn blocks_and_inlines() {
            let d = doc(|d| {
                d.heading(1, |h| h.text("Title"))
                    .para(|p| p.strong(|s| s.text("bold")))
                    .para(|p| p.link("https://example.com", |l| l.text("click")))
                    .code_block_lang("print('hi')", "python")
                    .ordered_list(|l| l.item(|i| i.text("one")).item(|i| i.text("two")))
            });
            assert_eq!(
                emitted(&d),
                "h1. Title\n\n*bold*\n\n[click|https://example.com]\n\n\
                 {code:python}\nprint('hi')\n{code}\n\n# one\n# two\n"
            );
        }

        #[test]
        fn jira_details_survive() {
            let s = "{panel:title=T|bgColor=#fff}\na -- b (/) &copy; ??c?? [~d] {toc}\n{panel}\n\n\
                     - x\n- y\n\nbq. q\n\n{noformat:nopanel=true}\nz\n{noformat}\n";
            let read = crate::rescribe::parse(s).unwrap().value;
            assert_eq!(emitted(&read), s);
        }

        #[test]
        fn split_text_is_escaped_as_a_whole() {
            let text = |s: &str| Node::new(node::TEXT).prop(prop::CONTENT, s);
            for (nodes, expected) in [
                (vec![text("-"), text(" x")], "\\- x\n"),
                (
                    vec![text("-"), Node::new(node::SOFT_BREAK), text("x")],
                    "\\- x\n",
                ),
                (vec![text("h1"), text(". x")], "h1&#46; x\n"),
            ] {
                let p = Node::new(node::PARAGRAPH).children(nodes);
                let root = Node::new(node::DOCUMENT).child(p);
                assert_eq!(emitted(&Document::new().with_content(root)), expected);
            }
        }

        #[test]
        fn empty_items_in_a_cell_are_a_warning() {
            let paragraph = |s: &str| {
                let text = Node::new(node::TEXT).prop(prop::CONTENT, s);
                Node::new(node::PARAGRAPH).child(text)
            };
            let written = |item: Node| {
                let full = Node::new(node::LIST_ITEM).child(paragraph("a"));
                let list = Node::new(node::LIST).children(vec![full, item]);
                let cell = Node::new(node::TABLE_CELL).child(list);
                let row = Node::new(node::TABLE_ROW).child(cell);
                let table = Node::new(node::TABLE).child(row);
                let root = Node::new(node::DOCUMENT).child(table);
                emit(&Document::new().with_content(root)).unwrap()
            };
            let item = || Node::new(node::LIST_ITEM);
            for empty in [
                item(),
                item().child(Node::new(node::PARAGRAPH)),
                item().child(paragraph("")),
            ] {
                let result = written(empty);
                assert!(result.has_warnings());
                assert_eq!(String::from_utf8(result.value).unwrap(), "|* a|\n");
            }
            assert!(!written(item().child(paragraph("b"))).has_warnings());
        }

        #[test]
        fn code_with_every_spelling_of_its_closing_tag_is_a_warning() {
            let written = |content: String| {
                let code = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content);
                let root = Node::new(node::DOCUMENT).child(code);
                emit(&Document::new().with_content(root)).unwrap()
            };
            let mut content = String::new();
            while let Some(tag) = verbatim_tag("code", &content) {
                assert!(!written(content.clone()).has_warnings());
                content.push_str(&format!("{{{tag}}}"));
            }
            assert!(written(content).has_warnings());
        }

        #[test]
        fn a_macro_is_raw_content() {
            let s = "{toc} {html}a[0]{html}\n";
            let read = crate::rescribe::parse(s).unwrap().value;
            let first = &read.content.children[0].children[0];
            assert_eq!(first.kind.as_str(), node::RAW_INLINE);
            assert_eq!(first.props.get_str(prop::FORMAT), Some("jira"));
            assert_eq!(emitted(&read), s);
        }
    }
}

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};
