//! [`OrgDoc`] to rescribe `Document`.
//!
//! What has no cross-format node keeps its Org source: whole elements as a
//! `raw_block` of format `org`, inline objects in an `org:source` property next
//! to their readable text.

use crate::ast::is_document_keyword;
use crate::block::LATE_TODO;
use crate::radio::plain_text;
use crate::{
    AffiliatedKeyword, Block, CheckboxState, Inline, LinkForm, ListItem, ListKind, MathDelimiter,
    OrgDoc, TableCell, TableRow, entity_text,
};
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, ParseError, ParseOptions, Properties, Severity,
    WarningKind,
};
use rescribe_format_api::Emit as _;
use rescribe_std::{Node, node, prop};

/// Parse Org-mode text into a rescribe Document.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse Org-mode with custom options.
pub fn parse_with_options(
    input: &str,
    _options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    let (mut org, diagnostics) = crate::parse_str(input);
    org.resolve_radio_links();
    org.resolve_todo_keywords();
    let mut reader = Reader {
        warnings: diagnostics
            .into_iter()
            .filter(|d| d.code != LATE_TODO)
            .map(|d| {
                let kind = WarningKind::Simplified(d.code.to_string());
                let warning = FidelityWarning::new(Severity::Minor, kind, d.message);
                warning.at(rescribe_core::Span {
                    start: d.span.start,
                    end: d.span.end,
                })
            })
            .collect(),
        list_indent: 0,
    };
    let (metadata, body) = reader.document(&org.blocks);
    let root = Node::new(node::DOCUMENT).children(body);
    let doc = Document::new().with_content(root).with_metadata(metadata);
    Ok(ConversionResult::with_warnings(doc, reader.warnings))
}

/// Add a line to a property that may already have some.
fn append(props: &mut Properties, key: String, value: &str) {
    let value = match props.get_str(&key) {
        Some(existing) => format!("{existing}\n{value}"),
        None => value.to_string(),
    };
    props.set(key, value);
}

/// The keys of `#+KEY:` lines as written, if [`super::write`] would not write
/// them like that by itself: in capitals and alphabetically.
fn keyword_order(keys: &[&str]) -> Option<String> {
    let mut default: Vec<String> = keys.iter().map(|key| key.to_uppercase()).collect();
    default.sort();
    (default != keys).then(|| keys.join(" "))
}

fn source_of(block: Block) -> String {
    let bytes = OrgDoc {
        blocks: vec![block],
    }
    .emit();
    let mut source = String::from_utf8_lossy(&bytes).into_owned();
    source.truncate(source.trim_end_matches('\n').len());
    source
}

fn source_of_inline(inlines: &[Inline]) -> String {
    source_of(Block::Paragraph {
        inlines: inlines.to_vec(),
        span: crate::Span::NONE,
    })
}

fn raw_org(block: &Block) -> Node {
    Node::new(node::RAW_BLOCK)
        .prop(prop::FORMAT, "org")
        .prop(prop::CONTENT, source_of(block.clone()))
}

fn text(content: impl Into<String>) -> Node {
    Node::new(node::TEXT).prop(prop::CONTENT, content.into())
}

fn code_block(content: &str, parameters: &Option<String>) -> Node {
    with(
        Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content),
        "org:parameters",
        parameters,
    )
}

/// Set a property if there is a value for it.
fn with(node: Node, key: &str, value: &Option<String>) -> Node {
    match value {
        Some(value) => node.prop(key, value.clone()),
        None => node,
    }
}

fn is_image(url: &str) -> bool {
    let extension = url.rsplit('.').next().unwrap_or("");
    let known = [
        "png", "jpg", "jpeg", "gif", "svg", "webp", "bmp", "tif", "tiff", "avif", "ico", "eps",
        "pbm", "pgm", "ppm", "xbm", "xpm",
    ];
    known.iter().any(|k| extension.eq_ignore_ascii_case(k))
}

struct Reader {
    warnings: Vec<FidelityWarning>,
    /// Indentation that a list has here unless it says otherwise.
    list_indent: usize,
}

impl Reader {
    /// Metadata and body. `#+KEY:` lines at the top are only metadata. Those
    /// after something else are metadata too, but also stay where they are, as a
    /// raw block with `org:metadata`.
    fn document(&mut self, blocks: &[Block]) -> (Properties, Vec<Node>) {
        let mut metadata = Properties::new();
        let mut keys = Vec::new();
        let mut nodes = Vec::new();
        let mut body = blocks.len();
        let mut done = 0;
        let mut in_head = true;
        for (index, block) in blocks.iter().enumerate() {
            in_head &= block.may_precede_metadata();
            let entries = match block {
                Block::Keyword { key, value, .. } if in_head || is_document_keyword(key) => {
                    vec![(key.to_lowercase(), value)]
                }
                Block::PropertyDrawer { properties, .. } if in_head => properties
                    .iter()
                    .map(|(key, value)| (format!("org:prop:{key}"), value))
                    .collect(),
                _ => {
                    body = body.min(index);
                    continue;
                }
            };
            for (key, value) in entries {
                append(&mut metadata, key, value);
            }
            if index < body {
                if let Block::Keyword { key, .. } = block {
                    keys.push(key.as_str());
                }
            } else {
                nodes.extend(self.blocks(&blocks[done..index]));
                nodes.push(raw_org(block).prop("org:metadata", true));
            }
            done = index + 1;
        }
        nodes.extend(self.blocks(&blocks[done..]));
        if let Some(order) = keyword_order(&keys) {
            metadata.set("org:keywords", order);
        }
        (metadata, nodes)
    }

    /// The contents of something a list in which is indented by `list_indent`
    /// unless it says otherwise.
    fn contents(&mut self, blocks: &[Block], list_indent: usize) -> Vec<Node> {
        let outer = std::mem::replace(&mut self.list_indent, list_indent);
        let nodes = self.blocks(blocks);
        self.list_indent = outer;
        nodes
    }

    fn blocks(&mut self, blocks: &[Block]) -> Vec<Node> {
        let mut nodes: Vec<Node> = Vec::with_capacity(blocks.len());
        for block in blocks {
            // Only these follow a heading directly, and they belong to it.
            let heading = nodes
                .last_mut()
                .filter(|n| n.kind.as_str() == node::HEADING);
            match (block, heading) {
                (Block::Planning { entries, .. }, Some(heading)) => {
                    for (keyword, value) in entries {
                        let key = format!("org:{}", keyword.to_lowercase());
                        if heading.props.contains(&key) {
                            let message = format!("only the last {keyword} of a heading counts");
                            let kind = WarningKind::Simplified("planning".to_string());
                            self.warnings.push(FidelityWarning::new(
                                Severity::Minor,
                                kind,
                                message,
                            ));
                        }
                        heading.props.set(key, value.clone());
                    }
                }
                (Block::PropertyDrawer { properties, .. }, Some(heading)) => {
                    for (key, value) in properties {
                        append(&mut heading.props, format!("org:prop:{key}"), value);
                    }
                }
                _ => nodes.push(self.block(block)),
            }
        }
        nodes
    }

    fn block(&mut self, block: &Block) -> Node {
        match block {
            Block::Paragraph { inlines, .. } => {
                Node::new(node::PARAGRAPH).children(convert_inlines(inlines))
            }
            Block::Heading { .. } => heading(block),
            Block::Drawer { name, children, .. } => Node::new(node::DIV)
                .prop("org:drawer", name.clone())
                .children(self.contents(children, 0)),
            Block::DynamicBlock {
                arguments,
                children,
                ..
            } => Node::new(node::DIV)
                .prop("org:dynamic-block", arguments.clone())
                .children(self.contents(children, 0)),
            Block::GreaterBlock {
                name,
                parameters,
                children,
                ..
            } => {
                let node = if name.eq_ignore_ascii_case("quote") {
                    Node::new(node::BLOCKQUOTE)
                } else if name.eq_ignore_ascii_case("center") {
                    Node::new(node::DIV)
                        .prop("org:block", name.clone())
                        .prop(prop::STYLE_ALIGN, "center")
                } else {
                    Node::new(node::DIV).prop("org:block", name.clone())
                };
                with(node, "org:parameters", parameters).children(self.contents(children, 0))
            }
            Block::List {
                kind,
                indent,
                items,
                ..
            } => {
                let list = match kind {
                    ListKind::Descriptive => self.definition_list(items),
                    _ => self.list(*kind == ListKind::Ordered, items),
                };
                if *indent == self.list_indent {
                    list
                } else {
                    list.prop("org:indent", *indent as i64)
                }
            }
            Block::Table { rows, formulas, .. } => self.table(rows, formulas),
            Block::FootnoteDef {
                label, children, ..
            } => Node::new(node::FOOTNOTE_DEF)
                .prop(prop::LABEL, label.clone())
                .children(self.contents(children, 0)),
            Block::Affiliated {
                keywords, block, ..
            } => self.affiliated(keywords, block),
            _ => leaf(block),
        }
    }

    fn affiliated(&mut self, keywords: &[AffiliatedKeyword], block: &Block) -> Node {
        let body = self.block(block);
        let captions: Vec<Node> = keywords
            .iter()
            .filter_map(|keyword| match keyword {
                AffiliatedKeyword::Caption { short, inlines, .. } => {
                    let caption = Node::new(node::CAPTION).children(convert_inlines(inlines));
                    Some(with(caption, "org:short", short))
                }
                AffiliatedKeyword::Keyword { .. } => None,
            })
            .collect();
        let mut node = if captions.is_empty() {
            body
        } else {
            Node::new(node::FIGURE).children(captions).child(body)
        };
        for keyword in keywords {
            if let AffiliatedKeyword::Keyword {
                key, option, value, ..
            } = keyword
            {
                let key = match option {
                    _ if key.eq_ignore_ascii_case("name") => "org:name".to_string(),
                    Some(option) => format!("org:affiliated:{key}[{option}]"),
                    None => format!("org:affiliated:{key}"),
                };
                append(&mut node.props, key, value);
            }
        }
        node
    }

    fn item_content(&mut self, item: &ListItem) -> Vec<Node> {
        let mut children = self.contents(&item.children, item.bullet.len() + 1);
        // An item holding one plain paragraph is tight: inlines directly.
        if let [only] = &mut children[..]
            && only.kind.as_str() == node::PARAGRAPH
            && only.props.is_empty()
        {
            return std::mem::take(&mut only.children);
        }
        children
    }

    fn list(&mut self, ordered: bool, items: &[ListItem]) -> Node {
        let mut list = Node::new(node::LIST).prop(prop::ORDERED, ordered);
        if let Some(first) = items.first() {
            let suffix = first
                .bullet
                .trim_start_matches(|c: char| c.is_ascii_digit());
            if suffix != if ordered { "." } else { "-" } {
                list = list.prop("org:bullet", suffix);
            }
        }
        for (index, item) in items.iter().enumerate() {
            let mut node = Node::new(node::LIST_ITEM).children(self.item_content(item));
            if let Some(counter) = &item.counter {
                match counter.parse::<i64>() {
                    Ok(start) if index == 0 => list = list.prop(prop::START, start),
                    _ => node = node.prop("org:counter", counter.clone()),
                }
            }
            if !has_expected_bullet(item, items, index, list.props.get_int(prop::START)) {
                node = node.prop("org:bullet", item.bullet.clone());
            }
            if let Some(tag) = &item.tag {
                node = node.prop("org:tag", source_of_inline(tag));
            }
            list = list.child(with_checkbox(node, item.checkbox));
        }
        list
    }

    fn definition_list(&mut self, items: &[ListItem]) -> Node {
        let mut list = Node::new(node::DEFINITION_LIST);
        let bullet = items.first().map_or("-", |item| item.bullet.as_str());
        if bullet != "-" {
            list = list.prop("org:bullet", bullet);
        }
        for item in items {
            let tag = item.tag.as_deref().unwrap_or_default();
            let term = Node::new(node::DEFINITION_TERM).children(convert_inlines(tag));
            let mut term = with(term, "org:counter", &item.counter);
            if item.bullet != bullet {
                term = term.prop("org:bullet", item.bullet.clone());
            }
            list = list.child(with_checkbox(term, item.checkbox)).child(
                Node::new(node::DEFINITION_DESC)
                    .children(self.contents(&item.children, item.bullet.len() + 1)),
            );
        }
        list
    }

    /// The rows above the first rule are the header, if any rows follow it.
    fn table(&mut self, rows: &[TableRow], formulas: &[String]) -> Node {
        let is_rule = |row: &TableRow| matches!(row, TableRow::Rule { .. });
        let header = rows
            .iter()
            .position(is_rule)
            .filter(|at| rows[*at..].iter().any(|row| !is_rule(row)))
            .unwrap_or(0);
        let mut table = Node::new(node::TABLE);
        let mut rules = Vec::new();
        let mut cookies: Vec<String> = Vec::new();
        let mut alignment: Vec<Option<&str>> = Vec::new();
        // Counts the cell rows of the source, cookie rows included.
        let mut above = 0;
        for row in rows {
            match row {
                TableRow::Rule { text, span } => {
                    rules.push(above.to_string());
                    if text.is_some() {
                        let kind = WarningKind::Simplified("table rule".to_string());
                        let message = "table rule with other content becomes a plain rule";
                        self.warnings.push(
                            FidelityWarning::new(Severity::Minor, kind, message).at(
                                rescribe_core::Span {
                                    start: span.start,
                                    end: span.end,
                                },
                            ),
                        );
                    }
                }
                TableRow::Cells { cells, .. } => {
                    above += 1;
                    if let Some(row) = cookie_row(cells) {
                        for (column, cookie) in row.iter().enumerate() {
                            alignment.resize(alignment.len().max(column + 1), None);
                            alignment[column] = alignment_of(cookie).or(alignment[column]);
                        }
                        cookies.push(format!("{}|{}", above - 1, row.join("|")));
                        continue;
                    }
                    let kind = if above <= header {
                        node::TABLE_HEADER
                    } else {
                        node::TABLE_CELL
                    };
                    let cells = cells
                        .iter()
                        .map(|cell| Node::new(kind).children(convert_inlines(&cell.inlines)));
                    let row = Node::new(node::TABLE_ROW).children(cells);
                    table = table.child(row);
                }
            }
        }
        for row in &mut table.children {
            for (cell, align) in row.children.iter_mut().zip(&alignment) {
                if let Some(align) = align {
                    cell.props.set(prop::STYLE_ALIGN, *align);
                }
            }
        }
        if !cookies.is_empty() {
            table = table.prop("org:cookies", cookies.join("\n"));
        }
        // Each rule by the number of rows above it; one below the header is
        // implied.
        let implied = if header > 0 {
            vec![header.to_string()]
        } else {
            Vec::new()
        };
        if rules != implied || !cookies.is_empty() {
            table = table.prop("org:rules", rules.join(" "));
        }
        if !formulas.is_empty() {
            table = table.prop("org:tblfm", formulas.join("\n"));
        }
        table
    }
}

/// Whether the writer gives the item its bullet without being told: the next
/// number, or the bullet of the first item.
fn has_expected_bullet(
    item: &ListItem,
    items: &[ListItem],
    index: usize,
    start: Option<i64>,
) -> bool {
    let first = &items[0].bullet;
    let suffix = first.trim_start_matches(|c: char| c.is_ascii_digit());
    if suffix.len() == first.len() {
        return item.bullet == *first;
    }
    let number = start.unwrap_or(1) + index as i64;
    item.bullet == format!("{number}{suffix}")
}

/// The cells of a row that holds nothing but alignment and width cookies such
/// as `<l>`, `<20>` and `<c5>`. Org does not export such a row.
pub(super) fn cookie_row(cells: &[TableCell]) -> Option<Vec<&str>> {
    let mut row = Vec::with_capacity(cells.len());
    for cell in cells {
        row.push(match &cell.inlines[..] {
            [] => "",
            [Inline::Text { text, .. }] if is_cookie(text) => text,
            _ => return None,
        });
    }
    row.iter().any(|cookie| !cookie.is_empty()).then_some(row)
}

fn is_cookie(text: &str) -> bool {
    let inner = text.strip_prefix('<').and_then(|t| t.strip_suffix('>'));
    inner.is_some_and(|inner| {
        let width = inner.strip_prefix(['l', 'c', 'r']).unwrap_or(inner);
        !inner.is_empty() && width.bytes().all(|b| b.is_ascii_digit())
    })
}

fn alignment_of(cookie: &str) -> Option<&'static str> {
    match cookie.as_bytes().get(1)? {
        b'l' => Some("left"),
        b'c' => Some("center"),
        b'r' => Some("right"),
        _ => None,
    }
}

fn with_checkbox(node: Node, checkbox: Option<CheckboxState>) -> Node {
    match checkbox {
        None => node,
        Some(CheckboxState::Unchecked) => node
            .prop("checkbox", "unchecked")
            .prop(prop::CHECKED, false),
        Some(CheckboxState::Checked) => node.prop("checkbox", "checked").prop(prop::CHECKED, true),
        Some(CheckboxState::Partial) => node.prop("checkbox", "partial"),
    }
}

fn heading(block: &Block) -> Node {
    let Block::Heading {
        level,
        todo,
        priority,
        commented,
        tags,
        inlines,
        ..
    } = block
    else {
        return raw_org(block);
    };
    let mut node = Node::new(node::HEADING)
        .prop(prop::LEVEL, *level as i64)
        .children(convert_inlines(inlines));
    node = with(node, "org:todo", todo);
    node = with(node, "org:priority", priority);
    if *commented {
        node = node.prop("org:commented", true);
    }
    if !tags.is_empty() {
        node = node.prop("org:tags", tags.join(":"));
    }
    node
}

/// Blocks without block children.
fn leaf(block: &Block) -> Node {
    match block {
        Block::CodeBlock {
            language,
            header_args,
            content,
            ..
        } => {
            let mut node = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content.clone());
            node = match language {
                Some(language) => node.prop(prop::LANGUAGE, language.clone()),
                None => node.prop("org:block", "src"),
            };
            with(node, "org:header-args", header_args)
        }
        Block::Example {
            parameters,
            content,
            ..
        } => code_block(content, parameters).prop("org:block", "example"),
        Block::FixedWidth { content, .. } => {
            code_block(content, &None).prop("org:block", "fixed-width")
        }
        Block::RawBlock {
            format,
            parameters,
            content,
            ..
        } => {
            let node = Node::new(node::RAW_BLOCK)
                .prop(prop::FORMAT, format.clone())
                .prop(prop::CONTENT, content.clone());
            with(node, "org:parameters", parameters)
        }
        Block::LatexEnvironment { source, .. } => Node::new(node::RAW_BLOCK)
            .prop(prop::FORMAT, "latex")
            .prop(prop::CONTENT, source.clone())
            .prop("org:environment", true),
        Block::Verse {
            parameters,
            inlines,
            ..
        } => {
            let lines = inlines.iter().map(|inline| match inline {
                Inline::SoftBreak { .. } => Node::new(node::LINE_BREAK),
                Inline::LineBreak { .. } => Node::new(node::LINE_BREAK).prop("org:source", "\\\\"),
                other => convert_inline(other),
            });
            let paragraph = Node::new(node::PARAGRAPH).children(lines);
            let div = Node::new(node::DIV)
                .prop("org:block", "verse")
                .child(paragraph);
            with(div, "org:parameters", parameters)
        }
        Block::HorizontalRule { .. } => Node::new(node::HORIZONTAL_RULE),
        _ => raw_org(block),
    }
}

fn convert_inlines(inlines: &[Inline]) -> Vec<Node> {
    inlines.iter().map(convert_inline).collect()
}

/// Readable text plus the markup it stands for.
fn sourced(content: impl Into<String>, inline: &Inline) -> Node {
    text(content).prop("org:source", source_of_inline(std::slice::from_ref(inline)))
}

fn parent(kind: &str, children: &[Inline]) -> Node {
    Node::new(kind).children(convert_inlines(children))
}

fn convert_inline(inline: &Inline) -> Node {
    match inline {
        Inline::Text { text: s, .. } => text(s.clone()),
        Inline::Bold(children, _) => parent(node::STRONG, children),
        Inline::Italic(children, _) => parent(node::EMPHASIS, children),
        Inline::Underline(children, _) => parent(node::UNDERLINE, children),
        Inline::Strikethrough(children, _) => parent(node::STRIKEOUT, children),
        Inline::Superscript {
            children, braced, ..
        } => with_braces(parent(node::SUPERSCRIPT, children), *braced),
        Inline::Subscript {
            children, braced, ..
        } => with_braces(parent(node::SUBSCRIPT, children), *braced),
        Inline::Code {
            content, verbatim, ..
        } => {
            let node = Node::new(node::CODE).prop(prop::CONTENT, content.clone());
            if *verbatim {
                node
            } else {
                node.prop("org:marker", "~")
            }
        }
        Inline::Link {
            url,
            form,
            children,
            ..
        } => link(url, *form, children),
        Inline::LineBreak { .. } => Node::new(node::LINE_BREAK),
        Inline::SoftBreak { .. } => Node::new(node::SOFT_BREAK),
        Inline::FootnoteRef { label, .. } => {
            Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, label.clone())
        }
        Inline::FootnoteDefinition {
            label, children, ..
        } => parent(node::FOOTNOTE_DEF, children).prop(prop::LABEL, label.clone()),
        Inline::MathInline {
            source, delimiter, ..
        } => {
            let kind = if delimiter.is_display() {
                "math_display"
            } else {
                "math_inline"
            };
            let node = Node::new(kind).prop("math:source", source.clone());
            match delimiter {
                MathDelimiter::Paren => node.prop("org:delimiter", "\\("),
                MathDelimiter::DoubleDollar => node.prop("org:delimiter", "$$"),
                MathDelimiter::Dollar | MathDelimiter::Bracket => node,
            }
        }
        Inline::LatexMacro { source, .. } => Node::new(node::RAW_INLINE)
            .prop(prop::FORMAT, "latex")
            .prop(prop::CONTENT, source.clone()),
        Inline::ExportSnippet { backend, value, .. } => Node::new(node::RAW_INLINE)
            .prop(prop::FORMAT, backend.clone())
            .prop(prop::CONTENT, value.clone()),
        Inline::Entity { name, .. } => sourced(entity_text(name).unwrap_or(name), inline),
        Inline::Macro { .. } | Inline::BabelCall { .. } | Inline::StatisticsCookie { .. } => {
            sourced(source_of_inline(std::slice::from_ref(inline)), inline)
        }
        Inline::Citation { .. } => {
            let source = source_of_inline(std::slice::from_ref(inline));
            Node::new(node::CITE)
                .prop("org:source", source.clone())
                .child(text(source))
        }
        Inline::Timestamp {
            active, value, end, ..
        } => {
            let node = Node::new(node::SPAN)
                .prop("org:timestamp-active", *active)
                .prop(prop::CONTENT, value.clone())
                .child(text(source_of_inline(std::slice::from_ref(inline))));
            with(node, "org:timestamp-end", end)
        }
        Inline::Target { value, .. } => Node::new(node::SPAN).prop(prop::ID, value.clone()),
        Inline::RadioTarget { children, .. } => parent(node::SPAN, children)
            .prop(prop::ID, plain_text(children))
            .prop("org:radio-target", true),
        Inline::SourceInline {
            language,
            header_args,
            source,
            ..
        } => {
            let node = Node::new(node::CODE)
                .prop(prop::LANGUAGE, language.clone())
                .prop(prop::CONTENT, source.clone());
            with(node, "org:header-args", header_args)
        }
    }
}

fn with_braces(node: Node, braced: bool) -> Node {
    if braced {
        node
    } else {
        node.prop("org:braced", false)
    }
}

fn link(url: &str, form: LinkForm, children: &[Inline]) -> Node {
    if children.is_empty() && form == LinkForm::Bracket && is_image(url) {
        return Node::new(node::IMAGE).prop(prop::URL, url);
    }
    let link = Node::new(node::LINK).prop(prop::URL, url);
    if children.is_empty() {
        let link = link.child(text(url));
        return match form {
            LinkForm::Bracket => link,
            LinkForm::Plain => link.prop("org:link-form", "plain"),
            LinkForm::Angle => link.prop("org:link-form", "angle"),
            LinkForm::Radio => link,
        };
    }
    if form == LinkForm::Radio {
        return Node::new(node::LINK)
            .prop(prop::URL, format!("#{url}"))
            .prop("org:link-form", "radio")
            .children(convert_inlines(children));
    }
    // Org shows a description that is itself an image link as the image.
    if let [Inline::Link { url, .. }] = children
        && is_image(url)
    {
        return link.child(Node::new(node::IMAGE).prop(prop::URL, url.clone()));
    }
    // A plain link in a description is only its text.
    let description = children.iter().map(|child| match child {
        Inline::Link { url, .. } => text(url),
        other => convert_inline(other),
    });
    link.children(description)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root_children(doc: &Document) -> &[Node] {
        &doc.content.children
    }

    #[test]
    fn test_parse_heading() {
        let input = "* Hello World\n** Subheading";
        let result = parse(input).unwrap();
        let doc = result.value;
        let children = root_children(&doc);

        assert_eq!(children.len(), 2);
        assert_eq!(children[0].kind.as_str(), node::HEADING);
        assert_eq!(children[0].props.get_int(prop::LEVEL), Some(1));
        assert_eq!(children[1].props.get_int(prop::LEVEL), Some(2));
    }

    #[test]
    fn test_parse_paragraph() {
        let input = "This is a paragraph.\n\nThis is another.";
        let result = parse(input).unwrap();
        let doc = result.value;
        let children = root_children(&doc);

        assert_eq!(children.len(), 2);
        assert_eq!(children[0].kind.as_str(), node::PARAGRAPH);
        assert_eq!(children[1].kind.as_str(), node::PARAGRAPH);
    }

    #[test]
    fn test_parse_emphasis() {
        let input = "/italic/ and *bold*";
        let result = parse(input).unwrap();
        let doc = result.value;
        let para = &root_children(&doc)[0];

        assert!(
            para.children
                .iter()
                .any(|n| n.kind.as_str() == node::EMPHASIS)
        );
        assert!(
            para.children
                .iter()
                .any(|n| n.kind.as_str() == node::STRONG)
        );
    }

    #[test]
    fn test_parse_list() {
        let input = "- First item\n- Second item";
        let result = parse(input).unwrap();
        let doc = result.value;
        let children = root_children(&doc);

        assert!(!children.is_empty());
        let list = &children[0];
        assert_eq!(list.kind.as_str(), node::LIST);
        assert_eq!(list.props.get_bool(prop::ORDERED), Some(false));
        assert_eq!(list.children.len(), 2);
    }

    #[test]
    fn test_parse_code_block() {
        let input = "#+BEGIN_SRC rust\nfn main() {}\n#+END_SRC";
        let result = parse(input).unwrap();
        let doc = result.value;
        let children = root_children(&doc);

        assert!(!children.is_empty());
        let code = &children[0];
        assert_eq!(code.kind.as_str(), node::CODE_BLOCK);
        assert_eq!(code.props.get_str(prop::LANGUAGE), Some("rust"));
    }

    #[test]
    fn test_parse_metadata() {
        let input = "#+TITLE: My Document\n#+AUTHOR: Jane Doe\n\nContent here.";
        let result = parse(input).unwrap();
        let doc = result.value;

        assert_eq!(doc.metadata.get_str("title"), Some("My Document"));
        assert_eq!(doc.metadata.get_str("author"), Some("Jane Doe"));
    }

    fn round_trip(input: &str) -> String {
        let doc = parse(input).unwrap().value;
        String::from_utf8(super::super::emit(&doc).unwrap().value).unwrap()
    }

    #[test]
    fn metadata_is_found_after_other_blocks() {
        let input = "# -*- mode: org -*-\n\n#+title: T\n\nText\n\n#+AUTHOR: A\n";
        let doc = parse(input).unwrap().value;
        assert_eq!(doc.metadata.get_str("title"), Some("T"));
        assert_eq!(doc.metadata.get_str("author"), Some("A"));
        assert_eq!(round_trip(input), input);
    }

    #[test]
    fn changed_metadata_is_written_once() {
        let mut doc = parse("# c\n#+TITLE: T\n").unwrap().value;
        doc.metadata.set("title", "New".to_string());
        let written = String::from_utf8(super::super::emit(&doc).unwrap().value).unwrap();
        assert_eq!(written, "#+TITLE: New\n\n# c\n");
    }

    #[test]
    fn layout_is_kept() {
        for input in [
            "#+TITLE: t\n#+date: d\n#+AUTHOR: a\n#+date: e\n\nx\n",
            "+ a :: b\n* no\n",
            "+ a :: b\n- c :: d\n",
            "- a\n    - b\n  - c\n",
            "1. a\n5. b\n",
        ] {
            let before = crate::parse_str(input).0.strip_spans();
            let written = round_trip(input);
            assert_eq!(
                crate::parse_str(&written).0.strip_spans(),
                before,
                "{written}"
            );
        }
    }
}
