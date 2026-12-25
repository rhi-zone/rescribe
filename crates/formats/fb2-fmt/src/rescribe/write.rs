use std::collections::HashSet;

use rescribe_core::{
    ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue,
    ResourceId, ResourceMap, Severity, WarningKind,
};
use rescribe_std::{node, prop};

use super::read::metadata;
use super::*;
use crate::ast::{Attribute, Element, FictionBook, Node as Ast, Tag, local_name};
use crate::{Author, Date, Emit as _, xml};

pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut translator = Translator {
        resources: &doc.resources,
        notes: Vec::new(),
        warnings: unwritten(doc),
    };
    let book = translator.book(doc);
    Ok(ConversionResult::with_warnings(
        book.emit(),
        translator.warnings,
    ))
}

/// Nodes of an XML fragment kept by the reader.
fn from_xml(xml: &str) -> Vec<Ast> {
    let (mut book, _) = crate::parse_str(xml);
    let mut nodes = std::mem::take(&mut book.prolog);
    nodes.append(&mut book.root.children);
    nodes
}

/// Which metadata properties say what, in the order of preference where several say the same.
const METADATA: &[(&str, Tag)] = &[
    ("title", Tag::BookTitle),
    ("author", Tag::Author),
    ("genre", Tag::Genre),
    ("meta:annotation", Tag::Annotation),
    ("abstract", Tag::Annotation),
    ("keywords", Tag::Keywords),
    ("date", Tag::Date),
    ("lang", Tag::Lang),
    ("language", Tag::Lang),
    ("publisher", Tag::Publisher),
];

/// The strings of a property. Empty for what isn't text or a number.
fn strings(value: &PropValue) -> Vec<String> {
    match value {
        PropValue::String(s) if !s.trim().is_empty() => vec![s.clone()],
        PropValue::Int(i) => vec![i.to_string()],
        PropValue::List(values) => values.iter().flat_map(strings).collect(),
        _ => Vec::new(),
    }
}

fn metadata_elements(tag: &Tag, values: Vec<String>) -> Vec<Element> {
    match tag {
        Tag::Author => values.iter().map(|name| author(name)).collect(),
        Tag::Genre => values
            .iter()
            .map(|genre| text_element(Tag::Genre, genre))
            .collect(),
        Tag::Annotation => vec![
            Element::new(Tag::Annotation)
                .with_children(values.iter().map(|v| text_element(Tag::P, v).into())),
        ],
        Tag::Date => vec![
            Date {
                text: values.join(", "),
                value: None,
            }
            .to_element(),
        ],
        _ => vec![text_element(tag.clone(), &values.join(", "))],
    }
}

/// The first child with this tag, inserted if there is none.
fn child_mut(e: &mut Element, tag: Tag) -> &mut Element {
    let position = |e: &Element| {
        e.children
            .iter()
            .position(|n| n.as_element().is_some_and(|e| e.tag == tag))
    };
    let at = position(e).unwrap_or_else(|| {
        e.insert(Element::new(tag.clone()));
        position(e).unwrap_or_default()
    });
    match &mut e.children[at] {
        Ast::Element(child) => child,
        _ => unreachable!("the position is that of an element"),
    }
}

/// Put `new` in place of the children with their tag.
fn replace(parent: &mut Element, tag: &Tag, new: Vec<Element>) {
    let is_old = |n: &Ast| n.as_element().is_some_and(|e| e.tag == *tag);
    let at = parent.children.iter().position(is_old);
    parent.children.retain(|n| !is_old(n));
    match at {
        Some(at) => {
            let new = new.into_iter().map(Ast::from);
            parent.children.splice(at..at, new);
        }
        None => new.into_iter().for_each(|e| parent.insert(e)),
    }
}

fn text_element(tag: Tag, text: &str) -> Element {
    Element::new(tag).with_text(text)
}

fn author(name: &str) -> Element {
    let person = match name.split_once(' ') {
        Some((first, last)) => Author {
            first_name: Some(first.to_string()),
            last_name: Some(last.to_string()),
            ..Author::default()
        },
        None => Author {
            nickname: Some(name.to_string()),
            ..Author::default()
        },
    };
    person.to_element(Tag::Author)
}

/// Whether FB2, or this module by other means than `Translator::attributes`, has a place for a
/// property.
fn is_written(n: &Node, key: &str) -> bool {
    if matches!(key, TYPE | LINK_TYPE | NOTE_TITLE | OUTSIDE) || key.starts_with(ATTRIBUTE) {
        return true;
    }
    if n.props.contains(TYPE) && matches!(key, prop::ID | prop::LEVEL | "html:class") {
        return true;
    }
    match n.kind.as_str() {
        node::TEXT => key == prop::CONTENT,
        node::CODE | node::CODE_BLOCK => matches!(key, prop::CONTENT | prop::ID),
        node::RAW_BLOCK | node::RAW_INLINE => matches!(key, prop::CONTENT | prop::FORMAT),
        node::HEADING => matches!(key, prop::LEVEL | prop::ID),
        node::LINK => matches!(key, prop::URL | prop::ID),
        node::IMAGE => {
            matches!(
                key,
                prop::URL | prop::ALT | prop::TITLE | prop::RESOURCE_ID | prop::ID
            )
        }
        // The url of the reference and the id of the note, where there are any, are written instead.
        node::FOOTNOTE_REF if key == prop::LABEL => {
            let label = n.props.get_str(key);
            let url = n.props.get_str(prop::URL);
            url.is_none_or(|url| url.strip_prefix('#') == label)
        }
        node::FOOTNOTE_DEF if key == prop::LABEL => {
            let id = n.props.get(prop::ID);
            id.is_none() || id == n.props.get(key)
        }
        node::FOOTNOTE_REF => matches!(key, prop::URL | prop::ID),
        node::FOOTNOTE_DEF => key == prop::ID,
        node::LIST => matches!(key, prop::ORDERED | prop::START),
        node::TABLE_CELL | node::TABLE_HEADER => matches!(
            key,
            prop::COLSPAN | prop::ROWSPAN | prop::STYLE_ALIGN | prop::ID
        ),
        node::PARAGRAPH
        | node::BLOCKQUOTE
        | node::TABLE
        | node::TABLE_ROW
        | node::HORIZONTAL_RULE
        | node::STRONG
        | node::EMPHASIS
        | node::STRIKEOUT
        | node::SUBSCRIPT
        | node::SUPERSCRIPT
        | node::UNDERLINE
        | node::SMALL_CAPS
        | node::ALL_CAPS
        | node::DEFINITION_TERM => key == prop::ID,
        _ => key == prop::CONTENT,
    }
}

/// A warning for each property that is lost, once per kind of node.
fn unwritten(doc: &Document) -> Vec<FidelityWarning> {
    let mut lost: HashSet<(&str, &str)> = HashSet::new();
    let mut illegal = false;
    let mut pending = vec![&doc.content];
    while let Some(n) = pending.pop() {
        for (key, value) in n.props.iter() {
            if !is_written(n, key) {
                lost.insert((n.kind.as_str(), key));
            }
            if let PropValue::String(s) = value {
                illegal |= !s.chars().all(xml::is_char);
            }
        }
        pending.extend(&n.children);
    }
    let mut lost: Vec<_> = lost.into_iter().collect();
    lost.sort_unstable();
    let mut warnings: Vec<FidelityWarning> = lost
        .into_iter()
        .map(|(kind, key)| unsupported(key, format!("`{key}` of {kind} isn't written")))
        .collect();
    if illegal {
        warnings.push(FidelityWarning::new(
            Severity::Minor,
            WarningKind::Simplified("text".to_string()),
            "characters that XML can't represent are replaced with U+FFFD",
        ));
    }
    warnings
}

fn unsupported(key: &str, message: String) -> FidelityWarning {
    FidelityWarning::new(
        Severity::Minor,
        WarningKind::UnsupportedProperty(key.to_string()),
        message,
    )
}

struct Translator<'a> {
    resources: &'a ResourceMap,
    /// Notes found in the content; FB2 keeps them in a body of their own.
    notes: Vec<Ast>,
    warnings: Vec<FidelityWarning>,
}

impl Translator<'_> {
    /// The root element as the reader kept it, with the metadata that has changed since, or a new
    /// one for a document from elsewhere.
    fn head(&mut self, doc: &Document) -> Element {
        let kept = doc.metadata.get_str(HEAD);
        let book = kept.map_or_else(FictionBook::default, |xml| crate::parse_str(xml).0);
        let original = metadata(&book);
        let mut root = book.root;
        let mut set: Vec<&Tag> = Vec::new();
        for (key, tag) in METADATA {
            let section = if *tag == Tag::Publisher {
                Tag::PublishInfo
            } else {
                Tag::TitleInfo
            };
            let Some(value) = doc.metadata.get(key) else {
                if original.contains(key) {
                    let section = child_mut(child_mut(&mut root, Tag::Description), section);
                    replace(section, tag, Vec::new());
                }
                continue;
            };
            let values = strings(value);
            if values.is_empty() || set.contains(&tag) {
                self.lost_metadata(key);
                continue;
            }
            set.push(tag);
            if original.get(key) == Some(value) {
                continue;
            }
            let section = child_mut(child_mut(&mut root, Tag::Description), section);
            replace(section, tag, metadata_elements(tag, values));
        }

        let mut others: Vec<&str> = doc
            .metadata
            .iter()
            .filter(|(key, value)| {
                !matches!(key.as_str(), HEAD | PROLOG | EPILOG)
                    && METADATA.iter().all(|(known, _)| known != key)
                    && original.get(key) != Some(*value)
            })
            .map(|(key, _)| key.as_str())
            .collect();
        others.sort_unstable();
        for key in others {
            self.lost_metadata(key);
        }
        if kept.is_none() {
            self.complete(&mut root);
        }
        root
    }

    fn lost_metadata(&mut self, key: &str) {
        self.warnings
            .push(unsupported(key, format!("metadata `{key}` isn't written")));
    }

    /// Add what the schema requires of a description, as far as something can be said.
    fn complete(&mut self, root: &mut Element) {
        let description = child_mut(root, Tag::Description);
        let info = child_mut(description, Tag::TitleInfo);
        let mut missing = Vec::new();
        for (tag, default) in [
            (Tag::Genre, Some("prose")),
            (Tag::Author, None),
            (Tag::BookTitle, Some("Untitled")),
            (Tag::Lang, Some("en")),
        ] {
            if info.child(&tag).is_none() {
                missing.push(match default {
                    Some(default) => format!("{} (written as \"{default}\")", tag.name()),
                    None => tag.name().to_string(),
                });
                if let Some(default) = default {
                    info.insert(text_element(tag, default));
                }
            }
        }
        missing.push("the author, date, id and version of the file".to_string());
        child_mut(description, Tag::DocumentInfo)
            .insert(text_element(Tag::ProgramUsed, "rescribe"));
        self.warnings.push(FidelityWarning::new(
            Severity::Info,
            WarningKind::Simplified("metadata".to_string()),
            format!(
                "FB2 requires metadata that the document lacks: {}",
                missing.join(", ")
            ),
        ));
    }

    fn warn(&mut self, n: &Node, message: &str) {
        let kind = n.kind.as_str().to_string();
        self.warnings.push(FidelityWarning::new(
            Severity::Minor,
            WarningKind::UnsupportedNode(kind.clone()),
            format!("{kind}: {message}"),
        ));
    }

    /// Report the properties for [`Translator::attributes`] of a node that gets no element.
    fn lost_attributes(&mut self, n: &Node) {
        let mut lost: Vec<&str> = n
            .props
            .iter()
            .map(|(key, _)| key.as_str())
            .filter(|key| key.starts_with(ATTRIBUTE) || (*key == prop::ID && is_written(n, key)))
            .collect();
        lost.sort_unstable();
        for key in lost {
            let message = format!("`{key}` of {} isn't written here", n.kind.as_str());
            self.warnings.push(unsupported(key, message));
        }
    }

    fn book(&mut self, doc: &Document) -> FictionBook {
        let is_foreign = !doc.metadata.contains(HEAD);
        let mut root = self.head(doc);
        // An unusable binary was kept after the description, and belongs after the bodies.
        let at = root
            .children
            .iter()
            .position(|n| n.as_element().is_some_and(|e| e.tag == Tag::Binary))
            .unwrap_or(root.children.len());
        let binaries = root.children.split_off(at);

        let mut foreign: Vec<&Node> = Vec::new();
        for n in &doc.content.children {
            if n.props.get_str(TYPE) == Some("body") {
                self.body(&mut foreign, &mut root);
                let body = self.block(n, &Tag::FictionBook);
                root.children.extend(body);
            } else if n.props.get_bool(OUTSIDE) == Some(true) {
                self.body(&mut foreign, &mut root);
                let outside = self.exact(std::slice::from_ref(n), &Tag::FictionBook);
                root.children.extend(outside);
            } else {
                foreign.push(n);
            }
        }
        self.body(&mut foreign, &mut root);
        if is_foreign && root.child(&Tag::Body).is_none() {
            root.children.push(
                Element::new(Tag::Body)
                    .with_child(Element::new(Tag::Section))
                    .into(),
            );
        }
        if !self.notes.is_empty() {
            let notes = std::mem::take(&mut self.notes);
            let existing = root.children.iter_mut().rev().find_map(|n| match n {
                Ast::Element(e) if e.tag == Tag::Body && e.attr("name") == Some("notes") => Some(e),
                _ => None,
            });
            match existing {
                Some(body) => body.children.extend(notes),
                None => root.children.push(
                    Element::new(Tag::Body)
                        .with_attribute("name", "notes")
                        .with_children(notes)
                        .into(),
                ),
            }
        }

        root.children.extend(binaries);
        let mut resources: Vec<_> = doc.resources.iter().collect();
        resources.sort_by_key(|(id, _)| id.as_str());
        for (id, r) in &resources {
            if let Some(name) = r.name.as_deref().filter(|name| *name != id.as_str()) {
                let message = format!(
                    "the name {name:?} of resource {:?} isn't written",
                    id.as_str()
                );
                self.warnings.push(unsupported("name", message));
            }
            for (key, _) in r.metadata.iter() {
                let message = format!("`{key}` of resource {:?} isn't written", id.as_str());
                self.warnings.push(unsupported(key, message));
            }
        }
        root.children.extend(
            resources
                .into_iter()
                .map(|(id, r)| Ast::from(Element::binary(id.as_str(), &r.mime_type, &r.data))),
        );

        let [prolog, epilog] =
            [PROLOG, EPILOG].map(|key| doc.metadata.get_str(key).map(from_xml).unwrap_or_default());
        FictionBook {
            prolog,
            root,
            epilog,
        }
    }

    /// Make a body of the nodes that don't come from an FB2 body: headings become nested
    /// sections.
    fn body(&mut self, nodes: &mut Vec<&Node>, root: &mut Element) {
        let mut items = Vec::new();
        for n in nodes.drain(..) {
            self.outline(n, &mut items);
        }
        if items.is_empty() {
            return;
        }
        let mut body = Element::new(Tag::Body);
        let mut open: Vec<(i64, Element)> = Vec::new();
        for item in items {
            let (level, section) = match item {
                Outline::Heading(level, title) => {
                    (level, Element::new(Tag::Section).with_child(title))
                }
                Outline::Block(Ast::Element(e)) if e.tag == Tag::Section && open.is_empty() => {
                    body.children.push(e.into());
                    continue;
                }
                Outline::Block(block) => {
                    match open.last_mut() {
                        Some((_, section)) => section.children.push(block),
                        // Closed by the first heading, whatever its level.
                        None => open.push((i64::MAX, Element::new(Tag::Section).with_child(block))),
                    }
                    continue;
                }
            };
            close_sections(&mut open, level, &mut body);
            open.push((level, section));
        }
        close_sections(&mut open, i64::MIN, &mut body);
        root.children.push(body.into());
    }

    fn outline(&mut self, n: &Node, items: &mut Vec<Outline>) {
        let foreign = n.props.get_str(TYPE).is_none();
        match n.kind.as_str() {
            node::HEADING if foreign => {
                let title = Element::new(Tag::Title).with_child(
                    self.attributes(n, Element::new(Tag::P))
                        .with_children(self.inlines(&n.children)),
                );
                let level = n.props.get_int(prop::LEVEL).unwrap_or(1);
                items.push(Outline::Heading(level, title));
            }
            node::DOCUMENT | node::DIV | node::FIGURE if foreign => {
                self.lost_attributes(n);
                let mut run: Vec<&Node> = Vec::new();
                for child in &n.children {
                    if is_inline(child) {
                        run.push(child);
                    } else {
                        self.paragraph(&mut run, items);
                        self.outline(child, items);
                    }
                }
                self.paragraph(&mut run, items);
            }
            _ if is_inline(n) => self.paragraph(&mut vec![n], items),
            _ => items.extend(self.block(n, &Tag::Section).into_iter().map(Outline::Block)),
        }
    }

    fn paragraph(&mut self, run: &mut Vec<&Node>, items: &mut Vec<Outline>) {
        if !run.is_empty() {
            let content: Vec<Ast> = run.drain(..).flat_map(|n| self.inline(n)).collect();
            let p = Element::new(Tag::P).with_children(content);
            items.push(Outline::Block(p.into()));
        }
    }

    /// Nodes as the content of a `parent`; inline nodes that can't stand there get a
    /// paragraph.
    fn blocks(&mut self, nodes: &[Node], parent: &Tag) -> Vec<Ast> {
        let mut blocks = Vec::new();
        let mut run: Vec<Ast> = Vec::new();
        for n in nodes {
            if is_inline(n) {
                run.extend(self.inline(n));
                continue;
            }
            end_run(&mut run, &mut blocks);
            blocks.extend(self.block(n, parent));
        }
        end_run(&mut run, &mut blocks);
        blocks
    }

    fn block(&mut self, n: &Node, parent: &Tag) -> Vec<Ast> {
        if let Some(name) = n.props.get_str(TYPE).filter(|name| is_name(name)) {
            return vec![self.typed(n, Tag::from_name(name)).into()];
        }
        let element = match n.kind.as_str() {
            node::PARAGRAPH if n.children.is_empty() => Element::new(Tag::EmptyLine),
            node::PARAGRAPH => Element::new(Tag::P).with_children(self.inlines(&n.children)),
            node::HEADING if parent.allows(&Tag::Subtitle) => {
                Element::new(Tag::Subtitle).with_children(self.inlines(&n.children))
            }
            node::HEADING => Element::new(Tag::P)
                .with_child(Element::new(Tag::Strong).with_children(self.inlines(&n.children))),
            node::BLOCKQUOTE if parent.allows(&Tag::Cite) => {
                Element::new(Tag::Cite).with_children(self.blocks(&n.children, &Tag::Cite))
            }
            node::CODE_BLOCK => {
                self.warn(
                    n,
                    "written as inline code, where line breaks are only spaces",
                );
                Element::new(Tag::P).with_child(text_element(
                    Tag::Code,
                    n.props.get_str(prop::CONTENT).unwrap_or_default(),
                ))
            }
            node::HORIZONTAL_RULE => {
                self.warn(n, "written as an empty line");
                Element::new(Tag::EmptyLine)
            }
            node::IMAGE if parent.allows(&Tag::Image) => return vec![self.image(n).into()],
            node::IMAGE => Element::new(Tag::P).with_child(self.image(n)),
            node::TABLE => return self.table(n),
            node::TABLE_ROW => self.row(n),
            node::TABLE_CELL | node::TABLE_HEADER => self.cell(n),
            node::LIST => return self.list(n, parent),
            node::FOOTNOTE_DEF => {
                let note = self.note(n).into();
                if *parent == Tag::Body {
                    return vec![note];
                }
                self.notes.push(note);
                return Vec::new();
            }
            node::RAW_BLOCK => return self.raw(n),
            node::DEFINITION_TERM => Element::new(Tag::P)
                .with_child(Element::new(Tag::Strong).with_children(self.inlines(&n.children))),
            _ => {
                if !matches!(n.kind.as_str(), node::DIV | node::FIGURE | node::DOCUMENT) {
                    self.warn(n, "only its content is written");
                }
                self.lost_attributes(n);
                let mut blocks: Vec<Ast> = Vec::new();
                if let Some(text) = n.props.get_str(prop::CONTENT) {
                    blocks.push(text_element(Tag::P, text).into());
                }
                blocks.extend(self.blocks(&n.children, parent));
                return blocks;
            }
        };
        vec![self.attributes(n, element).into()]
    }

    /// The element the reader made this node from.
    fn typed(&mut self, n: &Node, tag: Tag) -> Element {
        let mut children = &n.children[..];
        if tag == Tag::V
            && let Some((last, rest)) = children.split_last()
            && last.kind.as_str() == node::LINE_BREAK
        {
            children = rest;
        }
        let content = if tag == Tag::Title && n.kind.as_str() == node::HEADING {
            self.title(children)
        } else if n.kind.as_str() == node::DIV || n.kind.as_str() == node::BLOCKQUOTE {
            self.exact(children, &tag)
        } else {
            self.inlines(children)
        };
        self.attributes(n, Element::new(tag)).with_children(content)
    }

    /// Like [`Translator::blocks`], but text directly inside stays there.
    fn exact(&mut self, nodes: &[Node], parent: &Tag) -> Vec<Ast> {
        nodes
            .iter()
            .flat_map(|n| {
                if is_inline(n) {
                    self.inline(n)
                } else {
                    self.block(n, parent)
                }
            })
            .collect()
    }

    fn title(&mut self, nodes: &[Node]) -> Vec<Ast> {
        if nodes.is_empty() {
            return Vec::new();
        }
        nodes
            .split(|n| n.kind.as_str() == node::LINE_BREAK)
            .map(|line| match line {
                [] => Element::new(Tag::EmptyLine).into(),
                [n] if n
                    .props
                    .get_str(TYPE)
                    .is_some_and(|t| is_name(t) && !Tag::P.allows(&Tag::from_name(t))) =>
                {
                    self.inline(n).remove(0)
                }
                _ => Element::new(Tag::P)
                    .with_children(self.inlines(line))
                    .into(),
            })
            .collect()
    }

    fn note(&mut self, n: &Node) -> Element {
        let mut section = self.attributes(n, Element::new(Tag::Section));
        if section.attr("id").is_none()
            && let Some(label) = n.props.get_str(prop::LABEL)
        {
            section = section.with_attribute("id", label);
        }
        let title = n.props.get_str(NOTE_TITLE).map(from_xml);
        section
            .with_children(title.unwrap_or_default())
            .with_children(self.blocks(&n.children, &Tag::Section))
    }

    /// FB2 has no lists: each item is a paragraph that starts with its marker.
    fn list(&mut self, n: &Node, parent: &Tag) -> Vec<Ast> {
        self.warn(n, "written as paragraphs");
        let ordered = n.props.get_bool(prop::ORDERED).unwrap_or(false);
        let mut number = n.props.get_int(prop::START).unwrap_or(1);
        let mut blocks = Vec::new();
        for item in &n.children {
            let marker = if ordered {
                number += 1;
                format!("{}. ", number - 1)
            } else {
                "\u{2022} ".to_string()
            };
            let mut content = self.blocks(&item.children, parent);
            match content.first_mut() {
                Some(Ast::Element(p)) if p.tag == Tag::P => {
                    p.children.insert(0, Ast::text(marker));
                }
                _ => content.insert(0, text_element(Tag::P, &marker).into()),
            }
            blocks.append(&mut content);
        }
        blocks
    }

    fn table(&mut self, n: &Node) -> Vec<Ast> {
        let mut before = Vec::new();
        let mut table = self.attributes(n, Element::new(Tag::Table));
        for child in &n.children {
            match child.kind.as_str() {
                node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT => {
                    let rows = self.exact(&child.children, &Tag::Table);
                    table.children.extend(rows);
                }
                node::CAPTION => before.push(
                    Element::new(Tag::P)
                        .with_children(self.inlines(&child.children))
                        .into(),
                ),
                _ => {
                    let row = self.exact(std::slice::from_ref(child), &Tag::Table);
                    table.children.extend(row);
                }
            }
        }
        before.push(table.into());
        before
    }

    fn row(&mut self, n: &Node) -> Element {
        Element::new(Tag::Tr).with_children(self.exact(&n.children, &Tag::Tr))
    }

    fn cell(&mut self, n: &Node) -> Element {
        let mut cell = Element::new(if n.kind.as_str() == node::TABLE_HEADER {
            Tag::Th
        } else {
            Tag::Td
        });
        for name in [prop::COLSPAN, prop::ROWSPAN] {
            if let Some(count) = n.props.get_int(name)
                && !n.props.contains(&format!("{ATTRIBUTE}{name}"))
            {
                cell = cell.with_attribute(name, count.to_string());
            }
        }
        if let Some(align) = n.props.get_str(prop::STYLE_ALIGN) {
            cell = cell.with_attribute("align", align);
        }
        cell.with_children(self.inlines(&n.children))
    }

    fn image_href(&mut self, n: &Node, url: &str) -> String {
        if let Some((_, kept)) = kept_href(n)
            && kept.strip_prefix('#').unwrap_or(kept) == url
        {
            return kept.to_string();
        }
        let has = |id: &str| self.resources.contains_key(&ResourceId::from_string(id));
        let id = url.strip_prefix('#').unwrap_or(url);
        if has(id) {
            return format!("#{id}");
        }
        if let Some(id) = n.props.get_str(prop::RESOURCE_ID).filter(|id| has(id)) {
            return format!("#{id}");
        }
        // The first by id, so that the output doesn't depend on the map's order.
        let named = self
            .resources
            .iter()
            .filter(|(_, r)| r.name.as_deref() == Some(url))
            .map(|(id, _)| id.as_str())
            .min();
        if let Some(id) = named {
            return format!("#{id}");
        }
        self.warn(
            n,
            "the image isn't among the resources, and FB2 readers only show embedded ones",
        );
        url.to_string()
    }

    fn image(&mut self, n: &Node) -> Element {
        let mut e = Element::new(Tag::Image);
        if let Some(url) = n.props.get_str(prop::URL) {
            let href = self.image_href(n, url);
            e = linking(n, e, href);
        }
        for (name, key) in [("alt", prop::ALT), ("title", prop::TITLE)] {
            if let Some(value) = n.props.get_str(key) {
                e = e.with_attribute(name, value);
            }
        }
        self.attributes(n, e)
    }

    fn raw(&mut self, n: &Node) -> Vec<Ast> {
        if n.props.get_str(prop::FORMAT) == Some("fb2") {
            return from_xml(n.props.get_str(prop::CONTENT).unwrap_or_default());
        }
        self.warn(n, "raw content of another format is left out");
        Vec::new()
    }

    /// Add the `id` and the attributes kept by the reader.
    fn attributes(&mut self, n: &Node, mut e: Element) -> Element {
        let mut attributes: Vec<_> = n
            .props
            .iter()
            .filter_map(|(key, value)| match (key.strip_prefix(ATTRIBUTE), value) {
                (Some(name), PropValue::String(value)) => Some((name, value)),
                _ => None,
            })
            .filter(|(name, _)| !e.attributes.iter().any(|a| a.name == *name))
            .map(|(name, value)| Attribute::new(name.to_string(), value.clone()))
            .collect();
        attributes.sort_by(|a, b| a.name.cmp(&b.name));
        if let Some(id) = n.props.get_str(prop::ID) {
            e = e.with_attribute("id", id);
        }
        e.attributes.append(&mut attributes);
        e
    }

    /// Nodes as mixed content. Blocks can't stand there: their content is set apart by spaces.
    fn inlines(&mut self, nodes: &[Node]) -> Vec<Ast> {
        let mut content = Vec::new();
        let mut after_block = false;
        for n in nodes {
            let is_block = !is_inline(n)
                && !n.props.contains(TYPE)
                && !matches!(
                    n.kind.as_str(),
                    node::IMAGE | node::RAW_BLOCK | node::FOOTNOTE_DEF
                );
            let written = self.inline(n);
            if !written.is_empty() && !content.is_empty() && (is_block || after_block) {
                content.push(Ast::text(" "));
                self.warn(n, "joined to the text before it by a space");
            }
            after_block = is_block;
            content.extend(written);
        }
        content
    }

    fn inline(&mut self, n: &Node) -> Vec<Ast> {
        if let Some(name) = n.props.get_str(TYPE).filter(|name| is_name(name)) {
            return vec![self.typed(n, Tag::from_name(name)).into()];
        }
        let content = n.props.get_str(prop::CONTENT);
        let element = match n.kind.as_str() {
            node::TEXT => return vec![Ast::text(content.unwrap_or_default())],
            node::LINE_BREAK => {
                self.warn(n, "written as a line end, which FB2 treats as a space");
                return vec![Ast::text("\n")];
            }
            node::SOFT_BREAK => return vec![Ast::text(" ")],
            node::RAW_INLINE | node::RAW_BLOCK => return self.raw(n),
            node::IMAGE => return vec![self.image(n).into()],
            node::STRONG => Element::new(Tag::Strong),
            node::EMPHASIS => Element::new(Tag::Emphasis),
            node::STRIKEOUT => Element::new(Tag::Strikethrough),
            node::SUBSCRIPT => Element::new(Tag::Sub),
            node::SUPERSCRIPT => Element::new(Tag::Sup),
            node::UNDERLINE | node::SMALL_CAPS | node::ALL_CAPS => {
                Element::new(Tag::Style).with_attribute("name", n.kind.as_str())
            }
            node::CODE => text_element(Tag::Code, content.unwrap_or_default()),
            node::LINK => {
                let mut link = Element::new(Tag::A);
                if let Some(url) = n.props.get_str(prop::URL) {
                    link = linking(n, link, url.to_string());
                }
                match n.props.get_str(LINK_TYPE) {
                    Some(kind) => link.with_attribute("type", kind),
                    None => link,
                }
            }
            node::FOOTNOTE_REF => {
                let label = n.props.get_str(prop::LABEL).unwrap_or_default();
                let url = n
                    .props
                    .get_str(prop::URL)
                    .map_or_else(|| format!("#{label}"), str::to_string);
                let link = linking(n, Element::new(Tag::A), url).with_attribute("type", "note");
                if n.children.is_empty() && !n.props.contains(prop::URL) {
                    link.with_text(label)
                } else {
                    link
                }
            }
            node::FOOTNOTE_DEF => {
                let note = self.note(n).into();
                self.notes.push(note);
                return Vec::new();
            }
            kind => {
                if !matches!(kind, node::SPAN | node::PARAGRAPH) {
                    self.warn(n, "only its content is written");
                }
                self.lost_attributes(n);
                let mut nodes: Vec<Ast> = content.map(Ast::text).into_iter().collect();
                nodes.extend(self.inlines(&n.children));
                return nodes;
            }
        };
        let element = self.attributes(n, element);
        vec![element.with_children(self.inlines(&n.children)).into()]
    }
}

enum Outline {
    Heading(i64, Element),
    Block(Ast),
}

/// Close the open sections at `level` and deeper.
fn close_sections(open: &mut Vec<(i64, Element)>, level: i64, body: &mut Element) {
    while open.last().is_some_and(|(l, _)| *l >= level) {
        let Some((_, mut section)) = open.pop() else {
            return;
        };
        separate_content(&mut section);
        match open.last_mut() {
            Some((_, parent)) => parent.children.push(section.into()),
            None => body.children.push(section.into()),
        }
    }
}

/// A section holds either content or sections: give content beside sections its own.
fn separate_content(section: &mut Element) {
    if section.child(&Tag::Section).is_none() {
        return;
    }
    let mut content = Element::new(Tag::Section);
    for n in std::mem::take(&mut section.children) {
        match n.as_element().map(|e| &e.tag) {
            Some(Tag::Title | Tag::Epigraph | Tag::Annotation) => section.children.push(n),
            Some(Tag::Section) => {
                if !content.children.is_empty() {
                    let full = std::mem::replace(&mut content, Element::new(Tag::Section));
                    section.children.push(full.into());
                }
                section.children.push(n);
            }
            _ => content.children.push(n),
        }
    }
    if !content.children.is_empty() {
        section.children.push(content.into());
    }
}

fn end_run(run: &mut Vec<Ast>, blocks: &mut Vec<Ast>) {
    if !run.is_empty() {
        let p = Element::new(Tag::P).with_children(run.drain(..));
        blocks.push(p.into());
    }
}

/// The name and value of the link target, if the reader kept the attribute itself.
fn kept_href(n: &Node) -> Option<(&str, &str)> {
    n.props.iter().find_map(|(key, value)| {
        let name = key.strip_prefix(ATTRIBUTE)?;
        match value {
            PropValue::String(value) if local_name(name) == "href" => Some((name, value.as_str())),
            _ => None,
        }
    })
}

/// Add the link target, under the name it had when it was read.
fn linking(n: &Node, e: Element, href: String) -> Element {
    let name = kept_href(n).map_or("l:href", |(name, _)| name);
    e.with_attribute(name, href)
}

fn is_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['<', '>', '/', '&', '"', '\'', '=', ' ', '\t', '\n'])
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
            | node::QUOTED
    )
}
