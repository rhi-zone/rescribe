//! HTML emitter: converts an `HtmlDoc` AST back to HTML5.

use crate::ast::*;
use crate::markup::{Serializer, escaped};

/// Options for HTML emission.
#[derive(Clone, Debug, Default)]
pub struct EmitOptions {
    /// If true, add newlines and indentation for block-level elements.
    pub pretty: bool,
}

/// Emit an `HtmlDoc` as HTML bytes.
pub(crate) fn emit(doc: &HtmlDoc) -> Vec<u8> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit an `HtmlDoc` as HTML bytes with options.
pub fn emit_with_options(doc: &HtmlDoc, options: &EmitOptions) -> Vec<u8> {
    emit_fragment_with_options(&doc.nodes, options)
}

/// Emit a bare fragment (a slice of nodes with no surrounding document) as
/// HTML bytes. Useful for serializing a subtree in isolation — e.g. to
/// capture a foreign-namespace element (`<math>`, `<svg>`) verbatim for
/// raw preservation by a downstream consumer.
pub fn emit_fragment(nodes: &[Node]) -> Vec<u8> {
    emit_fragment_with_options(nodes, &EmitOptions::default())
}

/// Emit a bare fragment with options. See [`emit_fragment`].
pub fn emit_fragment_with_options(nodes: &[Node], options: &EmitOptions) -> Vec<u8> {
    let mut out = Serializer::new(Vec::new());
    let mut indent = 0;
    let mut steps: Vec<Step<'_>> = nodes.iter().rev().map(Step::Node).collect();
    while let Some(step) = steps.pop() {
        match step {
            Step::Node(Node::Doctype {
                name,
                public_id,
                system_id,
                ..
            }) => out.doctype(name, public_id, system_id),
            Step::Node(Node::Element {
                tag,
                attrs,
                children,
                self_closing,
                ..
            }) => {
                let on_own_line = options.pretty && !out.preserves_space() && is_block_element(tag);
                if on_own_line {
                    out.newline(indent);
                }
                out.start(tag, attrs, *self_closing && children.is_empty());
                let indents = children
                    .iter()
                    .any(|c| matches!(c, Node::Element { tag, .. } if is_block_element(tag)));
                indent += usize::from(indents);
                steps.push(Step::End {
                    tag,
                    indents,
                    on_own_line: on_own_line && indents && !out.preserves_space(),
                });
                steps.extend(children.iter().rev().map(Step::Node));
            }
            Step::End {
                tag,
                indents,
                on_own_line,
            } => {
                indent -= usize::from(indents);
                if on_own_line {
                    out.newline(indent);
                }
                out.end(tag);
            }
            Step::Node(Node::Text { content, .. }) => out.text(content),
            Step::Node(Node::Comment { content, .. }) => out.comment(content),
            Step::Node(Node::Raw { content, .. }) => out.raw(content),
        }
    }
    out.into_inner()
}

enum Step<'a> {
    Node(&'a Node),
    End {
        tag: &'a str,
        indents: bool,
        on_own_line: bool,
    },
}

/// Check if a tag is a block-level element (for pretty-printing).
fn is_block_element(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "body"
            | "dd"
            | "details"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "head"
            | "header"
            | "hr"
            | "html"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "tr"
            | "ul"
    )
}

/// Escape HTML special characters in text content.
pub fn escape_html(text: &str) -> String {
    escaped(text, false)
}

/// Escape HTML special characters in attribute values.
pub fn escape_attr(text: &str) -> String {
    escaped(text, true)
}
