//! Lexical pieces the parser and the writer have to agree on.

use std::borrow::Cow;

use crate::ast::Params;

/// Openers and closers of the sections in which nothing else is markup.
pub(crate) const VERBATIM: [(&str, &str); 5] = [
    ("~np~", "~/np~"),
    ("~pp~", "~/pp~"),
    ("~pre~", "~/pre~"),
    ("~tc~", "~/tc~"),
    ("~hc~", "~/hc~"),
];

/// Reads as nothing. Keeps things apart that would otherwise combine.
pub(crate) const NOTHING: &str = "~np~~/np~";

const NAMED_TILDE: [(&str, char); 11] = [
    ("bs", '\\'),
    ("hs", '\u{a0}'),
    ("amp", '&'),
    ("ldq", '\u{201c}'),
    ("rdq", '\u{201d}'),
    ("lsq", '\u{2018}'),
    ("rsq", '\u{2019}'),
    ("c", '\u{a9}'),
    ("--", '\u{2014}'),
    ("lt", '<'),
    ("gt", '>'),
];

/// The HTML entities common in wiki text. Others stay text.
const NAMED_ENTITY: [(&str, char); 25] = [
    ("amp", '&'),
    ("lt", '<'),
    ("gt", '>'),
    ("quot", '"'),
    ("apos", '\''),
    ("nbsp", '\u{a0}'),
    ("shy", '\u{ad}'),
    ("copy", '\u{a9}'),
    ("reg", '\u{ae}'),
    ("trade", '\u{2122}'),
    ("deg", '\u{b0}'),
    ("middot", '\u{b7}'),
    ("bull", '\u{2022}'),
    ("hellip", '\u{2026}'),
    ("ndash", '\u{2013}'),
    ("mdash", '\u{2014}'),
    ("lsquo", '\u{2018}'),
    ("rsquo", '\u{2019}'),
    ("ldquo", '\u{201c}'),
    ("rdquo", '\u{201d}'),
    ("laquo", '\u{ab}'),
    ("raquo", '\u{bb}'),
    ("times", '\u{d7}'),
    ("euro", '\u{20ac}'),
    ("sect", '\u{a7}'),
];

fn from_number(digits: &str, radix: u32) -> Option<char> {
    if digits.is_empty() || !digits.bytes().all(|b| (b as char).is_digit(radix)) {
        return None;
    }
    u32::from_str_radix(digits, radix)
        .ok()
        .filter(|&n| n != 0)
        .and_then(char::from_u32)
}

/// The character reference at the start of `s`: `~name~`, `~number~`,
/// `&name;` or `&#number;`. Returns its length and the character.
pub(crate) fn char_ref(s: &str) -> Option<(usize, char)> {
    let bytes = s.as_bytes();
    let close = match bytes.first()? {
        b'~' => b'~',
        b'&' => b';',
        _ => return None,
    };
    let len = bytes.iter().skip(1).take(12).position(|&b| b == close)? + 1;
    let name = s.get(1..len)?;
    let ch = if close == b'~' {
        from_number(name, 10).or_else(|| {
            NAMED_TILDE
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|&(_, c)| c)
        })
    } else if let Some(number) = name.strip_prefix('#') {
        match number.strip_prefix(['x', 'X']) {
            Some(hex) => from_number(hex, 16),
            None => from_number(number, 10),
        }
    } else {
        NAMED_ENTITY
            .iter()
            .find(|(n, _)| *n == name)
            .map(|&(_, c)| c)
    }?;
    Some((len + 1, ch))
}

/// An ASCII character written as `~number~` at the start of `s`. This is the
/// format's way to write a markup character literally, so it is read as text
/// rather than kept as a reference.
pub(crate) fn escape(s: &str) -> Option<(usize, char)> {
    let (len, ch) = char_ref(s)?;
    let is_escape = s.starts_with('~')
        && s.as_bytes()[1].is_ascii_digit()
        && matches!(ch, '\t' | '\n' | '\r' | ' '..='~');
    is_escape.then_some((len, ch))
}

pub(crate) fn push_escaped(out: &mut String, ch: char) {
    out.push('~');
    out.push_str(&(ch as u32).to_string());
    out.push('~');
}

/// Resolve the [`escape`]s in a string that is not otherwise parsed.
pub(crate) fn unescape(s: &str) -> Cow<'_, str> {
    let mut out = String::new();
    let mut done = 0;
    let mut i = 0;
    while let Some(p) = s[i..].find('~') {
        i += p;
        if let Some((len, ch)) = escape(&s[i..]) {
            out.push_str(&s[done..i]);
            out.push(ch);
            i += len;
            done = i;
        } else {
            i += 1;
        }
    }
    if done == 0 {
        Cow::Borrowed(s)
    } else {
        out.push_str(&s[done..]);
        Cow::Owned(out)
    }
}

/// Length of the token at the `~` that `s` starts with, if it is not one of
/// [`VERBATIM`]: a character reference, `~~` or `~`.
pub(crate) fn tilde_len(s: &str) -> usize {
    match char_ref(s) {
        Some((len, _)) => len,
        None => 1 + s[1..].starts_with('~') as usize,
    }
}

/// Whether the `~` that `s` starts with stays text even if characters after
/// it are written as escapes: in `~20 km`, but not in `~c_`, which could
/// become `~c~95~`.
pub(crate) fn is_plain_tilde(s: &str) -> bool {
    let after = s[1..].trim_start_matches(|c: char| c.is_ascii_alphanumeric());
    after.len() + 1 < s.len()
        && after
            .strip_prefix(' ')
            .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_alphanumeric()))
}

/// If `s` starts with the opener of a wiki link, `((` or `(relation(`, the length
/// of the relation.
pub(crate) fn wiki_link_opener(s: &str) -> Option<usize> {
    let rest = s.strip_prefix('(')?;
    let relation = rest
        .bytes()
        .take(64)
        .take_while(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        .count();
    (rest.as_bytes().get(relation) == Some(&b'(')).then_some(relation)
}

/// The plugin name after a `{`, when it is one.
pub(crate) fn plugin_name(s: &str) -> Option<&str> {
    let len = s
        .bytes()
        .take(51)
        .take_while(u8::is_ascii_alphanumeric)
        .count();
    (1..=50).contains(&len).then(|| &s[..len])
}

/// Names with lowercase letters are used as `{name args}`, without a body.
pub(crate) fn is_short_plugin(name: &str) -> bool {
    name.bytes().any(|b| b.is_ascii_lowercase())
}

/// The name in the `{NAME}` that `s` starts with.
pub(crate) fn end_tag(s: &str) -> Option<&str> {
    let rest = s.strip_prefix('{')?;
    let name = plugin_name(rest)?;
    (rest[name.len()..].starts_with('}') && !is_short_plugin(name)).then_some(name)
}

/// Whether `s` starts with a `{` that could begin or end a plugin. Where `s`
/// ends, anything may follow.
pub(crate) fn is_brace_markup(s: &str) -> bool {
    s.strip_prefix('{').is_some_and(|rest| {
        plugin_name(rest).is_some_and(|name| {
            matches!(
                rest.as_bytes().get(name.len()),
                None | Some(b'(' | b'}' | b' ' | b'\t' | b'\n' | b'\r')
            )
        })
    })
}

/// `foreground[,background]:` after the `~~` of colored text; one of the two
/// may be blank. Returns the length up to and including the colon as well.
pub(crate) fn color_header(s: &str) -> Option<(usize, &str, Option<&str>)> {
    // Color names and codes are short; the bound keeps a run of `~~` linear.
    let len = s
        .bytes()
        .take(80)
        .position(|b| matches!(b, b':' | b'~' | b'\n'))?;
    if s.as_bytes()[len] != b':' {
        return None;
    }
    let (foreground, background) = match s[..len].split_once(',') {
        Some((f, b)) => (f, Some(b)),
        None => (&s[..len], None),
    };
    if foreground.trim().is_empty() && background.is_none_or(|b| b.trim().is_empty()) {
        return None;
    }
    Some((len + 1, foreground.trim(), background.map(str::trim)))
}

/// Parse plugin parameters the way Tiki's `WikiParser_PluginArgumentParser`
/// does: `name=value` or `name=>value`, optionally quoted, separated by
/// spaces or commas.
pub fn parse_params(source: &str) -> Params {
    fn pairs(source: &str) -> Option<Params> {
        let separator = |c: char| c == ',' || c.is_whitespace();
        let mut params = Params::new();
        let mut rest = source.trim_matches(separator);
        while !rest.is_empty() {
            let (name, after) = rest.split_once('=')?;
            let name = name.trim();
            if name.is_empty() || name.contains(|c: char| c == '"' || separator(c)) {
                return None;
            }
            let after = after.strip_prefix('>').unwrap_or(after).trim_start();
            let quoted = after
                .chars()
                .next()
                .filter(|q| matches!(q, '"' | '\''))
                .and_then(|q| Some((q, closing_quote(after, q)?)));
            let (value, tail) = match quoted {
                Some((q, end)) => (
                    after[1..end].replace(&format!("\\{q}"), &q.to_string()),
                    &after[end + 1..],
                ),
                None => {
                    let end = unquoted_end(after);
                    (
                        after[..end].trim_end_matches(separator).to_string(),
                        &after[end..],
                    )
                }
            };
            params.push((name.to_string(), value));
            rest = tail.trim_start_matches(separator);
        }
        Some(params)
    }
    pairs(source).unwrap_or_else(|| vec![(String::new(), source.trim().to_string())])
}

fn closing_quote(s: &str, quote: char) -> Option<usize> {
    let bytes = s.as_bytes();
    (1..bytes.len()).find(|&i| bytes[i] == quote as u8 && bytes[i - 1] != b'\\')
}

/// An unquoted value runs up to the next ` name=` or `,name=`.
fn unquoted_end(s: &str) -> usize {
    let bytes = s.as_bytes();
    let mut candidate = None;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b',' || b.is_ascii_whitespace() {
            candidate = Some(i);
        } else if b == b'=' {
            if let Some(c) = candidate.filter(|c| c + 1 < i) {
                return c;
            }
        } else if !(b.is_ascii_alphanumeric() || b == b'_') {
            candidate = None;
        }
    }
    s.len()
}

/// The inverse of [`parse_params`].
pub fn format_params(params: &Params) -> String {
    let mut out = String::new();
    for (name, value) in params {
        if !out.is_empty() {
            out.push(' ');
        }
        if name.is_empty() {
            out.push_str(value);
        } else {
            out.push_str(name);
            out.push_str("=\"");
            out.push_str(&value.replace('"', "\\\""));
            if value.ends_with('\\') {
                out.push(' ');
            }
            out.push('"');
        }
    }
    out
}
