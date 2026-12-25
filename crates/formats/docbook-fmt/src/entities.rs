//! The replacement texts of a document's entities.

use std::collections::HashMap;
use std::sync::Arc;

use xml_entities::{
    DtdEntities, EntityDeclKind, EntityResolver, Resolution, Source, resolve_standard,
};

use crate::chars::is_char;
use crate::scan::{Reference, scan_reference};

/// Limit on the total of the replacement texts, both of the entities declared
/// and of the references to them.
const MAX_EXPANSION: usize = 16 * 1024 * 1024;

#[derive(Debug)]
pub(crate) struct Expansion {
    /// What the entity stands for in content, as XML that needs none of the
    /// document's declarations: references to declared entities are replaced,
    /// character references and the predefined entities are still there.
    pub xml: String,
    /// What it stands for in an attribute value (XML 1.0 section 3.3.3).
    pub attribute: String,
    /// `attribute` has references that can't be resolved, as `&name;`.
    pub unresolved: bool,
}

pub(crate) struct Entities {
    resolver: EntityResolver,
    /// The entities referenced so far, or why they have no replacement text.
    known: HashMap<String, Result<Arc<Expansion>, String>>,
    /// The `Expansion::xml` of the entities met while making another's.
    nested: HashMap<String, Arc<str>>,
    declared_len: usize,
    used_len: usize,
}

impl Entities {
    pub fn new(declared: DtdEntities) -> Self {
        Entities {
            resolver: EntityResolver::new(declared),
            known: HashMap::new(),
            nested: HashMap::new(),
            declared_len: 0,
            used_len: 0,
        }
    }

    /// The replacement for a reference to `name`, or why there is none.
    pub fn expand(&mut self, name: &str) -> Result<Arc<Expansion>, String> {
        const LIMIT: &str = "the document's entities stand for too much text";
        if !self.known.contains_key(name) {
            if self.declared_len > MAX_EXPANSION {
                return Err(LIMIT.to_string());
            }
            let expansion = self.build(name).map(Arc::new);
            if let Ok(expansion) = &expansion {
                self.declared_len += expansion.xml.len();
            }
            self.known.insert(name.to_string(), expansion);
        }
        let expansion = self.known[name].clone()?;
        let used = self.used_len.saturating_add(expansion.xml.len());
        if used > MAX_EXPANSION {
            return Err(LIMIT.to_string());
        }
        self.used_len = used;
        Ok(expansion)
    }

    fn build(&mut self, name: &str) -> Result<Expansion, String> {
        let xml = match self.resolver.try_resolve(name).map_err(|e| e.to_string())? {
            Resolution::Resolved {
                source: Source::Standard,
                text,
            } => Arc::from(escape(&text)),
            Resolution::Resolved { .. } => {
                flat_entity(self.resolver.declared(), &mut self.nested, name)
            }
            Resolution::ExternalUnresolved { system_id, .. } => {
                return Err(format!(
                    "the entity's text is in `{system_id}`, which isn't read"
                ));
            }
            Resolution::Unknown => return Err("the entity isn't declared".to_string()),
        };
        let (attribute, unresolved) = attribute_text(&xml);
        Ok(Expansion {
            xml: xml.to_string(),
            attribute,
            unresolved,
        })
    }
}

/// The replacement text of a declared entity that `try_resolve` has found to
/// be finite and of moderate depth.
fn flat_entity(
    declared: &DtdEntities,
    nested: &mut HashMap<String, Arc<str>>,
    name: &str,
) -> Arc<str> {
    if let Some(known) = nested.get(name) {
        return known.clone();
    }
    let text = match declared.get(name).map(|d| &d.kind) {
        Some(EntityDeclKind::Internal(value)) => Arc::from(flatten(declared, nested, value)),
        _ => Arc::from(""),
    };
    nested.insert(name.to_string(), Arc::clone(&text));
    text
}

fn flatten(declared: &DtdEntities, nested: &mut HashMap<String, Arc<str>>, value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let bytes = value.as_bytes();
    let mut copied = 0;
    let mut i = 0;
    // The quote around the attribute value being read, inside a tag.
    let mut in_tag = false;
    let mut quote = None;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'<' if !in_tag => {
                let rest = &value[i..];
                // References aren't recognized in these.
                let end = [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")]
                    .iter()
                    .find(|(open, _)| rest.starts_with(open))
                    .map(|(open, close)| {
                        rest[open.len()..]
                            .find(close)
                            .map_or(rest.len(), |at| open.len() + at + close.len())
                    });
                match end {
                    Some(len) => i += len,
                    None => {
                        in_tag = true;
                        i += 1;
                    }
                }
            }
            b'>' if quote.is_none() => {
                in_tag = false;
                i += 1;
            }
            b'"' | b'\'' if in_tag => {
                quote = match quote {
                    None => Some(b),
                    Some(open) if open == b => None,
                    other => other,
                };
                i += 1;
            }
            b'&' => {
                let Reference::Named(end) = scan_reference(bytes, i, i + 1) else {
                    i += 1;
                    continue;
                };
                let name = &value[i + 1..end];
                let replacement = match declared.get(name).map(|d| &d.kind) {
                    Some(EntityDeclKind::Internal(_)) => flat_entity(declared, nested, name),
                    Some(EntityDeclKind::External { .. }) => {
                        i = end + 1;
                        continue;
                    }
                    None => match resolve_standard(name) {
                        Some(text) => Arc::from(escape(text)),
                        None => {
                            i = end + 1;
                            continue;
                        }
                    },
                };
                out.push_str(&value[copied..i]);
                if quote.is_some() {
                    // Quotes in it don't end the value.
                    out.push_str(&replacement.replace('"', "&quot;").replace('\'', "&apos;"));
                } else {
                    out.push_str(&replacement);
                }
                i = end + 1;
                copied = i;
            }
            _ => i += 1,
        }
    }
    out.push_str(&value[copied..]);
    out
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c if is_char(c) => out.push(c),
            _ => out.push('\u{FFFD}'),
        }
    }
    out
}

fn attribute_text(xml: &str) -> (String, bool) {
    let mut out = String::with_capacity(xml.len());
    let mut unresolved = false;
    let mut copied = 0;
    let mut i = 0;
    while let Some(offset) = xml[i..].find(['&', '\t', '\n', '\r']) {
        let at = i + offset;
        i = at + 1;
        if xml.as_bytes()[at] != b'&' {
            out.push_str(&xml[copied..at]);
            out.push(' ');
            copied = i;
            continue;
        }
        match scan_reference(xml.as_bytes(), at, at + 1) {
            Reference::Char(c, end) => {
                out.push_str(&xml[copied..at]);
                out.push(c);
                copied = end;
                i = end;
            }
            Reference::Named(end) => {
                unresolved = true;
                i = end + 1;
            }
            Reference::More(_) | Reference::Literal => {}
        }
    }
    out.push_str(&xml[copied..]);
    (out, unresolved)
}
