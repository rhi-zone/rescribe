//! Names of people, from the parts the source format tells apart.

use super::write::plain_text;
use rescribe_core::Node;
use rescribe_std::{node, prop};

/// Properties that say which part of a name a node holds.
const PART_PROPS: [&str; 4] = ["csl:name-part", "jats:tag", "tei:tag", "docbook:tag"];

#[derive(Default)]
struct Name {
    honorific: Vec<String>,
    given: Vec<String>,
    particle: Vec<String>,
    family: Vec<String>,
    suffix: Vec<String>,
}

impl Name {
    /// `Last, First, Suffix`. RIS has no place for honorifics, so they go
    /// with the given names.
    fn format(&self) -> String {
        let join = |parts: [&[String]; 2]| parts.concat().join(" ");
        let given = join([&self.honorific, &self.given]);
        let last = join([&self.particle, &self.family]);
        let suffix = self.suffix.join(" ");
        if self.family.is_empty() {
            let parts = [given, last, suffix];
            return parts
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
        }
        match (given.is_empty(), suffix.is_empty()) {
            (true, true) => last,
            (false, true) => format!("{last}, {given}"),
            // An empty given name keeps the suffix in its place.
            (_, false) => format!("{last}, {given}, {suffix}"),
        }
    }
}

/// A person's name, and the texts in the field that are no part of it, such
/// as an affiliation. `None` if the field does not tell name parts apart: its
/// text is then the name as the source wrote it.
pub(super) fn person_name(field: &Node) -> Option<(String, Vec<String>)> {
    let mut name = Name::default();
    let mut rest = Vec::new();
    let mut has_parts = false;
    let mut stack: Vec<&Node> = field.children.iter().rev().collect();
    while let Some(part) = stack.pop() {
        let label = PART_PROPS.iter().find_map(|key| part.props.get_str(key));
        let list = match label {
            Some("family" | "surname") => &mut name.family,
            Some(
                "given" | "given-names" | "forename" | "firstname" | "givenname" | "othername"
                | "addName",
            ) => &mut name.given,
            Some("prefix" | "honorific" | "roleName") => &mut name.honorific,
            Some("non-dropping-particle" | "dropping-particle" | "nameLink") => &mut name.particle,
            Some("suffix" | "genName" | "lineage") => &mut name.suffix,
            _ if part.kind.as_str() == node::TEXT || part.children.is_empty() => {
                let text = part.props.get_str(prop::CONTENT).unwrap_or_default();
                // The rest is punctuation between the parts.
                if text.contains(char::is_alphanumeric) {
                    rest.push(normalized(text));
                }
                continue;
            }
            _ => {
                stack.extend(part.children.iter().rev());
                continue;
            }
        };
        has_parts = true;
        let text = normalized(&plain_text(part));
        if !text.is_empty() {
            list.push(text);
        }
    }
    has_parts.then(|| (name.format(), rest))
}

/// `text` with its white space collapsed, as in XML element content.
pub(super) fn normalized(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
