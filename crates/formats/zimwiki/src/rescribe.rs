//! Translation between [`ZimwikiDoc`](crate::ZimwikiDoc) and rescribe's
//! `Document`.
//!
//! What only Zim has is kept in `zimwiki:` properties, which the writer
//! direction reads back: `headers` (document metadata), `indent`, `marker`
//! (list items), `object-type` and `object-params` (raw blocks), `wrap`
//! (header cells), `autolink`, `image-options`, and `tag` (spans).

#![cfg_attr(
    not(all(feature = "reader-ast", feature = "writer-builder")),
    allow(dead_code)
)]

const HEADERS: &str = "zimwiki:headers";
const INDENT: &str = "zimwiki:indent";
const MARKER: &str = "zimwiki:marker";
const OBJECT_TYPE: &str = "zimwiki:object-type";
const OBJECT_PARAMS: &str = "zimwiki:object-params";
const WRAP: &str = "zimwiki:wrap";
const AUTOLINK: &str = "zimwiki:autolink";
const IMAGE_OPTIONS: &str = "zimwiki:image-options";
const TAG: &str = "zimwiki:tag";
const FORMAT: &str = "zimwiki";
#[cfg(feature = "writer-builder")]
const MATH_SOURCE: &str = "math:source";

#[cfg(feature = "reader-ast")]
mod read {
    use super::*;
    use crate::emit::walk;
    use crate::{Align, Checkbox, Column, Event, Marker, ZimwikiDoc, object_attributes};
    use rescribe_core::{
        ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, PropValue,
        Severity, WarningKind,
    };
    use rescribe_format_api::Parse as _;
    use rescribe_std::{node, prop};

    /// Parse ZimWiki markup.
    pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
        parse_with_options(input, &ParseOptions::default())
    }

    /// Parse ZimWiki markup with custom options.
    pub fn parse_with_options(
        input: &str,
        _options: &ParseOptions,
    ) -> Result<ConversionResult<Document>, ParseError> {
        let (zimwiki, diagnostics) = ZimwikiDoc::parse(input.as_bytes());
        let mut builder = NodeBuilder {
            open: vec![Node::new(node::DOCUMENT)],
            headers: Vec::new(),
            table: None,
        };
        walk(&zimwiki, &mut |event| builder.event(event));
        let mut document = Document::new();
        if let Some(root) = builder.open.pop() {
            document = document.with_content(root);
        }
        if !builder.headers.is_empty() {
            document
                .metadata
                .set(HEADERS, PropValue::List(builder.headers));
        }
        let warnings = diagnostics
            .into_iter()
            .map(|diagnostic| {
                FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::Simplified(diagnostic.code.to_string()),
                    diagnostic.message,
                )
                .at(rescribe_core::Span {
                    start: diagnostic.span.start,
                    end: diagnostic.span.end,
                })
            })
            .collect();
        Ok(ConversionResult::with_warnings(document, warnings))
    }

    struct Table {
        columns: Vec<Column>,
        row: usize,
        cell: usize,
    }

    /// Builds nodes from the AST's events rather than by recursion, since
    /// lists may be nested deeper than the call stack allows.
    struct NodeBuilder {
        /// The nodes being built, from the root in.
        open: Vec<Node>,
        headers: Vec<PropValue>,
        table: Option<Table>,
    }

    impl NodeBuilder {
        fn add(&mut self, node: Node) {
            if let Some(parent) = self.open.last_mut() {
                parent.children.push(node);
            }
        }

        fn event(&mut self, event: Event<'_>) {
            let start = match event {
                Event::Header { name, value } => {
                    let pair = vec![name.into(), value.into_owned().into()];
                    self.headers.push(PropValue::List(pair));
                    return;
                }
                Event::StartParagraph { indent } => indented(node::PARAGRAPH, indent),
                Event::StartHeading { level } => {
                    Node::new(node::HEADING).prop(prop::LEVEL, i64::from(level))
                }
                Event::CodeBlock { indent, content } => {
                    let code = indented(node::CODE_BLOCK, indent);
                    return self.add(code.prop(prop::CONTENT, content.into_owned()));
                }
                Event::Object {
                    indent,
                    object_type,
                    params,
                    content,
                } => return self.add(object(indent, &object_type, &params, &content)),
                Event::HorizontalRule => return self.add(Node::new(node::HORIZONTAL_RULE)),
                Event::StartList { ordered, indent } => {
                    indented(node::LIST, indent).prop(prop::ORDERED, ordered)
                }
                Event::StartListItem { marker } => self.item(&marker),
                Event::StartTable { columns } => {
                    self.table = Some(Table {
                        columns,
                        row: 0,
                        cell: 0,
                    });
                    Node::new(node::TABLE)
                }
                Event::StartTableRow => Node::new(node::TABLE_ROW),
                Event::StartTableCell => self.cell(),
                Event::Text(text) => {
                    let text = text.into_owned();
                    return self.add(Node::new(node::TEXT).prop(prop::CONTENT, text));
                }
                Event::InlineCode(text) => {
                    let text = text.into_owned();
                    return self.add(Node::new(node::CODE).prop(prop::CONTENT, text));
                }
                Event::LineBreak => return self.add(Node::new(node::LINE_BREAK)),
                Event::StartBold => Node::new(node::STRONG),
                Event::StartItalic => Node::new(node::EMPHASIS),
                Event::StartUnderline => Node::new(node::UNDERLINE),
                Event::StartStrikethrough => Node::new(node::STRIKEOUT),
                Event::StartSubscript => Node::new(node::SUBSCRIPT),
                Event::StartSuperscript => Node::new(node::SUPERSCRIPT),
                Event::StartLink { url, autolink } => {
                    let link = Node::new(node::LINK).prop(prop::URL, url.into_owned());
                    if autolink {
                        link.prop(AUTOLINK, true)
                    } else {
                        link
                    }
                }
                Event::InlineImage { url, options, alt } => {
                    let mut image = Node::new(node::IMAGE).prop(prop::URL, url.into_owned());
                    if let Some(options) = options {
                        image = image.prop(IMAGE_OPTIONS, options.into_owned());
                    }
                    if let Some(alt) = alt {
                        image = image.prop(prop::ALT, alt.into_owned());
                    }
                    return self.add(image);
                }
                Event::Anchor { name } => {
                    return self.add(Node::new(node::SPAN).prop(prop::ID, name.into_owned()));
                }
                Event::Tag { name } => {
                    let text = Node::new(node::TEXT).prop(prop::CONTENT, format!("@{name}"));
                    let tag = Node::new(node::SPAN).prop(TAG, name.into_owned());
                    return self.add(tag.child(text));
                }
                Event::EndParagraph
                | Event::EndHeading
                | Event::EndList
                | Event::EndListItem
                | Event::EndTable
                | Event::EndTableRow
                | Event::EndTableCell
                | Event::EndBold
                | Event::EndItalic
                | Event::EndUnderline
                | Event::EndStrikethrough
                | Event::EndSuperscript
                | Event::EndSubscript
                | Event::EndLink => return self.end(),
            };
            self.open.push(start);
        }

        fn end(&mut self) {
            let Some(mut done) = self.open.pop() else {
                return;
            };
            match done.kind.as_str() {
                node::LINK if done.children.is_empty() => {
                    let url = done.props.get_str(prop::URL).unwrap_or_default();
                    let text = Node::new(node::TEXT).prop(prop::CONTENT, url);
                    done.children.push(text);
                }
                node::TABLE_ROW => {
                    if let Some(table) = &mut self.table {
                        table.row += 1;
                        table.cell = 0;
                    }
                }
                _ => {}
            }
            self.add(done);
        }

        fn item(&mut self, marker: &Marker) -> Node {
            let item = Node::new(node::LIST_ITEM);
            match marker {
                Marker::Bullet => item,
                Marker::UnicodeBullet => item.prop(MARKER, "•"),
                Marker::Checkbox(state) => match state {
                    Checkbox::Unchecked => item.prop(prop::CHECKED, false),
                    Checkbox::Checked => item.prop(prop::CHECKED, true),
                    Checkbox::XChecked => item.prop(prop::CHECKED, true).prop(MARKER, "x"),
                    Checkbox::Migrated => item.prop(prop::CHECKED, false).prop(MARKER, ">"),
                    Checkbox::Transmigrated => item.prop(prop::CHECKED, false).prop(MARKER, "<"),
                },
                Marker::Number(number) => {
                    if let Some(list) = self.open.last_mut()
                        && list.children.is_empty()
                        && let Some(start) = number_value(number)
                        && start != 1
                    {
                        list.props.set(prop::START, start);
                    }
                    item.prop(MARKER, number.as_str())
                }
            }
        }

        fn cell(&mut self) -> Node {
            let Some(table) = &mut self.table else {
                return Node::new(node::TABLE_CELL);
            };
            let is_header = table.row == 0;
            let column = table.columns.get(table.cell).copied().unwrap_or_default();
            table.cell += 1;
            let mut cell = Node::new(if is_header {
                node::TABLE_HEADER
            } else {
                node::TABLE_CELL
            });
            match column.align {
                Align::Normal => {}
                Align::Left => cell = cell.prop(prop::STYLE_ALIGN, "left"),
                Align::Right => cell = cell.prop(prop::STYLE_ALIGN, "right"),
                Align::Center => cell = cell.prop(prop::STYLE_ALIGN, "center"),
            }
            if is_header && column.wrap {
                cell = cell.prop(WRAP, true);
            }
            cell
        }
    }

    fn indented(kind: &str, indent: usize) -> Node {
        let node = Node::new(kind);
        if indent > 0 {
            node.prop(INDENT, indent as i64)
        } else {
            node
        }
    }

    /// The `code` object holds source code; what others hold is known only to
    /// their plugins.
    fn object(indent: usize, object_type: &str, params: &str, content: &str) -> Node {
        let mut object = if object_type.eq_ignore_ascii_case("code") {
            let code = indented(node::CODE_BLOCK, indent);
            match object_attributes(params)
                .into_iter()
                .find(|(name, _)| name == "lang")
            {
                Some((_, language)) => code.prop(prop::LANGUAGE, language),
                None => code,
            }
        } else {
            indented(node::RAW_BLOCK, indent).prop(prop::FORMAT, FORMAT)
        };
        object = object.prop(prop::CONTENT, content);
        object
            .prop(OBJECT_TYPE, object_type)
            .prop(OBJECT_PARAMS, params)
    }

    fn number_value(number: &str) -> Option<i64> {
        match number.as_bytes() {
            [letter] if letter.is_ascii_alphabetic() => {
                Some(i64::from(letter.to_ascii_lowercase() - b'a') + 1)
            }
            _ => number.parse().ok(),
        }
    }
}

#[cfg(feature = "writer-builder")]
mod write {
    use super::*;
    use crate::{
        Align, Block, Checkbox, Column, Header, Inline, ListItem, Marker, Span, TableCell,
        TableRow, ZimwikiDoc, object_attributes,
    };
    use rescribe_core::{
        ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue,
        Severity, WarningKind,
    };
    use rescribe_format_api::Parse as _;
    use rescribe_std::{node, prop};

    use std::collections::HashMap;

    const NONE: Span = Span::NONE;

    /// Emit a document as ZimWiki markup.
    pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        emit_with_options(doc, &EmitOptions::default())
    }

    /// Emit a document as ZimWiki markup with custom options.
    pub fn emit_with_options(
        doc: &Document,
        _options: &EmitOptions,
    ) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        let mut converter = Converter::default();
        converter.resources(doc);
        let zimwiki = ZimwikiDoc {
            headers: converter.headers(doc),
            blocks: converter.blocks(&doc.content.children),
            span: NONE,
        };
        let (output, losses) = zimwiki.emit_checked();
        for loss in losses {
            let severity = match loss.severity {
                crate::Severity::Info => Severity::Minor,
                _ => Severity::Major,
            };
            let kind = WarningKind::Simplified(loss.code.to_string());
            converter.warn(severity, kind, &loss.message);
        }
        Ok(ConversionResult::with_warnings(output, converter.warnings))
    }

    #[derive(Default)]
    struct Converter {
        warnings: Vec<FidelityWarning>,
        /// Names of the document's resources by id.
        resource_names: HashMap<String, String>,
    }

    /// The properties of a node kind that are written, or whose loss has its
    /// own warning.
    fn known_properties(kind: &str) -> &'static [&'static str] {
        match kind {
            node::PARAGRAPH => &[INDENT],
            node::HEADING => &[prop::LEVEL],
            node::CODE_BLOCK | node::RAW_BLOCK => &[
                INDENT,
                prop::CONTENT,
                prop::LANGUAGE,
                prop::FORMAT,
                OBJECT_TYPE,
                OBJECT_PARAMS,
            ],
            node::LIST => &[INDENT, prop::ORDERED, prop::START],
            node::LIST_ITEM => &[MARKER, prop::CHECKED],
            node::TABLE_CELL | node::TABLE_HEADER => {
                &[WRAP, prop::STYLE_ALIGN, prop::COLSPAN, prop::ROWSPAN]
            }
            node::TEXT | node::CODE => &[prop::CONTENT],
            node::RAW_INLINE => &[prop::CONTENT, prop::FORMAT],
            node::LINK => &[prop::URL, AUTOLINK],
            node::IMAGE => &[
                prop::URL,
                prop::ALT,
                prop::TITLE,
                prop::RESOURCE_ID,
                IMAGE_OPTIONS,
            ],
            node::SPAN => &[TAG, prop::ID],
            node::DOCUMENT
            | node::DEFINITION_LIST
            | node::DEFINITION_TERM
            | node::DEFINITION_DESC
            | node::BLOCKQUOTE
            | node::HORIZONTAL_RULE
            | node::TABLE
            | node::TABLE_HEAD
            | node::TABLE_BODY
            | node::TABLE_FOOT
            | node::TABLE_ROW
            | node::STRONG
            | node::EMPHASIS
            | node::UNDERLINE
            | node::STRIKEOUT
            | node::SUBSCRIPT
            | node::SUPERSCRIPT
            | node::LINE_BREAK
            | node::SOFT_BREAK => &[],
            _ => &[prop::CONTENT, prop::LABEL, MATH_SOURCE],
        }
    }

    impl Converter {
        fn warn(&mut self, severity: Severity, kind: WarningKind, message: &str) {
            self.warnings
                .push(FidelityWarning::new(severity, kind, message));
        }

        fn simplified(&mut self, node: &Node, message: &str) {
            let kind = WarningKind::Simplified(node.kind.as_str().to_string());
            self.warn(Severity::Minor, kind, message);
        }

        /// Warns about the properties of `node` that aren't written.
        fn check_properties(&mut self, node: &Node) {
            let kind = node.kind.as_str();
            let known = known_properties(kind);
            for (key, value) in node.props.iter() {
                // Lists in ZimWiki have no space between items.
                let is_default = key == prop::TIGHT && *value == PropValue::Bool(true);
                if !known.contains(&key.as_str()) && !is_default {
                    self.warn(
                        Severity::Minor,
                        WarningKind::UnsupportedProperty(key.clone()),
                        &format!("{key} of a {kind} left out"),
                    );
                }
            }
        }

        fn resources(&mut self, doc: &Document) {
            for (id, resource) in doc.resources.iter() {
                self.warn(
                    Severity::Major,
                    WarningKind::ResourceFailed(id.clone()),
                    "ZimWiki can't hold files, only link to them",
                );
                let name = resource.name.as_deref().unwrap_or(id.as_str());
                self.resource_names
                    .insert(id.as_str().to_string(), name.to_string());
            }
        }

        fn headers(&mut self, doc: &Document) -> Vec<Header> {
            let mut headers = Vec::new();
            for (key, value) in doc.metadata.iter() {
                if key != HEADERS {
                    let kind = WarningKind::UnsupportedProperty(key.clone());
                    self.warn(Severity::Minor, kind, "metadata has no place in ZimWiki");
                    continue;
                }
                let PropValue::List(pairs) = value else {
                    continue;
                };
                for pair in pairs {
                    if let PropValue::List(pair) = pair
                        && let [PropValue::String(name), PropValue::String(value)] = &pair[..]
                    {
                        headers.push(Header {
                            name: name.clone(),
                            value: value.clone(),
                            span: NONE,
                        });
                    }
                }
            }
            headers
        }

        /// Converts block content. Runs of inline nodes become paragraphs.
        fn blocks(&mut self, nodes: &[Node]) -> Vec<Block> {
            let mut blocks = Vec::new();
            let mut rest = nodes;
            while let Some((first, after)) = rest.split_first() {
                let inline = rest.iter().take_while(|node| is_inline(node)).count();
                if inline > 0 {
                    blocks.push(paragraph(0, self.inlines(&rest[..inline])));
                    rest = &rest[inline..];
                } else {
                    self.block(first, &mut blocks);
                    rest = after;
                }
            }
            blocks
        }

        fn block(&mut self, node: &Node, blocks: &mut Vec<Block>) {
            self.check_properties(node);
            let indent = node.props.get_int(INDENT).unwrap_or(0).max(0) as usize;
            match node.kind.as_str() {
                node::PARAGRAPH => blocks.push(paragraph(indent, self.inlines(&node.children))),
                node::HEADING => {
                    let level = node.props.get_int(prop::LEVEL).unwrap_or(1);
                    if level > 5 {
                        self.simplified(node, "ZimWiki has five heading levels");
                    }
                    blocks.push(Block::Heading {
                        level: level.clamp(1, 5) as u8,
                        inlines: self.inlines(&node.children),
                        span: NONE,
                    });
                }
                node::CODE_BLOCK | node::RAW_BLOCK => blocks.extend(self.code(node, indent)),
                node::HORIZONTAL_RULE => blocks.push(Block::HorizontalRule { span: NONE }),
                node::BLOCKQUOTE => {
                    self.simplified(node, "ZimWiki has no quotes; lines are prefixed with >");
                    let mut quoted = self.blocks(&node.children);
                    for block in &mut quoted {
                        if let Block::Paragraph { inlines, .. } = block {
                            quote(inlines);
                        }
                    }
                    blocks.append(&mut quoted);
                }
                node::LIST => blocks.push(self.list(node, indent)),
                node::TABLE => self.table(node, blocks),
                node::DEFINITION_TERM => {
                    self.simplified(node, "ZimWiki has no definition lists");
                    let term = Inline::Bold(self.inlines(&node.children), NONE);
                    blocks.push(paragraph(0, vec![term]));
                }
                node::DEFINITION_DESC => {
                    let mut description = self.blocks(&node.children);
                    for block in &mut description {
                        match block {
                            Block::Paragraph { indent, .. }
                            | Block::CodeBlock { indent, .. }
                            | Block::Object { indent, .. }
                            | Block::List { indent, .. } => *indent += 1,
                            _ => {}
                        }
                    }
                    blocks.append(&mut description);
                }
                kind => {
                    if !matches!(kind, node::DOCUMENT | node::DEFINITION_LIST) {
                        let kind = WarningKind::UnsupportedNode(kind.to_string());
                        self.warn(Severity::Minor, kind, "only its content is kept");
                    }
                    if let Some(content) = fallback_content(node) {
                        blocks.push(paragraph(0, vec![text(&content)]));
                    }
                    blocks.extend(self.blocks(&node.children));
                }
            }
        }

        fn code(&mut self, node: &Node, indent: usize) -> Vec<Block> {
            let string = |key| node.props.get_str(key).map(str::to_string);
            let content = string(prop::CONTENT).unwrap_or_default();
            let language = string(prop::LANGUAGE).filter(|language| !language.is_empty());
            let object = match (string(OBJECT_TYPE), language) {
                (Some(kind), language) => {
                    let mut params = string(OBJECT_PARAMS).unwrap_or_default();
                    if kind.eq_ignore_ascii_case("code") {
                        params = with_language(params, language);
                    }
                    Some((kind, params))
                }
                (None, Some(language)) => Some(("code".to_string(), attribute("lang", &language))),
                (None, None) => None,
            };
            if let Some((object_type, params)) = object {
                return vec![Block::Object {
                    indent,
                    object_type,
                    params,
                    content,
                    span: NONE,
                }];
            }
            if node.kind.as_str() == node::RAW_BLOCK {
                let format = string(prop::FORMAT).unwrap_or_default();
                if format == FORMAT {
                    return parse_raw(&content);
                }
                let kind = WarningKind::UnsupportedNode(node::RAW_BLOCK.to_string());
                self.warn(
                    Severity::Major,
                    kind,
                    &format!("raw {format} block left out"),
                );
                return Vec::new();
            }
            vec![Block::CodeBlock {
                indent,
                content,
                span: NONE,
            }]
        }

        fn list(&mut self, node: &Node, indent: usize) -> Block {
            let ordered = node.props.get_bool(prop::ORDERED).unwrap_or(false);
            let start = i128::from(node.props.get_int(prop::START).unwrap_or(1).max(0));
            let mut items = Vec::new();
            for (number, child) in (start..).zip(&node.children) {
                let children = if child.kind.as_str() == node::LIST_ITEM {
                    self.check_properties(child);
                    self.blocks(&child.children)
                } else {
                    self.blocks(std::slice::from_ref(child))
                };
                let text_only = children.iter().enumerate().all(|(i, block)| match block {
                    Block::Paragraph { .. } => i == 0,
                    Block::List { .. } => true,
                    _ => false,
                });
                if !text_only {
                    self.simplified(child, "ZimWiki list items hold one line and nested lists");
                }
                let marker = child.props.get_str(MARKER);
                let marker = match (child.props.get_bool(prop::CHECKED), marker) {
                    (Some(true), Some("x")) => Marker::Checkbox(Checkbox::XChecked),
                    (Some(true), _) => Marker::Checkbox(Checkbox::Checked),
                    (Some(false), Some(">")) => Marker::Checkbox(Checkbox::Migrated),
                    (Some(false), Some("<")) => Marker::Checkbox(Checkbox::Transmigrated),
                    (Some(false), _) => Marker::Checkbox(Checkbox::Unchecked),
                    (None, Some(marker)) if ordered => Marker::Number(marker.to_string()),
                    (None, None) if ordered => Marker::Number(number.to_string()),
                    (None, Some("•")) => Marker::UnicodeBullet,
                    (None, _) => Marker::Bullet,
                };
                items.push(ListItem {
                    marker,
                    children,
                    span: NONE,
                });
            }
            Block::List {
                ordered,
                indent,
                items,
                span: NONE,
            }
        }

        fn table(&mut self, node: &Node, blocks: &mut Vec<Block>) {
            let mut rows: Vec<(&Node, bool)> = Vec::new();
            for child in &node.children {
                match child.kind.as_str() {
                    node::TABLE_ROW => rows.push((child, false)),
                    kind @ (node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT) => {
                        self.check_properties(child);
                        let in_head = kind == node::TABLE_HEAD;
                        rows.extend(child.children.iter().map(|row| (row, in_head)));
                    }
                    _ => self.block(child, blocks),
                }
            }
            let has_header = rows.first().is_some_and(|&(row, in_head)| {
                in_head
                    || row
                        .children
                        .first()
                        .is_some_and(|cell| cell.kind.as_str() == node::TABLE_HEADER)
            });
            let mut columns: Vec<Column> = Vec::new();
            let mut table_rows = Vec::new();
            // For each column, how many more rows a cell above reaches into.
            let mut covered: Vec<usize> = Vec::new();
            for &(row, _) in &rows {
                self.check_properties(row);
                let is_header = has_header && table_rows.is_empty();
                let mut cells = Vec::new();
                for node in &row.children {
                    self.check_properties(node);
                    fill_covered(&mut covered, &mut cells);
                    let span = |key, max| node.props.get_int(key).unwrap_or(1).clamp(1, max);
                    let colspan = span(prop::COLSPAN, 1000) as usize;
                    let rowspan = span(prop::ROWSPAN, 65534) as usize;
                    if colspan > 1 || rowspan > 1 {
                        self.simplified(node, "cell spans several; the others are left empty");
                    }
                    let first = cells.len();
                    let end = first + colspan;
                    if columns.len() < end {
                        columns.resize(end, Column::default());
                    }
                    if covered.len() < end {
                        covered.resize(end, 0);
                    }
                    for rows in &mut covered[first..end] {
                        *rows = rows.saturating_sub(1).max(rowspan - 1);
                    }
                    let align = match node.props.get_str(prop::STYLE_ALIGN) {
                        Some("left") => Align::Left,
                        Some("right") => Align::Right,
                        Some("center") => Align::Center,
                        _ => Align::Normal,
                    };
                    let column = &mut columns[first];
                    if column.align == Align::Normal {
                        column.align = align;
                    }
                    if node.props.contains(prop::STYLE_ALIGN) && column.align != align {
                        self.simplified(node, "ZimWiki aligns whole columns");
                    }
                    let mut inlines = self.cell_content(node);
                    if is_header {
                        column.wrap = node.props.get_bool(WRAP).unwrap_or(false);
                        if !inlines
                            .iter()
                            .all(|i| matches!(i, Inline::Text(..) | Inline::LineBreak { .. }))
                        {
                            self.simplified(node, "ZimWiki header cells hold plain text");
                            let mut plain = String::new();
                            plain_text(&inlines, &mut plain);
                            inlines = vec![text(&plain)];
                        }
                    }
                    cells.push(cell(inlines));
                    cells.resize_with(end, || cell(Vec::new()));
                }
                let last = covered.iter().rposition(|&rows| rows > 0);
                let end = last.map_or(0, |last| last + 1);
                for rows in covered.iter_mut().take(end).skip(cells.len()) {
                    *rows = rows.saturating_sub(1);
                    cells.push(cell(Vec::new()));
                }
                table_rows.push(TableRow { cells, span: NONE });
            }
            if !has_header && !rows.is_empty() {
                self.simplified(
                    node,
                    "ZimWiki tables have a header row; an empty one is added",
                );
                let cells = columns.iter().map(|_| cell(Vec::new())).collect();
                table_rows.insert(0, TableRow { cells, span: NONE });
            }
            if !table_rows.is_empty() {
                blocks.push(Block::Table {
                    columns,
                    rows: table_rows,
                    span: NONE,
                });
            }
        }

        fn cell_content(&mut self, cell: &Node) -> Vec<Inline> {
            let mut inlines = Vec::new();
            for block in self.blocks(&cell.children) {
                if !matches!(block, Block::Paragraph { .. }) {
                    self.simplified(cell, "ZimWiki cells hold only lines of inline content");
                }
                flatten(block, 0, &mut inlines);
            }
            inlines
        }

        fn inlines(&mut self, nodes: &[Node]) -> Vec<Inline> {
            let mut inlines = Vec::new();
            for node in nodes {
                self.inline(node, &mut inlines);
            }
            inlines
        }

        fn inline(&mut self, node: &Node, inlines: &mut Vec<Inline>) {
            self.check_properties(node);
            let string = |key| node.props.get_str(key).map(str::to_string);
            let content = string(prop::CONTENT);
            inlines.push(match node.kind.as_str() {
                node::TEXT => text(&content.unwrap_or_default()),
                node::CODE => Inline::Code(content.unwrap_or_default(), NONE),
                node::STRONG => Inline::Bold(self.inlines(&node.children), NONE),
                node::EMPHASIS => Inline::Italic(self.inlines(&node.children), NONE),
                node::UNDERLINE => Inline::Underline(self.inlines(&node.children), NONE),
                node::STRIKEOUT => Inline::Strikethrough(self.inlines(&node.children), NONE),
                node::SUBSCRIPT => Inline::Subscript(self.inlines(&node.children), NONE),
                node::SUPERSCRIPT => Inline::Superscript(self.inlines(&node.children), NONE),
                node::LINE_BREAK => Inline::LineBreak { span: NONE },
                node::SOFT_BREAK => text(" "),
                node::LINK => {
                    let url = string(prop::URL).unwrap_or_default();
                    let mut children = self.inlines(&node.children);
                    if let Some(image) = only_image(&mut children) {
                        // Labels hold no images, but images can link.
                        add_href(image, &url);
                        return inlines.append(&mut children);
                    }
                    if matches!(&children[..], [Inline::Text(label, _)] if *label == url) {
                        children.clear();
                    }
                    let autolink = node.props.get_bool(AUTOLINK) == Some(true);
                    Inline::Link {
                        autolink: autolink && children.is_empty(),
                        url,
                        children,
                        span: NONE,
                    }
                }
                node::IMAGE => {
                    if let Some(title) = string(prop::TITLE).filter(|title| !title.is_empty()) {
                        let kind = WarningKind::UnsupportedProperty(prop::TITLE.to_string());
                        let message = format!("image title \"{title}\" left out");
                        self.warn(Severity::Minor, kind, &message);
                    }
                    let mut url = string(prop::URL).unwrap_or_default();
                    if let Some(id) = string(prop::RESOURCE_ID)
                        && url.is_empty()
                    {
                        url = self.resource_names.get(&id).cloned().unwrap_or(id);
                    }
                    Inline::Image {
                        url,
                        options: string(IMAGE_OPTIONS),
                        alt: string(prop::ALT),
                        span: NONE,
                    }
                }
                node::SPAN if string(TAG).is_some() => Inline::Tag {
                    name: string(TAG).unwrap_or_default(),
                    span: NONE,
                },
                node::SPAN if string(prop::ID).is_some() => {
                    inlines.push(Inline::Anchor {
                        name: string(prop::ID).unwrap_or_default(),
                        span: NONE,
                    });
                    return inlines.extend(self.inlines(&node.children));
                }
                node::RAW_INLINE if string(prop::FORMAT).as_deref() == Some(FORMAT) => {
                    let content = content.unwrap_or_default();
                    return match &mut parse_raw(&content)[..] {
                        [
                            Block::Paragraph {
                                indent: 0,
                                inlines: raw,
                                ..
                            },
                        ] => inlines.append(raw),
                        _ => inlines.push(text(&content)),
                    };
                }
                kind => {
                    if kind != node::PARAGRAPH {
                        let kind = WarningKind::UnsupportedNode(kind.to_string());
                        self.warn(Severity::Minor, kind, "only its content is kept");
                    }
                    inlines.extend(fallback_content(node).map(|content| text(&content)));
                    return inlines.extend(self.inlines(&node.children));
                }
            });
        }
    }

    /// The blocks of ZimWiki source. Headers can't be in the middle of a page,
    /// so source that starts with them is text.
    fn parse_raw(source: &str) -> Vec<Block> {
        let (page, _) = ZimwikiDoc::parse(source.as_bytes());
        if page.headers.is_empty() {
            page.blocks
        } else {
            vec![paragraph(0, vec![text(source)])]
        }
    }

    /// The image in `label` if there is nothing else but blank text.
    fn only_image(label: &mut [Inline]) -> Option<&mut Inline> {
        let mut rest = label
            .iter_mut()
            .filter(|inline| !matches!(inline, Inline::Text(text, _) if text.trim().is_empty()));
        match (rest.next(), rest.next()) {
            (Some(image @ Inline::Image { .. }), None) => Some(image),
            _ => None,
        }
    }

    /// Makes an image link to `target`. Zim looks for options after the first
    /// `?` of the address, also if that has a query of its own.
    fn add_href(image: &mut Inline, target: &str) {
        let Inline::Image { url, options, .. } = image else {
            return;
        };
        let href = format!("href={}", encode_option(target));
        if let Some(options) = options {
            options.push('&');
            options.push_str(&href);
        } else if url.find('?').is_some_and(|at| at > 0) {
            url.push('&');
            url.push_str(&href);
        } else {
            *options = Some(href);
        }
    }

    /// Adds `block` to the content of a table cell, which has no blocks: one
    /// line for each item and row, with the cells of a row separated by ` | `.
    fn flatten(block: Block, indent: usize, out: &mut Vec<Inline>) {
        let mut line = |start: &str, inlines: Vec<Inline>| {
            if !out.is_empty() {
                out.push(Inline::LineBreak { span: NONE });
            }
            if !start.is_empty() {
                out.push(text(start));
            }
            out.extend(inlines);
        };
        match block {
            Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => line("", inlines),
            Block::CodeBlock { content, .. } | Block::Object { content, .. } => {
                line("", vec![Inline::Code(content, NONE)]);
            }
            Block::HorizontalRule { .. } => line("-----", Vec::new()),
            Block::List { items, .. } => {
                for mut item in items {
                    let mut children = std::mem::take(&mut item.children).into_iter().peekable();
                    let first = children.next_if(|block| matches!(block, Block::Paragraph { .. }));
                    let start = "\t".repeat(indent) + &marker_text(&item.marker);
                    if !out.is_empty() {
                        out.push(Inline::LineBreak { span: NONE });
                    }
                    out.push(text(&start));
                    if let Some(Block::Paragraph { mut inlines, .. }) = first {
                        out.append(&mut inlines);
                    }
                    for child in children {
                        flatten(child, indent + 1, out);
                    }
                }
            }
            Block::Table { rows, .. } => {
                for row in rows {
                    let mut cells = row.cells;
                    while cells.last().is_some_and(|cell| cell.inlines.is_empty()) {
                        cells.pop();
                    }
                    if cells.is_empty() {
                        continue;
                    }
                    let mut inlines = Vec::new();
                    for (i, mut cell) in cells.into_iter().enumerate() {
                        if i > 0 {
                            inlines.push(text(" | "));
                        }
                        inlines.append(&mut cell.inlines);
                    }
                    line("", inlines);
                }
            }
        }
    }

    fn marker_text(marker: &Marker) -> String {
        let marker = match marker {
            Marker::Bullet => "*",
            Marker::UnicodeBullet => "•",
            Marker::Checkbox(Checkbox::Unchecked) => "[ ]",
            Marker::Checkbox(Checkbox::Checked) => "[*]",
            Marker::Checkbox(Checkbox::XChecked) => "[x]",
            Marker::Checkbox(Checkbox::Migrated) => "[>]",
            Marker::Checkbox(Checkbox::Transmigrated) => "[<]",
            Marker::Number(number) => return format!("{number}. "),
        };
        format!("{marker} ")
    }

    /// Adds empty cells where cells of earlier rows reach into this one.
    fn fill_covered(covered: &mut [usize], cells: &mut Vec<TableCell>) {
        while let Some(rows @ 1..) = covered.get_mut(cells.len()) {
            *rows -= 1;
            cells.push(cell(Vec::new()));
        }
    }

    fn attribute(name: &str, value: &str) -> String {
        format!("{name}=\"{}\"", value.replace('"', "\"\""))
    }

    /// The parameters of a `code` object with `language` as its language.
    fn with_language(params: String, language: Option<String>) -> String {
        let mut attributes = object_attributes(&params);
        let current = attributes.iter().position(|(name, _)| name == "lang");
        let current_language = current.map(|i| attributes[i].1.as_str());
        if current_language.unwrap_or_default() == language.as_deref().unwrap_or_default() {
            return params;
        }
        attributes.retain(|(name, _)| name != "lang");
        if let Some(language) = language {
            attributes.insert(0, ("lang".to_string(), language));
        }
        let attributes: Vec<_> = attributes
            .iter()
            .map(|(name, value)| attribute(name, value))
            .collect();
        attributes.join(" ")
    }

    /// Percent-encodes `value` for an image option.
    fn encode_option(value: &str) -> String {
        let mut out = String::new();
        for byte in value.bytes() {
            if byte.is_ascii_alphanumeric() || b"/:.-_".contains(&byte) {
                out.push(char::from(byte));
            } else {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
        out
    }

    /// The text of a node of a kind that ZimWiki doesn't have.
    fn fallback_content(node: &Node) -> Option<String> {
        let string = |key| node.props.get_str(key);
        string(prop::CONTENT)
            .or_else(|| string(MATH_SOURCE))
            .map(str::to_string)
            .or_else(|| string(prop::LABEL).map(|label| format!("[{label}]")))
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

    fn text(content: &str) -> Inline {
        Inline::Text(content.to_string(), NONE)
    }

    fn paragraph(indent: usize, inlines: Vec<Inline>) -> Block {
        Block::Paragraph {
            indent,
            inlines,
            span: NONE,
        }
    }

    fn cell(inlines: Vec<Inline>) -> TableCell {
        TableCell {
            inlines,
            span: NONE,
        }
    }

    fn quote(inlines: &mut Vec<Inline>) {
        let mut quoted = vec![text("> ")];
        for inline in inlines.drain(..) {
            let is_break = matches!(inline, Inline::LineBreak { .. });
            quoted.push(inline);
            if is_break {
                quoted.push(text("> "));
            }
        }
        *inlines = quoted;
    }

    fn plain_text(inlines: &[Inline], out: &mut String) {
        for inline in inlines {
            match inline {
                Inline::Text(text, _) | Inline::Code(text, _) => out.push_str(text),
                Inline::Bold(children, _)
                | Inline::Italic(children, _)
                | Inline::Underline(children, _)
                | Inline::Strikethrough(children, _)
                | Inline::Subscript(children, _)
                | Inline::Superscript(children, _) => plain_text(children, out),
                Inline::Link { url, children, .. } => {
                    if children.is_empty() {
                        out.push_str(url);
                    } else {
                        plain_text(children, out);
                    }
                }
                Inline::Image { url, alt, .. } => out.push_str(alt.as_ref().unwrap_or(url)),
                Inline::Anchor { .. } => {}
                Inline::Tag { name, .. } => {
                    out.push('@');
                    out.push_str(name);
                }
                Inline::LineBreak { .. } => out.push('\n'),
            }
        }
    }
}

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};
