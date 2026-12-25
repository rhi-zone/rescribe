//! The two notations of a document settings block: `key: value` lines, and the
//! members of a JSON object.

use std::fmt::Write as _;

/// The value of a document setting. Numbers and booleans are text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingValue {
    Text(String),
    /// A JSON array.
    List(Vec<SettingValue>),
    /// A JSON object.
    Map(Vec<(String, SettingValue)>),
}

/// How deep JSON values nest. What is deeper is text.
const MAX_DEPTH: usize = 32;

/// The settings in the content of a [`Block::Settings`](crate::Block), in
/// order. If a key occurs twice, the last one counts.
pub fn settings_entries(content: &str) -> Vec<(String, SettingValue)> {
    let mut out = Vec::new();
    let mut rest = content;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        if rest.is_empty() {
            return out;
        }
        if let Some((key, after)) = json_member(rest) {
            let (value, after) = json_value(after, 0);
            out.push((key, value));
            rest = after;
            continue;
        }
        let (line, after) = rest.split_once('\n').unwrap_or((rest, ""));
        rest = after;
        if let Some((key, value)) = line.split_once(':') {
            let value = value.trim();
            let unquoted = ['"', '\''].into_iter().find_map(|quote| {
                let inner = value.strip_prefix(quote)?.strip_suffix(quote)?;
                Some(inner.replace(&format!("\\{quote}"), &quote.to_string()))
            });
            let value = unquoted.unwrap_or_else(|| value.to_string());
            out.push((key.trim().to_string(), SettingValue::Text(value)));
        }
    }
}

/// A quoted key and its colon.
fn json_member(s: &str) -> Option<(String, &str)> {
    let (key, rest) = json_string(s)?;
    Some((key, rest.trim_start().strip_prefix(':')?))
}

fn json_string(s: &str) -> Option<(String, &str)> {
    let mut chars = s.strip_prefix('"')?.char_indices();
    let mut out = String::new();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &s[i + 2..])),
            '\n' => return None,
            '\\' => match chars.next()?.1 {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'b' => out.push('\u{8}'),
                'f' => out.push('\u{c}'),
                'u' => {
                    let mut unit =
                        || (0..4).try_fold(0, |n, _| Some(n * 16 + chars.next()?.1.to_digit(16)?));
                    let mut code = unit()?;
                    if (0xd800..0xdc00).contains(&code) {
                        (chars.next()?.1 == '\\' && chars.next()?.1 == 'u').then_some(())?;
                        let mut unit = || {
                            (0..4).try_fold(0, |n, _| Some(n * 16 + chars.next()?.1.to_digit(16)?))
                        };
                        let low: u32 = unit()?;
                        code = 0x10000 + ((code - 0xd800) << 10) + low.checked_sub(0xdc00)?;
                    }
                    out.push(char::from_u32(code)?);
                }
                c => out.push(c),
            },
            c => out.push(c),
        }
    }
    None
}

/// A value and what follows it. Anything that is not JSON is text up to the
/// next comma or line ending.
fn json_value(s: &str, depth: usize) -> (SettingValue, &str) {
    let s = s.trim_start();
    if let Some((value, rest)) = json_string(s) {
        return (SettingValue::Text(value), rest);
    }
    let separator = |c: char| c.is_whitespace() || c == ',';
    if depth < MAX_DEPTH {
        if let Some(mut rest) = s.strip_prefix('[') {
            let mut items = Vec::new();
            loop {
                rest = rest.trim_start_matches(separator);
                if rest.is_empty() {
                    return (SettingValue::List(items), rest);
                }
                if let Some(rest) = rest.strip_prefix(']') {
                    return (SettingValue::List(items), rest);
                }
                let (item, after) = json_value(rest, depth + 1);
                items.push(item);
                rest = skip_stray(rest, after);
            }
        }
        if let Some(mut rest) = s.strip_prefix('{') {
            let mut members = Vec::new();
            loop {
                rest = rest.trim_start_matches(separator);
                if let Some(rest) = rest.strip_prefix('}') {
                    return (SettingValue::Map(members), rest);
                }
                let Some((key, after)) = json_member(rest) else {
                    return (SettingValue::Map(members), rest);
                };
                let (value, after) = json_value(after, depth + 1);
                members.push((key, value));
                rest = after;
            }
        }
    }
    let end = s.find([',', '\n', ']', '}']).unwrap_or(s.len());
    (SettingValue::Text(s[..end].trim().to_string()), &s[end..])
}

/// `after`, or if nothing was consumed, what follows the character in the way.
fn skip_stray<'a>(before: &'a str, after: &'a str) -> &'a str {
    if after.len() < before.len() {
        return after;
    }
    let mut chars = before.chars();
    chars.next();
    chars.as_str()
}

/// The content of a settings block with these settings: as `key: value` lines
/// if they can hold them, otherwise as JSON.
pub fn settings_source(entries: &[(String, SettingValue)]) -> String {
    let simple = entries.iter().all(|(key, value)| {
        let SettingValue::Text(value) = value else {
            return false;
        };
        !key.is_empty()
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            && value.trim() == value
            && !value.contains(['\n', '\r'])
            && !value.starts_with(['"', '\''])
    });
    let mut out = String::new();
    for (i, (key, value)) in entries.iter().enumerate() {
        match value {
            SettingValue::Text(value) if simple => {
                let _ = write!(out, "{key}: {value}");
            }
            _ => {
                push_json_string(&mut out, key);
                out.push_str(": ");
                push_json(&mut out, value);
                if i + 1 < entries.len() {
                    out.push(',');
                }
            }
        }
        if i + 1 < entries.len() {
            out.push('\n');
        }
    }
    out
}

fn push_json(out: &mut String, value: &SettingValue) {
    match value {
        SettingValue::Text(text) => push_json_string(out, text),
        SettingValue::List(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                push_json(out, item);
            }
            out.push(']');
        }
        SettingValue::Map(members) => {
            out.push('{');
            for (i, (key, value)) in members.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                push_json_string(out, key);
                out.push_str(": ");
                push_json(out, value);
            }
            out.push('}');
        }
    }
}

fn push_json_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> SettingValue {
        SettingValue::Text(value.to_string())
    }

    #[test]
    fn both_notations() {
        let entries = settings_entries("  title: A: B\n\nlist: a, b\nquoted: \"x\"");
        let expected = [("title", "A: B"), ("list", "a, b"), ("quoted", "x")];
        assert_eq!(entries, expected.map(|(k, v)| (k.to_string(), text(v))));

        // The example of section 4.5, with its unquoted value.
        let entries = settings_entries(
            "\"figure-classes\": [\n  \"equation\",\n  \"figure\"\n],\n\
             \"number-figures\": chapter,\n\"two-space-hack\": false,\n\"o\": {\"a\": [1]}",
        );
        let list = SettingValue::List;
        assert_eq!(
            entries,
            [
                (
                    "figure-classes".to_string(),
                    list(vec![text("equation"), text("figure")])
                ),
                ("number-figures".to_string(), text("chapter")),
                ("two-space-hack".to_string(), text("false")),
                (
                    "o".to_string(),
                    SettingValue::Map(vec![("a".to_string(), list(vec![text("1")]))])
                ),
            ]
        );
    }

    #[test]
    fn malformed_json_ends() {
        for input in [
            "\"a\": [}, ]]",
            "\"a\": [}",
            "\"a\": {\"b\"",
            "\"a\": {x}",
            "\"a\": \"\\ud83d\"",
            "\"a\": \"\\ud83d\\u0041\"",
            "\"",
            "]",
            "\"a\":",
        ] {
            settings_entries(input);
        }
        settings_entries(&"\"a\": [".repeat(10_000));
    }

    #[test]
    fn source_reads_back() {
        for entries in [
            vec![("a".to_string(), text("b, c"))],
            vec![
                ("a b".to_string(), text(" \"x\"\n\u{1}")),
                (
                    "c".to_string(),
                    SettingValue::Map(vec![(
                        "d".to_string(),
                        SettingValue::List(vec![text("1"), text("")]),
                    )]),
                ),
            ],
        ] {
            assert_eq!(settings_entries(&settings_source(&entries)), entries);
        }
    }
}
