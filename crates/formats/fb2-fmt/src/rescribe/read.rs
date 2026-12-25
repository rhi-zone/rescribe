use std::cell::Cell;
use std::collections::HashMap;

use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, Properties,
    Resource, ResourceId, ResourceMap, Severity, WarningKind,
};
use rescribe_std::{node, prop};

use super::*;
use crate::ast::{Diagnostic, Element, FictionBook, Node as Ast, Tag};
use crate::{Author, Parse as _, Series, fragment_to_xml};

/// Elements nested deeper are kept as raw XML: a `Document` can only be used, and even dropped,
/// recursively, so input could otherwise overflow the stack.
const MAX_DEPTH: usize = 100;

pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

pub fn parse_with_options(
    input: &str,
    _options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    Ok(translate(crate::parse_str(input)))
}

/// Like [`parse`], for input in any encoding that [`FictionBook::parse`] reads.
pub fn parse_bytes(input: &[u8]) -> Result<ConversionResult<Document>, ParseError> {
    Ok(translate(FictionBook::parse(input)))
}

fn translate((book, diagnostics): (FictionBook, Vec<Diagnostic>)) -> ConversionResult<Document> {
    let mut warnings: Vec<FidelityWarning> = diagnostics
        .into_iter()
        .map(|d| {
            FidelityWarning::new(
                Severity::Minor,
                WarningKind::Simplified(d.code.to_string()),
                d.message,
            )
        })
        .collect();
    let mut reader = Reader::default();
    let mut document = reader.document(book);
    document.resources = reader.resources;
    if reader.too_deep.get() {
        warnings.push(FidelityWarning::new(
            Severity::Major,
            WarningKind::Simplified("nesting".to_string()),
            format!("elements nested more than {MAX_DEPTH} deep are kept as raw XML"),
        ));
    }
    ConversionResult::with_warnings(document, warnings)
}

/// The metadata of a book, apart from its XML.
pub(super) fn metadata(book: &FictionBook) -> Properties {
    let mut values: HashMap<String, String> = HashMap::new();
    for section in book.description().into_iter().flat_map(Element::elements) {
        if section.tag == Tag::CustomInfo {
            let kind = section.attr("info-type").unwrap_or_default();
            add(
                &mut values,
                &format!("{VIEW}custom-info:{kind}"),
                section.text().trim(),
            );
            continue;
        }
        for e in section.elements() {
            let key = match (&section.tag, &e.tag) {
                (Tag::TitleInfo, Tag::BookTitle) => "title",
                (Tag::TitleInfo, Tag::Author) => "author",
                (Tag::TitleInfo, Tag::Genre) => "genre",
                (Tag::TitleInfo, Tag::Lang) => "lang",
                (Tag::TitleInfo, Tag::Keywords) => "keywords",
                (Tag::TitleInfo, Tag::Date) => "date",
                (Tag::TitleInfo, Tag::Annotation) => "meta:annotation",
                (Tag::PublishInfo, Tag::Publisher) => "publisher",
                (section, tag) => &format!("{VIEW}{}:{}", section.name(), tag.name()),
            };
            add(&mut values, key, &value(e, &section.tag));
        }
    }
    let mut metadata = Properties::new();
    for (key, value) in values {
        metadata.set(key, value);
    }
    metadata
}

/// Set `key`, or extend it if the element it is for is repeated.
fn add(values: &mut HashMap<String, String>, key: &str, value: &str) {
    if value.is_empty() {
        return;
    }
    match values.get_mut(key) {
        Some(before) => {
            before.push_str(", ");
            before.push_str(value);
        }
        None => {
            values.insert(key.to_string(), value.to_string());
        }
    }
}

/// An element of the description as plain text.
fn value(e: &Element, section: &Tag) -> String {
    match e.tag {
        Tag::Author | Tag::Translator => Author::from_element(e).display_name(),
        Tag::Publisher if *section == Tag::DocumentInfo => Author::from_element(e).display_name(),
        Tag::Sequence => {
            let mut series = vec![Series::from_element(e)];
            series.extend(Series::all_in(e));
            let series: Vec<String> = series
                .into_iter()
                .map(|s| match s.number {
                    Some(number) => format!("{} {number}", s.name),
                    None => s.name,
                })
                .collect();
            series.join(", ")
        }
        Tag::Coverpage => {
            let images: Vec<&str> = e
                .children_with(&Tag::Image)
                .filter_map(|image| image.attr("href"))
                .map(|href| href.strip_prefix('#').unwrap_or(href))
                .collect();
            images.join(", ")
        }
        Tag::Date if e.text().trim().is_empty() => e.attr("value").unwrap_or_default().to_string(),
        Tag::Annotation | Tag::History => block_text(e),
        _ => e.text().trim().to_string(),
    }
}

/// Text with a space between blocks, which `Element::text` runs together.
fn block_text(e: &Element) -> String {
    let mut text = String::new();
    let mut open = vec![e.children.iter()];
    while let Some(nodes) = open.last_mut() {
        match nodes.next() {
            Some(Ast::Text { text: t, .. }) => text.push_str(t),
            Some(Ast::Element(e)) => {
                if !Tag::P.allows(&e.tag) && !text.is_empty() && !text.ends_with(' ') {
                    text.push(' ');
                }
                open.push(e.children.iter());
            }
            Some(_) => {}
            None => {
                open.pop();
            }
        }
    }
    text.trim().to_string()
}

fn is_notes(body: &Element) -> bool {
    body.tag == Tag::Body && body.attr("name") == Some("notes")
}

/// Index of a notes body that its notes alone can represent, which are easier for other formats to
/// use. The writer puts such notes in a single body after everything else, so that is where they
/// must come from; any other notes body stays a `div` around its notes.
fn plain_notes(nodes: &[Ast]) -> Option<usize> {
    let is_binary = |n: &Ast| n.as_element().is_some_and(|e| e.tag == Tag::Binary);
    let last = nodes.iter().rposition(|n| !is_binary(n))?;
    let body = nodes[last].as_element().filter(|e| is_notes(e))?;
    let mut others = nodes[..last].iter().filter_map(Ast::as_element);
    let is_plain = body.attributes.len() == 1
        && !body.children.is_empty()
        && body
            .children
            .iter()
            .all(|n| n.as_element().is_some_and(|e| e.tag == Tag::Section))
        && others.clone().any(|e| e.tag == Tag::Body)
        && !others.any(is_notes);
    is_plain.then_some(last)
}

/// Where a node stands.
#[derive(Clone, Copy)]
struct Place {
    /// Of the headings here.
    level: i64,
    depth: usize,
    inline: bool,
}

const TOP: Place = Place {
    level: 1,
    depth: 0,
    inline: false,
};

#[derive(Default)]
struct Reader {
    resources: ResourceMap,
    too_deep: Cell<bool>,
}

impl Reader {
    fn document(&mut self, mut book: FictionBook) -> Document {
        let mut metadata = metadata(&book);
        let nodes = std::mem::take(&mut book.root.children);
        // Images are translated by what they refer to.
        let usable: Vec<bool> = nodes
            .iter()
            .map(|n| n.as_element().is_some_and(|e| self.insert_binary(e)))
            .collect();
        let notes = plain_notes(&nodes).filter(|_| !book.epilog.iter().any(is_visible));

        let mut content = Vec::new();
        self.around_root(book.prolog, PROLOG, &mut metadata, &mut content);
        let mut head = book.root;
        for (i, (n, is_usable)) in nodes.into_iter().zip(usable).enumerate() {
            match &n {
                _ if is_usable => {}
                Ast::Element(body) if notes == Some(i) => {
                    content.extend(body.elements().map(|e| self.note(e, TOP)));
                }
                Ast::Element(e) if e.tag == Tag::Body => content.push(self.element(e, TOP)),
                Ast::Element(e)
                    if matches!(e.tag, Tag::Description | Tag::Stylesheet | Tag::Binary) =>
                {
                    head.children.push(n);
                }
                _ if content.is_empty() && !is_visible(&n) => head.children.push(n),
                _ => content.push(self.convert(&n, TOP).prop(OUTSIDE, true)),
            }
        }
        self.around_root(book.epilog, EPILOG, &mut metadata, &mut content);
        metadata.set(HEAD, fragment_to_xml(&[head.into()]));

        Document {
            content: Node::new(node::DOCUMENT).children(content),
            resources: ResourceMap::default(),
            metadata,
            source: None,
        }
    }

    /// Nodes outside the root element: content goes to the content, the rest to the metadata.
    fn around_root(
        &self,
        nodes: Vec<Ast>,
        key: &str,
        metadata: &mut Properties,
        content: &mut Vec<Node>,
    ) {
        let (visible, hidden): (Vec<_>, Vec<_>) = nodes.into_iter().partition(is_visible);
        content.extend(
            visible
                .iter()
                .map(|n| self.convert(n, TOP).prop(OUTSIDE, true)),
        );
        if !hidden.is_empty() {
            metadata.set(key, fragment_to_xml(&hidden));
        }
    }

    /// False if this isn't a binary that can be a resource, because of broken data or a missing or
    /// repeated id.
    fn insert_binary(&mut self, e: &Element) -> bool {
        let binary = crate::Binary { element: e };
        if e.tag != Tag::Binary || e.attributes.len() != 2 {
            return false;
        }
        let (Some(id), Some(mime_type), Ok(data)) =
            (binary.id(), binary.content_type(), binary.data())
        else {
            return false;
        };
        let key = ResourceId::from_string(id);
        if self.resources.contains_key(&key) {
            return false;
        }
        self.resources
            .insert(key, Resource::new(mime_type, data).with_name(id));
        true
    }

    fn note(&self, section: &Element, at: Place) -> Node {
        let titles = section
            .children
            .iter()
            .take_while(|n| n.as_element().is_some_and(|e| e.tag == Tag::Title))
            .count();
        let (title, content) = section.children.split_at(titles);
        let mut n =
            Node::new(node::FOOTNOTE_DEF).children(content.iter().map(|n| self.convert(n, at)));
        if !title.is_empty() {
            n = n.prop(NOTE_TITLE, fragment_to_xml(title));
        }
        if let Some(id) = section.attr("id") {
            n = n.prop(prop::LABEL, id);
        }
        with_attributes(n, section, &[])
    }

    fn convert(&self, n: &Ast, at: Place) -> Node {
        match n {
            Ast::Text { text, .. } => {
                return Node::new(node::TEXT).prop(prop::CONTENT, text.as_str());
            }
            Ast::Element(e) if at.depth < MAX_DEPTH => return self.element(e, at),
            Ast::Element(_) => self.too_deep.set(true),
            Ast::Comment { .. } | Ast::ProcessingInstruction { .. } | Ast::Doctype { .. } => {}
        }
        let kind = if at.inline {
            node::RAW_INLINE
        } else {
            node::RAW_BLOCK
        };
        Node::new(kind)
            .prop(prop::FORMAT, "fb2")
            .prop(prop::CONTENT, fragment_to_xml(std::slice::from_ref(n)))
    }

    fn element(&self, e: &Element, at: Place) -> Node {
        let at = Place {
            depth: at.depth + 1,
            ..at
        };
        let within = |at: Place| e.children.iter().map(move |n| self.convert(n, at));
        let with_inlines =
            |kind: &str| Node::new(kind).children(within(Place { inline: true, ..at }));
        let with_blocks = |kind: &str| Node::new(kind).children(within(at));
        let typed = |n: Node| n.prop(TYPE, e.tag.name());

        let inline_node = match e.tag {
            Tag::Strong => Some(with_inlines(node::STRONG)),
            Tag::Emphasis => Some(with_inlines(node::EMPHASIS)),
            Tag::Strikethrough => Some(with_inlines(node::STRIKEOUT)),
            Tag::Sub => Some(with_inlines(node::SUBSCRIPT)),
            Tag::Sup => Some(with_inlines(node::SUPERSCRIPT)),
            Tag::Code if e.children.iter().all(|n| matches!(n, Ast::Text { .. })) => {
                Some(Node::new(node::CODE).prop(prop::CONTENT, e.text()))
            }
            Tag::A => return link(e, with_inlines),
            Tag::Image if e.children.is_empty() => return self.image(e),
            _ => None,
        };
        if let Some(n) = inline_node {
            return with_attributes(n, e, &[]);
        }
        if at.inline || matches!(e.tag, Tag::Style | Tag::Code) {
            return with_attributes(typed(with_inlines(node::SPAN)), e, &[]);
        }

        let heading_level = at.level.clamp(1, 6);
        let n = match e.tag {
            Tag::P if !e.children.is_empty() => with_inlines(node::PARAGRAPH),
            Tag::TextAuthor => {
                typed(with_inlines(node::PARAGRAPH)).prop("html:class", "text-author")
            }
            Tag::Title => typed(Node::new(node::HEADING).children(self.title(e, at)))
                .prop(prop::LEVEL, heading_level),
            Tag::Subtitle => typed(with_inlines(node::HEADING)).prop(prop::LEVEL, heading_level),
            Tag::Cite | Tag::Epigraph => typed(with_blocks(node::BLOCKQUOTE)),
            Tag::Poem | Tag::Stanza => {
                typed(with_blocks(node::DIV)).prop("html:class", e.tag.name())
            }
            Tag::V => typed(with_inlines(node::SPAN)).child(Node::new(node::LINE_BREAK)),
            Tag::Body if is_notes(e) => typed(Node::new(node::DIV).children(
                e.children.iter().map(|n| match n {
                    Ast::Element(e) if e.tag == Tag::Section => self.note(e, at),
                    n => self.convert(n, at),
                }),
            )),
            Tag::Section => typed(Node::new(node::DIV).children(within(Place {
                level: at.level + 1,
                ..at
            }))),
            Tag::Table => with_blocks(node::TABLE),
            Tag::Tr => with_blocks(node::TABLE_ROW),
            Tag::Td | Tag::Th => return cell(e, with_inlines),
            _ if e.tag.has_text(None) || e.tag == Tag::EmptyLine => {
                typed(with_inlines(node::PARAGRAPH))
            }
            _ => typed(with_blocks(node::DIV)),
        };
        with_attributes(n, e, &[])
    }

    /// The paragraphs of a title, separated by line breaks. An empty line is an empty paragraph,
    /// unless it is all there is.
    fn title(&self, e: &Element, at: Place) -> Vec<Node> {
        let at = Place { inline: true, ..at };
        let has_lines = e.children.iter().filter(|n| is_visible(n)).count() > 1;
        let mut nodes = Vec::new();
        let mut separate = false;
        for child in &e.children {
            if is_visible(child) && std::mem::replace(&mut separate, true) {
                nodes.push(Node::new(node::LINE_BREAK));
            }
            match child {
                Ast::Element(p)
                    if p.attributes.is_empty()
                        && (p.tag == Tag::P && !p.children.is_empty()
                            || p.tag == Tag::EmptyLine && p.children.is_empty() && has_lines) =>
                {
                    nodes.extend(p.children.iter().map(|n| self.convert(n, at)));
                }
                other => nodes.push(self.convert(other, at)),
            }
        }
        nodes
    }

    fn image(&self, e: &Element) -> Node {
        let mut n = Node::new(node::IMAGE);
        let mut consumed = vec!["alt", "title"];
        if let Some(href) = e.attr("href") {
            let id = href.strip_prefix('#');
            n = n.prop(prop::URL, id.unwrap_or(href));
            // Without a binary, the property alone doesn't say whether this was an id.
            if id.is_some_and(|id| self.resources.contains_key(&ResourceId::from_string(id))) {
                consumed.push("l:href");
            }
        }
        for (name, key) in [("alt", prop::ALT), ("title", prop::TITLE)] {
            if let Some(value) = unprefixed(e, name) {
                n = n.prop(key, value);
            }
        }
        with_attributes(n, e, &consumed)
    }
}

/// Whether this is content, rather than a comment or the like.
fn is_visible(n: &Ast) -> bool {
    matches!(n, Ast::Text { .. } | Ast::Element(_))
}

fn link(e: &Element, node: impl Fn(&str) -> Node) -> Node {
    let url = e.attr("href");
    let note = url.and_then(|url| url.strip_prefix('#'));
    let mut n = match (unprefixed(e, "type"), note) {
        (Some("note"), Some(id)) => node(node::FOOTNOTE_REF).prop(prop::LABEL, id),
        (Some(kind), _) => node(node::LINK).prop(LINK_TYPE, kind),
        (None, _) => node(node::LINK),
    };
    if let Some(url) = url {
        n = n.prop(prop::URL, url);
    }
    with_attributes(n, e, &["l:href", "type"])
}

fn cell(e: &Element, node: impl Fn(&str) -> Node) -> Node {
    let mut n = node(if e.tag == Tag::Th {
        node::TABLE_HEADER
    } else {
        node::TABLE_CELL
    });
    let mut consumed = Vec::new();
    if let Some(align) = unprefixed(e, "align") {
        n = n.prop(prop::STYLE_ALIGN, align);
        consumed.push("align");
    }
    for name in [prop::COLSPAN, prop::ROWSPAN] {
        if let Some(count) = unprefixed(e, name)
            && let Ok(number) = count.parse::<i64>()
        {
            n = n.prop(name, number);
            if number.to_string() == count {
                consumed.push(name);
            }
        }
    }
    with_attributes(n, e, &consumed)
}

/// Unlike `Element::attr`, never another vocabulary's attribute, such as `xlink:type`.
fn unprefixed<'a>(e: &'a Element, name: &str) -> Option<&'a str> {
    let attribute = e.attributes.iter().find(|a| a.name == name)?;
    Some(&attribute.value)
}

fn with_attributes(mut n: Node, e: &Element, consumed: &[&str]) -> Node {
    for a in &e.attributes {
        if a.name == "id" {
            n = n.prop(prop::ID, &*a.value);
        } else if !consumed.contains(&&*a.name) {
            n = n.prop(format!("{ATTRIBUTE}{}", a.name), &*a.value);
        }
    }
    n
}
