//! One bibliography field of the IR → RIS fields.
//!
//! The source format's own name for the field decides the tag if RIS has one
//! for it, else `field:role`. What has no tag becomes an `N1` note, with a
//! warning.

use super::date::iso_date;
use super::name::{normalized, person_name};
use super::write::{EntryWriter, plain_text};
use crate::scan::is_field_tag;
use rescribe_core::{Node, PropValue, Severity};
use rescribe_std::{node, prop};

/// Properties that hold the source format's name for a field, and the RIS tag
/// for each name.
const FIELD_NAMES: [(&str, fn(&str) -> Option<&'static str>); 6] = [
    ("bibtex:field", crate::bibtex_field_to_ris),
    ("csl:field", crate::csl_field_to_ris),
    ("endnote:field", crate::endnote_field_to_ris),
    ("docbook:tag", xml_field_to_ris),
    ("jats:tag", xml_field_to_ris),
    ("tei:tag", xml_field_to_ris),
];

/// The DocBook, JATS and TEI elements whose role in the IR is `misc`.
fn xml_field_to_ris(name: &str) -> Option<&'static str> {
    Some(match name {
        "abstract" => "AB",
        "keyword" => "KW",
        "note" | "annotation" | "comment" => "N1",
        "year" | "date" | "pubdate" => "PY",
        "isbn" | "issn" => "SN",
        "ext-link" | "uri" => "UR",
        "series" => "T3",
        "chapter-title" => "TI",
        _ => return None,
    })
}

fn role_to_ris(role: &str) -> Option<&'static str> {
    Some(match role {
        "author" => "AU",
        "editor" => "A2",
        "title" => "TI",
        "publisher" => "PB",
        "publisher_location" => "CY",
        "edition" => "ET",
        "volume" => "VL",
        "issue" => "IS",
        "page_first" => "SP",
        "page_last" => "EP",
        _ => return None,
    })
}

pub(super) fn is_name_prop(key: &str) -> bool {
    FIELD_NAMES.iter().any(|(name, _)| *name == key)
}

/// Whether `field` is the title of the entry itself, not of what it is part of.
pub(super) fn is_title(field: &Node) -> bool {
    field.props.get_str(prop::FIELD_ROLE) == Some("title")
        || field.props.get_str("jats:tag") == Some("chapter-title")
}

impl EntryWriter<'_> {
    /// `parent` is the entry that `field` is in.
    pub(super) fn field(&mut self, field: &Node, parent: &Node) {
        let props = &field.props;
        if let Some(tag) = props.get_str("ris:field") {
            if !tag.is_empty() && !is_field_tag(tag) {
                self.report.noted(tag);
            }
            self.entry.add_field(tag, &plain_text(field));
            return;
        }
        let source = FIELD_NAMES
            .iter()
            .find_map(|(key, tag)| Some((*key, props.get_str(key)?, tag)));
        let (format, name, named_tag) = match source {
            Some((key, name, tag)) => (key, name, tag(name)),
            None => ("", "", None),
        };
        let is_xml = matches!(format, "docbook:tag" | "jats:tag" | "tei:tag");
        let mut text = plain_text(field);
        if is_xml {
            text = normalized(&text);
        }
        let role = props.get_str(prop::FIELD_ROLE).unwrap_or("misc");
        self.lost_field_props(field, role);
        if text.is_empty() {
            return;
        }

        let is_pages = match name {
            "pages" | "page" | "pagenums" => true,
            "biblScope" => matches!(props.get_str("tei:attr:unit"), Some("page" | "pp")),
            _ => false,
        };
        if is_pages && role == "misc" {
            self.pages(&text);
            return;
        }
        if format == "jats:tag" && matches!(name, "month" | "day") {
            if !self
                .date
                .as_ref()
                .is_some_and(|(date, _)| date.contains_key(name))
            {
                self.note(name, &text);
            }
            return;
        }

        let tag = match role {
            "container_title" => Some(named_tag.unwrap_or_else(|| self.container_tag(name))),
            "identifier" => {
                let scheme = props.get_str(prop::FIELD_SCHEME);
                match scheme.unwrap_or(name).to_ascii_lowercase().as_str() {
                    "doi" => Some("DO"),
                    "url" | "uri" => Some("UR"),
                    "isbn" | "issn" | "sn" => Some("SN"),
                    _ => {
                        self.note(scheme.unwrap_or(name), &text);
                        return;
                    }
                }
            }
            _ => named_tag.or_else(|| role_to_ris(role)),
        };
        match tag {
            Some(tag @ ("AU" | "A2" | "A3" | "A4")) => {
                let (person, rest) = person_name(field).unwrap_or((text, Vec::new()));
                self.entry.add_field(tag, &person);
                for text in rest {
                    self.note(role, &text);
                }
            }
            Some("TI") if is_series(parent) => self.entry.add_field("T3", &text),
            Some("TI") if self.entry.get_first("TI").is_some() => {
                self.entry.add_field("T2", &text);
            }
            Some("PY") => self.date_field(name, &text),
            // BibTeX and CSL have one field for all keywords.
            Some("KW") if matches!(format, "bibtex:field" | "csl:field") => {
                let separator = if text.contains(';') { ';' } else { ',' };
                for keyword in text.split(separator).map(str::trim) {
                    if !keyword.is_empty() {
                        self.entry.add_field("KW", keyword);
                    }
                }
            }
            // The text of a link need not be its URL.
            Some("UR") if text.contains(char::is_whitespace) => self.note(name, &text),
            Some(tag) => self.entry.add_field(tag, &text),
            None => self.note(name, &text),
        }
    }

    fn container_tag(&self, name: &str) -> &'static str {
        match self.entry.entry_type.as_str() {
            "JOUR" | "EJOUR" | "JFULL" | "INPR" | "ABST" | "MGZN" | "NEWS" => "JO",
            // JATS has the title of a book, unless it cites a part of it, in
            // the same element as that of a journal.
            "BOOK" | "RPRT" | "THES" | "COMP" | "DATA" | "ELEC" | "PAT"
                if name == "source" && !self.has_title =>
            {
                "TI"
            }
            "GEN" => "JO",
            _ => "T2",
        }
    }

    fn date_field(&mut self, name: &str, text: &str) {
        match (iso_date(text), &self.date) {
            (Some(date), None) => self.date = Some((date, None)),
            // Says no more than the date of the entry.
            (Some(date), Some((known, _)))
                if date
                    .iter()
                    .all(|(key, value)| known.get(key) == Some(value)) => {}
            (None, None) if self.entry.get_first("PY").is_none() => {
                self.entry.add_field("PY", text);
            }
            _ => self.note(name, text),
        }
    }

    /// Keep a value RIS has no tag for, labeled with its name.
    fn note(&mut self, name: &str, text: &str) {
        if name.is_empty() {
            self.entry.add_field("N1", text);
        } else {
            self.entry.add_field("N1", &format!("{name}: {text}"));
        }
        self.report.noted(name);
    }

    /// A lone page, or a range written `1-10`, `1--10` or with an en dash.
    fn pages(&mut self, text: &str) {
        let parts: Vec<&str> = text
            .split(['-', '\u{2013}'])
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        if let [first, last] = parts[..] {
            self.entry.add_field("SP", first);
            self.entry.add_field("EP", last);
        } else {
            self.entry.add_field("SP", text);
        }
    }

    fn lost_field_props(&mut self, field: &Node, role: &str) {
        // The attribute that the scheme came from may be there as well.
        let scheme = field.props.get_str(prop::FIELD_SCHEME);
        for (key, value) in super::write::sorted_props(&field.props) {
            let written = matches!(
                key.as_str(),
                // `docbook:pagenums` repeats the text; the unit is used above.
                prop::FIELD_ROLE | prop::FIELD_SCHEME | "docbook:pagenums" | "tei:attr:unit"
            ) || is_name_prop(key)
                || (key == "jats:person-group-type"
                    && matches!(value, PropValue::String(group) if group == role))
                || matches!(value, PropValue::String(text) if Some(text.as_str()) == scheme);
            if !written {
                self.report.lost_property(node::BIBLIOGRAPHY_FIELD, key);
            }
        }
        let mut stack: Vec<&Node> = field.children.iter().collect();
        while let Some(node) = stack.pop() {
            let kind = node.kind.as_str();
            if !matches!(kind, node::TEXT | node::SPAN | node::SOFT_BREAK) {
                self.report.simplified(
                    Severity::Minor,
                    kind,
                    format!("RIS fields hold only text: `{kind}` was reduced to its text"),
                );
            }
            stack.extend(&node.children);
        }
    }
}

/// Whether `entry` describes the series that its parent is part of.
fn is_series(entry: &Node) -> bool {
    entry.props.get_str("tei:tag") == Some("series")
        || entry.props.get_str("docbook:biblioset-relation") == Some("series")
}
