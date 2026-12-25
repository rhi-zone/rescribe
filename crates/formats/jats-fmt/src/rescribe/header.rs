//! The front matter, `<journal-meta>` and `<article-meta>`.
//!
//! Both are kept whole, as XML in the metadata `jats:journal-meta` and `jats:article-meta`.
//! [`describe`] works out the rest of the metadata from them, for the reader and again for the
//! writer, which so finds out what has been changed since.

use std::collections::{BTreeMap, HashMap};

use rescribe_core::{PropValue, Properties};

use super::elements::is_element_only;
use super::read::is_blank;
use crate::events::{Event, TreeEvents};
use crate::names::SPACE;
use crate::{Attribute, Node as JNode, Span, parse_str};

pub(super) const JOURNAL: &str = "journal-meta";
pub(super) const ARTICLE: &str = "article-meta";

/// The children of `<article-meta>`, in the order they have to come in.
const ORDER: &[&str] = &[
    "article-id",
    "article-version",
    "article-version-alternatives",
    "article-categories",
    "title-group",
    "contrib-group",
    "aff",
    "aff-alternatives",
    "author-notes",
    "pub-date",
    "pub-date-not-available",
    "volume",
    "volume-id",
    "volume-series",
    "volume-issue-group",
    "issue",
    "issue-id",
    "issue-title",
    "issue-title-group",
    "issue-sponsor",
    "issue-part",
    "isbn",
    "supplement",
    "fpage",
    "lpage",
    "page-range",
    "elocation-id",
    "email",
    "ext-link",
    "uri",
    "product",
    "supplementary-material",
    "history",
    "pub-history",
    "permissions",
    "self-uri",
    "related-article",
    "related-object",
    "abstract",
    "trans-abstract",
    "kwd-group",
    "funding-group",
    "support-group",
    "conference",
    "counts",
    "custom-meta-group",
];

// ── Reading ─────────────────────────────────────────────────────────────────

/// The element that a `jats:*-meta` entry holds.
pub(super) fn kept(metadata: &Properties, name: &str) -> Option<JNode> {
    let (mut tree, _) = parse_str(metadata.get_str(&format!("jats:{name}"))?);
    let at = tree.nodes.iter().position(|n| n.name() == Some(name))?;
    Some(tree.nodes.swap_remove(at))
}

/// Metadata for the two elements: the text of each child under its name, and `title`, `subtitle`,
/// `author`, `date` and `keywords`. Where both have a child of the same name, the article's counts.
pub(super) fn describe(
    journal: Option<&JNode>,
    article: Option<&JNode>,
) -> BTreeMap<String, String> {
    let mut all = BTreeMap::new();
    for (section, is_article) in [(journal, false), (article, true)] {
        let mut fields = BTreeMap::new();
        for child in children(section) {
            match child.name() {
                Some("title-group") if is_article => {
                    for title in children(Some(child)) {
                        let key = match title.name() {
                            Some("article-title") => "title",
                            Some(name) => name,
                            None => continue,
                        };
                        add(&mut fields, key, &readable(title), "; ");
                    }
                }
                Some(name) => {
                    add(&mut fields, name, &readable(child), "; ");
                    if is_article {
                        describe_child(name, child, &mut fields);
                    }
                }
                None => {}
            }
        }
        all.extend(fields);
    }
    all
}

fn describe_child(name: &str, child: &JNode, fields: &mut BTreeMap<String, String>) {
    match name {
        "contrib-group" => {
            for author in children(Some(child)).iter().filter(|n| is_author(n)) {
                let name = children(Some(author)).iter().find_map(person);
                add(fields, "author", &name.unwrap_or_default(), "; ");
            }
        }
        "kwd-group" => {
            for keyword in children(Some(child)) {
                if matches!(keyword.name(), Some("kwd" | "compound-kwd" | "nested-kwd")) {
                    add(fields, "keywords", &readable(keyword), ", ");
                }
            }
        }
        "pub-date" if !fields.contains_key("date") => {
            let date = match child.get_attr("iso-8601-date") {
                Some(date) => date.into_owned(),
                None => match numeric_date(children(Some(child))) {
                    Some(date) => iso_date(&date),
                    None => readable(child),
                },
            };
            add(fields, "date", &date, "");
        }
        _ => {}
    }
}

fn add(fields: &mut BTreeMap<String, String>, key: &str, value: &str, separator: &str) {
    if value.is_empty() {
        return;
    }
    let field = fields.entry(key.to_string()).or_default();
    if !field.is_empty() {
        field.push_str(separator);
    }
    field.push_str(value);
}

fn children(node: Option<&JNode>) -> &[JNode] {
    node.and_then(JNode::children).unwrap_or_default()
}

fn is_author(contributor: &JNode) -> bool {
    contributor.name() == Some("contrib")
        && contributor
            .get_attr("contrib-type")
            .is_none_or(|kind| kind == "author")
}

/// The name in a child of `<contrib>`, given names first unless the source says otherwise.
fn person(node: &JNode) -> Option<String> {
    match node.name()? {
        "name" => {
            let part = |name: &str| {
                let part = children(Some(node)).iter().find(|n| n.name() == Some(name));
                part.map(readable)
            };
            let order = if node.get_attr("name-style").as_deref() == Some("eastern") {
                ["prefix", "surname", "given-names", "suffix"]
            } else {
                ["prefix", "given-names", "surname", "suffix"]
            };
            let parts: Vec<String> = order.into_iter().filter_map(part).collect();
            Some(parts.join(" "))
        }
        "name-alternatives" | "collab-alternatives" => children(Some(node)).iter().find_map(person),
        "string-name" | "collab" | "anonymous" => Some(readable(node)),
        _ => None,
    }
}

/// The text of an element, with white space collapsed, and a space between the parts of elements
/// that contain only other elements.
fn readable(node: &JNode) -> String {
    let mut out = String::new();
    let mut element_only = Vec::new();
    let mut space = false;
    for event in TreeEvents::of_nodes(std::slice::from_ref(node)) {
        match event {
            Event::StartElement { name, .. } => {
                space |= element_only.last() == Some(&true);
                element_only.push(is_element_only(&name));
            }
            Event::EndElement { .. } => {
                element_only.pop();
                space |= element_only.last() == Some(&true);
            }
            Event::Text(text) | Event::Cdata(text) => {
                if element_only.last() == Some(&true) && is_blank(&text) {
                    continue;
                }
                for c in text.chars() {
                    if SPACE.contains(&c) {
                        space = true;
                        continue;
                    }
                    if std::mem::take(&mut space) && !out.is_empty() {
                        out.push(' ');
                    }
                    out.push(c);
                }
            }
            _ => {}
        }
    }
    out
}

// ── Dates ───────────────────────────────────────────────────────────────────

pub(super) type Date = HashMap<String, PropValue>;

/// The date that `<year>`, `<month>` and `<day>` elements give, unless it is ambiguous.
pub(super) fn numeric_date<'a>(parts: impl IntoIterator<Item = &'a JNode> + Clone) -> Option<Date> {
    let part = |name| parts.clone().into_iter().find(|n| n.name() == Some(name));
    let text = |node: &JNode| node.text_content();
    let year = parse_year(&text(part("year")?))?;
    let month = part("month").and_then(|n| parse_month(&text(n)));
    let day = part("day").and_then(|n| parse_day(&text(n)));
    match (month, day) {
        (None, Some(_)) => None,
        _ => Some(date_map(year, month, day)),
    }
}

fn date_map(year: i64, month: Option<i64>, day: Option<i64>) -> Date {
    let parts = [("year", Some(year)), ("month", month), ("day", day)];
    parts
        .into_iter()
        .filter_map(|(name, n)| Some((name.to_string(), PropValue::Int(n?))))
        .collect()
}

pub(super) fn iso_date(date: &Date) -> String {
    let part = |key: &str| match date.get(key) {
        Some(PropValue::Int(n)) => Some(*n),
        _ => None,
    };
    let year = part("year").unwrap_or_default();
    match (part("month"), part("day")) {
        (Some(month), Some(day)) => format!("{year:04}-{month:02}-{day:02}"),
        (Some(month), None) => format!("{year:04}-{month:02}"),
        _ => format!("{year:04}"),
    }
}

/// `YYYY`, `YYYY-MM` or `YYYY-MM-DD`; JATS allows other values.
pub(super) fn parse_iso_date(text: &str) -> Option<Date> {
    let parts: Vec<&str> = text.trim().split('-').collect();
    match parts.as_slice() {
        [y] => Some(date_map(parse_year(y)?, None, None)),
        [y, m] => Some(date_map(
            parse_year(y)?,
            Some(parse_two_digit(m, 1..=12)?),
            None,
        )),
        [y, m, d] => Some(date_map(
            parse_year(y)?,
            Some(parse_two_digit(m, 1..=12)?),
            Some(parse_two_digit(d, 1..=31)?),
        )),
        _ => None,
    }
}

fn parse_year(text: &str) -> Option<i64> {
    let t = text.trim();
    if t.len() == 4 && t.chars().all(|c| c.is_ascii_digit()) {
        t.parse().ok()
    } else {
        None
    }
}

fn parse_two_digit(text: &str, range: std::ops::RangeInclusive<i64>) -> Option<i64> {
    if text.len() == 2 && text.chars().all(|c| c.is_ascii_digit()) {
        text.parse::<i64>().ok().filter(|n| range.contains(n))
    } else {
        None
    }
}

fn parse_day(text: &str) -> Option<i64> {
    let t = text.trim();
    let n: i64 = t.parse().ok()?;
    (1..=31).contains(&n).then_some(n)
}

/// A number, or an English name or its abbreviation.
fn parse_month(text: &str) -> Option<i64> {
    let t = text.trim();
    if let Ok(n) = t.parse::<i64>() {
        return (1..=12).contains(&n).then_some(n);
    }
    const MONTHS: [(&str, &str, i64); 12] = [
        ("jan", "january", 1),
        ("feb", "february", 2),
        ("mar", "march", 3),
        ("apr", "april", 4),
        ("may", "may", 5),
        ("jun", "june", 6),
        ("jul", "july", 7),
        ("aug", "august", 8),
        ("sep", "september", 9),
        ("oct", "october", 10),
        ("nov", "november", 11),
        ("dec", "december", 12),
    ];
    let lower = t.to_ascii_lowercase();
    MONTHS
        .iter()
        .find(|(abbr, full, _)| lower == *abbr || lower == *full)
        .map(|(_, _, n)| *n)
}

// ── Writing ─────────────────────────────────────────────────────────────────

/// The nodes of XML kept in a property.
pub(super) fn kept_xml(xml: &str) -> Vec<JNode> {
    parse_str(xml).0.nodes
}

pub(super) fn element(name: &str, attrs: Vec<Attribute<'static>>, children: Vec<JNode>) -> JNode {
    JNode::Element {
        name: name.to_string(),
        attrs,
        self_closing: children.is_empty(),
        children,
        span: Span::NONE,
    }
}

pub(super) fn text(content: impl Into<String>) -> JNode {
    JNode::Text {
        content: content.into(),
        span: Span::NONE,
    }
}

pub(super) fn raw(content: &str) -> JNode {
    JNode::Raw {
        content: content.to_string(),
        span: Span::NONE,
    }
}

/// `<day>`, `<month>` and `<year>`.
pub(super) fn date_elements(date: &Date) -> Vec<JNode> {
    ["day", "month", "year"]
        .into_iter()
        .filter_map(|name| match date.get(name) {
            Some(PropValue::Int(n)) => {
                let digits = if name == "year" { 4 } else { 2 };
                Some(element(name, vec![], vec![text(format!("{n:0digits$}"))]))
            }
            _ => None,
        })
        .collect()
}

/// Write the two elements. `problem` is told about each entry that can't be written.
pub(super) fn write(metadata: &Properties, mut problem: impl FnMut(&str, &str)) -> Vec<JNode> {
    let mut journal = kept(metadata, JOURNAL);
    let mut article = kept(metadata, ARTICLE);
    let before = describe(journal.as_ref(), article.as_ref());

    let is_same = |key: &str| {
        before
            .get(key)
            .is_some_and(|old| metadata.get_str(key) == Some(old))
    };
    let mut changed: Vec<(&str, &PropValue)> = metadata
        .iter()
        .map(|(key, value)| (key.as_str(), value))
        .filter(|(key, _)| !key.starts_with("jats:") && !is_same(key))
        .collect();
    let removed: Vec<&str> = before
        .keys()
        .map(String::as_str)
        .filter(|key| !metadata.contains(key))
        .collect();
    if changed.is_empty() && removed.is_empty() {
        return [JOURNAL, ARTICLE]
            .into_iter()
            .filter_map(|name| metadata.get_str(&format!("jats:{name}")).map(raw))
            .collect();
    }

    changed.sort_unstable_by_key(|(key, _)| *key);
    let mut meta = article
        .take()
        .unwrap_or_else(|| element(ARTICLE, vec![], vec![]));
    for key in removed {
        if !remove(&mut meta, key)
            && let Some(journal) = &mut journal
        {
            remove(journal, key);
        }
    }
    for (key, value) in changed {
        let Some(values) = scalars(value) else {
            problem(key, "JATS metadata can't be structured this way");
            continue;
        };
        if set(&mut meta, key, &values) {
            continue;
        }
        if before.contains_key(key) {
            let in_journal = journal
                .as_mut()
                .is_some_and(|j| replace_text(j, key, &values));
            if !replace_text(&mut meta, key, &values) && !in_journal {
                problem(
                    key,
                    "the element it was read from is structured, and kept unchanged",
                );
            }
            continue;
        }
        add_custom(&mut meta, key, &values);
    }
    let is_empty =
        |n: &JNode| children(Some(n)).is_empty() && n.attrs().is_none_or(<[_]>::is_empty);
    journal
        .into_iter()
        .chain(Some(meta).filter(|meta| !is_empty(meta)))
        .collect()
}

/// The texts of a value: one, or those of a list.
fn scalars(value: &PropValue) -> Option<Vec<String>> {
    Some(match value {
        PropValue::String(text) => vec![text.clone()],
        PropValue::Int(n) => vec![n.to_string()],
        PropValue::Float(n) => vec![n.to_string()],
        PropValue::Bool(b) => vec![b.to_string()],
        PropValue::List(items) => {
            let items: Option<Vec<_>> = items.iter().map(scalars).collect();
            items?.concat()
        }
        PropValue::Map(date) if date.contains_key("year") => vec![iso_date(date)],
        _ => return None,
    })
}

fn children_mut(node: &mut JNode) -> Option<&mut Vec<JNode>> {
    match node {
        JNode::Element { children, .. } => Some(children),
        _ => None,
    }
}

/// Add `child` to `<article-meta>` at the first place where it is allowed.
fn insert(meta: &mut JNode, child: JNode) {
    let rank = |node: &JNode| ORDER.iter().position(|name| node.name() == Some(name));
    let own = rank(&child);
    if let Some(children) = children_mut(meta) {
        let at = children.iter().position(|n| rank(n) > own);
        children.insert(at.unwrap_or(children.len()), child);
    }
}

/// The first child called `name`, added if there is none.
fn child<'a>(meta: &'a mut JNode, name: &str) -> Option<&'a mut Vec<JNode>> {
    let is_wanted = |n: &JNode| n.name() == Some(name);
    if !children(Some(meta)).iter().any(is_wanted) {
        insert(meta, element(name, vec![], vec![]));
    }
    children_mut(children_mut(meta)?.iter_mut().find(|n| is_wanted(n))?)
}

fn remove_children(node: &mut JNode, is_unwanted: impl Fn(&JNode) -> bool) -> bool {
    let Some(children) = children_mut(node) else {
        return false;
    };
    let before = children.len();
    children.retain(|n| !is_unwanted(n));
    children.len() < before
}

/// Remove the elements that the metadata `key` was read from.
fn remove(meta: &mut JNode, key: &str) -> bool {
    let in_groups = |meta: &mut JNode, group: &str, is_unwanted: &dyn Fn(&JNode) -> bool| {
        let groups = children_mut(meta).into_iter().flatten();
        groups
            .filter(|n| n.name() == Some(group))
            .fold(false, |any, group| {
                remove_children(group, is_unwanted) || any
            })
    };
    match key {
        "title" => in_groups(meta, "title-group", &|n| n.name() == Some("article-title")),
        "author" => in_groups(meta, "contrib-group", &is_author),
        "date" => remove_children(meta, |n| n.name() == Some("pub-date")),
        "keywords" => remove_children(meta, |n| n.name() == Some("kwd-group")),
        _ => {
            in_groups(meta, "title-group", &|n| n.name() == Some(key))
                || remove_children(meta, |n| n.name() == Some(key))
        }
    }
}

/// Write an entry that means the same in every format. False if `key` isn't one.
fn set(meta: &mut JNode, key: &str, values: &[String]) -> bool {
    let joined = values.join("; ");
    match key {
        "title" | "subtitle" => {
            remove(meta, key);
            let tag = if key == "title" { "article-title" } else { key };
            if let Some(titles) = child(meta, "title-group") {
                let at = match titles
                    .iter()
                    .position(|n| n.name() == Some("article-title"))
                {
                    Some(title) if key == "subtitle" => title + 1,
                    _ => 0,
                };
                titles.insert(at, element(tag, vec![], vec![text(joined)]));
            }
        }
        "author" => {
            remove(meta, key);
            if let Some(group) = child(meta, "contrib-group") {
                let authors = values.iter().flat_map(|v| v.split(';')).map(|author| {
                    let name = element("string-name", vec![], vec![text(author.trim())]);
                    let kind = Attribute::new("contrib-type", "author");
                    element("contrib", vec![kind], vec![name])
                });
                group.splice(0..0, authors);
            }
        }
        "date" => {
            remove(meta, key);
            insert(meta, publication_date(&joined));
        }
        "keywords" => {
            remove(meta, key);
            let keywords = values.iter().flat_map(|v| v.split(','));
            let keywords = keywords.map(|k| element("kwd", vec![], vec![text(k.trim())]));
            insert(meta, element("kwd-group", vec![], keywords.collect()));
        }
        "abstract" => {
            remove(meta, key);
            let paragraphs = values.iter().flat_map(|v| v.split("\n\n"));
            let paragraphs = paragraphs.map(|p| element("p", vec![], vec![text(p)]));
            insert(meta, element("abstract", vec![], paragraphs.collect()));
        }
        _ => return false,
    }
    true
}

fn publication_date(date: &str) -> JNode {
    let day = date.split(['T', ' ']).next().unwrap_or_default();
    match parse_iso_date(day) {
        Some(parts) => {
            let iso = Attribute::new("iso-8601-date", date.to_string());
            element("pub-date", vec![iso], date_elements(&parts))
        }
        None => {
            let date = element("string-date", vec![], vec![text(date)]);
            element("pub-date", vec![], vec![date])
        }
    }
}

/// Replace the elements called `name` by one with this text, if they contain nothing else.
fn replace_text(meta: &mut JNode, name: &str, values: &[String]) -> bool {
    let is_wanted = |n: &JNode| n.name() == Some(name);
    let is_text = |n: &JNode| matches!(n, JNode::Text { .. } | JNode::Cdata { .. });
    let mut wanted = children(Some(meta))
        .iter()
        .filter(|n| is_wanted(n))
        .peekable();
    if wanted.peek().is_none() || !wanted.all(|n| children(Some(n)).iter().all(is_text)) {
        return false;
    }
    let Some(siblings) = children_mut(meta) else {
        return false;
    };
    let at = siblings.iter().position(is_wanted).unwrap_or(0);
    let attrs = siblings[at].attrs().unwrap_or_default().to_vec();
    siblings.retain(|n| !is_wanted(n));
    siblings.insert(at, element(name, attrs, vec![text(values.join("; "))]));
    true
}

/// `<custom-meta>` is for "metadata not already defined in the Tag Set".
fn add_custom(meta: &mut JNode, name: &str, values: &[String]) {
    if let Some(group) = child(meta, "custom-meta-group") {
        group.extend(values.iter().map(|value| {
            let name = element("meta-name", vec![], vec![text(name)]);
            let value = element("meta-value", vec![], vec![text(value.clone())]);
            element("custom-meta", vec![], vec![name, value])
        }));
    }
}
