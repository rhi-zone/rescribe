//! `Document` to POD.

use super::{Sections, section_name};
use crate::parse::parse_inline;
use crate::{
    Block, DefinitionItem, FormatCode, Inline, LinkTarget, ListItem, PodDoc, Span,
    collect_inline_text,
};
use std::collections::HashMap;

use rescribe_core::{
    ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, Severity,
    WarningKind,
};
use rescribe_format_api::{Emit as _, Parse as _};
use rescribe_std::{node, prop};

/// Emit a document as POD markup.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document as POD markup with custom options.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut cx = Context::default();
    for (key, _) in doc.metadata.iter() {
        cx.lost_property(key, "POD has no document metadata");
    }
    cx.collect_sections(&doc.content);
    let pod = PodDoc {
        blocks: blocks(&doc.content.children, &mut cx),
        span: Span::NONE,
    };
    let (bytes, changed) = crate::emit::build_reporting(&pod);
    for name in changed {
        cx.lost_property(
            "encoding",
            &format!("=encoding {name} would have been false and was left out or replaced by utf8"),
        );
    }
    Ok(ConversionResult::with_warnings(bytes, cx.warnings))
}

#[derive(Default)]
struct Context {
    warnings: Vec<FidelityWarning>,
    /// The text of each heading and definition term, by id.
    texts: HashMap<String, String>,
    sections: Sections,
}

impl Context {
    fn warn(&mut self, kind: WarningKind, message: impl Into<String>) {
        self.warnings
            .push(FidelityWarning::new(Severity::Minor, kind, message));
    }

    fn lost_property(&mut self, name: &str, message: &str) {
        self.warn(WarningKind::UnsupportedProperty(name.into()), message);
    }

    fn collect_sections(&mut self, root: &Node) {
        for kind in [node::HEADING, node::DEFINITION_TERM] {
            let mut todo = vec![root];
            while let Some(node) = todo.pop() {
                if node.kind.as_str() == kind
                    && let Some(id) = node.props.get_str(prop::ID)
                {
                    let text = plain_text(node);
                    self.sections.add(&text, id);
                    self.texts.entry(id.to_string()).or_insert(text);
                }
                todo.extend(node.children.iter().rev());
            }
        }
    }

    /// The link target for `url`. `source` is the target that a POD link had,
    /// which is used as long as it is still read as this URL.
    fn target(&mut self, url: &str, source: Option<&str>) -> String {
        let is_same = |target: &str| self.sections.url(&LinkTarget::parse(target)) == url;
        if let Some(source) = source
            && is_same(source)
        {
            return source.to_string();
        }
        let fragment = url.strip_prefix('#');
        let text = fragment.and_then(|id| self.texts.get(id));
        let target = match text.map(String::as_str).or(fragment) {
            Some(section) => LinkTarget::escape(&format!("/{section}")),
            None => LinkTarget::escape(url),
        };
        if is_same(&target) {
            return target;
        }
        if text.is_none() {
            return LinkTarget::escape_name(url);
        }
        self.warn(
            WarningKind::Simplified(node::LINK.into()),
            format!("{url} is written as a link to the first section with the same text"),
        );
        target
    }
}

/// The text of a node, spaced as a POD parser would report it.
fn plain_text(node: &Node) -> String {
    let mut text = String::new();
    let mut todo = vec![node];
    while let Some(node) = todo.pop() {
        match node.kind.as_str() {
            node::TEXT | node::CODE => {
                text.push_str(node.props.get_str(prop::CONTENT).unwrap_or_default());
            }
            node::SOFT_BREAK | node::LINE_BREAK => text.push(' '),
            _ => todo.extend(node.children.iter().rev()),
        }
    }
    section_name(&text)
}

fn unsupported(node: &Node, cx: &mut Context, fallback: &str) {
    let kind = node.kind.as_str();
    cx.warn(
        WarningKind::UnsupportedNode(kind.into()),
        format!("POD has no {kind}; {fallback}"),
    );
}

fn string(node: &Node, key: &str) -> String {
    node.props.get_str(key).unwrap_or("").to_string()
}

fn is_inline(node: &Node) -> bool {
    matches!(
        node.kind.as_str(),
        node::TEXT
            | node::STRONG
            | node::EMPHASIS
            | node::UNDERLINE
            | node::STRIKEOUT
            | node::SUBSCRIPT
            | node::SUPERSCRIPT
            | node::SMALL_CAPS
            | node::ALL_CAPS
            | node::HIDDEN
            | node::QUOTED
            | node::CITE
            | node::CODE
            | node::LINK
            | node::IMAGE
            | node::SPAN
            | node::LINE_BREAK
            | node::SOFT_BREAK
            | node::RAW_INLINE
            | node::FOOTNOTE_REF
            | "math_inline"
    )
}

/// Convert blocks, wrapping each run of bare inline nodes in a paragraph.
fn blocks(nodes: &[Node], cx: &mut Context) -> Vec<Block> {
    let mut out = Vec::new();
    for run in nodes.chunk_by(|a, b| is_inline(a) && is_inline(b)) {
        if is_inline(&run[0]) {
            out.push(paragraph(inlines(run, cx)));
        } else {
            block(&run[0], &mut out, cx);
        }
    }
    out
}

fn paragraph(inlines: Vec<Inline>) -> Block {
    Block::Paragraph {
        inlines,
        span: Span::NONE,
    }
}

fn block(node: &Node, out: &mut Vec<Block>, cx: &mut Context) {
    let span = Span::NONE;
    let indent = node.props.get_str("pod:over").map(str::to_string);
    out.push(match node.kind.as_str() {
        node::HEADING => Block::Heading {
            level: node.props.get_int(prop::LEVEL).unwrap_or(1).clamp(1, 6) as u32,
            inlines: inlines(&node.children, cx),
            span,
        },
        node::PARAGRAPH => paragraph(inlines(&node.children, cx)),
        node::CODE_BLOCK => {
            let indent = node.props.get_str("pod:indent").unwrap_or("    ");
            let content = string(node, prop::CONTENT);
            let content = content.strip_suffix('\n').unwrap_or(&content);
            let trimmed = trim_blank_lines(content);
            if trimmed.len() != content.len() || trimmed.is_empty() {
                cx.warn(
                    WarningKind::Simplified(node::CODE_BLOCK.into()),
                    "POD verbatim blocks can't start or end with blank lines",
                );
            }
            if trimmed.is_empty() {
                return;
            }
            let lines: Vec<String> = trimmed
                .split('\n')
                .map(|line| match line {
                    "" => String::new(),
                    line => format!("{indent}{line}"),
                })
                .collect();
            if node.props.contains(prop::LANGUAGE) {
                cx.lost_property(prop::LANGUAGE, "POD verbatim blocks have no language");
            }
            Block::CodeBlock {
                content: lines.join("\n"),
                span,
            }
        }
        node::LIST => {
            let ordered = node.props.get_bool(prop::ORDERED).unwrap_or(false);
            if ordered
                && node
                    .props
                    .get_int(prop::START)
                    .is_some_and(|start| start != 1)
            {
                cx.lost_property(prop::START, "POD numbering starts at 1");
            }
            let items = node.children.iter().enumerate().map(|(i, item)| ListItem {
                marker: match item.props.get_str("pod:marker") {
                    Some(marker) => marker.to_string(),
                    None if ordered => format!("{}.", i + 1),
                    None => "*".to_string(),
                },
                inline: item.props.get_bool("pod:inline").unwrap_or(false),
                blocks: blocks(&item.children, cx),
                span,
            });
            Block::List {
                ordered,
                indent,
                items: items.collect(),
                span,
            }
        }
        node::DEFINITION_LIST => {
            let mut items: Vec<DefinitionItem> = Vec::new();
            for child in &node.children {
                let is_term = child.kind.as_str() == node::DEFINITION_TERM;
                if is_term || items.is_empty() {
                    items.push(DefinitionItem {
                        term: Vec::new(),
                        desc: Vec::new(),
                        span,
                    });
                }
                if let Some(item) = items.last_mut() {
                    if is_term {
                        item.term = inlines(&child.children, cx);
                    } else {
                        item.desc.extend(blocks(&child.children, cx));
                    }
                }
            }
            Block::DefinitionList {
                indent,
                items,
                span,
            }
        }
        node::BLOCKQUOTE => Block::BlockQuote {
            indent,
            blocks: blocks(&node.children, cx),
            span,
        },
        node::DIV if node.props.contains("pod:region") => Block::Region {
            format: string(node, "pod:region"),
            parameter: string(node, "pod:parameter"),
            is_for: node.props.get_bool("pod:for").unwrap_or(false),
            blocks: blocks(&node.children, cx),
            span,
        },
        node::RAW_BLOCK => {
            let content = string(node, prop::CONTENT);
            let format = string(node, prop::FORMAT);
            if node.props.get_bool("pod:nonpod").unwrap_or(false) {
                Block::NonPod { content, span }
            } else if let Some(command) = content.strip_prefix('=').filter(|_| format == "pod") {
                let (name, text) = command
                    .split_once(char::is_whitespace)
                    .unwrap_or((command, ""));
                Block::Command {
                    name: name.to_string(),
                    text: text.to_string(),
                    span,
                }
            } else {
                let content = trim_blank_lines(&content).to_string();
                if format.is_empty() {
                    cx.lost_property(prop::FORMAT, "raw block without a format, named \"text\"");
                }
                let raw = if node.props.get_bool("pod:for").unwrap_or(false) {
                    Block::ForBlock {
                        format,
                        content,
                        span,
                    }
                } else {
                    Block::RawBlock {
                        format,
                        parameter: string(node, "pod:parameter"),
                        content,
                        span,
                    }
                };
                if !reads_back(&raw) {
                    cx.warn(
                        WarningKind::Simplified(node::RAW_BLOCK.into()),
                        "lines that POD would take for commands were indented",
                    );
                }
                raw
            }
        }
        "encoding" => Block::Encoding {
            encoding: string(node, "encoding"),
            span,
        },
        node::TABLE_ROW => {
            let mut row = Vec::new();
            for (i, cell) in node.children.iter().enumerate() {
                if i > 0 {
                    row.push(Inline::Text(" | ".into(), span));
                }
                row.extend(inlines(&cell.children, cx));
            }
            paragraph(row)
        }
        _ => {
            if node.kind.as_str() != node::DIV || node.props.iter().next().is_some() {
                unsupported(node, cx, "only its content was written");
            }
            if let Some(content) = node.props.get_str(prop::CONTENT) {
                out.push(paragraph(vec![Inline::Text(content.into(), span)]));
            }
            out.extend(blocks(&node.children, cx));
            return;
        }
    });
}

fn inlines(nodes: &[Node], cx: &mut Context) -> Vec<Inline> {
    let mut out = Vec::new();
    for node in nodes {
        inline(node, &mut out, cx);
    }
    out
}

fn format(code: FormatCode, inlines: Vec<Inline>) -> Inline {
    Inline::Format {
        code,
        brackets: 1,
        inlines,
        span: Span::NONE,
    }
}

/// Whether raw data containing `=` survives being parsed again.
fn reads_back(raw: &Block) -> bool {
    let (Block::RawBlock { content, .. } | Block::ForBlock { content, .. }) = raw else {
        return true;
    };
    if !content.split('\n').any(|line| line.starts_with('=')) {
        return true;
    }
    let doc = PodDoc {
        blocks: vec![raw.clone()],
        span: Span::NONE,
    };
    let (reread, _) = PodDoc::parse(&doc.emit());
    matches!(
        reread.blocks.as_slice(),
        [Block::RawBlock { content: c, .. } | Block::ForBlock { content: c, .. }] if c == content
    )
}

/// `s` without the blank lines around it.
fn trim_blank_lines(s: &str) -> &str {
    let is_space = |c| matches!(c, ' ' | '\t' | '\n' | '\r');
    let end = s.trim_end_matches(is_space).len();
    let text = s.trim_start_matches(is_space).len();
    let start = s[..s.len() - text].rfind('\n').map_or(0, |i| i + 1);
    s.get(start..end).unwrap_or("")
}

/// A code with literal content, delimited by more brackets than the content has
/// in a row.
fn literal(code: FormatCode, content: String) -> Inline {
    let brackets = if content.contains(['<', '>']) {
        let longest = content.split(|c| c != '>').map(str::len).max();
        longest.unwrap_or(0).max(1) + 1
    } else {
        1
    };
    Inline::Format {
        code,
        brackets,
        inlines: vec![Inline::Text(content, Span::NONE)],
        span: Span::NONE,
    }
}

fn link(target: String, text: Vec<Inline>) -> Inline {
    let inferred = LinkTarget::parse(&target).inferred_text();
    let plain = text.iter().all(|i| matches!(i, Inline::Text(..)));
    let implied = plain && collect_inline_text(&text) == inferred;
    Inline::Link {
        text: (!implied && !text.is_empty()).then_some(text),
        target,
        brackets: 1,
        span: Span::NONE,
    }
}

fn inline(node: &Node, out: &mut Vec<Inline>, cx: &mut Context) {
    let text = |s: String| Inline::Text(s, Span::NONE);
    let pod_format = node.props.get_str("pod:format");
    let code = match node.kind.as_str() {
        node::STRONG => FormatCode::Bold,
        node::EMPHASIS if pod_format == Some("filename") => FormatCode::Filename,
        node::EMPHASIS => FormatCode::Italic,
        node::UNDERLINE => FormatCode::Underline,
        node::SPAN if pod_format == Some("nonbreaking") => FormatCode::NonBreaking,
        node::TEXT => return out.push(text(string(node, prop::CONTENT))),
        node::CODE => return out.push(literal(FormatCode::Code, string(node, prop::CONTENT))),
        node::LINK => {
            let children = inlines(&node.children, cx);
            let target = cx.target(&string(node, prop::URL), node.props.get_str("pod:target"));
            return out.push(link(target, children));
        }
        node::IMAGE => {
            unsupported(node, cx, "written as a link");
            let alt = string(node, prop::ALT);
            let alt = if alt.is_empty() { "image".into() } else { alt };
            let target = cx.target(&string(node, prop::URL), None);
            return out.push(link(target, vec![text(alt)]));
        }
        node::SOFT_BREAK => return out.push(text(" ".into())),
        node::LINE_BREAK => {
            unsupported(node, cx, "written as a space");
            return out.push(text(" ".into()));
        }
        node::RAW_INLINE if pod_format == Some("index") => {
            return out.push(literal(FormatCode::Index, string(node, prop::CONTENT)));
        }
        node::RAW_INLINE if node.props.get_str(prop::FORMAT) == Some("pod") => {
            return out.extend(parse_inline(&string(node, prop::CONTENT)));
        }
        _ => {
            if node.kind.as_str() != node::SPAN || node.props.iter().next().is_some() {
                unsupported(node, cx, "only its content was written");
            }
            if let Some(content) = node.props.get_str(prop::CONTENT) {
                out.push(text(content.to_string()));
            }
            return out.extend(inlines(&node.children, cx));
        }
    };
    out.push(format(code, inlines(&node.children, cx)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use rescribe_std::builder::*;

    fn emit_str(doc: &Document) -> String {
        let result = emit(doc).unwrap();
        String::from_utf8(result.value).unwrap()
    }

    #[test]
    fn test_emit_heading() {
        let doc = doc(|d| d.heading(1, |h| h.text("NAME")));
        let output = emit_str(&doc);
        assert!(output.contains("=head1 NAME"));
    }

    #[test]
    fn test_emit_heading_level2() {
        let doc = doc(|d| d.heading(2, |h| h.text("DESCRIPTION")));
        let output = emit_str(&doc);
        assert!(output.contains("=head2 DESCRIPTION"));
    }

    #[test]
    fn test_emit_paragraph() {
        let doc = doc(|d| d.para(|p| p.text("Hello, world!")));
        let output = emit_str(&doc);
        assert!(output.contains("Hello, world!"));
    }

    #[test]
    fn test_emit_bold() {
        let doc = doc(|d| d.para(|p| p.strong(|s| s.text("bold"))));
        let output = emit_str(&doc);
        assert!(output.contains("B<bold>"));
    }

    #[test]
    fn test_emit_italic() {
        let doc = doc(|d| d.para(|p| p.em(|e| e.text("italic"))));
        let output = emit_str(&doc);
        assert!(output.contains("I<italic>"));
    }

    #[test]
    fn test_emit_code() {
        let doc = doc(|d| d.para(|p| p.code("$var")));
        let output = emit_str(&doc);
        assert!(output.contains("C<$var>"));
    }

    #[test]
    fn test_emit_code_with_angle_brackets() {
        let doc = doc(|d| d.para(|p| p.code("$a <=> $b")));
        let output = emit_str(&doc);
        assert!(output.contains("C<< $a <=> $b >>"));
    }

    #[test]
    fn test_emit_link() {
        let doc = doc(|d| d.para(|p| p.link("perlpod", |l| l.text("perlpod"))));
        let output = emit_str(&doc);
        assert!(output.contains("L<perlpod>"));
    }

    #[test]
    fn test_emit_link_with_label() {
        let doc = doc(|d| d.para(|p| p.link("perlpod", |l| l.text("documentation"))));
        let output = emit_str(&doc);
        assert!(output.contains("L<documentation|perlpod>"));
    }

    #[test]
    fn test_emit_unordered_list() {
        let doc = doc(|d| d.bullet_list(|l| l.item(|i| i.text("one")).item(|i| i.text("two"))));
        let output = emit_str(&doc);
        assert!(output.contains("=over"));
        assert!(output.contains("=item *"));
        assert!(output.contains("one"));
        assert!(output.contains("two"));
        assert!(output.contains("=back"));
    }

    #[test]
    fn test_emit_ordered_list() {
        let doc =
            doc(|d| d.ordered_list(|l| l.item(|i| i.text("first")).item(|i| i.text("second"))));
        let output = emit_str(&doc);
        assert!(output.contains("=item 1."));
        assert!(output.contains("=item 2."));
    }

    #[test]
    fn test_emit_code_block() {
        let doc = doc(|d| d.code_block("print 'Hello';"));
        let output = emit_str(&doc);
        assert!(output.contains("    print 'Hello';"));
    }

    fn emit_node(node: Node) -> (String, Vec<FidelityWarning>) {
        let root = Node::new(node::DOCUMENT).child(node);
        let result = emit(&Document::new().with_content(root)).unwrap();
        (String::from_utf8(result.value).unwrap(), result.warnings)
    }

    fn raw(format: &str, content: &str) -> Node {
        Node::new(node::RAW_BLOCK)
            .prop(prop::FORMAT, format)
            .prop(prop::CONTENT, content)
    }

    #[test]
    fn raw_data_stays_in_its_region() {
        for content in ["a\n\n=end html\n\nb\n", "a\n=cut\nb\n", "=pod\n\nb\n"] {
            let (output, warnings) = emit_node(raw("html", content));
            assert_eq!(warnings.len(), 1, "{content}");
            let (doc, _) = PodDoc::parse(output.as_bytes());
            assert!(
                matches!(doc.blocks.as_slice(), [Block::RawBlock { .. }]),
                "{output}"
            );
        }
        let (output, warnings) = emit_node(raw("", "a\n"));
        assert!(output.contains("=begin text\n\na\n\n=end text\n"));
        assert_eq!(warnings.len(), 1);
        assert!(emit_node(raw("html", "<p>\n")).1.is_empty());
    }

    #[test]
    fn what_pod_cannot_hold_warns() {
        let list = Node::new(node::LIST)
            .prop(prop::ORDERED, true)
            .prop(prop::START, 5)
            .child(Node::new(node::LIST_ITEM));
        assert_eq!(emit_node(list).1.len(), 1);
        let code = |s: &str| Node::new(node::CODE_BLOCK).prop(prop::CONTENT, s);
        assert_eq!(emit_node(code("")).1.len(), 1);
        assert_eq!(emit_node(code("\n\nx\n")).1.len(), 1);
        assert_eq!(emit_node(code("  x\n")).1.len(), 0);

        let mut doc = doc(|d| d.para(|p| p.text("x")));
        doc.metadata.set("title", "T");
        assert_eq!(emit(&doc).unwrap().warnings.len(), 1);
    }

    #[test]
    fn text_like_commands_and_markers_reads_back() {
        let text = |s: &str| Node::new(node::TEXT).prop(prop::CONTENT, s);
        for s in ["=ab", "=cut", "=cutab", " x"] {
            let para = Node::new(node::PARAGRAPH).child(text(s));
            let item = Node::new(node::LIST_ITEM).child(para.clone());
            let list = Node::new(node::LIST).prop(prop::ORDERED, false).child(item);
            let quote = Node::new(node::BLOCKQUOTE).child(para.clone());
            for node in [para, list, quote] {
                let read = crate::rescribe::parse(&emit_node(node).0).unwrap().value;
                let mut read = &read.content;
                while let [only] = read.children.as_slice() {
                    read = only;
                }
                assert_eq!(read.props.get_str(prop::CONTENT), Some(s));
            }
        }
        for s in ["1.", "*", "* x"] {
            let term = Node::new(node::DEFINITION_TERM).child(text(s));
            let list = Node::new(node::DEFINITION_LIST).child(term);
            let read = crate::rescribe::parse(&emit_node(list).0).unwrap().value;
            let list = &read.content.children[0];
            assert_eq!(list.kind.as_str(), node::DEFINITION_LIST);
            let text = &list.children[0].children[0];
            assert_eq!(text.props.get_str(prop::CONTENT), Some(s));
        }
    }

    #[test]
    fn null_codes_in_the_input_survive() {
        let doc = crate::rescribe::parse("=pod\n\nZ<>=ab Z<>\n")
            .unwrap()
            .value;
        assert_eq!(emit_str(&doc), "=pod\n\nZ<>=ab Z<>\n\n=cut\n");
    }

    #[test]
    fn urls_survive() {
        for url in [
            "my file.html",
            "http://x/a b",
            "#frag",
            "#Frag",
            "#",
            "perlpod/a b",
            "/docs/x.html",
            "/a b/c",
            "//host/x",
        ] {
            let doc = doc(|d| d.para(|p| p.link(url, |l| l.text("t"))));
            let read = crate::rescribe::parse(&emit_str(&doc)).unwrap().value;
            let link = &read.content.children[0].children[0];
            assert_eq!(link.props.get_str(prop::URL), Some(url));
        }
    }

    #[test]
    fn section_links_name_the_heading() {
        let input = "=head2 C\n\n=head2 C++\n\nL<x|/C++>\n\n=cut\n";
        let mut doc = crate::rescribe::parse(input).unwrap().value;
        assert!(emit_str(&doc).contains("L<x|/C++>"));
        let link = &mut doc.content.children[2].children[0];
        link.props.set(prop::URL, "#c");
        assert!(emit_str(&doc).contains("L<x|/C>"));
    }

    #[test]
    fn link_sources_survive() {
        for input in [
            "=pod\n\n=head2 Prebuilt methods:\n\nL</Prebuilt methods>\n\n=cut\n",
            "=pod\n\n=over\n\n=item $\"\n\n=item $/ X<$/>\n\n=back\n\nL</$E<sol>>\n\n=cut\n",
            "=pod\n\n=head1 A\n\nL</none> L<x|/\"A\">\n\n=cut\n",
        ] {
            let doc = crate::rescribe::parse(input).unwrap().value;
            assert_eq!(emit_str(&doc), input);
        }
    }

    #[test]
    fn a_link_to_a_repeated_heading_warns() {
        let input = "=head2 A\n\n=head2 A\n\nL<x|/A>\n";
        let mut doc = crate::rescribe::parse(input).unwrap().value;
        assert!(emit(&doc).unwrap().warnings.is_empty());
        let link = &mut doc.content.children[2].children[0];
        link.props.set(prop::URL, "#a-1");
        assert_eq!(emit(&doc).unwrap().warnings.len(), 1);
    }

    #[test]
    fn a_declaration_left_out_warns() {
        let encoding = |name: &str| Node::new("encoding").prop("encoding", name);
        let para =
            Node::new(node::PARAGRAPH).child(Node::new(node::TEXT).prop(prop::CONTENT, "\u{e9}"));
        for (children, warnings) in [
            (vec![para.clone(), encoding("latin1")], 1),
            (vec![encoding("latin1"), encoding("cp1251")], 1),
            (vec![encoding("latin1"), para], 0),
        ] {
            let root = Node::new(node::DOCUMENT).children(children);
            let result = emit(&Document::new().with_content(root)).unwrap();
            assert_eq!(result.warnings.len(), warnings);
        }
    }

    #[test]
    fn output_matches_the_declared_encoding() {
        let parse = |s: &str| crate::rescribe::parse(s).unwrap().value;
        let bytes = emit(&parse("=encoding latin1\n\n\u{e9}\n")).unwrap().value;
        assert_eq!(bytes, b"=pod\n\n=encoding latin1\n\n\xE9\n\n=cut\n");
        let output = emit_str(&parse("=encoding big5\n\n\u{e9}\n"));
        assert_eq!(output, "=pod\n\n=encoding utf8\n\n\u{e9}\n\n=cut\n");
    }

    #[test]
    fn test_emit_pod_cut() {
        let doc = doc(|d| d.para(|p| p.text("Content")));
        let output = emit_str(&doc);
        assert!(output.starts_with("=pod"));
        assert!(output.ends_with("=cut\n"));
    }
}
