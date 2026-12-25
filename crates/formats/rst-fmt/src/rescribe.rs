//! AST↔`rescribe::Document` translation, gated behind the `rescribe` feature.
//!
//! What has no cross-format meaning is kept in `rst:*` properties, which
//! [`write`] turns back into the original construct.

use crate::ast::{Block, EnumFormat, EnumStyle, ListMarker};
use crate::block::enumerator_text;

/// The first marker of a list, as written in the `rst:list-marker` property.
fn marker_text(marker: ListMarker) -> String {
    match marker {
        ListMarker::Bullet(c) => c.to_string(),
        ListMarker::Enumerated { style, format, .. } => {
            let text = enumerator_text(style, 1).unwrap_or_default();
            match format {
                EnumFormat::Period => format!("{text}."),
                EnumFormat::Parens => format!("({text})"),
                EnumFormat::RightParen => format!("{text})"),
            }
        }
    }
}

const STYLES: [(EnumStyle, &str); 6] = [
    (EnumStyle::Auto, "decimal"),
    (EnumStyle::Arabic, "decimal"),
    (EnumStyle::LowerAlpha, "lower-alpha"),
    (EnumStyle::UpperAlpha, "upper-alpha"),
    (EnumStyle::LowerRoman, "lower-roman"),
    (EnumStyle::UpperRoman, "upper-roman"),
];

/// Where a document has its bibliographic fields, or would have them, and
/// whether it does: after the title and subtitle, which are the only sections of
/// their level, and anything that is not displayed.
fn docinfo_place(blocks: &[Block<'_>]) -> (usize, bool) {
    let is_only = |wanted: i64| {
        let mut levels = blocks
            .iter()
            .filter(|b| matches!(b, Block::Heading { level, .. } if *level == wanted));
        levels.next().is_some() && levels.next().is_none()
    };
    let mut titles = 0;
    for (i, b) in blocks.iter().enumerate() {
        match b {
            Block::FieldList { .. } => return (i, true),
            Block::Heading { level, .. }
                if titles < 2 && *level == titles + 1 && is_only(*level) =>
            {
                titles += 1;
            }
            Block::Comment { .. } | Block::SubstitutionDef { .. } | Block::Target(_) => {}
            Block::Directive { head, .. }
                if matches!(
                    head.name.to_ascii_lowercase().as_str(),
                    "role" | "default-role" | "meta"
                ) => {}
            _ => return (i, false),
        }
    }
    (blocks.len(), false)
}

const ADMONITIONS: [&str; 10] = [
    "attention",
    "caution",
    "danger",
    "error",
    "hint",
    "important",
    "note",
    "seealso",
    "tip",
    "warning",
];

#[cfg(feature = "reader-ast")]
pub mod read {
    use super::{ADMONITIONS, STYLES, docinfo_place, marker_text};
    use crate::ast::*;
    use crate::directives::{CsvDialect, unicode_text};
    use crate::inline::{RoleBase, Roles, reference_name, unescape_url};
    use crate::parse::{parse_inlines, parse_with_roles};
    use crate::targets::{Targets, identifier, plain_text};
    use crate::writer::emit_blocks;
    use rescribe_core::{
        ConversionResult, Document, FidelityWarning, ParseError, ParseOptions, PropValue,
        Properties, Severity, Span, WarningKind,
    };
    use rescribe_std::{Node, node, prop};
    use std::collections::HashMap;

    /// Parse RST text into a rescribe Document.
    pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
        parse_with_options(input, &ParseOptions::default())
    }

    /// Parse RST with custom options.
    pub fn parse_with_options(
        input: &str,
        _options: &ParseOptions,
    ) -> Result<ConversionResult<Document>, ParseError> {
        let (rst, diagnostics) = crate::parse_with_diagnostics(input);
        let mut reader = Reader {
            targets: Targets::new(&rst),
            roles: Roles::default(),
            anonymous: 0,
            depth: 0,
            expansions: 0,
            nesting: 0,
            keeps_lines: false,
            definitions: Vec::new(),
            warnings: diagnostics.into_iter().map(warning).collect(),
        };
        let mut blocks = reader.blocks(&rst.blocks);
        let metadata = reader.docinfo(&rst.blocks);
        blocks.append(&mut reader.definitions);
        let root = Node::new(node::DOCUMENT).children(blocks);
        let doc = Document::new().with_content(root).with_metadata(metadata);
        Ok(ConversionResult::with_warnings(doc, reader.warnings))
    }

    fn warning(d: crate::Diagnostic) -> FidelityWarning {
        let severity = match d.severity {
            crate::Severity::Info => Severity::Info,
            crate::Severity::Warning => Severity::Minor,
            crate::Severity::Error => Severity::Major,
        };
        FidelityWarning::new(severity, WarningKind::FeatureLost(d.code.into()), d.message).at(
            Span {
                start: d.span.start,
                end: d.span.end,
            },
        )
    }

    /// Limits on substitutions that contain substitutions.
    const MAX_DEPTH: usize = 8;
    const MAX_EXPANSIONS: usize = 100_000;
    /// Blocks nested deeper than this are kept as source text, because `Node`
    /// is dropped, cloned and compared recursively.
    const MAX_NESTING: usize = 64;

    struct Reader<'d> {
        targets: Targets<'d>,
        roles: Roles,
        /// Number of anonymous references seen so far.
        anonymous: usize,
        depth: usize,
        expansions: usize,
        nesting: usize,
        /// Whether line endings count, as in a parsed literal.
        keeps_lines: bool,
        /// Substitution definitions, which follow the content of the document.
        definitions: Vec<Node>,
        warnings: Vec<FidelityWarning>,
    }

    fn text(s: &str) -> Node {
        Node::new(node::TEXT).prop(prop::CONTENT, s.to_string())
    }

    /// Keep the options that `modeled` does not name, as a map of strings.
    fn with_options(node: Node, head: &DirectiveHead<'_>, modeled: &[&str]) -> Node {
        let mut rest = HashMap::new();
        for o in &head.options {
            if !modeled.contains(&o.name.as_ref()) {
                rest.entry(o.name.to_string())
                    .or_insert_with(|| PropValue::String(o.value.to_string()));
            }
        }
        if rest.is_empty() {
            node
        } else {
            node.prop("rst:options", PropValue::Map(rest))
        }
    }

    fn source(blocks: &[Block<'_>]) -> String {
        String::from_utf8_lossy(&emit_blocks(blocks))
            .trim_end()
            .to_string()
    }

    /// The text of nodes, one line per block.
    fn node_text(nodes: &[Node], out: &mut String) {
        for n in nodes {
            match n.kind.as_str() {
                node::SOFT_BREAK => out.push(' '),
                node::PARAGRAPH if !out.is_empty() => out.push('\n'),
                _ => {}
            }
            out.push_str(n.props.get_str(prop::CONTENT).unwrap_or(""));
            node_text(&n.children, out);
        }
    }

    fn table_row(cells: Vec<Node>, is_header: bool) -> Node {
        Node::new(if is_header {
            node::TABLE_HEADER
        } else {
            node::TABLE_ROW
        })
        .children(cells)
    }

    impl Reader<'_> {
        fn warn(&mut self, kind: WarningKind, message: String) {
            self.warnings
                .push(FidelityWarning::new(Severity::Minor, kind, message));
        }

        fn blocks(&mut self, blocks: &[Block<'_>]) -> Vec<Node> {
            if self.nesting == MAX_NESTING && !blocks.is_empty() {
                self.warn(
                    WarningKind::Simplified("nesting".into()),
                    format!("blocks nested deeper than {MAX_NESTING} levels are kept as source"),
                );
                let n = Node::new(node::RAW_BLOCK)
                    .prop(prop::FORMAT, "rst".to_string())
                    .prop("rst:source", true)
                    .prop(prop::CONTENT, source(blocks));
                return vec![n];
            }
            self.nesting += 1;
            let nodes = blocks.iter().filter_map(|b| self.block(b)).collect();
            self.nesting -= 1;
            nodes
        }

        /// The bibliographic fields, by lower-case name. They also stay in the
        /// content, as a field list.
        fn docinfo(&mut self, blocks: &[Block<'_>]) -> Properties {
            let mut metadata = Properties::new();
            let (at, true) = docinfo_place(blocks) else {
                return metadata;
            };
            let Some(Block::FieldList { fields, .. }) = blocks.get(at) else {
                return metadata;
            };
            // Translating the fields again must not repeat its side effects.
            let known = (self.warnings.len(), self.definitions.len());
            for f in fields {
                let text = |nodes: &[Node]| {
                    let mut out = String::new();
                    node_text(nodes, &mut out);
                    PropValue::String(out)
                };
                let value = match f.children.as_slice() {
                    [Block::List { items, .. }] => PropValue::List(
                        items
                            .iter()
                            .map(|i| text(&self.blocks(&i.children)))
                            .collect(),
                    ),
                    children => text(&self.blocks(children)),
                };
                metadata.set(plain_text(&f.name).to_lowercase(), value);
            }
            self.warnings.truncate(known.0);
            self.definitions.truncate(known.1);
            metadata
        }

        /// An image, in a link if it has a target.
        fn image(&mut self, head: &DirectiveHead<'_>, options: &[&str]) -> Node {
            let mut n = Node::new(node::IMAGE).prop(prop::URL, head.argument.to_string());
            if let Some(alt) = head.option("alt") {
                n = n.prop(prop::ALT, alt.to_string());
            }
            let n = with_options(n, head, options);
            let Some(target) = head.option("target") else {
                return n;
            };
            let target: String = target.split('\n').map(str::trim).collect();
            let url = match reference_name(&target) {
                Some(name) => self.targets.resolve(name).unwrap_or_else(|| {
                    self.warn(
                        WarningKind::FeatureLost("reference".into()),
                        format!("reference to undefined target `{name}`"),
                    );
                    target.clone()
                }),
                None => unescape_url(target.as_str().into()).into_owned(),
            };
            Node::new(node::LINK).prop(prop::URL, url).child(n)
        }

        /// A body that is a single paragraph becomes its inline content.
        fn body(&mut self, blocks: &[Block<'_>]) -> Vec<Node> {
            match blocks {
                [Block::Paragraph { inlines, .. }] => self.inlines(inlines),
                _ => self.blocks(blocks),
            }
        }

        fn definitions(&mut self, items: Vec<(Vec<Node>, &[Block<'_>])>) -> Node {
            let mut children = Vec::new();
            for (term, body) in items {
                children.push(Node::new(node::DEFINITION_TERM).children(term));
                children.push(Node::new(node::DEFINITION_DESC).children(self.body(body)));
            }
            Node::new(node::DEFINITION_LIST).children(children)
        }

        fn block(&mut self, block: &Block<'_>) -> Option<Node> {
            Some(match block {
                Block::Paragraph { inlines, .. } => {
                    Node::new(node::PARAGRAPH).children(self.inlines(inlines))
                }
                Block::Heading {
                    level,
                    adornment,
                    inlines,
                    ..
                } => {
                    let mut n = Node::new(node::HEADING).prop(prop::LEVEL, *level);
                    if let Some(a) = adornment {
                        let both = if a.overline { 2 } else { 1 };
                        n = n.prop("rst:adornment", a.marker.to_string().repeat(both));
                    }
                    n.children(self.inlines(inlines))
                }
                Block::HorizontalRule { marker, .. } => {
                    Node::new(node::HORIZONTAL_RULE).prop("rst:marker", marker.to_string())
                }
                Block::LiteralBlock { kind, content, .. } => {
                    let n = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content.to_string());
                    match kind {
                        LiteralKind::Indented => n,
                        LiteralKind::Quoted => n.prop("rst:literal", "quoted".to_string()),
                        LiteralKind::Doctest => n
                            .prop(prop::LANGUAGE, "python".to_string())
                            .prop("rst:literal", "doctest".to_string()),
                    }
                }
                Block::Blockquote { children, .. } => {
                    Node::new(node::BLOCKQUOTE).children(self.blocks(children))
                }
                Block::Attribution { inlines, .. } => Node::new(node::PARAGRAPH)
                    .prop("rst:attribution", true)
                    .children(self.inlines(inlines)),
                Block::List { marker, items, .. } => {
                    let mut n = Node::new(node::LIST)
                        .prop(prop::ORDERED, marker.is_ordered())
                        .prop("rst:list-marker", marker_text(*marker));
                    if let ListMarker::Enumerated { style, start, .. } = marker {
                        if *start != 1 {
                            n = n.prop(prop::START, *start);
                        }
                        if let Some((_, name)) = STYLES.iter().find(|(s, _)| s == style) {
                            n = n.prop(prop::LIST_STYLE, name.to_string());
                        }
                    }
                    let items = items
                        .iter()
                        .map(|i| Node::new(node::LIST_ITEM).children(self.blocks(&i.children)));
                    n.children(items.collect::<Vec<_>>())
                }
                Block::DefinitionList { items, .. } => {
                    let items = items
                        .iter()
                        .map(|i| {
                            let mut term = self.inlines(&i.term);
                            for c in &i.classifiers {
                                term.push(text(" : "));
                                let classifier = Node::new(node::SPAN)
                                    .prop("rst:classifier", true)
                                    .children(self.inlines(c));
                                term.push(classifier);
                            }
                            (term, i.children.as_slice())
                        })
                        .collect();
                    self.definitions(items)
                }
                Block::FieldList { fields, .. } => {
                    let items = fields
                        .iter()
                        .map(|f| (self.inlines(&f.name), f.children.as_slice()))
                        .collect();
                    self.definitions(items).prop("rst:field-list", true)
                }
                Block::OptionList { items, .. } => {
                    let items = items
                        .iter()
                        .map(|i| {
                            let mut term = Vec::new();
                            for o in &i.options {
                                if !term.is_empty() {
                                    term.push(text(", "));
                                }
                                term.push(Node::new(node::CODE).prop(prop::CONTENT, o.to_string()));
                            }
                            (term, i.children.as_slice())
                        })
                        .collect();
                    self.definitions(items).prop("rst:option-list", true)
                }
                Block::LineBlock { lines, .. } => {
                    let mut children = Vec::new();
                    for (i, l) in lines.iter().enumerate() {
                        if i > 0 {
                            children.push(Node::new(node::LINE_BREAK));
                        }
                        if l.indent > 0 {
                            children.push(text(&"\u{a0}".repeat(l.indent)));
                        }
                        children.extend(self.inlines(&l.inlines));
                    }
                    Node::new(node::DIV)
                        .prop("class", "line-block".to_string())
                        .child(Node::new(node::PARAGRAPH).children(merge_text(children)))
                }
                Block::Table { rows, .. } => {
                    let rows = rows
                        .iter()
                        .map(|r| {
                            let cells = r.cells.iter().map(|c| {
                                let mut n =
                                    Node::new(node::TABLE_CELL).children(self.body(&c.children));
                                if c.colspan > 1 {
                                    n = n.prop(prop::COLSPAN, c.colspan as i64);
                                }
                                if c.rowspan > 1 {
                                    n = n.prop(prop::ROWSPAN, c.rowspan as i64);
                                }
                                n
                            });
                            table_row(cells.collect(), r.is_header)
                        })
                        .collect::<Vec<_>>();
                    Node::new(node::TABLE).children(rows)
                }
                Block::FootnoteDef {
                    label, children, ..
                } => Node::new(node::FOOTNOTE_DEF)
                    .prop(prop::LABEL, label.to_string())
                    .children(self.body(children)),
                Block::CitationDef {
                    label, children, ..
                } => Node::new(node::FOOTNOTE_DEF)
                    .prop(prop::LABEL, label.to_string())
                    .prop("rst:citation", true)
                    .children(self.body(children)),
                Block::Target(t) => {
                    let mut n = Node::new("rst:target").prop("name", t.name.to_string());
                    if t.url.is_empty() {
                        n = n.prop(prop::ID, identifier(&t.name));
                    } else {
                        n = n.prop(prop::URL, t.url.to_string());
                    }
                    if t.indirect {
                        n = n.prop("indirect", true);
                    }
                    n
                }
                // Expanded where it is used.
                Block::SubstitutionDef { name, .. } => {
                    let n = Node::new("rst:substitution_def")
                        .prop("name", name.to_string())
                        .prop("rst:source", source(std::slice::from_ref(block)));
                    self.definitions.push(n);
                    return None;
                }
                Block::Directive {
                    head,
                    title,
                    children,
                    ..
                } => self.directive(head, title, children),
                Block::LiteralDirective { head, content, .. } => {
                    self.literal_directive(head, content)
                }
                Block::ParsedLiteral { head, inlines, .. } => {
                    self.keeps_lines = true;
                    let text = Node::new(node::PARAGRAPH).children(self.inlines(inlines));
                    self.keeps_lines = false;
                    let n = Node::new(node::DIV)
                        .prop("rst:directive", head.name.to_string())
                        .child(text);
                    with_options(n, head, &[])
                }
                Block::Comment { content, .. } => {
                    Node::new("rst:comment").prop(prop::CONTENT, content.to_string())
                }
            })
        }

        fn directive(
            &mut self,
            head: &DirectiveHead<'_>,
            title: &[Inline<'_>],
            children: &[Block<'_>],
        ) -> Node {
            self.roles.declare(head);
            let name = head.name.to_ascii_lowercase();
            match name.as_str() {
                "image" if children.is_empty() => {
                    let n = self.image(head, &["alt", "target"]);
                    return if n.kind.as_str() == node::LINK {
                        Node::new(node::PARAGRAPH).child(n)
                    } else {
                        n
                    };
                }
                "figure" => {
                    let all: Vec<&str> = head.options.iter().map(|o| o.name.as_ref()).collect();
                    let mut parts = vec![self.image(head, &all)];
                    let legend = match children.split_first() {
                        Some((Block::Paragraph { inlines, .. }, rest)) => {
                            let caption = Node::new(node::CAPTION).children(self.inlines(inlines));
                            parts.push(caption);
                            rest
                        }
                        _ => children,
                    };
                    parts.extend(self.blocks(legend));
                    let figure = Node::new(node::FIGURE).children(parts);
                    return with_options(figure, head, &["alt", "target"]);
                }
                "table" => {
                    if let [Block::Table { .. }] = children {
                        let table = self.blocks(children).pop();
                        let rows = table.map(|t| t.children).unwrap_or_default();
                        return self.captioned_table(head, title, rows);
                    }
                }
                "list-table" => {
                    if let Some(rows) = self.list_table_rows(head, children) {
                        return self
                            .captioned_table(head, title, rows)
                            .prop("rst:directive", name);
                    }
                }
                _ => {}
            }
            let name = name.as_str();
            let mut parts = Vec::new();
            if !title.is_empty() {
                parts.push(
                    Node::new(node::PARAGRAPH)
                        .prop("rst:title", true)
                        .children(self.inlines(title)),
                );
            }
            parts.extend(self.blocks(children));
            let n = if name == "admonition" {
                Node::new("admonition").prop("admonition_type", name.to_string())
            } else {
                let class = match name {
                    "container" => head.argument.to_string(),
                    _ if ADMONITIONS.contains(&name) => name.to_string(),
                    _ => String::new(),
                };
                let mut n = Node::new(node::DIV).prop("rst:directive", head.name.to_string());
                if !class.is_empty() {
                    n = n.prop("class", class);
                }
                if !head.argument.is_empty() {
                    n = n.prop("rst:argument", head.argument.to_string());
                }
                n
            };
            with_options(n.children(parts), head, &[])
        }

        fn captioned_table(
            &mut self,
            head: &DirectiveHead<'_>,
            title: &[Inline<'_>],
            rows: Vec<Node>,
        ) -> Node {
            let mut n = Node::new(node::TABLE);
            if !title.is_empty() {
                n = n.child(Node::new(node::CAPTION).children(self.inlines(title)));
            }
            with_options(n.children(rows), head, &["header-rows", "header"])
        }

        fn list_table_rows(
            &mut self,
            head: &DirectiveHead<'_>,
            children: &[Block<'_>],
        ) -> Option<Vec<Node>> {
            let [Block::List { items, .. }] = children else {
                return None;
            };
            let headers = header_rows(head);
            let mut rows = Vec::new();
            for (i, row) in items.iter().enumerate() {
                let [Block::List { items: cells, .. }] = row.children.as_slice() else {
                    return None;
                };
                let cells = cells
                    .iter()
                    .map(|c| Node::new(node::TABLE_CELL).children(self.body(&c.children)));
                rows.push(table_row(cells.collect(), i < headers));
            }
            Some(rows)
        }

        fn literal_directive(&mut self, head: &DirectiveHead<'_>, content: &str) -> Node {
            let content_prop = |n: Node| n.prop(prop::CONTENT, content.to_string());
            match head.name.to_ascii_lowercase().as_str() {
                "raw" => {
                    let n = content_prop(Node::new(node::RAW_BLOCK))
                        .prop(prop::FORMAT, head.argument.to_string());
                    with_options(n, head, &[])
                }
                "math" => {
                    let n = Node::new("math_display").prop("math:source", content.to_string());
                    with_options(n, head, &[])
                }
                "csv-table" if head.option("file").or(head.option("url")).is_none() => {
                    let dialect = CsvDialect::from_options(head);
                    let mut rows = dialect.read(head.option("header").unwrap_or_default());
                    let headers = rows.len() + header_rows(head);
                    rows.extend(dialect.read(content));
                    let rows = rows
                        .iter()
                        .enumerate()
                        .map(|(i, row)| {
                            let cells = row.iter().map(|cell| {
                                let (doc, _) = parse_with_roles(cell, &self.roles);
                                Node::new(node::TABLE_CELL).children(self.body(&doc.blocks))
                            });
                            table_row(cells.collect(), i < headers)
                        })
                        .collect();
                    let title = parse_inlines(&head.argument, &self.roles);
                    self.captioned_table(head, &title, rows)
                        .prop("rst:directive", "csv-table".to_string())
                }
                name => {
                    if name == "csv-table" {
                        self.warn(
                            WarningKind::FeatureLost(name.into()),
                            "the rows of a table in another file are not read".into(),
                        );
                    }
                    let mut n = content_prop(Node::new(node::CODE_BLOCK));
                    let is_code = matches!(name, "code" | "code-block" | "sourcecode");
                    if !is_code {
                        n = n.prop("rst:directive", head.name.to_string());
                    }
                    if !head.argument.is_empty() {
                        let key = if is_code {
                            prop::LANGUAGE
                        } else {
                            "rst:argument"
                        };
                        n = n.prop(key, head.argument.to_string());
                    }
                    with_options(n, head, &[])
                }
            }
        }

        fn inlines(&mut self, inlines: &[Inline<'_>]) -> Vec<Node> {
            let mut out = Vec::with_capacity(inlines.len());
            for i in inlines {
                self.inline(i, &mut out);
            }
            merge_text(out)
        }

        fn inline(&mut self, inline: &Inline<'_>, out: &mut Vec<Node>) {
            let n = match inline {
                Inline::Text(s, _) => text(s),
                Inline::SoftBreak(_) if self.keeps_lines => Node::new(node::LINE_BREAK),
                Inline::SoftBreak(_) => Node::new(node::SOFT_BREAK),
                Inline::Emphasis(c, _) => Node::new(node::EMPHASIS).children(self.inlines(c)),
                Inline::Strong(c, _) => Node::new(node::STRONG).children(self.inlines(c)),
                Inline::Code(s, _) => Node::new(node::CODE).prop(prop::CONTENT, s.to_string()),
                Inline::Role { role, children, .. } => {
                    let (kind, usual) = match role.as_ref() {
                        "emphasis" => (node::EMPHASIS, false),
                        "strong" => (node::STRONG, false),
                        "sub" => (node::SUBSCRIPT, true),
                        "subscript" => (node::SUBSCRIPT, false),
                        "sup" => (node::SUPERSCRIPT, true),
                        "superscript" => (node::SUPERSCRIPT, false),
                        "small-caps" => (node::SMALL_CAPS, true),
                        "sc" => (node::SMALL_CAPS, false),
                        "strike" => (node::STRIKEOUT, true),
                        "del" | "s" => (node::STRIKEOUT, false),
                        "underline" => (node::UNDERLINE, true),
                        "u" => (node::UNDERLINE, false),
                        "literal" => (node::CODE, false),
                        _ => (node::SPAN, false),
                    };
                    let mut n = Node::new(kind);
                    if !usual {
                        n = n.prop("rst:role", role.to_string());
                    }
                    if kind == node::CODE {
                        n.prop(prop::CONTENT, plain_text(children))
                    } else {
                        n.children(self.inlines(children))
                    }
                }
                Inline::RawRole { role, content, .. } => {
                    let content = content.to_string();
                    let def = self.roles.get(role);
                    let (base, detail) =
                        def.map_or((RoleBase::Other, String::new()), |d| (d.base, d.detail));
                    let n = match base {
                        RoleBase::Math => Node::new("math_inline").prop("math:source", content),
                        RoleBase::Raw => Node::new(node::RAW_INLINE)
                            .prop(prop::CONTENT, content)
                            .prop(prop::FORMAT, detail),
                        RoleBase::Code | RoleBase::Other => {
                            let n = Node::new(node::CODE).prop(prop::CONTENT, content);
                            if detail.is_empty() {
                                n
                            } else {
                                n.prop(prop::LANGUAGE, detail)
                            }
                        }
                    };
                    if role == "math" {
                        n
                    } else {
                        n.prop("rst:role", role.to_string())
                    }
                }
                Inline::Link { url, children, .. } => Node::new(node::LINK)
                    .prop(prop::URL, url.to_string())
                    .children(self.inlines(children)),
                Inline::Reference {
                    name,
                    kind,
                    children,
                    ..
                } => {
                    let children = self.inlines(children);
                    self.reference(name, *kind, children)
                }
                Inline::FootnoteRef { label, .. } => {
                    Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, label.to_string())
                }
                Inline::CitationRef { label, .. } => Node::new(node::FOOTNOTE_REF)
                    .prop(prop::LABEL, label.to_string())
                    .prop("rst:citation", true),
                Inline::SubstitutionRef {
                    name, reference, ..
                } => {
                    let expansion = self.substitution(name);
                    match reference {
                        Some(kind) => self.reference(name, *kind, expansion),
                        None => return out.extend(expansion),
                    }
                }
                Inline::InlineTarget(name, _) => Node::new(node::SPAN)
                    .prop(prop::ID, identifier(name))
                    .prop("rst:target", true)
                    .child(text(name)),
            };
            out.push(n);
        }

        fn reference(&mut self, name: &str, kind: RefKind, children: Vec<Node>) -> Node {
            let url = if kind == RefKind::Anonymous {
                self.anonymous += 1;
                self.targets.resolve_anonymous(self.anonymous - 1)
            } else {
                self.targets.resolve(name)
            };
            match url {
                Some(url) => Node::new(node::LINK)
                    .prop(prop::URL, url)
                    .children(children),
                None => {
                    self.warn(
                        WarningKind::FeatureLost("reference".into()),
                        format!("reference to undefined target `{name}`"),
                    );
                    Node::new(node::SPAN)
                        .prop("rst:reference", name.to_string())
                        .children(children)
                }
            }
        }

        fn substitution(&mut self, name: &str) -> Vec<Node> {
            self.expansions += 1;
            let definition = self
                .targets
                .substitution(name)
                .filter(|_| self.depth < MAX_DEPTH && self.expansions < MAX_EXPANSIONS)
                .and_then(<[_]>::first);
            if let Some(Block::Directive { head, title, .. }) = definition {
                match head.name.to_ascii_lowercase().as_str() {
                    "replace" => {
                        self.depth += 1;
                        let nodes = self.inlines(title);
                        self.depth -= 1;
                        return nodes;
                    }
                    "image" => {
                        let mut n = self.image(head, &["alt", "target"]);
                        let image = match n.children.first_mut() {
                            Some(image) => image,
                            None => &mut n,
                        };
                        if !image.props.contains(prop::ALT) {
                            image.props.set(prop::ALT, name.to_string());
                        }
                        image.props.set("rst:substitution", name.to_string());
                        return vec![n];
                    }
                    "unicode" => return vec![text(&unicode_text(&head.argument))],
                    _ => {}
                }
            }
            self.warn(
                WarningKind::FeatureLost("substitution".into()),
                format!("substitution `{name}` cannot be expanded"),
            );
            vec![
                Node::new(node::SPAN)
                    .prop("rst:substitution", name.to_string())
                    .child(text(name)),
            ]
        }
    }

    fn header_rows(head: &DirectiveHead<'_>) -> usize {
        head.option("header-rows")
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0)
    }

    /// Join adjacent text nodes, which substitutions leave behind.
    fn merge_text(nodes: Vec<Node>) -> Vec<Node> {
        let mut out: Vec<Node> = Vec::with_capacity(nodes.len());
        for n in nodes {
            if n.kind.as_str() == node::TEXT
                && let Some(last) = out.last_mut()
                && last.kind.as_str() == node::TEXT
            {
                let joined = [&*last, &n].map(|n| n.props.get_str(prop::CONTENT).unwrap_or(""));
                let joined = joined.concat();
                last.props.set(prop::CONTENT, joined);
            } else {
                out.push(n);
            }
        }
        out
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn children(input: &str) -> Vec<Node> {
            parse(input).unwrap().value.content.children
        }

        #[test]
        fn heading_and_paragraph() {
            let c = children("Hello World\n===========\n\nSome text.");
            assert_eq!(c.len(), 2);
            assert_eq!(c[0].kind.as_str(), node::HEADING);
            assert_eq!(c[0].props.get_int(prop::LEVEL), Some(1));
            assert_eq!(c[1].kind.as_str(), node::PARAGRAPH);
        }

        #[test]
        fn references_resolve_to_later_targets() {
            let c = children("See `here`_ and there__.\n\n.. _here: http://a\n__ http://b\n");
            let urls: Vec<_> = c[0]
                .children
                .iter()
                .filter_map(|n| n.props.get_str(prop::URL))
                .collect();
            assert_eq!(urls, ["http://a", "http://b"]);
        }

        #[test]
        fn parse_problems_become_warnings() {
            let r = parse("a\n\n.. plantuml::\n\n   x\n").unwrap();
            let at = r.warnings.iter().filter_map(|w| w.span.as_ref());
            assert_eq!(at.map(|s| s.start).collect::<Vec<_>>(), [3]);
        }

        #[test]
        fn substitution_merges_into_text() {
            let c = children(".. |x| replace:: Acme\n\nHello |x| world.\n");
            assert_eq!(
                c[0].children[0].props.get_str(prop::CONTENT),
                Some("Hello Acme world.")
            );
        }
    }
}

#[cfg(feature = "writer-builder")]
pub mod write {
    use super::{ADMONITIONS, STYLES, docinfo_place, marker_text};
    use crate::ast::*;
    use crate::directives::CsvDialect;
    use crate::inline::{RoleBase, Roles, fits_raw_role, reference_name, unescape_url};
    use crate::parse::parse_bytes;
    use crate::targets::{identifier, normalize_name, plain_text};
    use crate::writer::{emit_blocks, escape_url};
    use rescribe_core::{
        ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue,
        ResourceId, ResourceMap, Severity, WarningKind,
    };
    use rescribe_format_api::Span;
    use rescribe_std::{node, prop};
    use std::borrow::Cow;
    use std::collections::{HashMap, HashSet};

    const NONE: Span = Span::NONE;
    /// Blocks and inline content nested deeper than this are reduced to text.
    const MAX_NESTING: usize = 128;

    /// Emit a document as RST.
    pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        emit_with_options(doc, &EmitOptions::default())
    }

    /// Emit a document as RST with custom options.
    pub fn emit_with_options(
        doc: &Document,
        _options: &EmitOptions,
    ) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        let mut w = Translator {
            warnings: Vec::new(),
            definitions: Vec::new(),
            resources: &doc.resources,
            taken: HashSet::new(),
            images: HashMap::new(),
            new_images: HashMap::new(),
            roles: Roles::default(),
            new_roles: Vec::new(),
            labels: HashMap::new(),
            nesting: 0,
            keeps_lines: false,
        };
        w.find_definitions(&doc.content);
        let mut blocks = w.blocks(&doc.content.children);
        w.metadata(doc, &mut blocks);
        for id in doc.resources.keys() {
            w.warn(
                WarningKind::ResourceFailed(id.clone()),
                "RST cannot embed resources",
            );
        }
        let roles = std::mem::take(&mut w.new_roles).into_iter();
        let mut all: Vec<Block<'_>> = roles
            .map(|head| directive(head, Vec::new(), Vec::new()))
            .collect();
        all.append(&mut blocks);
        all.append(&mut w.definitions);
        let output = crate::emit(&RstDoc { blocks: all });
        Ok(ConversionResult::with_warnings(output, w.warnings))
    }

    struct Translator<'d> {
        warnings: Vec<FidelityWarning>,
        /// Footnotes and substitutions defined for inline nodes.
        definitions: Vec<Block<'d>>,
        resources: &'d ResourceMap,
        /// Normalized names of all substitutions.
        taken: HashSet<String>,
        /// The image substitutions of the document, by normalized name.
        images: HashMap<String, DirectiveHead<'static>>,
        /// Names of the substitutions defined for images without one, by a
        /// representation of the directive.
        new_images: HashMap<String, String>,
        roles: Roles,
        /// `role` directives to add.
        new_roles: Vec<DirectiveHead<'static>>,
        /// The URL that each link label is defined as; empty for a place in the
        /// document.
        labels: HashMap<String, Cow<'d, str>>,
        nesting: usize,
        /// Whether line endings count, as in a parsed literal.
        keeps_lines: bool,
    }

    /// The blocks of RST source that the reader has kept in a property.
    fn kept_source(source: &str) -> Vec<Block<'static>> {
        std::mem::take(&mut parse_bytes(source.as_bytes()).0.blocks)
    }

    /// All text below `nodes`, without recursion.
    fn all_text(nodes: &[Node]) -> String {
        let mut out = String::new();
        let mut stack = vec![nodes.iter()];
        while let Some(it) = stack.last_mut() {
            let Some(n) = it.next() else {
                stack.pop();
                continue;
            };
            if !is_inline(n) && !out.is_empty() {
                out.push(' ');
            }
            out.push_str(get(n, prop::CONTENT));
            stack.push(n.children.iter());
        }
        out
    }

    fn scalar(value: &PropValue) -> Option<String> {
        Some(match value {
            PropValue::String(s) => s.clone(),
            PropValue::Int(i) => i.to_string(),
            PropValue::Float(f) => f.to_string(),
            PropValue::Bool(b) => b.to_string(),
            PropValue::List(_) | PropValue::Map(_) => return None,
        })
    }

    /// Paragraphs for the lines of a metadata value.
    fn value_blocks(value: String) -> Vec<Block<'static>> {
        let lines = value.lines().filter(|l| !l.trim().is_empty());
        lines
            .map(|l| paragraph(vec![text(l.trim().to_string())]))
            .collect()
    }

    fn is_image(n: &Node) -> bool {
        n.kind.as_str() == node::IMAGE
    }

    /// The image, with the URL it links to, if that is all there is and it was
    /// not a substitution.
    fn lone_image(nodes: &[Node]) -> Option<(&Node, Option<&str>)> {
        let (img, target) = match nodes {
            [n] if is_image(n) => (n, None),
            [n] if n.kind.as_str() == node::LINK => match n.children.as_slice() {
                [i] if is_image(i) => (i, Some(get(n, prop::URL))),
                _ => return None,
            },
            _ => return None,
        };
        (!img.props.contains("rst:substitution")).then_some((img, target))
    }

    fn get<'d>(n: &'d Node, key: &str) -> &'d str {
        n.props.get_str(key).unwrap_or("")
    }

    fn flag(n: &Node, key: &str) -> bool {
        n.props.get_bool(key).unwrap_or(false)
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

    fn option<'d>(name: &'static str, value: impl Into<Cow<'d, str>>) -> DirectiveOption<'d> {
        DirectiveOption {
            name: name.into(),
            value: value.into(),
        }
    }

    /// The directive options kept in a node, in the order of their names.
    fn options(n: &Node) -> Vec<DirectiveOption<'_>> {
        let Some(PropValue::Map(map)) = n.props.get("rst:options") else {
            return Vec::new();
        };
        let mut out: Vec<DirectiveOption<'_>> = map
            .iter()
            .filter_map(|(name, value)| {
                Some(DirectiveOption {
                    name: name.into(),
                    value: match value {
                        PropValue::String(s) => s.into(),
                        other => scalar(other)?.into(),
                    },
                })
            })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    fn head<'d>(name: &'d str, argument: &'d str, n: &'d Node) -> DirectiveHead<'d> {
        DirectiveHead {
            name: name.into(),
            argument: argument.into(),
            options: options(n),
        }
    }

    fn directive<'d>(
        head: DirectiveHead<'d>,
        title: Vec<Inline<'d>>,
        children: Vec<Block<'d>>,
    ) -> Block<'d> {
        Block::Directive {
            head,
            title,
            children,
            span: NONE,
        }
    }

    fn paragraph(inlines: Vec<Inline<'_>>) -> Block<'_> {
        Block::Paragraph {
            inlines,
            span: NONE,
        }
    }

    fn text<'d>(s: impl Into<Cow<'d, str>>) -> Inline<'d> {
        Inline::Text(s.into(), NONE)
    }

    /// A label that RST accepts for a footnote: a number, or a named one.
    fn footnote_label(n: &Node) -> Cow<'_, str> {
        let label = get(n, prop::LABEL);
        let is_name = |s: &str| {
            !s.is_empty()
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.chars().all(|c| c.is_alphanumeric() || c == '-')
                && !s.contains("--")
        };
        let is_number = !label.is_empty() && label.bytes().all(|b| b.is_ascii_digit());
        let auto = label.strip_prefix('#');
        if flag(n, "rst:citation")
            || label == "*"
            || is_number
            || auto.is_some_and(|name| name.is_empty() || is_name(name))
        {
            return label.into();
        }
        if label.is_empty() {
            return "#".into();
        }
        format!("#{}", identifier(label)).into()
    }

    impl<'d> Translator<'d> {
        fn warn(&mut self, kind: WarningKind, message: impl Into<String>) {
            self.warnings
                .push(FidelityWarning::new(Severity::Minor, kind, message));
        }

        /// Take note of the names that the document defines.
        fn find_definitions(&mut self, root: &'d Node) {
            let mut stack = vec![root.children.iter()];
            while let Some(it) = stack.last_mut() {
                let Some(n) = it.next() else {
                    stack.pop();
                    continue;
                };
                stack.push(n.children.iter());
                match n.kind.as_str() {
                    "rst:target" if !flag(n, "indirect") => {
                        let name = normalize_name(get(n, "name"));
                        self.labels.insert(name, get(n, prop::URL).into());
                    }
                    "rst:substitution_def" => {
                        let name = normalize_name(get(n, "name"));
                        if let [Block::SubstitutionDef { children, .. }] =
                            kept_source(get(n, "rst:source")).as_slice()
                            && let [Block::Directive { head, .. }] = children.as_slice()
                            && head.name.eq_ignore_ascii_case("image")
                        {
                            self.images.insert(name.clone(), head.clone());
                        }
                        self.taken.insert(name);
                    }
                    _ => {}
                }
            }
        }

        /// Add the metadata that the content does not have already.
        fn metadata(&mut self, doc: &Document, blocks: &mut Vec<Block<'d>>) {
            let (at, exists) = docinfo_place(blocks);
            let mut present = HashSet::new();
            if exists && let Block::FieldList { fields, .. } = &blocks[at] {
                present.extend(fields.iter().map(|f| plain_text(&f.name).to_lowercase()));
            }
            let mut entries: Vec<_> = doc.metadata.iter().collect();
            entries.sort_by_key(|(name, _)| *name);
            let mut added = Vec::new();
            for (name, value) in entries {
                if present.contains(&name.to_lowercase()) {
                    continue;
                }
                let children = match value {
                    PropValue::List(items) => {
                        let items: Option<Vec<ListItem<'_>>> = items
                            .iter()
                            .map(|v| {
                                Some(ListItem {
                                    children: value_blocks(scalar(v)?),
                                    span: NONE,
                                })
                            })
                            .collect();
                        items.map(|items| {
                            vec![Block::List {
                                marker: ListMarker::Bullet('-'),
                                items,
                                span: NONE,
                            }]
                        })
                    }
                    value => scalar(value).map(value_blocks),
                };
                match children {
                    Some(children) if !name.trim().is_empty() => added.push(Field {
                        name: vec![text(name.clone())],
                        children,
                        span: NONE,
                    }),
                    _ => self.warn(
                        WarningKind::FeatureLost("metadata".into()),
                        format!("metadata `{name}` has no RST equivalent"),
                    ),
                }
            }
            if added.is_empty() {
                return;
            }
            if exists && let Block::FieldList { fields, .. } = &mut blocks[at] {
                fields.append(&mut added);
            } else {
                let list = Block::FieldList {
                    fields: added,
                    span: NONE,
                };
                blocks.insert(at, list);
            }
        }

        /// Whether to give up on nodes that are nested too deeply.
        fn is_too_deep(&mut self, nodes: &[Node]) -> bool {
            let too_deep = self.nesting >= MAX_NESTING && !nodes.is_empty();
            if too_deep {
                self.warn(
                    WarningKind::Simplified("nesting".into()),
                    format!("only the text is kept below {MAX_NESTING} levels of nesting"),
                );
            }
            too_deep
        }

        /// Translate children that may mix blocks and inline content; runs of
        /// the latter become paragraphs.
        fn blocks(&mut self, nodes: &'d [Node]) -> Vec<Block<'d>> {
            if self.is_too_deep(nodes) {
                return vec![paragraph(vec![text(all_text(nodes))])];
            }
            self.nesting += 1;
            let mut out = Vec::new();
            let in_run = |n: &Node| is_inline(n) || is_image(n);
            for group in nodes.chunk_by(|a, b| in_run(a) && in_run(b)) {
                let lone = |n| lone_image(std::slice::from_ref(n)).is_some();
                if in_run(&group[0]) && !group.iter().all(lone) {
                    self.paragraph(group, &mut out);
                } else {
                    for n in group {
                        self.block(n, &mut out);
                    }
                }
            }
            self.nesting -= 1;
            out
        }

        fn paragraph(&mut self, nodes: &'d [Node], out: &mut Vec<Block<'d>>) {
            if let Some((img, target)) = lone_image(nodes) {
                out.push(match self.image_head("image", img, img, target) {
                    Some(head) => directive(head, vec![], vec![]),
                    None => paragraph(vec![text(get(img, prop::ALT))]),
                });
            } else if nodes.iter().any(|n| n.kind.as_str() == node::LINE_BREAK) {
                let lines = self.lines(nodes);
                out.push(Block::LineBlock { lines, span: NONE });
            } else {
                out.push(paragraph(self.inlines(nodes)));
            }
        }

        /// A line block is the only place RST has line breaks.
        fn lines(&mut self, nodes: &'d [Node]) -> Vec<Line<'d>> {
            nodes
                .split(|n| n.kind.as_str() == node::LINE_BREAK)
                .map(|nodes| {
                    let mut inlines = self.inlines(nodes);
                    let mut indent = 0;
                    if let Some(Inline::Text(s, _)) = inlines.first_mut() {
                        let rest = s.trim_start_matches('\u{a0}');
                        indent = (s.len() - rest.len()) / '\u{a0}'.len_utf8();
                        *s = Cow::Owned(rest.to_string());
                    }
                    Line {
                        indent,
                        inlines,
                        span: NONE,
                    }
                })
                .collect()
        }

        fn block(&mut self, n: &'d Node, out: &mut Vec<Block<'d>>) {
            let span = NONE;
            let block = match n.kind.as_str() {
                node::PARAGRAPH if flag(n, "rst:attribution") => Block::Attribution {
                    inlines: self.inlines(&n.children),
                    span,
                },
                node::PARAGRAPH => return self.paragraph(&n.children, out),
                node::IMAGE | node::LINK => return self.paragraph(std::slice::from_ref(n), out),
                node::CAPTION => {
                    self.warn(
                        WarningKind::Simplified("caption".into()),
                        "a caption outside of a table or figure becomes a paragraph",
                    );
                    return self.paragraph(&n.children, out);
                }
                "rst:substitution_def" => {
                    return out.extend(kept_source(get(n, "rst:source")));
                }
                node::RAW_BLOCK if flag(n, "rst:source") => {
                    return out.extend(kept_source(get(n, prop::CONTENT)));
                }
                node::HEADING => {
                    let mut marks = get(n, "rst:adornment").chars();
                    Block::Heading {
                        level: n.props.get_int(prop::LEVEL).unwrap_or(1),
                        adornment: marks.next().map(|marker| Adornment {
                            marker,
                            overline: marks.next().is_some(),
                        }),
                        inlines: self.inlines(&n.children),
                        span,
                    }
                }
                node::HORIZONTAL_RULE => Block::HorizontalRule {
                    marker: get(n, "rst:marker").chars().next().unwrap_or('-'),
                    span,
                },
                node::CODE_BLOCK => self.code_block(n),
                node::BLOCKQUOTE => Block::Blockquote {
                    children: self.blocks(&n.children),
                    span,
                },
                node::LIST => self.list(n),
                node::DEFINITION_LIST => self.definition_list(n),
                node::FIGURE => return self.figure(n, out),
                node::TABLE => return self.table(n, out),
                node::DIV if get(n, "class") == "line-block" => {
                    let mut lines = Vec::new();
                    for child in &n.children {
                        lines.extend(self.lines(&child.children));
                    }
                    Block::LineBlock { lines, span }
                }
                node::DIV => match n.props.get_str("rst:directive") {
                    Some(name) if name.eq_ignore_ascii_case("parsed-literal") => {
                        self.keeps_lines = true;
                        let mut inlines = Vec::new();
                        for (i, child) in n.children.iter().enumerate() {
                            if i > 0 {
                                inlines.extend([Inline::SoftBreak(NONE), Inline::SoftBreak(NONE)]);
                            }
                            inlines.extend(self.inlines(&child.children));
                        }
                        self.keeps_lines = false;
                        Block::ParsedLiteral {
                            head: head(name, "", n),
                            inlines,
                            span,
                        }
                    }
                    Some(name) => {
                        let head = head(name, get(n, "rst:argument"), n);
                        self.roles.declare(&head);
                        self.titled_directive(head, &n.children)
                    }
                    None => match n.props.get_str("class") {
                        Some(class) => {
                            let children = self.blocks(&n.children);
                            directive(head("container", class, n), vec![], children)
                        }
                        None => return out.extend(self.blocks(&n.children)),
                    },
                },
                node::RAW_BLOCK => Block::LiteralDirective {
                    head: head("raw", get(n, prop::FORMAT), n),
                    content: get(n, prop::CONTENT).into(),
                    span,
                },
                "math_display" => Block::LiteralDirective {
                    head: head("math", "", n),
                    content: get(n, "math:source").into(),
                    span,
                },
                node::FOOTNOTE_DEF => self.footnote(n),
                "admonition" => {
                    let kind = get(n, "admonition_type");
                    let known = ADMONITIONS.iter().find(|a| a.eq_ignore_ascii_case(kind));
                    match known {
                        Some(name) => self.titled_directive(head(name, "", n), &n.children),
                        None => {
                            let mut block =
                                self.titled_directive(head("admonition", "", n), &n.children);
                            if let Block::Directive { title, .. } = &mut block
                                && title.is_empty()
                            {
                                title.push(text(if kind.is_empty() { "Note" } else { kind }));
                            }
                            block
                        }
                    }
                }
                "rst:comment" => Block::Comment {
                    content: get(n, prop::CONTENT).into(),
                    span,
                },
                "rst:target" => Block::Target(Target {
                    name: get(n, "name").into(),
                    url: get(n, prop::URL).into(),
                    indirect: flag(n, "indirect"),
                    span,
                }),
                node::DOCUMENT | node::LIST_ITEM => return out.extend(self.blocks(&n.children)),
                kind => {
                    self.warn(
                        WarningKind::UnsupportedNode(kind.to_string()),
                        format!("no RST equivalent for node: {kind}"),
                    );
                    if n.children.is_empty()
                        && let Some(content) = n.props.get_str(prop::CONTENT)
                    {
                        paragraph(vec![text(content)])
                    } else {
                        return out.extend(self.blocks(&n.children));
                    }
                }
            };
            out.push(block);
        }

        fn titled_directive(&mut self, head: DirectiveHead<'d>, nodes: &'d [Node]) -> Block<'d> {
            let (title, rest) = match nodes.split_first() {
                Some((first, rest)) if flag(first, "rst:title") => {
                    (self.inlines(&first.children), rest)
                }
                _ => (Vec::new(), nodes),
            };
            let children = self.blocks(rest);
            directive(head, title, children)
        }

        fn code_block(&mut self, n: &'d Node) -> Block<'d> {
            let content = get(n, prop::CONTENT);
            let content: Cow<'d, str> = content.strip_suffix('\n').unwrap_or(content).into();
            let literal = |kind, content| Block::LiteralBlock {
                kind,
                content,
                span: NONE,
            };
            match get(n, "rst:literal") {
                "quoted" => return literal(LiteralKind::Quoted, content),
                "doctest" => return literal(LiteralKind::Doctest, content),
                _ => {}
            }
            let head = match n.props.get_str("rst:directive") {
                Some(name) => head(name, get(n, "rst:argument"), n),
                None => head("code-block", get(n, prop::LANGUAGE), n),
            };
            if head.name == "code-block"
                && head.argument.is_empty()
                && head.options.is_empty()
                && !content.trim().is_empty()
            {
                return literal(LiteralKind::Indented, content);
            }
            Block::LiteralDirective {
                head,
                content,
                span: NONE,
            }
        }

        fn list(&mut self, n: &'d Node) -> Block<'d> {
            let marker = get(n, "rst:list-marker");
            let marker = if flag(n, prop::ORDERED) {
                let start = n.props.get_int(prop::START).unwrap_or(1);
                let named = get(n, prop::LIST_STYLE);
                let by_name = STYLES.iter().rev().find(|(_, name)| *name == named);
                let default = ListMarker::Enumerated {
                    style: by_name.map_or(EnumStyle::Arabic, |s| s.0),
                    format: EnumFormat::Period,
                    start,
                };
                let formats = [
                    EnumFormat::Period,
                    EnumFormat::Parens,
                    EnumFormat::RightParen,
                ];
                STYLES
                    .iter()
                    .flat_map(|&(style, _)| {
                        formats.map(|format| ListMarker::Enumerated {
                            style,
                            format,
                            start,
                        })
                    })
                    .find(|&m| marker_text(m) == marker)
                    .unwrap_or(default)
            } else {
                ListMarker::Bullet(marker.chars().next().unwrap_or('-'))
            };
            let items = n
                .children
                .iter()
                .map(|item| ListItem {
                    children: if item.kind.as_str() == node::LIST_ITEM {
                        self.blocks(&item.children)
                    } else {
                        self.blocks(std::slice::from_ref(item))
                    },
                    span: NONE,
                })
                .collect();
            Block::List {
                marker,
                items,
                span: NONE,
            }
        }

        fn definition_list(&mut self, n: &'d Node) -> Block<'d> {
            let span = NONE;
            let mut entries: Vec<(&'d [Node], Vec<Block<'d>>)> = Vec::new();
            for c in &n.children {
                if c.kind.as_str() == node::DEFINITION_TERM {
                    entries.push((&c.children, Vec::new()));
                } else {
                    if entries.is_empty() {
                        entries.push((&[], Vec::new()));
                    }
                    let body = self.blocks(&c.children);
                    if let Some(last) = entries.last_mut() {
                        last.1.extend(body);
                    }
                }
            }
            if flag(n, "rst:field-list") {
                let fields = entries.into_iter().map(|(name, children)| Field {
                    name: self.inlines(name),
                    children,
                    span,
                });
                return Block::FieldList {
                    fields: fields.collect(),
                    span,
                };
            }
            if flag(n, "rst:option-list") {
                let items = entries.into_iter().map(|(term, children)| OptionItem {
                    options: term
                        .iter()
                        .filter(|n| n.kind.as_str() == node::CODE)
                        .map(|n| get(n, prop::CONTENT).into())
                        .collect(),
                    children,
                    span,
                });
                return Block::OptionList {
                    items: items.collect(),
                    span,
                };
            }
            let items = entries.into_iter().map(|(nodes, children)| {
                let mut parts = nodes.split(|n| flag(n, "rst:classifier"));
                let mut term = self.inlines(parts.next().unwrap_or_default());
                let classifiers: Vec<_> = nodes
                    .iter()
                    .filter(|n| flag(n, "rst:classifier"))
                    .map(|n| self.inlines(&n.children))
                    .collect();
                if !classifiers.is_empty()
                    && let Some(Inline::Text(s, _)) = term.last_mut()
                    && let Some(rest) = s.strip_suffix(" : ")
                {
                    *s = Cow::Owned(rest.to_string());
                }
                DefinitionItem {
                    term,
                    classifiers,
                    children,
                    span,
                }
            });
            Block::DefinitionList {
                items: items.collect(),
                span,
            }
        }

        /// The directive for an image, unless it has no address.
        fn image_head(
            &mut self,
            name: &'static str,
            n: &'d Node,
            options_from: &'d Node,
            target: Option<&'d str>,
        ) -> Option<DirectiveHead<'d>> {
            let mut url: Cow<'d, str> = get(n, prop::URL).into();
            if url.is_empty() {
                let id = ResourceId::from_string(get(n, prop::RESOURCE_ID));
                let file = self.resources.get(&id).and_then(|r| r.name.as_deref());
                self.warn(
                    WarningKind::FeatureLost("image".into()),
                    "the image has no URL; only the name of its file or its text is written",
                );
                url = file?.into();
            }
            if n.props.contains(prop::TITLE) {
                self.warn(
                    WarningKind::UnsupportedProperty(prop::TITLE.into()),
                    "RST images have no title",
                );
            }
            let mut head = DirectiveHead {
                name: name.into(),
                argument: url,
                options: options(options_from),
            };
            if let Some(target) = target {
                head.options.insert(0, option("target", escape_url(target)));
            }
            if let Some(alt) = n.props.get_str(prop::ALT) {
                // A blank line would end the options.
                let lines: Vec<&str> = alt.lines().filter(|l| !l.trim().is_empty()).collect();
                head.options.insert(0, option("alt", lines.join("\n")));
            }
            Some(head)
        }

        fn figure(&mut self, n: &'d Node, out: &mut Vec<Block<'d>>) {
            // The image may be in a link, paragraph or other wrapper.
            let image = n.children.iter().find_map(|holder| {
                let mut inner = holder;
                let mut target = None;
                while !is_image(inner) {
                    if inner.kind.as_str() == node::LINK {
                        target = Some(get(inner, prop::URL));
                    }
                    let [only] = inner.children.as_slice() else {
                        return None;
                    };
                    inner = only;
                }
                Some((holder, inner, target))
            });
            let head = image.and_then(|(holder, img, target)| {
                Some((holder, self.image_head("figure", img, n, target)?))
            });
            let Some((holder, head)) = head else {
                self.warn(
                    WarningKind::Simplified("figure".into()),
                    "an RST figure needs an image of its own; kept only the content",
                );
                return out.extend(self.blocks(&n.children));
            };
            let is_caption = |c: &&'d Node| c.kind.as_str() == node::CAPTION;
            let caption = n.children.iter().find(is_caption);
            let mut children = Vec::new();
            if let Some(c) = caption {
                children.extend(self.blocks(&c.children));
            }
            for c in &n.children {
                if !std::ptr::eq(c, holder) && c.kind.as_str() != node::CAPTION {
                    if children.is_empty() {
                        // The first paragraph would be read as the caption.
                        children.push(Block::Comment {
                            content: "".into(),
                            span: NONE,
                        });
                    }
                    children.extend(self.blocks(std::slice::from_ref(c)));
                }
            }
            out.push(directive(head, vec![], children));
        }

        fn table(&mut self, n: &'d Node, out: &mut Vec<Block<'d>>) {
            let mut rows = Vec::new();
            self.table_rows(&n.children, false, &mut rows);
            let caption = n.children.iter().find(|c| c.kind.as_str() == node::CAPTION);
            let title = caption.map_or_else(Vec::new, |c| self.inlines(&c.children));
            out.push(self.table_block(n, title, rows));
            for c in &n.children {
                let is_known = matches!(
                    c.kind.as_str(),
                    node::CAPTION
                        | node::TABLE_HEAD
                        | node::TABLE_BODY
                        | node::TABLE_FOOT
                        | node::TABLE_ROW
                        | node::TABLE_HEADER
                );
                if !is_known {
                    self.warn(
                        WarningKind::UnsupportedNode(c.kind.as_str().to_string()),
                        "a table has only rows; put other content after it",
                    );
                    out.extend(self.blocks(std::slice::from_ref(c)));
                }
            }
        }

        fn table_block(
            &mut self,
            n: &'d Node,
            title: Vec<Inline<'d>>,
            rows: Vec<TableRow<'d>>,
        ) -> Block<'d> {
            let name = get(n, "rst:directive");
            let headers = rows.iter().take_while(|r| r.is_header).count();
            let is_plain = !rows.is_empty()
                && rows[headers..].iter().all(|r| !r.is_header)
                && rows.iter().all(|r| {
                    !r.cells.is_empty() && r.cells.iter().all(|c| c.colspan == 1 && c.rowspan == 1)
                });
            let is_even = rows
                .windows(2)
                .all(|r| r[0].cells.len() == r[1].cells.len());
            let mut head = head("table", "", n);
            if is_plain && (name == "csv-table" || name == "list-table" && is_even) {
                head.name = name.into();
                if headers > 0 {
                    head.options
                        .push(option("header-rows", headers.to_string()));
                }
                if name == "csv-table" {
                    let source = |blocks: &[Block<'_>]| {
                        let source = emit_blocks(blocks);
                        String::from_utf8_lossy(&source).trim_end().to_string()
                    };
                    let cells: Vec<Vec<String>> = rows
                        .iter()
                        .map(|r| r.cells.iter().map(|c| source(&c.children)).collect())
                        .collect();
                    if !title.is_empty() {
                        // The argument may span lines, but means the same on one.
                        let title = source(&[paragraph(title)]);
                        head.argument = title.replace('\n', " ").into();
                    }
                    let content = CsvDialect::from_options(&head).write(&cells).into();
                    return Block::LiteralDirective {
                        head,
                        content,
                        span: NONE,
                    };
                }
                let list = |c, items| Block::List {
                    marker: ListMarker::Bullet(c),
                    items,
                    span: NONE,
                };
                let item = |children| ListItem {
                    children,
                    span: NONE,
                };
                let rows = rows.into_iter().map(|r| {
                    let cells = r.cells.into_iter().map(|c| item(c.children)).collect();
                    item(vec![list('-', cells)])
                });
                return directive(head, title, vec![list('*', rows.collect())]);
            }
            head.options.retain(|o| {
                let is_known = matches!(
                    o.name.as_ref(),
                    "class" | "name" | "align" | "width" | "widths"
                );
                if !is_known {
                    self.warnings.push(FidelityWarning::new(
                        Severity::Minor,
                        WarningKind::UnsupportedProperty(o.name.to_string()),
                        "option cannot be kept for this kind of table",
                    ));
                }
                is_known
            });
            let table = Block::Table { rows, span: NONE };
            if title.is_empty() && head.options.is_empty() {
                table
            } else {
                directive(head, title, vec![table])
            }
        }

        fn table_rows(&mut self, nodes: &'d [Node], header: bool, out: &mut Vec<TableRow<'d>>) {
            let size = |n: &Node, key| {
                n.props
                    .get_int(key)
                    .map_or(1, |v| v.clamp(1, 1000) as usize)
            };
            for n in nodes {
                match n.kind.as_str() {
                    node::TABLE_HEAD => self.table_rows(&n.children, true, out),
                    node::TABLE_BODY | node::TABLE_FOOT => {
                        self.table_rows(&n.children, false, out);
                    }
                    kind @ (node::TABLE_ROW | node::TABLE_HEADER) => out.push(TableRow {
                        cells: n
                            .children
                            .iter()
                            .map(|c| TableCell {
                                children: self.blocks(&c.children),
                                colspan: size(c, prop::COLSPAN),
                                rowspan: size(c, prop::ROWSPAN),
                                span: NONE,
                            })
                            .collect(),
                        is_header: header || kind == node::TABLE_HEADER,
                        span: NONE,
                    }),
                    _ => {}
                }
            }
        }

        fn footnote(&mut self, n: &'d Node) -> Block<'d> {
            let label = footnote_label(n);
            let children = self.blocks(&n.children);
            let span = NONE;
            if flag(n, "rst:citation") {
                Block::CitationDef {
                    label,
                    children,
                    span,
                }
            } else {
                Block::FootnoteDef {
                    label,
                    children,
                    span,
                }
            }
        }

        fn inlines(&mut self, nodes: &'d [Node]) -> Vec<Inline<'d>> {
            if self.is_too_deep(nodes) {
                return vec![text(all_text(nodes))];
            }
            self.nesting += 1;
            let mut out = Vec::with_capacity(nodes.len());
            for n in nodes {
                self.inline(n, &mut out);
            }
            self.nesting -= 1;
            out
        }

        /// Translate `nodes` and put markup around the result. RST cannot nest
        /// inline markup, so this keeps the outermost markup of text, and leaves
        /// what is not text outside of it.
        fn wrap(
            &mut self,
            nodes: &'d [Node],
            in_link: bool,
            mut make: impl FnMut(&mut Self, Vec<Inline<'d>>) -> Inline<'d>,
            out: &mut Vec<Inline<'d>>,
        ) {
            let children = self.inlines(nodes);
            let is_text = |i: &Inline<'_>| matches!(i, Inline::Text(..) | Inline::SoftBreak(_));
            if children.iter().all(is_text) {
                let made = make(self, children);
                return out.push(made);
            }
            self.warn(
                WarningKind::Simplified("inline".into()),
                "RST has no nested inline markup; kept the outermost",
            );
            let mut run = Vec::new();
            let mut stack = vec![children.into_iter()];
            loop {
                let next = stack.last_mut().map(Iterator::next);
                let atom = match next {
                    None => None,
                    Some(None) => {
                        stack.pop();
                        continue;
                    }
                    Some(Some(i)) => match i {
                        Inline::Text(..) | Inline::SoftBreak(_) => {
                            run.push(i);
                            continue;
                        }
                        Inline::Emphasis(c, _)
                        | Inline::Strong(c, _)
                        | Inline::Role { children: c, .. } => {
                            stack.push(c.into_iter());
                            continue;
                        }
                        Inline::Link { children: c, .. }
                        | Inline::Reference { children: c, .. }
                            if in_link =>
                        {
                            stack.push(c.into_iter());
                            continue;
                        }
                        Inline::Code(s, _) if in_link => {
                            run.push(text(s));
                            continue;
                        }
                        i => Some(i),
                    },
                };
                let blank = |i: &Inline<'_>| match i {
                    Inline::Text(s, _) => s.trim().is_empty(),
                    _ => true,
                };
                if run.iter().all(blank) {
                    out.append(&mut run);
                } else {
                    let made = make(self, std::mem::take(&mut run));
                    out.push(made);
                }
                match atom {
                    Some(atom) => out.push(atom),
                    None => return,
                }
            }
        }

        fn link(&mut self, url: &'d str, children: Vec<Inline<'d>>) -> Inline<'d> {
            // A named link defines its label as a target, which must stay unique.
            let label = normalize_name(&plain_text(&children));
            let known = self.labels.entry(label).or_insert(url.into());
            let kind = if *known == url {
                LinkKind::Embedded
            } else {
                LinkKind::EmbeddedAnonymous
            };
            Inline::Link {
                url: url.into(),
                kind,
                children,
                span: NONE,
            }
        }

        /// How the document itself refers to an image, if by a substitution that
        /// still means the same.
        fn known_image(&self, n: &'d Node, target: Option<&str>) -> Option<Inline<'d>> {
            let name = n.props.get_str("rst:substitution")?;
            let def = self.images.get(&normalize_name(name))?;
            let mut rest: Vec<_> = def
                .options
                .iter()
                .filter(|o| o.name != "alt" && o.name != "target")
                .collect();
            rest.sort_by(|a, b| a.name.cmp(&b.name));
            if def.argument != get(n, prop::URL)
                || def.option("alt").unwrap_or(name) != get(n, prop::ALT)
                || !rest.into_iter().eq(&options(n))
            {
                return None;
            }
            let own_target = def.option("target").map(|t| {
                let t: String = t.split('\n').map(str::trim).collect();
                match reference_name(&t) {
                    Some(name) => self
                        .labels
                        .get(&normalize_name(name))
                        .map(|url| url.to_string())
                        .unwrap_or(t),
                    None => unescape_url(t.as_str().into()).into_owned(),
                }
            });
            let reference = if own_target.as_deref() == target {
                None
            } else if own_target.is_none()
                && let Some(url) = target
                && self
                    .labels
                    .get(&normalize_name(name))
                    .is_some_and(|u| u == url)
            {
                Some(RefKind::Named)
            } else {
                return None;
            };
            Some(Inline::SubstitutionRef {
                name: name.into(),
                reference,
                span: NONE,
            })
        }

        fn image(&mut self, n: &'d Node, target: Option<&'d str>) -> Inline<'d> {
            if let Some(known) = self.known_image(n, target) {
                return known;
            }
            let Some(mut head) = self.image_head("image", n, n, target) else {
                return text(get(n, prop::ALT));
            };
            if head.option("alt").is_none() {
                // Otherwise it would be the name of the substitution.
                head.options.insert(0, option("alt", ""));
            }
            let key = format!("{head:?}");
            let name = match self.new_images.get(&key) {
                Some(name) => name.clone(),
                None => {
                    let mut count = self.new_images.len() + 1;
                    while self.taken.contains(&format!("image-{count}")) {
                        count += 1;
                    }
                    let name = format!("image-{count}");
                    self.taken.insert(name.clone());
                    self.new_images.insert(key, name.clone());
                    self.definitions.push(Block::SubstitutionDef {
                        name: name.clone().into(),
                        children: vec![directive(head, vec![], vec![])],
                        span: NONE,
                    });
                    name
                }
            };
            Inline::SubstitutionRef {
                name: name.into(),
                reference: None,
                span: NONE,
            }
        }

        /// Content in a role that takes it verbatim.
        fn verbatim(&mut self, role: impl Into<Cow<'d, str>>, content: Cow<'d, str>) -> Inline<'d> {
            let role = role.into();
            if !fits_raw_role(&content) {
                self.warn(
                    WarningKind::Simplified(role.to_string()),
                    format!("RST cannot write `{content}` in a role; wrote it as a literal"),
                );
            }
            Inline::RawRole {
                role,
                content,
                span: NONE,
            }
        }

        /// The name of a role based on `base` with the given language or format,
        /// declaring one unless there is `own`.
        fn role_for(
            &mut self,
            base: RoleBase,
            detail: &'d str,
            own: Option<&'d str>,
        ) -> Cow<'d, str> {
            let fits = |roles: &Roles, name: &str| {
                roles
                    .get(name)
                    .map(|r| r.base == base && r.detail == detail)
            };
            if let Some(own) = own
                && fits(&self.roles, own) == Some(true)
            {
                return own.into();
            }
            let (base_name, option_name) = match base {
                RoleBase::Raw => ("raw", "format"),
                _ => ("code", "language"),
            };
            let stem = format!("{base_name}-{}", identifier(detail));
            let mut name = stem.clone();
            let mut count = 1;
            loop {
                match fits(&self.roles, &name) {
                    Some(true) => return name.into(),
                    Some(false) => {
                        count += 1;
                        name = format!("{stem}-{count}");
                    }
                    None => break,
                }
            }
            let head = DirectiveHead {
                name: "role".into(),
                argument: format!("{name}({base_name})").into(),
                options: vec![option(option_name, detail.to_string())],
            };
            self.roles.declare(&head);
            self.new_roles.push(head);
            name.into()
        }

        fn inline(&mut self, n: &'d Node, out: &mut Vec<Inline<'d>>) {
            let span = NONE;
            let content = get(n, prop::CONTENT);
            let role_prop = n.props.get_str("rst:role");
            let default_role = match n.kind.as_str() {
                node::STRIKEOUT => Some("strike"),
                node::UNDERLINE => Some("underline"),
                node::SUBSCRIPT => Some("sub"),
                node::SUPERSCRIPT => Some("sup"),
                node::SMALL_CAPS => Some("small-caps"),
                _ => None,
            };
            let inline = match n.kind.as_str() {
                node::TEXT => text(content),
                node::CODE => {
                    let language = get(n, prop::LANGUAGE);
                    match role_prop {
                        Some(role) if language.is_empty() && !self.roles.is_verbatim(role) => {
                            Inline::Role {
                                role: role.into(),
                                children: vec![text(content)],
                                span,
                            }
                        }
                        None if language.is_empty() => Inline::Code(content.into(), span),
                        _ => {
                            let role = self.role_for(RoleBase::Code, language, role_prop);
                            self.verbatim(role, content.into())
                        }
                    }
                }
                node::SOFT_BREAK => Inline::SoftBreak(span),
                node::LINE_BREAK if self.keeps_lines => Inline::SoftBreak(span),
                node::LINE_BREAK => {
                    self.warn(
                        WarningKind::Simplified("line_break".into()),
                        "RST has line breaks only in line blocks",
                    );
                    Inline::SoftBreak(span)
                }
                node::SPAN if n.props.contains("rst:reference") => {
                    let name = get(n, "rst:reference");
                    let make = |_: &mut Self, children| Inline::Reference {
                        name: name.into(),
                        kind: RefKind::Named,
                        children,
                        span,
                    };
                    return self.wrap(&n.children, true, make, out);
                }
                node::SPAN if n.props.contains("rst:substitution") => Inline::SubstitutionRef {
                    name: get(n, "rst:substitution").into(),
                    reference: None,
                    span,
                },
                node::SPAN if flag(n, "rst:target") => {
                    let name = plain_text(&self.inlines(&n.children));
                    Inline::InlineTarget(name.into(), span)
                }
                "math_inline" => {
                    let role = match role_prop {
                        Some(own)
                            if self
                                .roles
                                .get(own)
                                .is_some_and(|r| r.base == RoleBase::Math) =>
                        {
                            own
                        }
                        _ => "math",
                    };
                    // Spaces and line endings mean the same in a formula.
                    let source = get(n, "math:source").trim();
                    let source = if source.contains('\n') {
                        source.replace('\n', " ").into()
                    } else {
                        source.into()
                    };
                    self.verbatim(role, source)
                }
                node::RAW_INLINE => {
                    let format = get(n, prop::FORMAT);
                    if identifier(format).is_empty() {
                        self.warn(
                            WarningKind::FeatureLost("raw_inline".into()),
                            "raw content without a format is written as text",
                        );
                        text(content)
                    } else {
                        let role = self.role_for(RoleBase::Raw, format, role_prop);
                        self.verbatim(role, content.into())
                    }
                }
                _ if role_prop.or(default_role).is_some() => {
                    let role = role_prop.or(default_role).unwrap_or_default();
                    let make = |_: &mut Self, children| Inline::Role {
                        role: role.into(),
                        children,
                        span,
                    };
                    return self.wrap(&n.children, false, make, out);
                }
                node::EMPHASIS => {
                    let make = |_: &mut Self, children| Inline::Emphasis(children, span);
                    return self.wrap(&n.children, false, make, out);
                }
                node::STRONG => {
                    let make = |_: &mut Self, children| Inline::Strong(children, span);
                    return self.wrap(&n.children, false, make, out);
                }
                node::LINK => {
                    let url = get(n, prop::URL);
                    if n.props.contains(prop::TITLE) {
                        self.warn(
                            WarningKind::UnsupportedProperty(prop::TITLE.into()),
                            "RST links have no title",
                        );
                    }
                    if n.children.is_empty() {
                        let link = self.link(url, Vec::new());
                        out.push(link);
                    }
                    for part in n.children.chunk_by(|a, b| !is_image(a) && !is_image(b)) {
                        if is_image(&part[0]) {
                            let image = self.image(&part[0], Some(url));
                            out.push(image);
                        } else {
                            let make = |w: &mut Self, children| w.link(url, children);
                            self.wrap(part, true, make, out);
                        }
                    }
                    return;
                }
                node::IMAGE => self.image(n, None),
                node::FOOTNOTE_REF if flag(n, "rst:citation") => Inline::CitationRef {
                    label: get(n, prop::LABEL).into(),
                    span,
                },
                node::FOOTNOTE_REF => Inline::FootnoteRef {
                    label: footnote_label(n),
                    span,
                },
                node::FOOTNOTE_DEF => {
                    let note = self.footnote(n);
                    self.definitions.push(note);
                    Inline::FootnoteRef {
                        label: footnote_label(n),
                        span,
                    }
                }
                node::QUOTED => {
                    let (open, close) = match get(n, prop::QUOTE_TYPE) {
                        "single" => ("\u{2018}", "\u{2019}"),
                        _ => ("\u{201c}", "\u{201d}"),
                    };
                    out.push(text(open));
                    out.extend(self.inlines(&n.children));
                    text(close)
                }
                kind => {
                    if kind != node::SPAN {
                        self.warn(
                            WarningKind::UnsupportedNode(kind.to_string()),
                            format!("no RST equivalent for inline node: {kind}"),
                        );
                    }
                    if n.children.is_empty() && !content.is_empty() {
                        text(content)
                    } else {
                        return out.extend(self.inlines(&n.children));
                    }
                }
            };
            out.push(inline);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use rescribe_std::builder::*;

        fn emit_str(doc: &Document) -> String {
            String::from_utf8(emit(doc).unwrap().value).unwrap()
        }

        #[test]
        fn headings_by_level() {
            let d = doc(|d| {
                d.heading(1, |h| h.text("Title"))
                    .heading(2, |h| h.text("Subtitle"))
            });
            assert_eq!(emit_str(&d), "Title\n=====\n\nSubtitle\n--------\n");
        }

        #[test]
        fn inline_markup() {
            let d = doc(|d| d.para(|p| p.em(|e| e.text("a")).strong(|s| s.text("b")).code("c")));
            assert_eq!(emit_str(&d), "*a*\\ **b**\\ ``c``\n");
        }

        #[test]
        fn link() {
            let d = doc(|d| d.para(|p| p.link("https://example.com", |l| l.text("click"))));
            assert_eq!(emit_str(&d), "`click <https://example.com>`_\n");
        }

        #[cfg(feature = "reader-ast")]
        fn read(input: &str) -> Document {
            super::super::read::parse(input).unwrap().value
        }

        /// Write `d` and read it back.
        #[cfg(feature = "reader-ast")]
        fn again(d: &Document) -> Vec<Node> {
            read(&emit_str(d)).content.children
        }

        fn root(children: impl IntoIterator<Item = Node>) -> Document {
            Document::new().with_content(Node::new(node::DOCUMENT).children(children))
        }

        fn para(children: impl IntoIterator<Item = Node>) -> Node {
            Node::new(node::PARAGRAPH).children(children)
        }

        fn txt(s: &str) -> Node {
            Node::new(node::TEXT).prop(prop::CONTENT, s.to_string())
        }

        fn img(url: &str) -> Node {
            Node::new(node::IMAGE).prop(prop::URL, url.to_string())
        }

        fn link_to(url: &str, child: Node) -> Node {
            Node::new(node::LINK)
                .prop(prop::URL, url.to_string())
                .child(child)
        }

        #[cfg(feature = "reader-ast")]
        #[test]
        fn source_round_trips() {
            for s in [
                ".. |x| replace:: unused text\n",
                "See |logo|_ here.\n\n.. _logo: http://a\n.. |logo| image:: l.png\n",
                "See |logo| here.\n\n.. |logo| image:: l.png\n   :target: http://a\n",
                "+---------------+\n| See |i| here. |\n+---------------+\n\n.. |i| image:: l.png\n",
                ".. csv-table:: A *title*\n   :header: \"x\", \"y\"\n   :delim: ;\n   :escape: !\n\n   \"a;!\"b\"; c\n",
                ".. csv-table:: T\n   :file: data.csv\n",
                ".. list-table:: T\n   :header-rows: 1\n   :stub-columns: 1\n\n   * - a\n     - b\n   * - c\n     - d\n",
                ".. role:: py(code)\n   :language: python\n\nA :py:`\"\\n\"` b.\n",
                ".. role:: h(raw)\n   :format: html\n\nA :h:`<b>\\n` b.\n",
                ".. parsed-literal::\n\n   a *b*\n     c\n\n   d\n",
                ".. figure:: a.png\n   :target: http://b\n\n   Caption\n",
                "Title\n=====\n\n:Author: Me\n:Version: 1\n\nText.\n",
                ".. plantuml:: x\n   y\n\n   a *-- b\n   if x\n     y\n",
            ] {
                let first = read(s);
                let second = read(&emit_str(&first));
                assert_eq!(
                    first.content,
                    second.content,
                    "{s}\n---\n{}",
                    emit_str(&first)
                );
                assert_eq!(first.metadata, second.metadata, "{s}");
            }
        }

        #[cfg(feature = "reader-ast")]
        #[test]
        fn markup_like_text_round_trips() {
            for s in [
                "\\\\", "\\", "a:", ":a:", "*", "`", "|x|", "a_", "..", "- a", "====", "-v",
            ] {
                let link = || link_to("http://b", txt("l"));
                for d in [
                    root([para([txt(s)])]),
                    root([Node::new(node::HEADING)
                        .prop(prop::LEVEL, 1i64)
                        .child(txt(s))]),
                    root([para([txt(s), link()])]),
                    root([para([link(), txt(s)])]),
                    root([para([
                        Node::new(node::CODE).prop(prop::CONTENT, s.to_string())
                    ])]),
                ] {
                    let mut got = String::new();
                    let mut want = String::new();
                    for (nodes, out) in [(&again(&d), &mut got), (&d.content.children, &mut want)] {
                        *out = all_text(nodes);
                    }
                    assert_eq!(got, want, "{}", emit_str(&d));
                }
            }
            let code = Node::new(node::CODE).prop(prop::CONTENT, "ab ``` cd".to_string());
            let back = again(&root([para([code])]));
            assert_eq!(all_text(&back), "ab ``` cd");
        }

        #[cfg(feature = "reader-ast")]
        #[test]
        fn image_in_link_keeps_both() {
            let d = root([para([txt("a "), link_to("http://b", img("i.png"))])]);
            let back = again(&d);
            let link = &back[0].children[1];
            assert_eq!(link.kind.as_str(), node::LINK);
            assert_eq!(link.props.get_str(prop::URL), Some("http://b"));
            assert_eq!(link.children[0].props.get_str(prop::URL), Some("i.png"));
        }

        #[cfg(feature = "reader-ast")]
        #[test]
        fn figure_keeps_link_and_other_content() {
            let figure = |c: Node| root([Node::new(node::FIGURE).child(c)]);
            let back = again(&figure(para([link_to("http://b", img("i.png"))])));
            let link = &back[0].children[0];
            assert_eq!(link.props.get_str(prop::URL), Some("http://b"));

            let d = figure(para([img("i.png"), txt(" beside")]));
            assert!(!emit(&d).unwrap().warnings.is_empty());
            assert!(all_text(&again(&d)).contains("beside"));
        }

        #[test]
        fn losses_are_reported() {
            let mut with_resource = root([Node::new(node::IMAGE)
                .prop(prop::RESOURCE_ID, "r".to_string())
                .prop(prop::ALT, "alt".to_string())]);
            let resource = rescribe_core::Resource::png(Vec::new());
            with_resource
                .resources
                .insert(ResourceId::from_string("r"), resource);
            let backquote = Node::new("math_inline").prop("math:source", "a` b".to_string());
            let table = Node::new(node::TABLE).children([
                Node::new(node::TABLE_ROW).child(Node::new(node::TABLE_CELL).child(txt("x"))),
                para([txt("stray")]),
            ]);
            for (d, kept) in [
                (with_resource, "alt"),
                (root([para([backquote])]), "b"),
                (root([table]), "stray"),
            ] {
                assert!(!emit(&d).unwrap().warnings.is_empty(), "{kept}");
                assert!(emit_str(&d).contains(kept), "{kept}");
            }
        }

        #[cfg(feature = "reader-ast")]
        #[test]
        fn metadata_becomes_docinfo() {
            let mut d = root([para([txt("Text")])]);
            d.metadata.set("author", "Me".to_string());
            d.metadata.set(
                "tags",
                PropValue::List(vec![
                    PropValue::String("a".into()),
                    PropValue::String("b".into()),
                ]),
            );
            assert_eq!(read(&emit_str(&d)).metadata, d.metadata);
        }

        #[cfg(feature = "reader-ast")]
        #[test]
        fn deep_nesting_does_not_overflow() {
            let d = read(&format!("{}x", "- ".repeat(50_000)));
            assert!(emit_str(&d).ends_with("x\n"));
        }

        #[test]
        fn code_block_and_list() {
            let d = doc(|d| {
                d.code_block_lang("print('hi')", "python")
                    .bullet_list(|l| l.item(|i| i.text("one")).item(|i| i.text("two")))
            });
            assert_eq!(
                emit_str(&d),
                ".. code-block:: python\n\n   print('hi')\n\n- one\n- two\n"
            );
        }
    }
}

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};

#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};
