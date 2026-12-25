//! Front matter from document metadata. `commonmark-fmt` takes it as text.

use std::collections::HashSet;

use commonmark_fmt::FrontMatterKind;
use rescribe_core::{Document, PropValue, Properties};

/// Root property with the source of the front matter.
pub const CONTENT: &str = "md:front_matter";
/// Root property with its format, `yaml` or `toml`.
pub const FORMAT: &str = "md:front_matter_format";

/// The front matter to write, and whether its source had to be given up because
/// the metadata is no longer what it says.
pub fn of(doc: &Document) -> (Option<(FrontMatterKind, String)>, bool) {
    let source = doc.content.props.get_str(CONTENT);
    if let Some(source) = source
        && is_current(source, &doc.metadata)
    {
        let kind = match doc.content.props.get_str(FORMAT) {
            Some("toml") => FrontMatterKind::Toml,
            _ => FrontMatterKind::Yaml,
        };
        return (Some((kind, source.to_string())), false);
    }
    let written =
        (!doc.metadata.is_empty()).then(|| (FrontMatterKind::Yaml, to_yaml(&doc.metadata)));
    (written, source.is_some())
}

/// Whether `source` has the names and values in `metadata` and no other names.
/// This compares text, so it can take equal metadata for changed, which only
/// costs the original layout. It misses a value changed to one that is elsewhere
/// in the source.
fn is_current(source: &str, metadata: &Properties) -> bool {
    let mut names = HashSet::new();
    for (key, value) in metadata.iter() {
        names.insert(key.as_str());
        // Readers join the keys of nested mappings with dots.
        names.extend(key.split('.'));
        add_names(value, &mut names);
    }
    let nothing_removed = source
        .lines()
        .filter_map(line_key)
        .all(|key| names.contains(key));
    nothing_removed
        && names
            .iter()
            .all(|name| source.contains(name) || name.contains('.'))
        && metadata.iter().all(|(_, value)| contains(source, value))
}

fn add_names<'a>(value: &'a PropValue, names: &mut HashSet<&'a str>) {
    match value {
        PropValue::List(items) => items.iter().for_each(|item| add_names(item, names)),
        PropValue::Map(map) => {
            for (key, value) in map {
                names.insert(key);
                add_names(value, names);
            }
        }
        _ => {}
    }
}

/// The key at the start of a line of YAML or TOML, unless its value is one that
/// readers leave out of the metadata.
fn line_key(line: &str) -> Option<&str> {
    let line = line.trim_start_matches([' ', '\t', '-']);
    if line.starts_with(['#', '[']) {
        return None;
    }
    let (key, value) = line.split_once([':', '='])?;
    if matches!(value.trim(), "null" | "~" | "[]" | "{}") {
        return None;
    }
    Some(key.trim().trim_matches(['"', '\'']))
}

fn contains(source: &str, value: &PropValue) -> bool {
    match value {
        // Strings can be folded over several lines.
        PropValue::String(s) => s.split_whitespace().all(|word| source.contains(word)),
        PropValue::Int(i) => source.contains(&i.to_string()),
        PropValue::Float(f) => source.contains(&f.to_string()),
        PropValue::Bool(b) => source.contains(&b.to_string()),
        PropValue::List(items) => items.iter().all(|item| contains(source, item)),
        PropValue::Map(map) => map.values().all(|value| contains(source, value)),
    }
}

/// Keys such as `author.name` are written as they are, which readers here take
/// for the same metadata as a nested mapping.
fn to_yaml(metadata: &Properties) -> String {
    let mut entries: Vec<_> = metadata.iter().collect();
    entries.sort_by_key(|(key, _)| key.as_str());
    let mut out = String::new();
    for (key, value) in entries {
        yaml_string(key, false, &mut out);
        out.push_str(": ");
        yaml_value(value, false, &mut out);
        out.push('\n');
    }
    out
}

fn yaml_value(value: &PropValue, nested: bool, out: &mut String) {
    match value {
        PropValue::String(s) => yaml_string(s, nested, out),
        PropValue::Int(i) => out.push_str(&i.to_string()),
        PropValue::Float(f) if f.is_nan() => out.push_str(".nan"),
        PropValue::Float(f) if f.is_infinite() => {
            out.push_str(if *f > 0.0 { ".inf" } else { "-.inf" });
        }
        // Unlike `Display`, this keeps a decimal point in whole numbers.
        PropValue::Float(f) => out.push_str(&format!("{f:?}")),
        PropValue::Bool(b) => out.push_str(&b.to_string()),
        PropValue::List(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                yaml_value(item, true, out);
            }
            out.push(']');
        }
        PropValue::Map(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_by_key(|(key, _)| key.as_str());
            out.push('{');
            for (i, (key, value)) in entries.into_iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                yaml_string(key, true, out);
                out.push_str(": ");
                yaml_value(value, true, out);
            }
            out.push('}');
        }
    }
}

/// `nested` is inside brackets, where more characters need quotes.
fn yaml_string(s: &str, nested: bool, out: &mut String) {
    let is_reserved = ["true", "false", "null", "yes", "no", "on", "off", "y", "n"]
        .iter()
        .any(|word| s.eq_ignore_ascii_case(word));
    let is_plain = s.starts_with(char::is_alphabetic)
        && !s.ends_with([' ', ':'])
        && !s.contains(": ")
        && !s.contains(" #")
        && !s.contains(is_escaped)
        && !(nested && s.contains([',', '[', ']', '{', '}', ':']))
        && !is_reserved;
    if is_plain {
        out.push_str(s);
        return;
    }
    out.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if is_escaped(c) => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Characters YAML doesn't allow as they are, or takes for line breaks. All are
/// in the Basic Multilingual Plane.
fn is_escaped(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{2028}' | '\u{2029}' | '\u{feff}' | '\u{fffe}' | '\u{ffff}'
        )
}
