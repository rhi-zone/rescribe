//! `<ref>` elements as `bibliography_entry` nodes, and back.
//!
//! The entry stands for the first citation of the reference, and its fields for what the citation
//! contains. Everything else in the `<ref>` is marked with where it stands, as `jats:in-ref`:
//! `before` or `after` the citation, or `alternative-before` or `alternative-after` it in a
//! `<citation-alternatives>`. Further citations are entries of their own there.

use rescribe_core::{Node, PropValue};
use rescribe_std::{node, prop};

use super::attributes::{self, Written};
use super::elements::is_element_only;
use super::header::{
    Date, date_elements, element, iso_date, kept_xml, numeric_date, parse_iso_date, raw, text,
};
use super::read::{Context, Reader, attach_attrs, fragment, is_blank, plain_text};
use super::write::Writer;
use crate::{Attribute, Node as JNode};

type Attributes = [Attribute<'static>];

fn is_citation(node: &JNode) -> bool {
    matches!(
        node.name(),
        Some("element-citation" | "mixed-citation" | "nlm-citation")
    )
}

fn is_date(name: Option<&str>) -> bool {
    matches!(name, Some("date" | "year" | "month" | "day"))
}

/// The date that the elements of a citation give: the `iso-8601-date` attribute of the `<date>` or
/// `<year>` if there is one, else what the year, month and day say.
fn date(elements: &[&JNode]) -> Option<Date> {
    let iso = |n: &JNode| parse_iso_date(&n.get_attr("iso-8601-date")?);
    let find = |name| elements.iter().find(|n| n.name() == Some(name));
    match find("date") {
        Some(date) => iso(date).or_else(|| numeric_date(date.children().unwrap_or_default())),
        None => iso(find("year")?).or_else(|| numeric_date(elements.iter().copied())),
    }
}

// ── Reading ─────────────────────────────────────────────────────────────────

impl Reader {
    pub(super) fn reference(
        &mut self,
        attrs: &Attributes,
        kids: &[JNode],
        inside: Context<'_>,
    ) -> Node {
        let mut entry = None;
        let mut others = [Vec::new(), Vec::new()];
        for kid in kids {
            let alternatives = kid.children().unwrap_or_default();
            if kid.name() == Some("citation-alternatives")
                && entry.is_none()
                && alternatives.iter().any(is_citation)
            {
                let mut main = None;
                for kid in alternatives {
                    self.in_reference(kid, "alternative-", inside, &mut main, &mut others);
                }
                entry = main.map(|entry: Node| {
                    let attrs = kid.attrs().unwrap_or_default();
                    let attrs = attributes::properties("citation-alternatives-attr", attrs);
                    attrs.fold(
                        entry.prop("jats:citation-alternatives", true),
                        |entry, (key, value)| entry.prop(key, value),
                    )
                });
            } else {
                self.in_reference(kid, "", inside, &mut entry, &mut others);
            }
        }
        let mut entry = entry.unwrap_or_else(|| Node::new(node::BIBLIOGRAPHY_ENTRY));
        let [before, after] = others;
        let fields = std::mem::take(&mut entry.children);
        entry.children = before.into_iter().chain(fields).chain(after).collect();
        for attribute in attrs {
            let key = match &*attribute.name {
                "id" => prop::ID,
                "xml:lang" => prop::LANGUAGE,
                _ => {
                    let attrs = std::slice::from_ref(attribute);
                    for (key, value) in attributes::properties("ref-attr", attrs) {
                        entry = entry.prop(key, value);
                    }
                    continue;
                }
            };
            entry = entry.prop(key, attribute.value.to_string());
        }
        entry
    }

    /// Convert a child of a `<ref>` or `<citation-alternatives>`: into `main` if it is the first
    /// citation, else into one of `others`, which come before and after it.
    fn in_reference(
        &mut self,
        kid: &JNode,
        place: &str,
        inside: Context<'_>,
        main: &mut Option<Node>,
        others: &mut [Vec<Node>; 2],
    ) {
        let nodes = match kid {
            JNode::Element {
                name,
                attrs,
                children,
                ..
            } if is_citation(kid) => {
                let citation = self.citation(name, attrs, children, inside);
                if main.is_none() {
                    *main = Some(citation);
                    return;
                }
                vec![citation]
            }
            _ => self.citation_part(kid, inside),
        };
        let is_after = main.is_some();
        let place = format!("{place}{}", if is_after { "after" } else { "before" });
        others[usize::from(is_after)].extend(
            nodes
                .into_iter()
                .map(|node| node.prop("jats:in-ref", place.clone())),
        );
    }

    fn citation(
        &mut self,
        name: &str,
        attrs: &Attributes,
        kids: &[JNode],
        inside: Context<'_>,
    ) -> Node {
        let mut entry = Node::new(node::BIBLIOGRAPHY_ENTRY).prop("jats:tag", name.to_string());
        for (key, value) in attributes::properties(attributes::OWN, attrs) {
            entry = entry.prop(key, value);
        }
        let inside = Context {
            parent: name,
            inline: true,
            ..inside
        };
        let has_text = !is_element_only(name);
        let kids: Vec<&JNode> = kids
            .iter()
            .filter(|kid| has_text || !is_blank_text(kid))
            .collect();

        let dates: Vec<&JNode> = kids.iter().copied().filter(|n| is_date(n.name())).collect();
        let date = date(&dates);
        // Where text runs on through the date, or something else stands between its parts, the
        // elements stay as fields.
        let first = kids.iter().position(|n| is_date(n.name())).unwrap_or(0);
        let is_run = kids[first..]
            .iter()
            .take(dates.len())
            .all(|n| is_date(n.name()));
        let modeled = date.is_some() && !has_text && is_run;
        if let Some(date) = date {
            entry = entry.prop(prop::DATE, PropValue::Map(date));
        }

        let mut fields = Vec::new();
        for kid in kids {
            if !(modeled && is_date(kid.name())) {
                fields.extend(self.citation_part(kid, inside));
            } else if !entry.props.contains("jats:date-raw") {
                let xml: String = dates.iter().map(|n| fragment(n)).collect();
                entry = entry
                    .prop("jats:date-raw", xml)
                    .prop("jats:date-at", fields.len() as i64);
            }
        }
        if has_text {
            let blank = |n: Option<&Node>| n.is_some_and(is_blank_node);
            if blank(fields.last()) {
                fields.pop();
            }
            if blank(fields.first()) {
                fields.remove(0);
            }
        }
        entry.children(fields)
    }

    fn citation_part(&mut self, kid: &JNode, inside: Context<'_>) -> Vec<Node> {
        let JNode::Element {
            name,
            attrs,
            children,
            ..
        } = kid
        else {
            let mut out = Vec::new();
            if !(is_element_only(inside.parent) && is_blank_text(kid)) {
                self.leaf(kid, true, &mut out);
            }
            return out;
        };
        if name == "person-group" {
            return self.person_group(attrs, children, inside);
        }
        let role = match name.as_str() {
            "article-title" | "chapter-title" | "data-title" => "title",
            "source" => "container_title",
            "publisher-name" => "publisher",
            "publisher-loc" => "publisher_location",
            "edition" => "edition",
            "volume" => "volume",
            "issue" => "issue",
            "fpage" => "page_first",
            "lpage" => "page_last",
            "pub-id" => "identifier",
            // Names outside a `<person-group>` don't say whose they are; mostly the authors'.
            _ if is_person(name) => "author",
            _ => "misc",
        };
        // A date is the same in one more element, but no deeper.
        let is_date = name == "date" && inside.parent != "date";
        let inside = Context {
            parent: name,
            inline: true,
            ..inside
        };
        let children = if is_date {
            let parts = children.iter();
            parts
                .flat_map(|kid| self.citation_part(kid, inside))
                .collect()
        } else {
            self.children(children, inside)
        };
        let mut field = field(role, name, attrs, children);
        if name == "pub-id"
            && let Some(scheme) = attributes::attr(attrs, "pub-id-type")
        {
            field = field.prop(prop::FIELD_SCHEME, scheme.into_owned());
        }
        vec![field]
    }

    /// The members of a `<person-group>`: a field each, with the group's number and type. Its
    /// other attributes are with the first.
    fn person_group(
        &mut self,
        attrs: &Attributes,
        kids: &[JNode],
        inside: Context<'_>,
    ) -> Vec<Node> {
        let group = self.next_group();
        let kind = attributes::attr(attrs, "person-group-type");
        let role = match kind.as_deref() {
            None | Some("author") => "author",
            Some("editor") => "editor",
            Some(_) => "misc",
        };
        let mut out = Vec::new();
        for kid in kids {
            match kid {
                JNode::Element {
                    name,
                    attrs,
                    children,
                    ..
                } => {
                    let context = Context {
                        parent: name,
                        inline: true,
                        ..inside
                    };
                    let children = self.children(children, context);
                    let role = if is_person(name) { role } else { "misc" };
                    out.push(field(role, name, attrs, children));
                }
                _ if is_element_only(inside.parent) && is_blank_text(kid) => {}
                _ => self.leaf(kid, true, &mut out),
            }
        }
        if out.is_empty() {
            return vec![field("misc", "person-group", attrs, Vec::new())];
        }
        for member in &mut out {
            member.props.set("jats:person-group", group);
            if let Some(kind) = &kind {
                member.props.set("jats:person-group-type", kind.to_string());
            }
        }
        let others: Vec<_> = attrs
            .iter()
            .filter(|a| a.name != "person-group-type")
            .cloned()
            .collect();
        for (key, value) in attributes::properties("person-group-attr", &others) {
            out[0].props.set(key, value);
        }
        out
    }
}

fn is_person(name: &str) -> bool {
    matches!(
        name,
        "name"
            | "name-alternatives"
            | "string-name"
            | "collab"
            | "collab-alternatives"
            | "anonymous"
    )
}

fn is_blank_text(node: &JNode) -> bool {
    matches!(node, JNode::Text { content, .. } if is_blank(content))
}

fn is_blank_node(node: &Node) -> bool {
    node.kind.as_str() == node::TEXT && is_blank(&plain_text(node))
}

fn field(role: &str, name: &str, attrs: &Attributes, children: Vec<Node>) -> Node {
    let field = Node::new(node::BIBLIOGRAPHY_FIELD)
        .prop(prop::FIELD_ROLE, role.to_string())
        .prop("jats:tag", name.to_string())
        .children(children);
    attach_attrs(field, name, attrs)
}

// ── Writing ─────────────────────────────────────────────────────────────────

impl Writer {
    pub(super) fn reference(&mut self, node: &Node) -> JNode {
        self.check(node);
        let mut attrs = Written::new("ref-attr", &node.props);
        if let Some(id) = node.props.get_str(prop::ID) {
            attrs.set("id", id);
        }
        if let Some(language) = node.props.get_str(prop::LANGUAGE) {
            attrs.set("xml:lang", language);
        }
        attrs.add_kept();

        let [mut before, mut alternatives, mut after, mut last] = [const { Vec::new() }; 4];
        let mut fields = Vec::new();
        for child in &node.children {
            let place = match child.props.get_str("jats:in-ref") {
                Some("before") => &mut before,
                Some("alternative-before") => &mut alternatives,
                Some("alternative-after") => &mut last,
                Some(_) => &mut after,
                None => {
                    fields.push(child);
                    continue;
                }
            };
            if child.kind.as_str() == node::BIBLIOGRAPHY_ENTRY {
                place.push(self.citation(child, &child.children.iter().collect::<Vec<_>>()));
            } else {
                place.extend(self.inline(child));
            }
        }
        let has_citation = !fields.is_empty()
            || node.children.is_empty()
            || node.props.contains("jats:tag")
            || node.props.contains(prop::DATE);
        if has_citation {
            alternatives.push(self.citation(node, &fields));
        }
        alternatives.append(&mut last);
        if node.props.get_bool("jats:citation-alternatives") == Some(true) {
            let attrs = Written::kept("citation-alternatives-attr", &node.props);
            before.push(element(
                "citation-alternatives",
                attrs.into_vec(),
                alternatives,
            ));
        } else {
            before.append(&mut alternatives);
        }
        before.append(&mut after);
        element("ref", attrs.into_vec(), before)
    }

    fn citation(&mut self, entry: &Node, fields: &[&Node]) -> JNode {
        let mut children = Vec::new();
        let mut date = match entry.props.get(prop::DATE) {
            Some(PropValue::Map(date))
                if !fields.iter().any(|n| is_date(n.props.get_str("jats:tag"))) =>
            {
                Some(date)
            }
            _ => None,
        };
        let date_at = entry.props.get_int("jats:date-at");
        let mut fields = fields.iter().copied().enumerate().peekable();
        while let Some((i, field)) = fields.next() {
            if date_at == Some(i as i64)
                && let Some(date) = date.take()
            {
                children.extend(citation_date(entry, date));
            }
            let Some(group) = person_group(field) else {
                children.extend(self.inline(field));
                continue;
            };
            let mut members = self.inline(field);
            while let Some((_, next)) = fields.next_if(|(_, n)| person_group(n) == Some(group)) {
                members.extend(self.inline(next));
            }
            let mut attrs = Written::new("person-group-attr", &field.props);
            if let Some(kind) = group.1 {
                attrs.set("person-group-type", kind);
            }
            attrs.add_kept();
            children.push(element("person-group", attrs.into_vec(), members));
        }
        if let Some(date) = date {
            children.extend(citation_date(entry, date));
        }
        let tag = entry.props.get_str("jats:tag");
        let attrs = Written::kept(attributes::OWN, &entry.props);
        element(
            tag.unwrap_or("element-citation"),
            attrs.into_vec(),
            children,
        )
    }

    pub(super) fn bibliography_field(&mut self, node: &Node) -> JNode {
        self.check(node);
        let tag = field_tag(node);
        let mut attrs = self.common_attrs(node);
        if tag == "pub-id"
            && let Some(scheme) = node.props.get_str(prop::FIELD_SCHEME)
        {
            attrs.set("pub-id-type", scheme);
        }
        let children = self.inline_children(node);
        element(tag, attrs.into_vec(), children)
    }
}

/// The element for a bibliography field.
pub(super) fn field_tag(node: &Node) -> &str {
    if let Some(tag) = node.props.get_str("jats:tag") {
        return tag;
    }
    match node.props.get_str(prop::FIELD_ROLE).unwrap_or("misc") {
        // `<name>` requires its parts to be told apart.
        "author" | "editor" => "string-name",
        "title" => "article-title",
        "container_title" => "source",
        "publisher" => "publisher-name",
        "publisher_location" => "publisher-loc",
        "edition" => "edition",
        "volume" => "volume",
        "issue" => "issue",
        "page_first" => "fpage",
        "page_last" => "lpage",
        "identifier" => "pub-id",
        _ => "comment",
    }
}

/// The `<person-group>` that a field belongs to: its number, if it was read from one, and type.
fn person_group(field: &Node) -> Option<(Option<i64>, Option<&str>)> {
    let number = field.props.get_int("jats:person-group");
    let kind = field.props.get_str("jats:person-group-type");
    if number.is_some() || kind.is_some() {
        return Some((number, kind));
    }
    let role = field.props.get_str(prop::FIELD_ROLE);
    role.filter(|role| matches!(*role, "author" | "editor") && !field.props.contains("jats:tag"))
        .map(|role| (None, Some(role)))
}

/// The elements for the date of `entry`: those it was read from, unless it has changed since.
fn citation_date(entry: &Node, value: &Date) -> Vec<JNode> {
    if let Some(xml) = entry.props.get_str("jats:date-raw") {
        let nodes = kept_xml(xml);
        if date(&nodes.iter().collect::<Vec<_>>()).as_ref() == Some(value) {
            return vec![raw(xml)];
        }
    }
    let mut elements = date_elements(value);
    if let Some(JNode::Element { attrs, .. }) =
        elements.iter_mut().find(|n| n.name() == Some("year"))
    {
        attrs.push(Attribute::new("iso-8601-date", iso_date(value)));
    }
    if elements.is_empty() {
        elements.push(text(""));
    }
    elements
}
