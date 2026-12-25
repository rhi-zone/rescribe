//! Replacing `&name;` references by the text they stand for.
//!
//! `xml_entities` works out the text. It expands references inside it, so that `&lt;` and a literal
//! `<` in an entity's value look the same afterwards; whether an entity is text or markup is
//! decided here, from the declarations.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use xml_entities::{DtdEntities, EntityDeclKind, EntityResolver, Resolution, Source};

use crate::names::{is_char, is_name};

/// How much text declared entities may produce: a fixed allowance, plus a multiple of the input
/// read so far. A small entity referenced often could otherwise expand to gigabytes.
const ALLOWANCE: usize = 1 << 20;
const AMPLIFICATION: usize = 16;

#[derive(Clone)]
pub(crate) enum Unresolved {
    /// `name` can't be a reference: not an XML name, nor a number that denotes a character.
    Malformed,
    Undeclared,
    /// Declared, but defined in another file.
    External,
    /// Declared, but not to be replaced by text; says why.
    NotText(Rc<str>),
}

pub(crate) struct Entities {
    resolver: EntityResolver,
    /// The outcome for each entity that the document declares and has referred to.
    known: HashMap<String, Result<Rc<str>, Unresolved>>,
    produced: usize,
}

impl Entities {
    pub(crate) fn new(declared: DtdEntities) -> Self {
        Entities {
            resolver: EntityResolver::new(declared),
            known: HashMap::new(),
            produced: 0,
        }
    }

    /// Append to `out` what `&name;`, found at `offset` in the input, stands for. Leaves `out`
    /// alone on failure.
    pub(crate) fn append(
        &mut self,
        name: &str,
        offset: usize,
        in_attribute: bool,
        out: &mut String,
    ) -> Result<(), Unresolved> {
        if let Some(number) = name.strip_prefix('#') {
            out.push(numbered(number).ok_or(Unresolved::Malformed)?);
            return Ok(());
        }
        if !is_name(name) {
            return Err(Unresolved::Malformed);
        }
        let limit = ALLOWANCE.saturating_add(offset.saturating_mul(AMPLIFICATION));
        let text = match self.known.get(name) {
            Some(known) => known.clone(),
            None if self.produced > limit => return Err(too_much()),
            None => {
                let text = match self.resolver.try_resolve(name) {
                    Ok(Resolution::Resolved {
                        text,
                        source: Source::Standard,
                    }) => {
                        out.push_str(&text);
                        return Ok(());
                    }
                    Ok(Resolution::Unknown) => return Err(Unresolved::Undeclared),
                    Ok(Resolution::ExternalUnresolved { .. }) => Err(Unresolved::External),
                    Err(reason) => Err(Unresolved::NotText(reason.to_string().into())),
                    Ok(Resolution::Resolved { text, .. }) => {
                        self.produced += text.len();
                        match self.not_text(name) {
                            Some(reason) => Err(Unresolved::NotText(reason.into())),
                            None => Ok(Rc::from(text)),
                        }
                    }
                };
                self.known.insert(name.to_string(), text.clone());
                text
            }
        }?;
        if self.produced + text.len() > limit {
            return Err(too_much());
        }
        self.produced += text.len();
        if in_attribute {
            // Unlike a character reference, white space from an entity is normalized (3.3.3).
            out.extend(text.chars().map(|c| match c {
                '\t' | '\n' | '\r' => ' ',
                _ => c,
            }));
        } else {
            out.push_str(&text);
        }
        Ok(())
    }

    /// Why the declared entity `name` means more than text, if it does. Looks through the values of
    /// all entities it refers to.
    fn not_text(&self, name: &str) -> Option<&'static str> {
        let declared = self.resolver.declared();
        let mut seen = HashSet::from([name]);
        let mut pending = vec![name];
        while let Some(name) = pending.pop() {
            let mut rest = match declared.get(name).map(|declaration| &declaration.kind) {
                Some(EntityDeclKind::Internal(value)) => value.as_str(),
                Some(_) => return Some("it refers to an external entity"),
                None => match self.resolver.resolve(name) {
                    Resolution::Resolved { .. } => continue,
                    _ => return Some("it refers to an undeclared entity"),
                },
            };
            while let Some(at) = rest.find(['&', '<']) {
                let Some(reference) = rest[at..].strip_prefix('&') else {
                    return Some("it contains markup");
                };
                let end = reference.find(';').unwrap_or(0);
                let name = &reference[..end];
                rest = &reference[end..];
                match name.strip_prefix('#') {
                    Some(number) if numbered(number).is_some() => {}
                    None if is_name(name) => {
                        if seen.insert(name) {
                            pending.push(name);
                        }
                    }
                    _ => return Some("it contains a malformed reference"),
                }
            }
        }
        None
    }
}

fn too_much() -> Unresolved {
    Unresolved::NotText("the document's entities expand to too much text".into())
}

/// Whether `b` can be part of what stands between `&` and `;`.
pub(crate) fn is_reference_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'#' | b'.' | b'-' | b'_' | b':') || b >= 0x80
}

fn numbered(number: &str) -> Option<char> {
    let (digits, radix) = match number.strip_prefix('x') {
        Some(digits) => (digits, 16),
        None => (number, 10),
    };
    if !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    char::from_u32(u32::from_str_radix(digits, radix).ok()?).filter(|&c| is_char(c))
}
