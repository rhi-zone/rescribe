//! rescribe IR → RIS. See the reader module for the IR shape.
//!
//! Entries read from another format have no `ris:` properties. Their type, key
//! and fields are mapped from that format's own names (`bibtex:field`,
//! `csl:field`, ...).

use super::date::{Date, completed_date, iso_date, parse_date};
use super::field::{is_name_prop, is_title};
use crate::{LineEnding, RisDoc, RisEntry, RisField, Span, StrayLine};
use rescribe_core::{
    ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue, Severity,
    WarningKind,
};
use rescribe_std::{node, prop};
use std::collections::HashSet;

/// Emit a document as RIS.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document as RIS with options.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut ris = RisDoc::default();
    let mut stray = Vec::new();
    let mut report = Report::default();
    for (key, _) in sorted_props(&doc.metadata) {
        report.lost_property(node::DOCUMENT, key);
    }
    let mut stack: Vec<&Node> = doc.content.children.iter().rev().collect();
    while let Some(node) = stack.pop() {
        match node.kind.as_str() {
            node::BIBLIOGRAPHY_ENTRY => ris.entries.push(RisEntry {
                leading: std::mem::take(&mut stray),
                ..entry(node, &mut report)
            }),
            node::RAW_BLOCK if node.props.get_str(prop::FORMAT) == Some("ris") => {
                let text = node.props.get_str(prop::CONTENT).unwrap_or_default();
                stray.push(StrayLine {
                    text: text.to_string(),
                    span: Span::NONE,
                });
            }
            kind => {
                if kind == node::BIBLIOGRAPHY {
                    ris.bom |= node.props.get_bool("ris:bom").unwrap_or(false);
                    match node.props.get_str("ris:line-ending") {
                        Some("crlf") => ris.line_ending = LineEnding::CrLf,
                        Some("cr") => ris.line_ending = LineEnding::Cr,
                        _ => {}
                    }
                } else if node.children.is_empty() {
                    report.unsupported(kind, "RIS holds only bibliography entries");
                }
                stack.extend(node.children.iter().rev());
            }
        }
    }
    ris.trailing = stray;
    Ok(ConversionResult::with_warnings(
        crate::emit(&ris).into_bytes(),
        report.warnings,
    ))
}

const KEY_PROPS: [&str; 4] = ["bibtex:key", "csl:id", "endnote:key", prop::ID];

/// Properties naming the reference type, and how to map each.
const TYPE_PROPS: [(&str, fn(&str) -> &'static str); 5] = [
    ("bibtex:entry-type", crate::bibtex_type_to_ris),
    ("csl:type", crate::csl_type_to_ris),
    ("endnote:ref-type-name", crate::endnote_type_to_ris),
    ("endnote:type", crate::endnote_type_to_ris),
    (
        "jats:attr:publication-type",
        crate::jats_publication_type_to_ris,
    ),
];

pub(super) struct EntryWriter<'a> {
    pub(super) entry: RisEntry,
    pub(super) report: &'a mut Report,
    /// The entry's date, and the node that has it as a property, if any.
    pub(super) date: Option<(Date, Option<&'a Node>)>,
    pub(super) has_title: bool,
}

fn entry(root: &Node, report: &mut Report) -> RisEntry {
    // Nested entries (an article within its journal, say) share one record,
    // and so do nested fields.
    let mut entries = vec![root];
    let mut parts = Vec::new();
    let mut stack: Vec<(&Node, &Node)> = root.children.iter().rev().map(|c| (root, c)).collect();
    while let Some((parent, child)) = stack.pop() {
        let is_field = |n: &Node| n.kind.as_str() == node::BIBLIOGRAPHY_FIELD;
        if child.kind.as_str() == node::BIBLIOGRAPHY_ENTRY {
            entries.push(child);
            stack.extend(child.children.iter().rev().map(|c| (child, c)));
        } else if is_field(child) && child.children.iter().any(is_field) {
            stack.extend(child.children.iter().rev().map(|c| (parent, c)));
        } else {
            parts.push((parent, child));
        }
    }

    let dated = entries.iter().copied().find_map(|entry| {
        let Some(PropValue::Map(date)) = entry.props.get(prop::DATE) else {
            return None;
        };
        Some((date.clone(), Some(entry)))
    });
    let mut writer = EntryWriter {
        entry: RisEntry::new(&entry_type(root, &parts, report)),
        report,
        date: dated,
        has_title: parts.iter().any(|(_, part)| is_title(part)),
    };
    let key = KEY_PROPS.iter().find_map(|key| root.props.get_str(key));
    if !root.props.contains("ris:type")
        && let Some(key) = key
    {
        writer.entry.add_field("ID", key);
    }
    for entry in entries {
        writer.lost_entry_props(entry, std::ptr::eq(entry, root), key);
    }
    for (parent, part) in parts {
        match part.kind.as_str() {
            node::BIBLIOGRAPHY_FIELD => writer.field(part, parent),
            // Citations that are written out have text between their fields.
            node::TEXT => writer.text_between_fields(part),
            kind => writer
                .report
                .unsupported(kind, "RIS entries hold only fields"),
        }
    }
    writer.date_lines();
    writer.entry
}

fn entry_type(root: &Node, parts: &[(&Node, &Node)], report: &mut Report) -> String {
    if let Some(ris_type) = root.props.get_str("ris:type") {
        return ris_type.to_string();
    }
    let source = TYPE_PROPS.iter().find_map(|(key, map)| {
        let name = root.props.get_str(key).filter(|name| !name.is_empty())?;
        Some((name, map(name)))
    });
    let Some((name, ris_type)) = source else {
        return "GEN".to_string();
    };
    let is_chapter =
        |(_, part): &(&Node, &Node)| part.props.get_str("jats:tag") == Some("chapter-title");
    if ris_type == "BOOK" && parts.iter().any(is_chapter) {
        return "CHAP".to_string();
    }
    if ris_type == "GEN" && !matches!(name, "misc" | "document" | "Generic" | "13") {
        report.simplified(
            Severity::Minor,
            name,
            format!("no RIS reference type is known for `{name}`: wrote the generic `GEN`"),
        );
    }
    ris_type.to_string()
}

impl EntryWriter<'_> {
    /// Report the properties of an entry that the record does not have. `id`
    /// is the record's key.
    fn lost_entry_props(&mut self, entry: &Node, is_root: bool, id: Option<&str>) {
        let date = match (&self.date, entry.props.get(prop::DATE)) {
            (Some((date, _)), Some(PropValue::Map(own))) if date == own => Some(date.clone()),
            _ => None,
        };
        let says_date = |value: &PropValue| match value {
            PropValue::String(text) => date.is_some() && iso_date(text) == date,
            _ => false,
        };
        for (key, value) in sorted_props(&entry.props) {
            let is_type = TYPE_PROPS.iter().any(|(name, _)| *name == key);
            let written = match key.as_str() {
                prop::DATE => date.is_some(),
                "bibtex:raw-date" | "tei:date-text" | "jats:date-attr:iso-8601-date" => {
                    says_date(value)
                }
                "tei:date-attr" => matches!(value, PropValue::String(attr) if attr == "when"),
                // The record's XML, whose fields are mapped, and whether the
                // date had an element of its own.
                "endnote:raw" | "jats:date-element" => true,
                "docbook:biblioset-relation" => true,
                _ if is_type => is_root,
                key if is_name_prop(key) || key.starts_with("ris:") => true,
                _ => {
                    is_root && matches!(value, PropValue::String(text) if Some(text.as_str()) == id)
                }
            };
            if !written {
                self.report.lost_property(node::BIBLIOGRAPHY_ENTRY, key);
            }
        }
    }

    fn text_between_fields(&mut self, text: &Node) {
        let content = text.props.get_str(prop::CONTENT).unwrap_or_default();
        if content.contains(char::is_alphanumeric) {
            self.entry.add_field("N1", content.trim());
            self.report.simplified(
                Severity::Minor,
                node::TEXT,
                "RIS has no text between fields: wrote it as an `N1` note",
            );
        } else if !content.trim().is_empty() {
            self.report.simplified(
                Severity::Info,
                "punctuation",
                "RIS has no punctuation between fields: dropped it",
            );
        }
    }

    /// Write the year as `PY`, and as `DA` the full date if more is known.
    ///
    /// The format as first published has only `PY`, as `YYYY/MM/DD/other` with
    /// all its slashes even if parts are missing (`1999///`). Current readers
    /// disagree: Pandoc takes the empty parts for zeros, and ignores a `PY`
    /// that has a month.
    fn date_lines(&mut self) {
        let Some((date, node)) = self.date.take() else {
            return;
        };
        let source = |key: &str| node.and_then(|node| node.props.get_str(key));
        let index = |key: &str| {
            let index = node.and_then(|node| node.props.get_int(key)).unwrap_or(0);
            usize::try_from(index).unwrap_or(0)
        };
        let tag = source("ris:date-tag").unwrap_or("PY");

        // The source text is stale if the date was changed since.
        if let Some(text) = source("ris:date") {
            let full = source("ris:full-date");
            let year = parse_date(text);
            let read = match (&year, full) {
                (Some(year), Some(full)) => completed_date(year, full),
                _ => year,
            };
            if read.as_ref() == Some(&date) {
                let mut lines = vec![(index("ris:date-index"), tag, text)];
                lines.extend(full.map(|full| (index("ris:full-date-index"), "DA", full)));
                lines.sort_by_key(|(index, ..)| *index);
                for (index, tag, value) in lines {
                    self.insert(index, tag, value.to_string());
                }
                return;
            }
        }

        let part = |key: &str, max: i64| match date.get(key) {
            Some(PropValue::Int(value)) if (1..=max).contains(value) => Some(*value),
            _ => None,
        };
        let (year, month) = (part("year", 9999), part("month", 12));
        let day = month.and_then(|_| part("day", 31));
        let mut keys: Vec<&String> = date.keys().collect();
        keys.sort();
        for key in keys {
            let is_written = match key.as_str() {
                "year" => year.is_some(),
                "month" => year.and(month).is_some(),
                "day" => year.and(day).is_some(),
                _ => false,
            };
            if !is_written {
                self.report.warn(
                    Severity::Major,
                    WarningKind::UnsupportedProperty(format!("{}/{key}", prop::DATE)),
                    format!(
                        "RIS dates are a year, a month in it and a day in that: dropped the {key}"
                    ),
                );
            }
        }
        let Some(year) = year else {
            return;
        };
        let at = index("ris:date-index");
        if let Some(month) = month {
            let day = day.map(|day| format!("/{day:02}")).unwrap_or_default();
            self.insert(at, "DA", format!("{year:04}/{month:02}{day}"));
        }
        let tag = if tag == "DA" { "PY" } else { tag };
        self.insert(at, tag, format!("{year:04}"));
    }

    fn insert(&mut self, index: usize, tag: &str, value: String) {
        let index = index.min(self.entry.fields.len());
        let field = RisField {
            tag: tag.to_string(),
            value,
            span: Span::NONE,
        };
        self.entry.fields.insert(index, field);
    }
}

/// The text of a node's descendants.
pub(super) fn plain_text(node: &Node) -> String {
    let mut text = String::new();
    let mut stack = vec![node];
    while let Some(node) = stack.pop() {
        match node.props.get_str(prop::CONTENT) {
            Some(content) => text.push_str(content),
            None if matches!(node.kind.as_str(), node::SOFT_BREAK | node::LINE_BREAK) => {
                text.push(' ');
            }
            None => {}
        }
        stack.extend(node.children.iter().rev());
    }
    text
}

/// Properties are unordered; sorting makes the warnings deterministic.
pub(super) fn sorted_props(props: &rescribe_core::Properties) -> Vec<(&String, &PropValue)> {
    let mut props: Vec<_> = props.iter().collect();
    props.sort_by_key(|(key, _)| *key);
    props
}

/// The warnings of a conversion, each once.
#[derive(Default)]
pub(super) struct Report {
    warnings: Vec<FidelityWarning>,
    messages: HashSet<String>,
}

impl Report {
    fn warn(&mut self, severity: Severity, kind: WarningKind, message: impl Into<String>) {
        let message = message.into();
        if self.messages.insert(message.clone()) {
            self.warnings
                .push(FidelityWarning::new(severity, kind, message));
        }
    }

    pub(super) fn simplified(
        &mut self,
        severity: Severity,
        name: &str,
        message: impl Into<String>,
    ) {
        self.warn(severity, WarningKind::Simplified(name.to_string()), message);
    }

    pub(super) fn noted(&mut self, name: &str) {
        self.simplified(
            Severity::Minor,
            name,
            format!("no RIS tag is known for `{name}`: wrote it as an `N1` note"),
        );
    }

    fn unsupported(&mut self, kind: &str, reason: &str) {
        self.warn(
            Severity::Major,
            WarningKind::UnsupportedNode(kind.to_string()),
            format!("{reason}: dropped `{kind}`"),
        );
    }

    pub(super) fn lost_property(&mut self, kind: &str, key: &str) {
        self.warn(
            Severity::Minor,
            WarningKind::UnsupportedProperty(key.to_string()),
            format!("RIS has no `{key}` on `{kind}`"),
        );
    }
}

#[cfg(all(test, feature = "reader-ast"))]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn emit_str(doc: &Document) -> (String, Vec<FidelityWarning>) {
        let output = emit(doc).unwrap();
        (String::from_utf8(output.value).unwrap(), output.warnings)
    }

    fn emit_entry(entry: Node) -> (String, Vec<FidelityWarning>) {
        emit_str(&Document::new().with_content(
            Node::new(node::DOCUMENT).child(Node::new(node::BIBLIOGRAPHY).child(entry)),
        ))
    }

    fn date(parts: &[(&str, i64)]) -> PropValue {
        let part = |&(key, value): &(&str, i64)| (key.to_string(), PropValue::Int(value));
        PropValue::Map(parts.iter().map(part).collect::<HashMap<_, _>>())
    }

    #[test]
    fn documents_round_trip_through_the_ir() {
        for input in [
            "TY  - JOUR\nAU  - A\nPY  - 2020\nKW  - \nJO  - J\nJO  - K\nER  - \n\n",
            "\u{feff}Banner\r\nTY  - BOOK\r\nY1  - 2020/01//Spring\r\nAB  - a\r\n\r\nb\r\nER  - \r\n\r\nend\r\n",
            "TY  - JOUR\nDA  - 2020/03/15/Spring\nAU  - A\nPY  - 2020\nTI  - T\nER  - \n\n",
            "TY  - JOUR\nPY  - 2020///\nTI  - T\nDA  - 2020/03\nER  - \n\n",
            "TY  - JOUR\nTI  - T\nDA  - 2020/03/15\nER  - \n\n",
            "TY  - JOUR\nPY  - 2020/03/15\nDA  - 2020/03/15\nER  - \n\n",
            "TY  - JOUR\nPY  - 2020\nDA  - 2021/03/15\nER  - \n\n",
        ] {
            let doc = super::super::parse(input).unwrap().value;
            let (output, warnings) = emit_str(&doc);
            assert_eq!(output, input);
            assert!(warnings.is_empty(), "{input}: {warnings:?}");
        }
    }

    #[test]
    fn a_full_date_is_written_as_a_year_and_a_date() {
        for (parts, expected) in [
            (vec![("year", 2020)], "PY  - 2020\n"),
            (
                vec![("year", 2020), ("month", 3)],
                "PY  - 2020\nDA  - 2020/03\n",
            ),
            (
                vec![("year", 2020), ("month", 3), ("day", 15)],
                "PY  - 2020\nDA  - 2020/03/15\n",
            ),
        ] {
            let value = date(&parts);
            let entry = Node::new(node::BIBLIOGRAPHY_ENTRY).prop(prop::DATE, value.clone());
            let (output, warnings) = emit_entry(entry);
            assert_eq!(output, format!("TY  - GEN\n{expected}ER  - \n\n"));
            assert!(warnings.is_empty());
            let read = super::super::parse(&output).unwrap().value;
            let entry = &read.content.children[0].children[0];
            assert_eq!(entry.props.get(prop::DATE), Some(&value));
            assert!(entry.children.is_empty());
        }
    }

    #[test]
    fn a_changed_date_replaces_the_source_text() {
        let input = "TY  - JOUR\nTI  - T\nPY  - 2020\nDA  - 2020/03/15\nER  - \n\n";
        let mut doc = super::super::parse(input).unwrap().value;
        let entry = &mut doc.content.children[0].children[0];
        entry
            .props
            .set(prop::DATE, date(&[("year", 2021), ("month", 4)]));
        assert_eq!(
            emit_str(&doc).0,
            "TY  - JOUR\nTI  - T\nPY  - 2021\nDA  - 2021/04\nER  - \n\n"
        );
    }

    #[test]
    fn date_parts_that_ris_cannot_hold_are_reported() {
        for (parts, expected) in [
            (vec![("month", 3)], ""),
            (vec![("year", 2020), ("day", 5)], "PY  - 2020\n"),
            (vec![("year", 2020), ("month", 21)], "PY  - 2020\n"),
            (vec![("year", 2020), ("season", 2)], "PY  - 2020\n"),
        ] {
            let entry = Node::new(node::BIBLIOGRAPHY_ENTRY).prop(prop::DATE, date(&parts));
            let (output, warnings) = emit_entry(entry);
            assert_eq!(output, format!("TY  - GEN\n{expected}ER  - \n\n"));
            assert_eq!(warnings.len(), 1);
        }
    }

    #[test]
    fn invalid_tags_become_notes() {
        let field = Node::new(node::BIBLIOGRAPHY_FIELD)
            .prop("ris:field", "ER")
            .child(Node::new(node::TEXT).prop(prop::CONTENT, "x"));
        let entry = Node::new(node::BIBLIOGRAPHY_ENTRY)
            .prop("ris:type", "JOUR")
            .child(field);
        let (output, warnings) = emit_entry(entry);
        assert_eq!(output, "TY  - JOUR\nN1  - ER: x\nER  - \n\n");
        assert_eq!(warnings.len(), 1);
    }
}
