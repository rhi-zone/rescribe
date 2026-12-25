//! RIS → rescribe IR.
//!
//! A document is one `bibliography` of `bibliography_entry` nodes holding one
//! `bibliography_field` per RIS field, in source order (see
//! `rescribe_std::node` and ADR 0005 in the rescribe repo). `field:role` gives
//! a field's meaning and `ris:field` its tag. The publication date is the
//! entry's `date` property instead of a field; `ris:date`, `ris:date-tag` and
//! `ris:date-index` keep its source text, tag and place. Lines outside entries
//! are `raw_block` nodes of format `ris` between the entries.

use super::date::{completed_date, parse_date};
use crate::{Diagnostic, LineEnding, RisDoc, RisEntry, StrayLine};
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, Severity, Span, WarningKind,
};
use rescribe_std::{PropValue, node, prop};

/// Parse RIS text into a document.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &Default::default())
}

/// Parse RIS text with options.
pub fn parse_with_options(
    input: &str,
    _options: &rescribe_core::ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    let (ris_doc, diagnostics) = crate::parse(input);
    let document =
        Document::new().with_content(Node::new(node::DOCUMENT).children(bibliography(&ris_doc)));
    let warnings = diagnostics.into_iter().map(warning).collect();
    Ok(ConversionResult::with_warnings(document, warnings))
}

fn warning(diagnostic: Diagnostic) -> FidelityWarning {
    let severity = match diagnostic.severity {
        crate::Severity::Info => Severity::Info,
        _ => Severity::Minor,
    };
    FidelityWarning::new(
        severity,
        WarningKind::Simplified(diagnostic.code.to_string()),
        diagnostic.message,
    )
    .at(Span {
        start: diagnostic.span.start,
        end: diagnostic.span.end,
    })
}

fn bibliography(doc: &RisDoc) -> Option<Node> {
    let mut children = Vec::new();
    for entry in &doc.entries {
        children.extend(entry.leading.iter().map(stray_to_node));
        children.push(entry_to_node(entry));
    }
    children.extend(doc.trailing.iter().map(stray_to_node));
    if children.is_empty() && !doc.bom {
        return None;
    }
    let mut node = Node::new(node::BIBLIOGRAPHY).children(children);
    if doc.bom {
        node = node.prop("ris:bom", true);
    }
    match doc.line_ending {
        LineEnding::Lf => {}
        LineEnding::CrLf => node = node.prop("ris:line-ending", "crlf"),
        LineEnding::Cr => node = node.prop("ris:line-ending", "cr"),
    }
    Some(node)
}

fn stray_to_node(line: &StrayLine) -> Node {
    Node::new(node::RAW_BLOCK)
        .prop(prop::FORMAT, "ris")
        .prop(prop::CONTENT, line.text.clone())
}

/// `field:role` for a tag. RIS does not say which of several journal name
/// variants is "the" container title, so all of them are.
fn field_role(tag: &str) -> &'static str {
    match tag {
        "AU" | "A1" => "author",
        "A2" | "ED" => "editor",
        "TI" | "T1" => "title",
        "JO" | "JF" | "JA" | "J1" | "J2" | "T2" => "container_title",
        "PB" => "publisher",
        "CY" => "publisher_location",
        "ET" => "edition",
        "VL" => "volume",
        "IS" => "issue",
        "SP" => "page_first",
        "EP" => "page_last",
        "DO" | "UR" | "SN" => "identifier",
        _ => "misc",
    }
}

/// `SN` holds an ISBN, ISSN or report number and RIS has no rule to tell which
/// (ADR 0008), so its scheme is named after the tag.
fn identifier_scheme(tag: &str) -> Option<&'static str> {
    match tag {
        "DO" => Some("doi"),
        "UR" => Some("url"),
        "SN" => Some("sn"),
        _ => None,
    }
}

fn entry_to_node(entry: &RisEntry) -> Node {
    let mut entry_node = Node::new(node::BIBLIOGRAPHY_ENTRY)
        .prop("ris:type", entry.entry_type.clone())
        .prop("ris:key", entry.generate_cite_key());

    // `Y1` is an older name for `PY`.
    let date = ["PY", "Y1", "DA"].iter().find_map(|tag| {
        let i = entry.fields.iter().position(|f| f.tag == *tag)?;
        Some((i, parse_date(&entry.fields[i].value)?))
    });
    let mut date_indices = [None; 2];
    if let Some((i, mut map)) = date {
        let field = &entry.fields[i];
        date_indices[0] = Some(i);
        // `PY` often has only the year, and `DA` the full date.
        let full = entry.fields.iter().enumerate().find_map(|(i, full)| {
            let is_date = full.tag == "DA" && field.tag != "DA";
            Some((i, completed_date(&map, &full.value).filter(|_| is_date)?))
        });
        if let Some((i, full)) = full {
            map = full;
            date_indices[1] = Some(i);
            entry_node = entry_node
                .prop("ris:full-date", entry.fields[i].value.clone())
                .prop("ris:full-date-index", i as i64);
        }
        entry_node = entry_node
            .prop(prop::DATE, PropValue::Map(map))
            .prop("ris:date", field.value.clone())
            .prop("ris:date-tag", field.tag.clone())
            .prop("ris:date-index", i as i64);
    }

    let mut has_title = false;
    for (i, field) in entry.fields.iter().enumerate() {
        if date_indices.contains(&Some(i)) {
            continue;
        }
        let mut role = field_role(&field.tag);
        if role == "title" && std::mem::replace(&mut has_title, true) {
            role = "misc";
        }
        let mut node = Node::new(node::BIBLIOGRAPHY_FIELD)
            .prop(prop::FIELD_ROLE, role)
            .prop("ris:field", field.tag.clone());
        if let Some(scheme) = identifier_scheme(&field.tag) {
            node = node.prop(prop::FIELD_SCHEME, scheme);
        }
        if !field.value.is_empty() {
            node = node.child(Node::new(node::TEXT).prop(prop::CONTENT, field.value.clone()));
        }
        entry_node = entry_node.child(node);
    }
    entry_node
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(input: &str) -> Node {
        let doc = parse(input).unwrap().value;
        doc.content.children[0].children[0].clone()
    }

    #[test]
    fn repeated_tags_all_become_fields() {
        let entry = entry("TY  - JOUR\nSN  - 1\nSN  - 2\nTI  - A\nT1  - A\nER  - \n");
        let roles: Vec<_> = entry
            .children
            .iter()
            .map(|c| c.props.get_str(prop::FIELD_ROLE).unwrap())
            .collect();
        assert_eq!(roles, ["identifier", "identifier", "title", "misc"]);
    }

    #[test]
    fn dates_are_structured() {
        let entry = entry("TY  - JOUR\nPY  - 2020/03/15/Spring\nER  - ");
        let Some(PropValue::Map(map)) = entry.props.get(prop::DATE) else {
            panic!("expected a structured date");
        };
        assert_eq!(map.get("year"), Some(&PropValue::Int(2020)));
        assert_eq!(map.get("month"), Some(&PropValue::Int(3)));
        assert_eq!(map.get("day"), Some(&PropValue::Int(15)));
    }

    #[test]
    fn unstructured_dates_stay_fields() {
        let entry = entry("TY  - JOUR\nPY  - in press\nER  - ");
        assert!(entry.props.get(prop::DATE).is_none());
        assert_eq!(entry.children.len(), 1);
    }

    #[test]
    fn diagnostics_become_warnings() {
        let warnings = parse("TY  - JOUR\nAU  - A\nAU - B").unwrap().warnings;
        let messages: Vec<_> = warnings.iter().map(|w| format!("{:?}", w.kind)).collect();
        assert_eq!(
            messages,
            [
                "Simplified(\"ris::malformed-tag\")",
                "Simplified(\"ris::missing-er\")"
            ]
        );
    }

    #[test]
    fn empty_input_has_no_bibliography() {
        assert!(parse("").unwrap().value.content.children.is_empty());
    }
}
