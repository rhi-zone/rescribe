//! Entity references: the predefined ones, character references, and entities that the doctype
//! declares.

use std::borrow::Cow;
use std::collections::HashMap;

use xml_entities::{DtdEntities, EntityDeclKind};

use crate::xml;

/// How deep entities may refer to each other.
const MAX_DEPTH: usize = 32;
/// How much text may be copied to work out what the declared entities stand for, in bytes.
const MAX_DECLARED: usize = 1 << 20;
/// How much text the references to them may add to a document, in bytes.
const MAX_EXPANDED: usize = 1 << 24;

#[derive(Default)]
pub(crate) struct Entities {
    /// What each declared entity stands for; `None` if that isn't plain text, or too much.
    declared: HashMap<String, Option<String>>,
    declared_len: usize,
    expanded_len: usize,
}

impl Entities {
    /// Read the declarations of a doctype.
    pub(crate) fn declare(&mut self, doctype: &str) {
        let (declarations, _) = DtdEntities::parse_doctype(doctype);
        // In a fixed order, because what still fits depends on it.
        let mut names: Vec<&str> = declarations.iter().map(|d| &*d.name).collect();
        names.sort_unstable();
        for name in names {
            self.expand(name, &declarations, 0);
        }
    }

    /// Work out what the entity `name` stands for, if that isn't known.
    fn expand(&mut self, name: &str, declarations: &DtdEntities, depth: usize) {
        if self.declared.contains_key(name) {
            return;
        }
        // What an entity that refers to itself finds.
        self.declared.insert(name.to_string(), None);
        let text = self.text_of(name, declarations, depth);
        self.declared.insert(name.to_string(), text);
    }

    fn text_of(&mut self, name: &str, declarations: &DtdEntities, depth: usize) -> Option<String> {
        let EntityDeclKind::Internal(value) = &declarations.get(name)?.kind else {
            return None;
        };
        if depth == MAX_DEPTH || value.contains('<') {
            return None;
        }
        let mut text = String::new();
        for (i, part) in value.split('&').enumerate() {
            let mut after = part;
            if i > 0 {
                let reference;
                (reference, after) = part.split_once(';')?;
                if let Some(c) = character(reference) {
                    text.push(c);
                } else {
                    self.expand(reference, declarations, depth + 1);
                    let len = self.declared.get(reference)?.as_ref()?.len();
                    self.charge(len)?;
                    text.push_str(self.declared.get(reference)?.as_ref()?);
                }
            }
            self.charge(after.len())?;
            text.push_str(after);
        }
        Some(xml::legal_text(Cow::Owned(text)).into_owned())
    }

    /// Count text before it is copied, whether or not that leads to anything, so that a doctype
    /// full of failing entities can't keep the parser busy.
    fn charge(&mut self, len: usize) -> Option<()> {
        self.declared_len = self.declared_len.saturating_add(len);
        (self.declared_len <= MAX_DECLARED).then_some(())
    }

    /// What `&name;` stands for, if it is known.
    pub(crate) fn resolve(&mut self, name: &str) -> Option<String> {
        if let Some(c) = character(name) {
            return Some(c.to_string());
        }
        let text = self.declared.get(name)?.as_ref()?;
        self.expanded_len += text.len();
        (self.expanded_len <= MAX_EXPANDED).then(|| text.clone())
    }
}

fn character(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "apos" => Some('\''),
        "quot" => Some('"'),
        _ => {
            let digits = name.strip_prefix('#')?;
            let code = match digits.strip_prefix('x') {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => digits.parse(),
            };
            char::from_u32(code.ok()?).filter(|&c| xml::is_char(c))
        }
    }
}
