//! The content of a field: `<style>` runs on one side, inline nodes on the
//! other.

use crate::node::{Visitor, walk};
use crate::{Element, LeafKind, OwnedAttrs, XmlNode};
use rescribe_core::Node;
use rescribe_std::{node, prop};
use std::collections::BTreeSet;

/// `<style>` faces and the nodes they correspond to, outermost first.
const FACES: [(&str, &str); 5] = [
    ("bold", node::STRONG),
    ("italic", node::EMPHASIS),
    ("underline", node::UNDERLINE),
    ("superscript", node::SUPERSCRIPT),
    ("subscript", node::SUBSCRIPT),
];

/// The other attributes of `<style>`: the property for each, and the value that
/// means nothing special.
const ATTRS: [(&str, &str, &str); 4] = [
    ("font", prop::STYLE_FONT, "default"),
    ("size", prop::STYLE_SIZE, "100%"),
    ("color", prop::STYLE_COLOR, ""),
    ("charset", "endnote:charset", ""),
];

#[derive(Clone, Debug, Default, PartialEq)]
struct Style {
    faces: [bool; FACES.len()],
    /// Values of [`ATTRS`], as properties.
    attrs: [Option<String>; ATTRS.len()],
}

/// Text in one style. A `\r` is a line break.
#[derive(Debug, Default)]
struct Run {
    style: Style,
    text: String,
}

/// Whether line breaks in the field are content.
pub(super) fn is_multiline(path: &str) -> bool {
    matches!(path, "abstract" | "notes" | "research-notes")
}

pub(super) fn normalized(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn push(runs: &mut Vec<Run>, style: &Style, text: &str) {
    match runs.last_mut() {
        Some(last) if last.style == *style => last.text.push_str(text),
        _ => runs.push(Run {
            style: style.clone(),
            text: text.to_string(),
        }),
    }
}

// ── From XML ────────────────────────────────────────────────────────────────

/// The inline nodes for the text in `element`.
pub(super) fn inlines(element: &Element, multiline: bool) -> Vec<Node> {
    let mut collector = Collector {
        runs: Vec::new(),
        styles: vec![Style::default()],
    };
    walk(&element.children, &mut collector);
    let runs = without_layout(&collector.runs, multiline);
    runs.iter().flat_map(run_to_nodes).collect()
}

struct Collector {
    runs: Vec<Run>,
    /// The style in each open element.
    styles: Vec<Style>,
}

impl Collector {
    fn text(&mut self, text: &str) {
        if let Some(style) = self.styles.last() {
            push(&mut self.runs, style, text);
        }
    }
}

impl Visitor for Collector {
    fn start(&mut self, name: &str, attrs: &OwnedAttrs, _: bool) {
        let mut style = self.styles.last().cloned().unwrap_or_default();
        for (key, value) in attrs.iter().filter(|_| name == "style") {
            if key == "face" {
                let value = value.to_lowercase();
                for (i, (face, _)) in FACES.iter().enumerate() {
                    style.faces[i] |= value.contains(face);
                }
            } else if let Some(i) = ATTRS.iter().position(|(attr, ..)| attr == key) {
                let (.., default) = ATTRS[i];
                let is_points = key == "size" && value.parse::<f64>().is_ok();
                style.attrs[i] = match value.as_str() {
                    value if value == default || value.is_empty() => None,
                    value if is_points => Some(format!("{value}pt")),
                    value => Some(value.to_string()),
                };
            }
        }
        self.styles.push(style);
    }

    fn end(&mut self) {
        self.styles.pop();
    }

    fn leaf(&mut self, kind: LeafKind, content: &str) {
        match kind {
            LeafKind::Text | LeafKind::CData => self.text(content),
            LeafKind::EntityRef => self.text(&format!("&{content};")),
            LeafKind::Comment | LeafKind::Pi | LeafKind::Doctype => {}
        }
    }
}

/// Drop white space at the ends, and unless the field is multiline, reduce it to
/// single spaces elsewhere.
fn without_layout(runs: &[Run], multiline: bool) -> Vec<Run> {
    let mut out = Vec::new();
    // White space that is only kept if something follows.
    let mut held: Vec<Run> = Vec::new();
    for run in runs {
        let mut rest = run.text.as_str();
        while let Some(first) = rest.chars().next() {
            let is_space = first.is_whitespace();
            let end = rest.find(|c: char| c.is_whitespace() != is_space);
            let (part, after) = rest.split_at(end.unwrap_or(rest.len()));
            rest = after;
            if !is_space {
                for space in held.drain(..) {
                    push(&mut out, &space.style, &space.text);
                }
                push(&mut out, &run.style, part);
            } else if multiline && !out.is_empty() {
                push(&mut held, &run.style, part);
            } else if held.is_empty() && !out.is_empty() {
                push(&mut held, &run.style, " ");
            }
        }
    }
    out
}

fn run_to_nodes(run: &Run) -> Vec<Node> {
    let mut content = Vec::new();
    for (i, line) in run.text.replace("\r\n", "\r").split('\r').enumerate() {
        if i > 0 {
            content.push(Node::new(node::LINE_BREAK));
        }
        if !line.is_empty() {
            content.push(Node::new(node::TEXT).prop(prop::CONTENT, line));
        }
    }
    if run.style.attrs.iter().any(Option::is_some) {
        let mut span = Node::new(node::SPAN).children(content);
        for ((_, key, _), value) in ATTRS.iter().zip(&run.style.attrs) {
            if let Some(value) = value {
                span = span.prop(*key, value.as_str());
            }
        }
        content = vec![span];
    }
    for ((_, kind), _) in FACES
        .iter()
        .zip(run.style.faces)
        .rev()
        .filter(|(_, on)| *on)
    {
        content = vec![Node::new(*kind).children(content)];
    }
    content
}

// ── To XML ──────────────────────────────────────────────────────────────────

/// Inline nodes as text and `<style>` runs. Runs don't nest: each lists
/// everything that applies to it. What has no style goes to `lost`.
pub(super) fn xml(nodes: &[Node], multiline: bool, lost: &mut BTreeSet<String>) -> Vec<XmlNode> {
    let mut runs = Vec::new();
    let mut stack: Vec<(&Node, Style)> =
        nodes.iter().rev().map(|n| (n, Style::default())).collect();
    while let Some((node, mut style)) = stack.pop() {
        let kind = node.kind.as_str();
        let mut text = node.props.get_str(prop::CONTENT);
        match kind {
            node::TEXT => {}
            node::SOFT_BREAK => text = Some(" "),
            node::LINE_BREAK if multiline => text = Some("\r"),
            node::LINE_BREAK => {
                lost.insert(kind.to_string());
                text = Some(" ");
            }
            node::SPAN => {
                for (key, _) in node.props.iter() {
                    match ATTRS.iter().position(|(_, prop, _)| prop == key) {
                        Some(i) => style.attrs[i] = node.props.get_str(key).map(str::to_string),
                        None if key.starts_with("style:") => {
                            lost.insert(key.clone());
                        }
                        None => {}
                    }
                }
            }
            node::LINK => {
                let url = node.props.get_str(prop::URL);
                if url.is_some_and(|url| url != plain_text(node)) {
                    lost.insert(kind.to_string());
                }
            }
            _ => match FACES.iter().position(|(_, face)| *face == kind) {
                Some(i) => style.faces[i] = true,
                None => {
                    lost.insert(kind.to_string());
                    text = text.or(node.props.get_str(prop::ALT));
                }
            },
        }
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            push(&mut runs, &style, text);
        }
        stack.extend(node.children.iter().rev().map(|n| (n, style.clone())));
    }
    runs.into_iter().map(run_to_xml).collect()
}

fn run_to_xml(run: Run) -> XmlNode {
    if run.style == Style::default() {
        return XmlNode::text(run.text);
    }
    let faces: Vec<&str> = FACES
        .iter()
        .zip(run.style.faces)
        .filter_map(|((name, _), on)| on.then_some(*name))
        .collect();
    let face = match faces.as_slice() {
        [] => "normal".to_string(),
        faces => faces.join(" "),
    };
    let mut element = Element::new("style").with_attr("face", face);
    for ((name, ..), value) in ATTRS.iter().zip(run.style.attrs) {
        if let Some(value) = value {
            element = element.with_attr(*name, value.strip_suffix("pt").unwrap_or(&value));
        }
    }
    element.with_text(run.text).into()
}

pub(super) fn plain_text(node: &Node) -> String {
    let mut text = String::new();
    let mut stack = vec![node];
    while let Some(node) = stack.pop() {
        match node.kind.as_str() {
            node::SOFT_BREAK | node::LINE_BREAK => text.push(' '),
            _ => text.push_str(node.props.get_str(prop::CONTENT).unwrap_or_default()),
        }
        stack.extend(node.children.iter().rev());
    }
    text
}
