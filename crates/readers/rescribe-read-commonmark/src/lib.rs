//! CommonMark reader for rescribe.
//!
//! Parses CommonMark (with GFM strikethrough) into rescribe's document IR
//! using the `commonmark-fmt` crate.

use std::collections::HashMap;

use commonmark_fmt::{
    Block, CmDoc, CodeBlockStyle, ColumnAlignment, EmphasisMarker, FrontMatter, FrontMatterKind,
    HardBreakStyle, HeadingStyle, Inline, LinkKind, ListItem, ListKind, OrderedMarker,
    StrikethroughMarker, TableRow, ThematicBreakMarker, plain_text,
};
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, ParseError, ParseOptions, PropValue, Properties,
    Severity, Span, WarningKind,
};
use rescribe_format_api::Parse as _;
use rescribe_std::{Node, node, prop};

/// Parse CommonMark input into a document.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse CommonMark input into a document with options.
pub fn parse_with_options(
    input: &str,
    opts: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    Ok(parse_bytes(input.as_bytes(), opts))
}

fn parse_bytes(input: &[u8], _opts: &ParseOptions) -> ConversionResult<Document> {
    let (cm_doc, diags) = CmDoc::parse(input);

    let mut warnings: Vec<FidelityWarning> = diags
        .into_iter()
        .map(|d| {
            FidelityWarning::new(
                Severity::Minor,
                WarningKind::FeatureLost(d.code.to_string()),
                d.message,
            )
        })
        .collect();

    let mut metadata = Properties::new();
    if let Some(fm) = &cm_doc.frontmatter {
        parse_frontmatter(fm, &mut metadata, &mut warnings);
    }

    let root = Node::new(node::DOCUMENT).children(convert_blocks(&cm_doc.blocks));
    let root = root_props(&cm_doc, root);
    let doc = Document::new().with_content(root).with_metadata(metadata);
    ConversionResult::with_warnings(doc, warnings)
}

/// Parse front-matter content (raw YAML/TOML text captured by commonmark-fmt)
/// into document metadata.
fn parse_frontmatter(
    fm: &FrontMatter,
    metadata: &mut Properties,
    warnings: &mut Vec<FidelityWarning>,
) {
    match fm.kind {
        FrontMatterKind::Yaml => parse_yaml_metadata(&fm.content, metadata, warnings),
        FrontMatterKind::Toml => parse_toml_metadata(&fm.content, metadata, warnings),
    }
}

fn parse_yaml_metadata(
    content: &str,
    metadata: &mut Properties,
    warnings: &mut Vec<FidelityWarning>,
) {
    match serde_yaml::from_str::<serde_yaml::Value>(content) {
        Ok(serde_yaml::Value::Mapping(map)) => {
            flatten_yaml_value("", &serde_yaml::Value::Mapping(map), metadata, warnings);
        }
        Ok(_) => warnings.push(FidelityWarning::new(
            Severity::Minor,
            WarningKind::FeatureLost("yaml_frontmatter".to_string()),
            "YAML frontmatter must be a mapping/object",
        )),
        Err(e) => warnings.push(FidelityWarning::new(
            Severity::Minor,
            WarningKind::FeatureLost("yaml_frontmatter".to_string()),
            format!("Failed to parse YAML frontmatter: {e}"),
        )),
    }
}

fn flatten_yaml_value(
    prefix: &str,
    value: &serde_yaml::Value,
    metadata: &mut Properties,
    warnings: &mut Vec<FidelityWarning>,
) {
    match value {
        serde_yaml::Value::Mapping(map) => {
            for (k, v) in map {
                if let serde_yaml::Value::String(key_str) = k {
                    let full_key = if prefix.is_empty() {
                        key_str.clone()
                    } else {
                        format!("{prefix}.{key_str}")
                    };
                    flatten_yaml_value(&full_key, v, metadata, warnings);
                } else {
                    warnings.push(yaml_loss(format!("key {k:?} is not a string")));
                }
            }
        }
        serde_yaml::Value::String(s) => metadata.set(prefix, s.clone()),
        serde_yaml::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                metadata.set(prefix, i);
            } else if let Some(f) = n.as_f64() {
                metadata.set(prefix, f);
            }
        }
        serde_yaml::Value::Bool(b) => metadata.set(prefix, *b),
        serde_yaml::Value::Sequence(seq) => {
            let items: Vec<PropValue> = seq.iter().filter_map(yaml_to_prop_value).collect();
            if !items.is_empty() {
                metadata.set(prefix, PropValue::List(items));
            }
        }
        serde_yaml::Value::Null => {
            warnings.push(yaml_loss(format!("{prefix:?} is null")));
        }
        serde_yaml::Value::Tagged(tagged) => {
            warnings.push(yaml_loss(format!("tag {} of {prefix:?}", tagged.tag)));
            flatten_yaml_value(prefix, &tagged.value, metadata, warnings);
        }
    }
}

/// Something in the front matter that metadata can't hold. It is still in the
/// root's `md:front_matter`.
fn yaml_loss(what: String) -> FidelityWarning {
    FidelityWarning::new(
        Severity::Minor,
        WarningKind::FeatureLost("yaml_frontmatter".to_string()),
        format!("not in the document metadata: {what}"),
    )
}

fn yaml_to_prop_value(value: &serde_yaml::Value) -> Option<PropValue> {
    match value {
        serde_yaml::Value::String(s) => Some(PropValue::String(s.clone())),
        serde_yaml::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(PropValue::Int(i))
            } else {
                n.as_f64().map(PropValue::Float)
            }
        }
        serde_yaml::Value::Bool(b) => Some(PropValue::Bool(*b)),
        serde_yaml::Value::Sequence(seq) => Some(PropValue::List(
            seq.iter().filter_map(yaml_to_prop_value).collect(),
        )),
        serde_yaml::Value::Mapping(map) => {
            let items: HashMap<String, PropValue> = map
                .iter()
                .filter_map(|(k, v)| {
                    if let serde_yaml::Value::String(key) = k {
                        yaml_to_prop_value(v).map(|pv| (key.clone(), pv))
                    } else {
                        None
                    }
                })
                .collect();
            Some(PropValue::Map(items))
        }
        serde_yaml::Value::Null => None,
        serde_yaml::Value::Tagged(tagged) => yaml_to_prop_value(&tagged.value),
    }
}

fn parse_toml_metadata(
    content: &str,
    metadata: &mut Properties,
    warnings: &mut Vec<FidelityWarning>,
) {
    match content.parse::<toml::Value>() {
        Ok(toml::Value::Table(table)) => {
            flatten_toml_value("", &toml::Value::Table(table), metadata);
        }
        Ok(_) => warnings.push(FidelityWarning::new(
            Severity::Minor,
            WarningKind::FeatureLost("toml_frontmatter".to_string()),
            "TOML frontmatter must be a table/object",
        )),
        Err(e) => warnings.push(FidelityWarning::new(
            Severity::Minor,
            WarningKind::FeatureLost("toml_frontmatter".to_string()),
            format!("Failed to parse TOML frontmatter: {e}"),
        )),
    }
}

fn flatten_toml_value(prefix: &str, value: &toml::Value, metadata: &mut Properties) {
    match value {
        toml::Value::Table(table) => {
            for (key, v) in table {
                let full_key = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                flatten_toml_value(&full_key, v, metadata);
            }
        }
        toml::Value::String(s) => metadata.set(prefix, s.clone()),
        toml::Value::Integer(i) => metadata.set(prefix, *i),
        toml::Value::Float(f) => metadata.set(prefix, *f),
        toml::Value::Boolean(b) => metadata.set(prefix, *b),
        toml::Value::Array(arr) => {
            let items: Vec<PropValue> = arr.iter().filter_map(toml_to_prop_value).collect();
            if !items.is_empty() {
                metadata.set(prefix, PropValue::List(items));
            }
        }
        toml::Value::Datetime(dt) => metadata.set(prefix, dt.to_string()),
    }
}

fn toml_to_prop_value(value: &toml::Value) -> Option<PropValue> {
    match value {
        toml::Value::String(s) => Some(PropValue::String(s.clone())),
        toml::Value::Integer(i) => Some(PropValue::Int(*i)),
        toml::Value::Float(f) => Some(PropValue::Float(*f)),
        toml::Value::Boolean(b) => Some(PropValue::Bool(*b)),
        toml::Value::Array(arr) => Some(PropValue::List(
            arr.iter().filter_map(toml_to_prop_value).collect(),
        )),
        toml::Value::Table(table) => {
            let items: HashMap<String, PropValue> = table
                .iter()
                .filter_map(|(k, v)| toml_to_prop_value(v).map(|pv| (k.clone(), pv)))
                .collect();
            Some(PropValue::Map(items))
        }
        toml::Value::Datetime(dt) => Some(PropValue::String(dt.to_string())),
    }
}

/// Link definitions and front matter have no node of their own. They are kept as
/// properties of the root so that a Markdown writer can restore them.
fn root_props(doc: &CmDoc, mut root: Node) -> Node {
    if let Some(fm) = &doc.frontmatter {
        let kind = match fm.kind {
            FrontMatterKind::Yaml => "yaml",
            FrontMatterKind::Toml => "toml",
        };
        root = root
            .prop("md:front_matter_format", kind)
            .prop("md:front_matter", fm.content.clone());
    }
    if !doc.link_defs.is_empty() {
        let defs = doc.link_defs.iter().map(|def| {
            let mut map = HashMap::from([
                ("label".to_string(), PropValue::String(def.label.clone())),
                ("url".to_string(), PropValue::String(def.url.clone())),
            ]);
            if let Some(title) = &def.title {
                map.insert("title".to_string(), PropValue::String(title.clone()));
            }
            PropValue::Map(map)
        });
        root = root.prop("md:link_definitions", PropValue::List(defs.collect()));
    }
    root
}

fn convert_blocks(blocks: &[Block]) -> Vec<Node> {
    blocks.iter().map(convert_block).collect()
}

fn convert_block(block: &Block) -> Node {
    match block {
        Block::Paragraph { inlines, span } => span_node(
            Node::new(node::PARAGRAPH).children(convert_inlines(inlines)),
            span,
        ),
        Block::Heading {
            level,
            style,
            inlines,
            span,
        } => span_node(
            Node::new(node::HEADING)
                .prop(prop::LEVEL, i64::from(*level))
                .prop(
                    prop::MD_HEADING_STYLE,
                    match style {
                        HeadingStyle::Atx => "atx",
                        HeadingStyle::Setext => "setext",
                    },
                )
                .children(convert_inlines(inlines)),
            span,
        ),
        Block::CodeBlock {
            language,
            content,
            style,
            span,
        } => {
            let mut n = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content.clone());
            if let Some(lang) = language {
                n = n.prop(prop::LANGUAGE, lang.clone());
            }
            n = match style {
                CodeBlockStyle::Backticks => n.prop(prop::MD_FENCE_CHAR, "`"),
                CodeBlockStyle::Tildes => n.prop(prop::MD_FENCE_CHAR, "~"),
                CodeBlockStyle::Indented => n.prop("md:code_block_style", "indented"),
            };
            span_node(n, span)
        }
        Block::HtmlBlock { content, span } => span_node(
            Node::new(node::RAW_BLOCK)
                .prop(prop::FORMAT, "html")
                .prop(prop::CONTENT, content.clone()),
            span,
        ),
        Block::Blockquote { blocks, span } => span_node(
            Node::new(node::BLOCKQUOTE).children(convert_blocks(blocks)),
            span,
        ),
        Block::List {
            kind,
            items,
            tight,
            span,
        } => {
            let list = Node::new(node::LIST)
                .prop(prop::TIGHT, *tight)
                .children(items.iter().map(|item| convert_list_item(item, *tight)));
            let list = match kind {
                ListKind::Unordered { marker } => list
                    .prop(prop::ORDERED, false)
                    .prop(prop::MD_LIST_MARKER, marker.to_string()),
                ListKind::Ordered { start, marker } => list
                    .prop(prop::ORDERED, true)
                    // List numbers have at most nine digits.
                    .prop(prop::START, *start as i64)
                    .prop(
                        prop::MD_LIST_MARKER,
                        match marker {
                            OrderedMarker::Period => ".",
                            OrderedMarker::Paren => ")",
                        },
                    ),
            };
            span_node(list, span)
        }
        Block::ThematicBreak { marker, span } => span_node(
            Node::new(node::HORIZONTAL_RULE).prop(
                prop::MD_BREAK_CHAR,
                match marker {
                    ThematicBreakMarker::Hyphen => "-",
                    ThematicBreakMarker::Asterisk => "*",
                    ThematicBreakMarker::Underscore => "_",
                },
            ),
            span,
        ),
        Block::Table {
            alignments,
            head,
            rows,
            span,
        } => {
            let alignments: Vec<&str> = alignments
                .iter()
                .map(|a| match a {
                    ColumnAlignment::None => "none",
                    ColumnAlignment::Left => "left",
                    ColumnAlignment::Center => "center",
                    ColumnAlignment::Right => "right",
                })
                .collect();
            let head = Node::new(node::TABLE_HEAD).child(convert_row(head));
            span_node(
                Node::new(node::TABLE)
                    .prop("column_alignments", alignments.join(","))
                    .child(head)
                    .children(rows.iter().map(convert_row)),
                span,
            )
        }
        Block::FootnoteDefinition {
            label,
            blocks,
            span,
        } => span_node(
            Node::new(node::FOOTNOTE_DEF)
                .prop(prop::LABEL, label.clone())
                .children(convert_blocks(blocks)),
            span,
        ),
        Block::DefinitionList { items, tight, span } => {
            let mut children = Vec::new();
            for item in items {
                children
                    .push(Node::new(node::DEFINITION_TERM).children(convert_inlines(&item.term)));
                children.extend(
                    item.definitions
                        .iter()
                        .map(|d| Node::new(node::DEFINITION_DESC).children(convert_blocks(d))),
                );
            }
            span_node(
                Node::new(node::DEFINITION_LIST)
                    .prop(prop::TIGHT, *tight)
                    .children(children),
                span,
            )
        }
    }
}

fn convert_row(row: &TableRow) -> Node {
    let cells = row.cells.iter().map(|cell| {
        span_node(
            Node::new(node::TABLE_CELL).children(convert_inlines(&cell.inlines)),
            &cell.span,
        )
    });
    span_node(Node::new(node::TABLE_ROW).children(cells), &row.span)
}

/// The IR has no paragraph in a tight item that holds nothing else.
fn convert_list_item(item: &ListItem, tight: bool) -> Node {
    let children = match item.blocks.as_slice() {
        [Block::Paragraph { inlines, .. }] if tight => convert_inlines(inlines),
        blocks => convert_blocks(blocks),
    };
    let mut node = Node::new(node::LIST_ITEM).children(children);
    if let Some(checked) = item.checked {
        node = node.prop(prop::CHECKED, checked);
    }
    span_node(node, &item.span)
}

fn convert_inlines(inlines: &[Inline]) -> Vec<Node> {
    inlines.iter().map(convert_inline).collect()
}

fn convert_inline(inline: &Inline) -> Node {
    match inline {
        Inline::Text { content, span } => span_node(
            Node::new(node::TEXT).prop(prop::CONTENT, content.clone()),
            span,
        ),
        Inline::SoftBreak { span } => span_node(Node::new(node::SOFT_BREAK), span),
        Inline::HardBreak { style, span } => {
            let mut n = Node::new(node::LINE_BREAK);
            if *style == HardBreakStyle::Backslash {
                n = n.prop(prop::MD_BREAK_CHAR, "\\");
            }
            span_node(n, span)
        }
        Inline::Emphasis {
            marker,
            inlines,
            span,
        } => span_node(
            Node::new(node::EMPHASIS)
                .prop(
                    prop::MD_EMPHASIS_MARKER,
                    match marker {
                        EmphasisMarker::Asterisk => "*",
                        EmphasisMarker::Underscore => "_",
                    },
                )
                .children(convert_inlines(inlines)),
            span,
        ),
        Inline::Strong {
            marker,
            inlines,
            span,
        } => span_node(
            Node::new(node::STRONG)
                .prop(
                    prop::MD_STRONG_MARKER,
                    match marker {
                        EmphasisMarker::Asterisk => "**",
                        EmphasisMarker::Underscore => "__",
                    },
                )
                .children(convert_inlines(inlines)),
            span,
        ),
        Inline::Strikethrough {
            marker,
            inlines,
            span,
        } => span_node(
            Node::new(node::STRIKEOUT)
                .prop(
                    "md:strikeout_marker",
                    match marker {
                        StrikethroughMarker::Single => "~",
                        StrikethroughMarker::Double => "~~",
                    },
                )
                .children(convert_inlines(inlines)),
            span,
        ),
        Inline::Code { content, span } => span_node(
            Node::new(node::CODE).prop(prop::CONTENT, content.clone()),
            span,
        ),
        Inline::HtmlInline { content, span } => span_node(
            Node::new(node::RAW_INLINE)
                .prop(prop::FORMAT, "html")
                .prop(prop::CONTENT, content.clone()),
            span,
        ),
        Inline::Link {
            inlines,
            url,
            title,
            kind,
            span,
        } => {
            let n = Node::new(node::LINK).children(convert_inlines(inlines));
            span_node(link_props(n, url, title.as_deref(), kind), span)
        }
        Inline::Image {
            inlines,
            url,
            title,
            kind,
            span,
        } => {
            let mut n = Node::new(node::IMAGE).prop(prop::ALT, plain_text(inlines));
            // `alt` says all there is to say about a plain description.
            if !matches!(inlines.as_slice(), [] | [Inline::Text { .. }]) {
                n = n.children(convert_inlines(inlines));
            }
            span_node(link_props(n, url, title.as_deref(), kind), span)
        }
        Inline::FootnoteReference { label, span } => span_node(
            Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, label.clone()),
            span,
        ),
        Inline::InlineMath { source, span } => span_node(
            Node::new("math_inline")
                .prop("math:format", "latex")
                .prop("math:source", source.clone()),
            span,
        ),
        Inline::DisplayMath { source, span } => span_node(
            Node::new("math_display")
                .prop("math:format", "latex")
                .prop("math:source", source.clone()),
            span,
        ),
    }
}

/// `md:link_kind` is only set for links not written inline.
fn link_props(mut node: Node, url: &str, title: Option<&str>, kind: &LinkKind) -> Node {
    node = node.prop(prop::URL, url);
    if let Some(title) = title {
        node = node.prop(prop::TITLE, title);
    }
    let (kind, label) = match kind {
        LinkKind::Inline => return node,
        LinkKind::Autolink => ("autolink", None),
        LinkKind::Full { label } => ("full", Some(label)),
        LinkKind::Collapsed { label } => ("collapsed", Some(label)),
        LinkKind::Shortcut { label } => ("shortcut", Some(label)),
    };
    node = node.prop("md:link_kind", kind);
    if let Some(label) = label {
        node = node.prop("md:link_label", label.clone());
    }
    node
}

fn span_node(mut node: Node, span: &commonmark_fmt::Span) -> Node {
    if *span != commonmark_fmt::Span::NONE {
        node.span = Some(Span {
            start: span.start,
            end: span.end,
        });
    }
    node
}
