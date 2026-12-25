//! `TypstDoc` to `Document`.
//!
//! Source details without a counterpart in the IR go into `typst:*`
//! properties, which [`super::write`] reads back.

use crate::ast::shorthand_char;
use crate::{
    Block, BlockKind, Comment, Image, Inline, InlineKind, LinkForm, RowKind, Severity, Table,
};
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, WarningKind,
};
use rescribe_std::{node, prop};

/// Parse Typst source into a document.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse Typst source with custom options.
pub fn parse_with_options(
    input: &str,
    _options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    let (doc, diagnostics) = crate::parse_str(input);
    let content = Node::new(node::DOCUMENT).children(blocks(&doc.blocks));
    let warnings = diagnostics
        .into_iter()
        .map(|d| {
            FidelityWarning::new(
                match d.severity {
                    Severity::Error => rescribe_core::Severity::Major,
                    _ => rescribe_core::Severity::Minor,
                },
                WarningKind::UnsupportedNode("typst:syntax-error".to_owned()),
                format!("{} at {}..{}", d.message, d.span.start, d.span.end),
            )
        })
        .collect();
    Ok(ConversionResult::with_warnings(
        Document::new().with_content(content),
        warnings,
    ))
}

fn blocks(blocks: &[Block]) -> Vec<Node> {
    let mut out: Vec<Node> = Vec::with_capacity(blocks.len());
    for b in blocks {
        // A label names the element before it.
        if let BlockKind::Label(name) = &b.kind
            && let Some(last) = out.last_mut()
            && matches!(
                last.kind.as_str(),
                node::HEADING | node::FIGURE | node::TABLE
            )
            && last.props.get_str(prop::ID).is_none()
        {
            last.props.set(prop::ID, name.clone());
            continue;
        }
        out.push(block(b));
    }
    out
}

fn inlines(inlines: &[Inline]) -> Vec<Node> {
    inlines.iter().map(inline).collect()
}

/// Inline content that may hold blocks, as blocks if it does.
fn mixed(content: &[Inline]) -> Vec<Node> {
    let is_break = |i: &Inline| matches!(i.kind, InlineKind::Block(_) | InlineKind::Parbreak);
    if !content.iter().any(is_break) {
        return inlines(content);
    }
    let mut out = Vec::new();
    for run in content.split_inclusive(is_break) {
        let (text, end) = match run.split_last() {
            Some((last, text)) if is_break(last) => (text, Some(last)),
            _ => (run, None),
        };
        if !text.is_empty() {
            out.push(Node::new(node::PARAGRAPH).children(inlines(text)));
        }
        if let Some(Inline {
            kind: InlineKind::Block(b),
            ..
        }) = end
        {
            out.push(block(b));
        }
    }
    out
}

fn opt(node: Node, key: &str, value: &Option<String>) -> Node {
    match value {
        Some(value) => node.prop(key, value.clone()),
        None => node,
    }
}

fn raw(kind: &str, source: &str) -> Node {
    Node::new(kind)
        .prop(prop::FORMAT, "typst")
        .prop(prop::CONTENT, source.to_owned())
}

fn image(image: &Image) -> Node {
    let n = Node::new(node::IMAGE).prop(prop::URL, image.url.clone());
    opt(opt(n, prop::ALT, &image.alt), "typst:args", &image.args)
}

fn code(kind: &str, lang: &Option<String>, content: &str, fence: usize) -> Node {
    let n = Node::new(kind).prop(prop::CONTENT, content.to_owned());
    let n = opt(n, prop::LANGUAGE, lang);
    let default = if kind == node::CODE { 1 } else { 3 };
    if fence == default {
        n
    } else {
        n.prop("typst:fence", fence as i64)
    }
}

fn comments(node: Node, comments: &[Comment]) -> Node {
    if comments.is_empty() {
        return node;
    }
    let text: Vec<&str> = comments.iter().map(|c| c.text.as_str()).collect();
    node.prop("typst:trailing-comments", text.join("\n"))
}

fn table(table: &Table) -> Node {
    let rows = table.rows.iter().map(|row| {
        let cell_kind = match row.kind {
            RowKind::Header => node::TABLE_HEADER,
            _ => node::TABLE_CELL,
        };
        let cells = row.cells.iter().map(|cell| {
            let mut n = Node::new(cell_kind).children(mixed(&cell.content));
            if cell.colspan != 1 {
                n = n.prop(prop::COLSPAN, cell.colspan as i64);
            }
            if cell.rowspan != 1 {
                n = n.prop(prop::ROWSPAN, cell.rowspan as i64);
            }
            opt(n, "typst:args", &cell.args)
        });
        let n = Node::new(node::TABLE_ROW).children(cells);
        match row.kind {
            RowKind::Header => n.prop("typst:row", "header"),
            RowKind::Footer => n.prop("typst:row", "footer"),
            RowKind::Body => n,
        }
    });
    let n = Node::new(node::TABLE)
        .prop("columns", table.columns as i64)
        .children(rows);
    opt(
        opt(n, "typst:columns", &table.tracks),
        "typst:args",
        &table.args,
    )
}

fn block(block: &Block) -> Node {
    match &block.kind {
        BlockKind::Paragraph(body) => Node::new(node::PARAGRAPH).children(inlines(body)),
        BlockKind::Heading { level, body } => Node::new(node::HEADING)
            .prop(prop::LEVEL, *level as i64)
            .children(mixed(body)),
        BlockKind::CodeBlock {
            lang,
            content,
            fence,
        } => code(node::CODE_BLOCK, lang, content, *fence),
        BlockKind::List {
            ordered,
            tight,
            items,
        } => {
            let children = items.iter().map(|item| {
                let mut n = Node::new(node::LIST_ITEM).children(blocks(&item.blocks));
                if let Some(number) = item.number {
                    n = match i64::try_from(number) {
                        Ok(number) => n.prop("typst:number", number),
                        Err(_) => n.prop("typst:number", number.to_string()),
                    };
                }
                comments(n, &item.trailing_comments)
            });
            let n = Node::new(node::LIST)
                .prop(prop::ORDERED, *ordered)
                .prop(prop::TIGHT, *tight)
                .children(children);
            match items.first().and_then(|i| i64::try_from(i.number?).ok()) {
                Some(start) => n.prop(prop::START, start),
                None => n,
            }
        }
        BlockKind::DefinitionList { tight, items } => {
            let children = items.iter().flat_map(|item| {
                let desc = Node::new(node::DEFINITION_DESC).children(mixed(&item.desc));
                [
                    Node::new(node::DEFINITION_TERM).children(mixed(&item.term)),
                    comments(desc, &item.trailing_comments),
                ]
            });
            Node::new(node::DEFINITION_LIST)
                .prop(prop::TIGHT, *tight)
                .children(children)
        }
        BlockKind::Quote { args, body } => opt(
            called(
                Node::new(node::BLOCKQUOTE).children(blocks(body)),
                args.is_none(),
            ),
            "typst:args",
            args,
        ),
        BlockKind::Table(t) => table(t),
        BlockKind::Figure(figure) => {
            let mut children = blocks(&figure.body);
            if let Some(caption) = &figure.caption {
                children.push(Node::new(node::CAPTION).children(mixed(caption)));
            }
            let n = Node::new(node::FIGURE).children(children);
            opt(n, "typst:args", &figure.args)
        }
        BlockKind::HorizontalRule => Node::new(node::HORIZONTAL_RULE),
        BlockKind::Image(i) => image(i),
        BlockKind::Call { name, args, body } => opt(
            Node::new(node::DIV)
                .prop("typst:call", name.clone())
                .children(blocks(body)),
            "typst:args",
            args,
        ),
        BlockKind::Label(name) => raw(node::RAW_BLOCK, &format!("<{name}>")),
        BlockKind::Comment(source) | BlockKind::Raw(source) => raw(node::RAW_BLOCK, source),
    }
}

fn math(kind: &str, source: &str) -> Node {
    Node::new(kind)
        .prop("math:source", source.to_owned())
        .prop("math:format", "typst")
}

fn wrap(kind: &str, body: &[Inline]) -> Node {
    Node::new(kind).children(mixed(body))
}

fn text(content: impl Into<String>) -> Node {
    Node::new(node::TEXT).prop(prop::CONTENT, content.into())
}

fn called(node: Node, call: bool) -> Node {
    if call {
        node.prop("typst:function", true)
    } else {
        node
    }
}

/// The node kind a call with arguments has when it has none.
fn call_kind(name: &str) -> &'static str {
    match name {
        "strong" => node::STRONG,
        "emph" => node::EMPHASIS,
        "underline" => node::UNDERLINE,
        "strike" => node::STRIKEOUT,
        "sub" => node::SUBSCRIPT,
        "super" => node::SUPERSCRIPT,
        "smallcaps" => node::SMALL_CAPS,
        "quote" => node::QUOTED,
        _ => node::SPAN,
    }
}

fn inline(inline: &Inline) -> Node {
    match &inline.kind {
        InlineKind::Text(t) => text(t.clone()),
        InlineKind::Strong { call, body } => called(wrap(node::STRONG, body), *call),
        InlineKind::Emph { call, body } => called(wrap(node::EMPHASIS, body), *call),
        InlineKind::Underline(body) => wrap(node::UNDERLINE, body),
        InlineKind::Strike(body) => wrap(node::STRIKEOUT, body),
        InlineKind::Subscript(body) => wrap(node::SUBSCRIPT, body),
        InlineKind::Superscript(body) => wrap(node::SUPERSCRIPT, body),
        InlineKind::SmallCaps(body) => wrap(node::SMALL_CAPS, body),
        InlineKind::Footnote(body) => wrap(node::FOOTNOTE_DEF, body),
        InlineKind::Code {
            lang,
            content,
            fence,
        } => code(node::CODE, lang, content, *fence),
        InlineKind::Link { url, form, body } => {
            let n = Node::new(node::LINK).prop(prop::URL, url.clone());
            match form {
                LinkForm::CallWithBody => n.children(mixed(body)),
                LinkForm::Call => n.prop("typst:link", "call").child(text(url.clone())),
                LinkForm::Bare => n.prop("typst:link", "bare").child(text(url.clone())),
            }
        }
        InlineKind::Image(i) => image(i),
        InlineKind::LineBreak => Node::new(node::LINE_BREAK),
        InlineKind::SoftBreak => Node::new(node::SOFT_BREAK),
        InlineKind::Parbreak => raw(node::RAW_INLINE, "#parbreak()"),
        InlineKind::MathInline(source) => math("math_inline", source),
        InlineKind::MathDisplay(source) => math("math_block", source),
        InlineKind::SmartQuote { double } => {
            text(if *double { "\"" } else { "'" }).prop("typst:smartquote", true)
        }
        InlineKind::Shorthand(source) => {
            let content = shorthand_char(source).map_or(source.clone(), String::from);
            text(content).prop("typst:shorthand", source.clone())
        }
        InlineKind::Ref { target, supplement } => {
            let n = Node::new(node::LINK)
                .prop(prop::URL, format!("#{target}"))
                .prop("typst:ref", target.clone());
            match supplement {
                Some(body) => n.children(mixed(body)),
                None => n,
            }
        }
        InlineKind::Label(name) => Node::new(node::SPAN)
            .prop(prop::ID, name.clone())
            .prop("typst:label", true),
        InlineKind::Call { name, args, body } => {
            let n = wrap(call_kind(name), body).prop("typst:call", name.clone());
            let n = if name == "quote" {
                n.prop(prop::QUOTE_TYPE, "double")
            } else {
                n
            };
            opt(n, "typst:args", args)
        }
        InlineKind::Comment(source) | InlineKind::Raw(source) => raw(node::RAW_INLINE, source),
        InlineKind::Block(b) => block(b),
    }
}

#[cfg(all(test, feature = "writer-builder"))]
mod tests {
    use super::*;

    fn kinds(input: &str) -> Vec<String> {
        let doc = parse(input).unwrap().value;
        doc.content.children[0]
            .children
            .iter()
            .map(|n| n.kind.as_str().to_owned())
            .collect()
    }

    #[test]
    fn inline_kinds() {
        assert_eq!(
            kinds("a *b* _c_ `d` $e$ #sub[f]"),
            [
                "text",
                "strong",
                "text",
                "emphasis",
                "text",
                "code",
                "text",
                "math_inline",
                "text",
                "subscript"
            ]
        );
    }

    #[test]
    fn heading_label_is_its_id() {
        let doc = parse("= A <a>\n\nText").unwrap().value;
        assert_eq!(doc.content.children.len(), 2);
        assert_eq!(doc.content.children[0].props.get_str(prop::ID), Some("a"));
    }

    #[test]
    fn number_over_i64() {
        let input = "18446744073709551615. a\n";
        let doc = parse(input).unwrap().value;
        let written = super::super::emit(&doc).unwrap().value;
        assert_eq!(String::from_utf8(written).unwrap(), input);
    }

    #[test]
    fn deep_nesting() {
        for unit in ["#[", "#emph[", "- ", "*_", "#f(a)[", "#footnote[- "] {
            let doc = parse(&unit.repeat(3000)).unwrap();
            assert_eq!(doc.warnings[0].severity, rescribe_core::Severity::Major);
            // As deep as it gets without being cut off.
            let input = unit.repeat(crate::MAX_NESTING / 3);
            assert!(!parse(&input).unwrap().value.content.children.is_empty());
        }
    }

    #[test]
    fn syntax_errors_are_warnings() {
        assert_eq!(parse("*a").unwrap().warnings.len(), 1);
    }
}
