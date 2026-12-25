//! Attribute lists: `[style#id.role%option,positional,name="value"]`.

use crate::ast::{AttrList, BlockAttrs, ImageData};
use std::ops::Range;

/// One entry of an attribute list, as byte ranges into the list.
pub(crate) struct Entry {
    pub key: Option<Range<usize>>,
    /// Without surrounding quotes and spaces.
    pub value: Range<usize>,
    pub quote: Option<u8>,
}

impl Entry {
    fn value(&self, list: &str) -> String {
        let raw = &list[self.value.clone()];
        match self.quote {
            Some(b'"') => raw.replace("\\\"", "\""),
            Some(_) => raw.replace("\\'", "'"),
            None => raw.to_string(),
        }
    }
}

fn skip_spaces(bytes: &[u8], mut at: usize) -> usize {
    while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
        at += 1;
    }
    at
}

fn trimmed(list: &str, range: Range<usize>) -> Range<usize> {
    let text = &list[range.clone()];
    let start = range.start + (text.len() - text.trim_ascii_start().len());
    start..start + text.trim_ascii().len()
}

/// The end of the quoted string that starts at `at`, if nothing but spaces
/// separates it from the next comma.
fn quoted(bytes: &[u8], at: usize) -> Option<(Range<usize>, usize)> {
    let quote = *bytes.get(at).filter(|b| matches!(b, b'"' | b'\''))?;
    let mut end = at + 1;
    while end < bytes.len() && bytes[end] != quote {
        end += if bytes[end] == b'\\' { 2 } else { 1 };
    }
    if end >= bytes.len() {
        return None;
    }
    let after = skip_spaces(bytes, end + 1);
    (after == bytes.len() || bytes[after] == b',').then_some((at + 1..end, after))
}

pub(crate) fn split(list: &str) -> Vec<Entry> {
    let bytes = list.as_bytes();
    let mut entries = Vec::new();
    let mut at = 0;
    if list.trim_ascii().is_empty() {
        return entries;
    }
    loop {
        let start = skip_spaces(bytes, at);
        let mut key = None;
        let mut value_start = start;
        let mut name_end = start;
        while bytes
            .get(name_end)
            .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            name_end += 1;
        }
        if name_end > start {
            let equals = skip_spaces(bytes, name_end);
            if bytes.get(equals) == Some(&b'=') {
                key = Some(start..name_end);
                value_start = skip_spaces(bytes, equals + 1);
            }
        }
        let next = if let Some((value, after)) = quoted(bytes, value_start) {
            entries.push(Entry {
                key,
                value,
                quote: Some(bytes[value_start]),
            });
            after
        } else {
            let end = list[value_start..]
                .find(',')
                .map_or(list.len(), |n| value_start + n);
            entries.push(Entry {
                key,
                value: trimmed(list, value_start..end),
                quote: None,
            });
            end
        };
        if next >= bytes.len() {
            return entries;
        }
        at = next + 1;
    }
}

pub(crate) fn parse(list: &str) -> AttrList {
    let mut out = AttrList::default();
    for entry in split(list) {
        let value = entry.value(list);
        match entry.key {
            Some(key) => out.named.push((list[key].to_string(), value)),
            None => out.positional.push(value),
        }
    }
    trim_positional(&mut out.positional);
    out
}

fn trim_positional(positional: &mut Vec<String>) {
    while positional.last().is_some_and(String::is_empty) {
        positional.pop();
    }
}

impl BlockAttrs {
    /// Merge the attribute list of one block attribute line.
    pub(crate) fn merge(&mut self, list: &str) {
        for (index, entry) in split(list).into_iter().enumerate() {
            let value = entry.value(list);
            let Some(key) = entry.key else {
                if index == 0 {
                    self.shorthand(&value);
                } else {
                    let slot = index - 1;
                    if self.rest.positional.len() <= slot {
                        self.rest.positional.resize(slot + 1, String::new());
                    }
                    if !value.is_empty() {
                        self.rest.positional[slot] = value;
                    }
                }
                continue;
            };
            match &list[key] {
                "id" => self.id = Some(value),
                "role" => self
                    .roles
                    .extend(value.split_ascii_whitespace().map(Into::into)),
                "options" | "opts" => self.options.extend(
                    value
                        .split(',')
                        .map(str::trim_ascii)
                        .filter(|o| !o.is_empty())
                        .map(Into::into),
                ),
                "title" => self.title = Some(value),
                key => {
                    self.rest.named.retain(|(name, _)| name != key);
                    self.rest.named.push((key.to_string(), value));
                }
            }
        }
        trim_positional(&mut self.rest.positional);
    }

    fn shorthand(&mut self, text: &str) {
        let specials = ['#', '.', '%'];
        let end = text.find(specials).unwrap_or(text.len());
        if end > 0 {
            self.style = Some(text[..end].to_string());
        }
        let mut rest = &text[end..];
        while let Some(marker) = rest.chars().next() {
            let end = rest[1..].find(specials).map_or(rest.len(), |n| n + 1);
            let value = &rest[1..end];
            if !value.is_empty() {
                match marker {
                    '#' => self.id = Some(value.to_string()),
                    '.' => self.roles.push(value.to_string()),
                    _ => self.options.push(value.to_string()),
                }
            }
            rest = &rest[end..];
        }
    }

    /// The content of the brackets, with `style` and `positional` in the
    /// place of the values that moved to fields of the block.
    pub(crate) fn source(&self, style: Option<&str>, positional: &[&str]) -> String {
        let shorthand_safe =
            |text: &String| !text.is_empty() && !text.contains(['#', '.', '%', ',', '"', '=']);
        let mut first = style.or(self.style.as_deref()).unwrap_or("").to_string();
        let mut named = Vec::new();
        if let Some(id) = &self.id {
            if shorthand_safe(id) {
                first.push('#');
                first.push_str(id);
            } else {
                named.push(("id", id.clone()));
            }
        }
        if self.roles.iter().all(shorthand_safe) {
            for role in &self.roles {
                first.push('.');
                first.push_str(role);
            }
        } else {
            named.push(("role", self.roles.join(" ")));
        }
        if self.options.iter().all(shorthand_safe) {
            for option in &self.options {
                first.push('%');
                first.push_str(option);
            }
        } else {
            named.push(("options", self.options.join(",")));
        }
        let mut values = vec![first.as_str()];
        values.extend(positional);
        values.extend(
            self.rest
                .positional
                .iter()
                .skip(positional.len())
                .map(String::as_str),
        );
        let named = named
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .chain(
                self.rest
                    .named
                    .iter()
                    .map(|(key, value)| (key.as_str(), value.as_str())),
            );
        write_list(&values, named)
    }
}

/// Parse an image macro's attributes.
pub(crate) fn image(url: &str, list: &str) -> ImageData {
    let mut attrs = parse(list);
    let mut positional = std::mem::take(&mut attrs.positional).into_iter();
    let mut next = || positional.next().filter(|value| !value.is_empty());
    let (alt, width, height) = (next(), next(), next());
    attrs.positional = positional.collect();
    ImageData {
        url: url.to_string(),
        resolved: None,
        alt: attrs.take("alt").or(alt),
        width: attrs.take("width").or(width),
        height: attrs.take("height").or(height),
        attrs,
    }
}

pub(crate) fn image_source(image: &ImageData) -> String {
    let mut values: Vec<&str> = [&image.alt, &image.width, &image.height]
        .into_iter()
        .map(|value| value.as_deref().unwrap_or(""))
        .collect();
    values.extend(image.attrs.positional.iter().map(String::as_str));
    while values.last().is_some_and(|value| value.is_empty()) {
        values.pop();
    }
    let named = image
        .attrs
        .named
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()));
    write_list(&values, named).replace(']', "\\]")
}

pub(crate) fn write_list<'a>(
    positional: &[&str],
    named: impl Iterator<Item = (&'a str, &'a str)>,
) -> String {
    let mut out = String::new();
    for (index, value) in positional.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        let plain = !value.contains([',', '"', '=', '\n']) && !value.starts_with('\'');
        write_value(&mut out, value, plain && value.trim_ascii() == *value);
    }
    for (key, value) in named {
        if !out.is_empty() {
            out.push(',');
        }
        out.push_str(key);
        out.push('=');
        let plain = !value.is_empty()
            && value
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ':' | '/'));
        write_value(&mut out, value, plain);
    }
    out
}

fn write_value(out: &mut String, value: &str, plain: bool) {
    if plain {
        out.push_str(value);
    } else {
        out.push('"');
        out.push_str(&value.replace('"', "\\\""));
        out.push('"');
    }
}

/// Id and roles in the brackets in front of a formatting mark. As in
/// Asciidoctor, only the first positional attribute counts.
pub(crate) fn mark_attrs(list: &str) -> (Option<String>, Vec<String>) {
    let first = list.split(',').next().unwrap_or("").trim_ascii();
    if !first.starts_with(['.', '#']) {
        let roles = first.split_ascii_whitespace().map(str::to_string);
        return (None, roles.collect());
    }
    let (before, after) = first.split_once('#').unwrap_or((first, ""));
    let (id, more) = after.split_once('.').unwrap_or((after, ""));
    let roles = before.split('.').chain(more.split('.'));
    let roles = roles.filter(|role| !role.is_empty()).map(str::to_string);
    (
        Some(id.to_string()).filter(|id| !id.is_empty()),
        roles.collect(),
    )
}

/// The brackets' content for an id and roles.
pub(crate) fn mark_source(id: Option<&str>, roles: &[String]) -> String {
    let id = id.map(|id| format!("#{id}")).unwrap_or_default();
    let roles = roles.iter().map(|role| format!(".{role}"));
    id + &roles.collect::<String>()
}
