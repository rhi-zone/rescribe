//! Fields of entries that were read from other formats.

use super::text::{normalized, plain_text};
use super::types::Item;
use rescribe_core::Node;
use rescribe_std::{node, prop};

/// Where a field goes.
pub(super) enum Target {
    Path(&'static str),
    /// Like `Path`, but in a record of this type the element means something
    /// else.
    Misread(&'static str),
    /// To the notes, with this label.
    Note(String),
}

pub(super) fn target(field: &Node, item: Item) -> Target {
    const NAMES: [&str; 6] = [
        "bibtex:field",
        "csl:field",
        "ris:field",
        "docbook:tag",
        "jats:tag",
        "tei:tag",
    ];
    let name = NAMES.iter().find_map(|key| field.props.get_str(key));
    let role = field.props.get_str(prop::FIELD_ROLE).unwrap_or("misc");
    let note = |label: &str| Target::Note(label.to_string());
    match role {
        "misc" => {
            let name = name.unwrap_or(role);
            path_for_name(name, item).map_or_else(|| note(name), Target::Path)
        }
        "identifier" => {
            let scheme = field.props.get_str(prop::FIELD_SCHEME);
            let scheme = scheme.map(str::to_ascii_lowercase);
            match scheme.as_deref() {
                Some("doi") => Target::Path("electronic-resource-num"),
                Some("url" | "uri") => Target::Path("urls/web-urls/url"),
                Some(scheme) if scheme == item.isbn_scheme() => Target::Path("isbn"),
                // EndNote has a single field for all of these.
                Some("isbn" | "issn" | "report-number" | "patent-number") => {
                    Target::Misread("isbn")
                }
                Some(scheme) => note(scheme),
                None => note(name.unwrap_or(role)),
            }
        }
        _ => match item.path(role) {
            Some((path, true)) => Target::Path(path),
            Some((path, false)) => Target::Misread(path),
            None => note(role),
        },
    }
}

/// The element for a field without a role of its own.
fn path_for_name(name: &str, item: Item) -> Option<&'static str> {
    Some(match name {
        "abstract" | "AB" | "N2" => "abstract",
        "note" | "annote" | "annotation" | "comment" | "N1" => "notes",
        "RN" => "research-notes",
        "keywords" | "keyword" | "KW" => "keywords/keyword",
        "pages" | "page" => "pages",
        "date" | "issued" | "pubdate" | "year" | "DA" => "dates/pub-dates/date",
        "urldate" | "accessed" | "Y2" => "access-date",
        "language" | "langid" | "LA" => "language",
        "series" | "collection-title" | "T3" => item.series_path(),
        "chapter-title" => "titles/title",
        "shorttitle" | "title-short" | "ST" => "titles/short-title",
        "TT" => "titles/translated-title",
        "J2" => "titles/alt-title",
        "container-title-short" | "shortjournal" | "JA" => "periodical/abbr-1",
        "JF" => "periodical/full-title",
        "A3" => "tertiary-authors/author",
        "translator" | "A4" => "subsidiary-authors/author",
        "TA" => "translated-authors/author",
        "AD" => "auth-address",
        "type" | "genre" | "M3" => "work-type",
        "volumes" | "number-of-volumes" | "NV" => "num-vols",
        "SE" => "section",
        "RP" => "reprint-edition",
        "OP" => "orig-pub",
        "RI" => "reviewed-item",
        "call-number" | "CN" => "call-num",
        "AN" => "accession-num",
        "source" | "DB" => "remote-database-name",
        "DP" => "remote-database-provider",
        "ext-link" | "L2" => "urls/text-urls/url",
        "L1" => "urls/pdf-urls/url",
        "L3" => "urls/related-urls/url",
        "L4" => "urls/image-urls/url",
        "C1" => "custom1",
        "C2" => "custom2",
        "C3" => "custom3",
        "C4" => "custom4",
        "C5" => "custom5",
        "C6" => "custom6",
        "C7" => "custom7",
        _ => return None,
    })
}

/// A name whose parts are told apart, as EndNote writes it: `Family, Given,
/// Suffix`. `None` if the field just has text.
pub(super) fn person_name(field: &Node) -> Option<String> {
    const LABELS: [&str; 4] = ["csl:name-part", "jats:tag", "tei:tag", "docbook:tag"];
    let mut given = Vec::new();
    let mut family = Vec::new();
    let mut suffix = Vec::new();
    let mut rest = Vec::new();
    let mut stack: Vec<&Node> = field.children.iter().rev().collect();
    while let Some(part) = stack.pop() {
        let label = LABELS.iter().find_map(|key| part.props.get_str(key));
        let list = match label {
            Some("family" | "surname") => &mut family,
            // Honorifics have no place of their own.
            Some(
                "given" | "given-names" | "forename" | "firstname" | "givenname" | "othername"
                | "addName" | "prefix" | "honorific" | "roleName",
            ) => &mut given,
            Some("non-dropping-particle" | "dropping-particle" | "nameLink") => {
                let text = normalized(&plain_text(part));
                family.insert(0, text);
                continue;
            }
            Some("suffix" | "genName" | "lineage") => &mut suffix,
            _ if part.children.is_empty() => &mut rest,
            _ => {
                stack.extend(part.children.iter().rev());
                continue;
            }
        };
        list.push(normalized(&plain_text(part)));
    }
    // Punctuation between the parts.
    rest.retain(|text| text.contains(char::is_alphanumeric));
    if family.is_empty() {
        let is_split = field.children.len() > 1
            && field.children.iter().all(|c| c.kind.as_str() == node::TEXT);
        if given.is_empty() && !is_split {
            return None;
        }
        return Some([given, rest, suffix].concat().join(" "));
    }
    let mut name = family.join(" ");
    let given = [given, rest].concat().join(" ");
    if !given.is_empty() || !suffix.is_empty() {
        name = format!("{name}, {given}");
    }
    if !suffix.is_empty() {
        name = format!("{name}, {}", suffix.join(" "));
    }
    Some(name)
}
