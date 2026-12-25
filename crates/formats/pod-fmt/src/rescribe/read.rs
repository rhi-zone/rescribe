//! POD to `Document`.

use super::{Sections, anchor};
use crate::link::escape_text;
use crate::{
    Block, Diagnostic, FormatCode, Inline, LinkTarget, PodDoc, Severity, collect_inline_text,
    entity_text,
};
use std::collections::{HashMap, VecDeque};

use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions,
    Severity as Fidelity, Span, WarningKind,
};
use rescribe_format_api::Parse as _;
use rescribe_std::{node, prop};

/// Parse POD markup that is already decoded; its `=encoding` isn't applied.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse POD markup with custom options.
pub fn parse_with_options(
    input: &str,
    _options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    Ok(convert(crate::parse_text(input)))
}

/// Parse POD markup in the encoding that it declares or appears to be in.
pub fn parse_bytes(input: &[u8]) -> Result<ConversionResult<Document>, ParseError> {
    Ok(convert(PodDoc::parse(input)))
}

fn convert((doc, diagnostics): (PodDoc, Vec<Diagnostic>)) -> ConversionResult<Document> {
    let warnings = diagnostics
        .into_iter()
        .map(|d| {
            let severity = match d.severity {
                Severity::Info => Fidelity::Info,
                Severity::Warning => Fidelity::Minor,
                Severity::Error => Fidelity::Major,
            };
            FidelityWarning::new(severity, WarningKind::Simplified(d.code.into()), d.message).at(
                Span {
                    start: d.span.start,
                    end: d.span.end,
                },
            )
        })
        .collect();
    let mut cx = Context {
        warnings,
        ..Default::default()
    };
    cx.assign_ids(&doc.blocks);
    let root = Node::new(node::DOCUMENT).children(blocks(&doc.blocks, &mut cx));
    ConversionResult::with_warnings(Document::new().with_content(root), cx.warnings)
}

#[derive(Default)]
struct Context {
    warnings: Vec<FidelityWarning>,
    /// Ids of the headings and of the terms, in document order.
    headings: VecDeque<String>,
    terms: VecDeque<String>,
    sections: Sections,
}

impl Context {
    fn assign_ids(&mut self, blocks: &[Block]) {
        let mut headings = Vec::new();
        let mut terms = Vec::new();
        collect_sections(blocks, &mut headings, &mut terms);
        let mut taken: HashMap<String, usize> = HashMap::new();
        // Headings first, so that their ids don't depend on the terms.
        for (texts, ids) in [(headings, &mut self.headings), (terms, &mut self.terms)] {
            for text in texts {
                let base = anchor(&text);
                let mut id = base.clone();
                while taken.contains_key(&id) {
                    let count = taken.entry(base.clone()).or_default();
                    *count += 1;
                    id = format!("{base}-{count}");
                }
                taken.insert(id.clone(), 0);
                self.sections.add(&text, &id);
                ids.push_back(id);
            }
        }
    }
}

fn collect_sections(blocks: &[Block], headings: &mut Vec<String>, terms: &mut Vec<String>) {
    for block in blocks {
        match block {
            Block::Heading { inlines, .. } => headings.push(collect_inline_text(inlines)),
            Block::DefinitionList { items, .. } => {
                for item in items {
                    terms.push(collect_inline_text(&item.term));
                    collect_sections(&item.desc, headings, terms);
                }
            }
            Block::List { items, .. } => {
                for item in items {
                    collect_sections(&item.blocks, headings, terms);
                }
            }
            Block::BlockQuote { blocks, .. } | Block::Region { blocks, .. } => {
                collect_sections(blocks, headings, terms);
            }
            _ => {}
        }
    }
}

fn blocks(blocks: &[Block], cx: &mut Context) -> Vec<Node> {
    blocks.iter().map(|b| block(b, cx)).collect()
}

fn block(block: &Block, cx: &mut Context) -> Node {
    match block {
        Block::Heading { level, inlines, .. } => {
            let id = cx.headings.pop_front().unwrap_or_default();
            Node::new(node::HEADING)
                .prop(prop::LEVEL, i64::from(*level))
                .prop(prop::ID, id)
                .children(convert_inlines(inlines, cx))
        }

        Block::Paragraph { inlines, .. } => {
            Node::new(node::PARAGRAPH).children(convert_inlines(inlines, cx))
        }

        Block::CodeBlock { content, .. } => {
            let indent = common_indent(content);
            let stripped: Vec<&str> = content
                .split('\n')
                .map(|line| line.strip_prefix(indent).unwrap_or(line))
                .collect();
            Node::new(node::CODE_BLOCK)
                .prop(prop::CONTENT, stripped.join("\n"))
                .prop("pod:indent", indent)
        }

        Block::List {
            ordered,
            indent,
            items,
            ..
        } => {
            let items = items.iter().enumerate().map(|(i, item)| {
                let mut node = Node::new(node::LIST_ITEM).children(blocks(&item.blocks, cx));
                let expected = if *ordered {
                    format!("{}.", i + 1)
                } else {
                    "*".to_string()
                };
                if item.marker != expected {
                    node = node.prop("pod:marker", item.marker.as_str());
                }
                if item.inline {
                    node = node.prop("pod:inline", true);
                }
                node
            });
            let list = Node::new(node::LIST)
                .prop(prop::ORDERED, *ordered)
                .children(items);
            with_over(list, indent)
        }

        Block::DefinitionList { indent, items, .. } => {
            let mut children = Vec::new();
            for item in items {
                let id = cx.terms.pop_front().unwrap_or_default();
                children.push(
                    Node::new(node::DEFINITION_TERM)
                        .prop(prop::ID, id)
                        .children(convert_inlines(&item.term, cx)),
                );
                children.push(Node::new(node::DEFINITION_DESC).children(blocks(&item.desc, cx)));
            }
            with_over(Node::new(node::DEFINITION_LIST).children(children), indent)
        }

        Block::BlockQuote {
            indent,
            blocks: children,
            ..
        } => with_over(
            Node::new(node::BLOCKQUOTE).children(blocks(children, cx)),
            indent,
        ),

        Block::RawBlock {
            format,
            parameter,
            content,
            ..
        } => with_parameter(
            Node::new(node::RAW_BLOCK)
                .prop(prop::FORMAT, format.as_str())
                .prop(prop::CONTENT, with_newline(content)),
            parameter,
        ),

        Block::ForBlock {
            format, content, ..
        } => Node::new(node::RAW_BLOCK)
            .prop(prop::FORMAT, format.as_str())
            .prop(prop::CONTENT, content.as_str())
            .prop("pod:for", true),

        Block::Region {
            format,
            parameter,
            is_for,
            blocks: children,
            ..
        } => {
            let mut div = Node::new(node::DIV)
                .prop("pod:region", format.as_str())
                .children(blocks(children, cx));
            if *is_for {
                div = div.prop("pod:for", true);
            }
            with_parameter(div, parameter)
        }

        Block::Encoding { encoding, .. } => {
            Node::new("encoding").prop("encoding", encoding.as_str())
        }

        Block::Command { name, text, .. } => Node::new(node::RAW_BLOCK)
            .prop(prop::FORMAT, "pod")
            .prop(prop::CONTENT, format!("={name} {text}").trim_end()),

        Block::NonPod { content, .. } => Node::new(node::RAW_BLOCK)
            .prop(prop::FORMAT, "pod")
            .prop(prop::CONTENT, content.as_str())
            .prop("pod:nonpod", true),
    }
}

/// Raw blocks in a `Document` end with a newline.
fn with_newline(content: &str) -> String {
    if content.is_empty() {
        String::new()
    } else {
        format!("{content}\n")
    }
}

fn with_over(node: Node, indent: &Option<String>) -> Node {
    match indent {
        Some(indent) => node.prop("pod:over", indent.as_str()),
        None => node,
    }
}

fn with_parameter(node: Node, parameter: &str) -> Node {
    if parameter.is_empty() {
        node
    } else {
        node.prop("pod:parameter", parameter)
    }
}

/// The longest whitespace prefix shared by all non-blank lines.
fn common_indent(content: &str) -> &str {
    let mut lines = content.split('\n').filter(|line| !line.trim().is_empty());
    let Some(first) = lines.next() else {
        return "";
    };
    let mut len = first.len() - first.trim_start_matches([' ', '\t']).len();
    for line in lines {
        len = first.as_bytes()[..len]
            .iter()
            .zip(line.as_bytes())
            .take_while(|(a, b)| a == b)
            .count();
    }
    &first[..len]
}

fn convert_inlines(inlines: &[Inline], cx: &mut Context) -> Vec<Node> {
    let mut out = Output::default();
    push_inlines(inlines, &mut out, cx);
    out.finish()
}

fn push_inlines(inlines: &[Inline], out: &mut Output, cx: &mut Context) {
    for inline in inlines {
        push_inline(inline, out, cx);
    }
}

/// Inline nodes under construction, where adjacent text becomes one node.
#[derive(Default)]
struct Output {
    nodes: Vec<Node>,
    text: String,
}

impl Output {
    fn push(&mut self, node: Node) {
        self.end_text();
        self.nodes.push(node);
    }

    fn end_text(&mut self) {
        if !self.text.is_empty() {
            let text = std::mem::take(&mut self.text);
            self.nodes
                .push(Node::new(node::TEXT).prop(prop::CONTENT, text));
        }
    }

    fn finish(mut self) -> Vec<Node> {
        self.end_text();
        self.nodes
    }
}

fn push_inline(inline: &Inline, out: &mut Output, cx: &mut Context) {
    match inline {
        Inline::Text(s, _) => out.text.push_str(s),
        Inline::Entity(name, _) => out.text.push_str(&entity_text(name)),
        Inline::Link { text, target, .. } => {
            let resolved = LinkTarget::parse(target);
            let mut children = convert_inlines(text.as_deref().unwrap_or_default(), cx);
            if children.is_empty() {
                children =
                    vec![Node::new(node::TEXT).prop(prop::CONTENT, resolved.inferred_text())];
            }
            out.push(
                Node::new(node::LINK)
                    .prop(prop::URL, cx.sections.url(&resolved))
                    .prop("pod:target", target.as_str())
                    .children(children),
            );
        }
        Inline::Format {
            code,
            inlines,
            span,
            ..
        } => {
            let container = match code {
                FormatCode::Bold => Node::new(node::STRONG),
                FormatCode::Italic => Node::new(node::EMPHASIS),
                FormatCode::Underline => Node::new(node::UNDERLINE),
                // perlpod: "Typically displayed in italics".
                FormatCode::Filename => Node::new(node::EMPHASIS).prop("pod:format", "filename"),
                FormatCode::NonBreaking => Node::new(node::SPAN).prop("pod:format", "nonbreaking"),
                FormatCode::Code | FormatCode::Index | FormatCode::Null => {
                    let formatted =
                        |i: &Inline| !matches!(i, Inline::Text(..) | Inline::Entity(..));
                    if inlines.iter().any(formatted) {
                        cx.warnings.push(
                            FidelityWarning::new(
                                Fidelity::Minor,
                                WarningKind::FeatureLost("nested formatting".into()),
                                format!("formatting inside {}<> was dropped", code.letter()),
                            )
                            .at(Span {
                                start: span.start,
                                end: span.end,
                            }),
                        );
                    }
                    let content = collect_inline_text(inlines);
                    out.push(match code {
                        FormatCode::Code => Node::new(node::CODE).prop(prop::CONTENT, content),
                        FormatCode::Index => Node::new(node::RAW_INLINE)
                            .prop(prop::FORMAT, "pod")
                            .prop(prop::CONTENT, content)
                            .prop("pod:format", "index"),
                        _ => Node::new(node::RAW_INLINE)
                            .prop(prop::FORMAT, "pod")
                            .prop(prop::CONTENT, format!("Z<{}>", escape_text(&content))),
                    });
                    return;
                }
                FormatCode::Unknown(letter) => {
                    out.text.push_str(&format!("{letter}<"));
                    push_inlines(inlines, out, cx);
                    out.text.push('>');
                    return;
                }
            };
            out.push(container.children(convert_inlines(inlines, cx)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alloc_probe::TOTAL_BYTES;

    /// The kind, id, and URL of every node that has either.
    fn anchors(doc: &Document) -> Vec<String> {
        let mut out = Vec::new();
        let mut todo = vec![&doc.content];
        while let Some(node) = todo.pop() {
            out.extend(node.props.get_str(prop::ID).map(str::to_string));
            out.extend(node.props.get_str(prop::URL).map(str::to_string));
            todo.extend(node.children.iter().rev());
        }
        out
    }

    #[test]
    fn same_page_links_reach_their_section() {
        let doc = parse_str(
            "=pod\n\nL</C++> L</$E<sol>> L</new> L</none>\n\n\
             =over\n\n=item new\n\n=item c\n\n=back\n\n=head2 C\n\n=head2 C++\n\n=head2 $/\n",
        );
        assert_eq!(
            anchors(&doc),
            [
                "#c-1", "#section", "#new", "#none", "new", "c-2", "c", "c-1", "section"
            ]
        );
    }

    #[test]
    fn index_entries_are_not_part_of_the_section() {
        let doc = parse_str(
            "=pod\n\nL</$E<sol>> L</a b>\n\n=over\n\n=item $\"\n\n=item $/\nX<$/>\n\n\
             =item a X<y> b\n\n=back\n",
        );
        assert_eq!(
            anchors(&doc),
            ["#section-1", "#a--b", "section", "section-1", "a--b"]
        );
    }

    #[test]
    fn joining_text_is_linear() {
        fn allocated(escapes: usize) -> usize {
            let mut inlines = Vec::new();
            for _ in 0..escapes {
                inlines.push(Inline::Entity("lt".into(), crate::Span::NONE));
                inlines.push(Inline::Text("x".into(), crate::Span::NONE));
            }
            let before = TOTAL_BYTES.with(|t| t.get());
            let nodes = convert_inlines(&inlines, &mut Context::default());
            assert_eq!(nodes.len(), 1);
            TOTAL_BYTES.with(|t| t.get()) - before
        }
        assert!(allocated(4096) < 3 * allocated(2048));
    }

    #[test]
    fn unexpected_markers_stay_in_the_text() {
        let doc = parse_str("=over\n\n=item * a\n\n=item 404\n\nb\n\n=back\n");
        let item = &doc.content.children[0].children[1];
        let text = &item.children[0].children[0];
        assert_eq!(text.props.get_str(prop::CONTENT), Some("404"));
    }

    #[test]
    fn decoded_input_ignores_the_declared_encoding() {
        for name in ["latin1", "shift_jis"] {
            let doc = parse_str(&format!("=encoding {name}\n\n\u{e9}\n"));
            let text = &doc.content.children[1].children[0];
            assert_eq!(text.props.get_str(prop::CONTENT), Some("\u{e9}"));
        }
        let doc = parse_bytes(b"=encoding latin1\n\n\xC3\xA9\n")
            .unwrap()
            .value;
        let text = &doc.content.children[1].children[0];
        assert_eq!(text.props.get_str(prop::CONTENT), Some("\u{c3}\u{a9}"));
    }

    #[test]
    fn formatting_dropped_from_literal_codes_warns() {
        for input in ["C<a B<b>>", "X<a B<b>>", "Z<a B<b>>"] {
            let result = parse(&format!("=pod\n\n{input}\n")).unwrap();
            assert_eq!(result.warnings.len(), 1, "{input}");
        }
        let doc = parse_str("=pod\n\nZ<< a > b >>\n");
        let raw = &doc.content.children[0].children[0];
        assert_eq!(raw.props.get_str(prop::CONTENT), Some("Z<a E<gt> b>"));
    }

    fn parse_str(input: &str) -> Document {
        parse(input).unwrap().value
    }

    #[test]
    fn test_parse_heading() {
        let doc = parse_str("=head1 NAME\n");
        assert_eq!(doc.content.children.len(), 1);
        assert_eq!(doc.content.children[0].kind.as_str(), node::HEADING);
        assert_eq!(doc.content.children[0].props.get_int(prop::LEVEL), Some(1));
    }

    #[test]
    fn test_parse_heading_level2() {
        let doc = parse_str("=head2 DESCRIPTION\n");
        assert_eq!(doc.content.children[0].props.get_int(prop::LEVEL), Some(2));
    }

    #[test]
    fn test_parse_paragraph() {
        let doc = parse_str("=pod\n\nThis is a paragraph.\n");
        assert_eq!(doc.content.children.len(), 1);
        assert_eq!(doc.content.children[0].kind.as_str(), node::PARAGRAPH);
    }

    #[test]
    fn test_parse_bold() {
        let doc = parse_str("=pod\n\nThis is B<bold> text.\n");
        let para = &doc.content.children[0];
        assert!(
            para.children
                .iter()
                .any(|n| n.kind.as_str() == node::STRONG)
        );
    }

    #[test]
    fn test_parse_italic() {
        let doc = parse_str("=pod\n\nThis is I<italic> text.\n");
        let para = &doc.content.children[0];
        assert!(
            para.children
                .iter()
                .any(|n| n.kind.as_str() == node::EMPHASIS)
        );
    }

    #[test]
    fn test_parse_code() {
        let doc = parse_str("=pod\n\nUse C<my $var> here.\n");
        let para = &doc.content.children[0];
        assert!(para.children.iter().any(|n| n.kind.as_str() == node::CODE));
    }

    #[test]
    fn test_parse_link() {
        let doc = parse_str("=pod\n\nSee L<perlpod> for details.\n");
        let para = &doc.content.children[0];
        assert!(para.children.iter().any(|n| n.kind.as_str() == node::LINK));
    }

    #[test]
    fn test_parse_verbatim() {
        let doc = parse_str("=pod\n\n    print \"Hello\";\n");
        assert_eq!(doc.content.children.len(), 1);
        assert_eq!(doc.content.children[0].kind.as_str(), node::CODE_BLOCK);
    }

    #[test]
    fn test_parse_list() {
        let doc = parse_str("=over\n\n=item * First\n\n=item * Second\n\n=back\n");
        let list = &doc.content.children[0];
        assert_eq!(list.kind.as_str(), node::LIST);
        assert_eq!(list.children.len(), 2);
    }

    #[test]
    fn test_parse_escape() {
        let doc = parse_str("=pod\n\nE<lt>tag E<gt>\n");
        let para = &doc.content.children[0];
        let text = para.children[0].props.get_str(prop::CONTENT).unwrap_or("");
        assert!(text.contains('<'));
        assert!(text.contains('>'));
    }

    #[test]
    fn test_parse_double_brackets() {
        let doc = parse_str("=pod\n\nC<< $a <=> $b >>\n");
        let para = &doc.content.children[0];
        let code = para.children.iter().find(|n| n.kind.as_str() == node::CODE);
        assert!(code.is_some());
        let content = code.unwrap().props.get_str(prop::CONTENT).unwrap_or("");
        assert!(content.contains("<=>"));
    }
}
