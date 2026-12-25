//! Lexical rules shared by the block parser, the inline parser and the writer.
//!
//! The writer decides what to escape with the same predicates the parser recognizes markup
//! with, so the two can't disagree.

use std::borrow::Cow;

use crate::ast::Param;
use crate::entities;

pub(crate) fn is_alnum(c: Option<char>) -> bool {
    c.is_some_and(char::is_alphanumeric)
}

/// True for whitespace and for the edge of the text.
pub(crate) fn is_space(c: Option<char>) -> bool {
    c.is_none_or(char::is_whitespace)
}

/// Whitespace that is insignificant around blocks and line breaks. Not Unicode whitespace: a
/// no-break space is content.
pub(crate) const BLANK: [char; 3] = [' ', '\t', '\r'];

/// The characters that `\` escapes. Before any other it is an ordinary backslash.
///
/// From the renderer's `BackslashEscapeRendererComponent`, as quoted in `utils/escape.js` of
/// Atlassian's `@atlaskit/editor-wikimarkup-transformer`.
pub(crate) fn is_escapable(b: u8) -> bool {
    matches!(
        b,
        b'-' | b'#'
            | b'*'
            | b'_'
            | b'+'
            | b'?'
            | b'^'
            | b'~'
            | b'|'
            | b'%'
            | b'{'
            | b'}'
            | b'['
            | b']'
            | b'('
            | b')'
            | b'!'
            | b'@'
    )
}

pub(crate) enum Backslash {
    /// `\X`: the literal character after the backslash.
    Escape,
    /// `\\`
    Break,
    /// A run of this many literal backslashes.
    Literal(usize),
}

/// How the backslash `s` starts with reads, if none precedes it.
///
/// The renderer's rule for a break is `(?<!\\)\\{2}(?!\S*\\)`, so that `\\server\share` is not
/// one. An escape must not follow a backslash either.
pub(crate) fn backslash_at(s: &str) -> Backslash {
    let b = s.as_bytes();
    let run = b.iter().take_while(|&&c| c == b'\\').count();
    match run {
        1 if b.get(1).is_some_and(|&c| is_escapable(c)) => Backslash::Escape,
        2 if !s[2..]
            .chars()
            .find(|&c| c == '\\' || c.is_whitespace())
            .is_some_and(|c| c == '\\') =>
        {
            Backslash::Break
        }
        _ => Backslash::Literal(run),
    }
}

/// Length of what the backslash `s` starts with belongs to.
pub(crate) fn backslash_len(s: &str) -> usize {
    match backslash_at(s) {
        Backslash::Escape | Backslash::Break => 2,
        Backslash::Literal(n) => n,
    }
}

/// The numeric character reference of ASCII punctuation at the start of `s`.
///
/// It is how text has a character literally that `\` can't escape, so it reads as text and not
/// as an entity.
pub(crate) fn punctuation_ref_at(s: &str) -> Option<(usize, char)> {
    entities::entity_at(s).filter(|(_, c)| s.starts_with("&#") && c.is_ascii_punctuation())
}

/// Resolve [`punctuation_ref_at`] in a macro parameter, link target or image source, where a
/// backslash escapes nothing.
pub(crate) fn unescape_value(s: &str) -> Cow<'_, str> {
    if !s.contains("&#") {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while let Some(c) = s[i..].chars().next() {
        match punctuation_ref_at(&s[i..]) {
            Some((len, c)) => {
                out.push(c);
                i += len;
            }
            None => {
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    Cow::Owned(out)
}

/// Inverse of [`unescape_value`]. A line break can't occur in these positions and becomes a
/// space.
pub(crate) fn escape_value(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.char_indices() {
        let next = s.as_bytes().get(i + c.len_utf8());
        match c {
            '\n' | '\r' => out.push(' '),
            '|' | '}' | '{' | '[' | ']' | '!' => push_ref(&mut out, c),
            '&' if punctuation_ref_at(&s[i..]).is_some() => push_ref(&mut out, c),
            // It would hide the character that ends the value from the scan for it.
            '\\' if next.is_none_or(|&n| is_escapable(n)) => push_ref(&mut out, c),
            _ => out.push(c),
        }
    }
    out
}

/// An ASCII punctuation character as a string.
pub(crate) fn punctuation(c: char) -> &'static str {
    const ALL: &str = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~";
    ALL.find(c).map_or("", |i| &ALL[i..i + 1])
}

pub(crate) fn push_ref(out: &mut String, c: char) {
    out.push_str("&#");
    out.push_str(&u32::from(c).to_string());
    out.push(';');
}

/// Resolve escapes and character references in monospaced text, where nothing else is markup.
pub(crate) fn unescape_code(s: &str) -> Cow<'_, str> {
    if !s.contains(['\\', '&']) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while let Some(c) = s[i..].chars().next() {
        let rest = &s[i..];
        i += match c {
            '\\' => match backslash_at(rest) {
                Backslash::Escape => {
                    out.push_str(&rest[1..2]);
                    2
                }
                Backslash::Break => {
                    out.push_str(r"\\");
                    2
                }
                Backslash::Literal(n) => {
                    out.push_str(&rest[..n]);
                    n
                }
            },
            '&' => match entities::entity_at(rest) {
                Some((len, c)) => {
                    out.push(c);
                    len
                }
                None => {
                    out.push(c);
                    1
                }
            },
            _ => {
                out.push(c);
                c.len_utf8()
            }
        };
    }
    Cow::Owned(out)
}

/// Inverse of [`unescape_code`]. `delimiters` are the characters around the text that would end
/// it.
pub(crate) fn escape_code(s: &str, delimiters: &[char]) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.char_indices() {
        let next = s[i + c.len_utf8()..].chars().next();
        match c {
            '\n' | '\r' => out.push(' '),
            '\\' if next.is_none_or(|n| u8::try_from(n).is_ok_and(is_escapable)) => {
                push_ref(&mut out, c);
            }
            '&' if entities::entity_at(&s[i..]).is_some() => push_ref(&mut out, c),
            _ => {
                let escape = match c {
                    '}' => matches!(next, None | Some('}')),
                    '{' => matches!(next, None | Some('}')) || could_be_tag(&s[i..]),
                    _ => delimiters.contains(&c),
                };
                if escape {
                    out.push('\\');
                }
                out.push(c);
            }
        }
    }
    out
}

/// Length of the delimiter that `s` starts with, if monospaced text can start there.
pub(crate) fn code_start(s: &str, prev: Option<char>) -> Option<usize> {
    if s.starts_with("{{{}") {
        return Some(4);
    }
    let text = s.strip_prefix("{{")?;
    (!is_alnum(prev) && !is_space(text.chars().next())).then_some(2)
}

/// Where the monospaced text that starts at `s[from]` ends: the end of its content and of its
/// closing delimiter `}}` or `{}}}`.
///
/// `Err` is a position before which no monospaced text can end. `stop` is a character that ends
/// the text's container.
pub(crate) fn code_end(s: &str, from: usize, stop: Option<u8>) -> Result<(usize, usize), usize> {
    let b = s.as_bytes();
    let mut i = from;
    while let Some(&c) = b.get(i) {
        match c {
            b'\n' => return Err(i),
            b'\\' => i += backslash_len(&s[i..]),
            b'{' if s[i..].starts_with("{}}}") => return Ok((i, i + 4)),
            b'}' if b.get(i + 1) == Some(&b'}') => {
                if !is_alnum(s[i + 2..].chars().next()) {
                    if s[..i].ends_with(char::is_whitespace) {
                        return Err(i);
                    }
                    return Ok((i, i + 2));
                }
                i += 1;
            }
            _ if Some(c) == stop => return Err(i),
            _ => i += 1,
        }
    }
    Err(s.len())
}

// ── Macros ────────────────────────────────────────────────────────────────────

/// A macro tag: `{name}` or `{name:params}`.
pub(crate) struct Tag<'a> {
    pub name: &'a str,
    pub params: Option<&'a str>,
    pub len: usize,
}

/// The macro tag `s` starts with. A tag ends on its own line and contains no `{`,
/// which also keeps the scan linear over runs of `{a:{a:`.
pub(crate) fn tag_at(s: &str) -> Option<Tag<'_>> {
    let b = s.as_bytes();
    if b.first() != Some(&b'{') || !b.get(1)?.is_ascii_alphabetic() {
        return None;
    }
    let mut i = 2;
    while b
        .get(i)
        .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        i += 1;
    }
    let name = &s[1..i];
    match b.get(i)? {
        b'}' => Some(Tag {
            name,
            params: None,
            len: i + 1,
        }),
        b':' => {
            let from = i + 1;
            i = from;
            loop {
                match b.get(i)? {
                    b'}' => break,
                    b'{' | b'\n' => return None,
                    _ => i += 1,
                }
            }
            Some(Tag {
                name,
                params: Some(&s[from..i]),
                len: i + 1,
            })
        }
        _ => None,
    }
}

/// Whether `name` is that of a macro which is a block of its own. Case doesn't matter, but a
/// closing tag must be spelled like its opening tag.
pub(crate) fn is_block_macro(name: &str) -> bool {
    ["code", "noformat", "quote", "panel"]
        .iter()
        .any(|m| name.eq_ignore_ascii_case(m))
}

impl Tag<'_> {
    /// The tag that closes this one. Its spelling must be the same.
    pub(crate) fn closer(&self) -> String {
        format!("{{{}}}", self.name)
    }
}

/// Whether `name` is that of the one macro this crate doesn't model whose body is known not to
/// be wiki markup.
pub(crate) fn is_html(name: &str) -> bool {
    name.eq_ignore_ascii_case("html")
}

/// The end of the first `closer` in the body of a macro that starts `s`. One after a backslash
/// is text.
pub(crate) fn find_closer(s: &str, closer: &str) -> Option<usize> {
    s.match_indices(closer)
        .find(|&(i, _)| !s[..i].ends_with('\\'))
        .map(|(i, _)| i + closer.len())
}

/// A spelling of the tag `name` that doesn't occur in `content`, for a macro whose content
/// can't be escaped. `None` if every spelling occurs.
pub fn verbatim_tag(name: &str, content: &str) -> Option<String> {
    (0..1u32 << name.len())
        .map(|upper| {
            name.char_indices()
                .map(|(i, c)| match upper >> i & 1 {
                    1 => c.to_ascii_uppercase(),
                    _ => c,
                })
                .collect::<String>()
        })
        .find(|tag| !content.contains(&format!("{{{tag}}}")))
}

/// Split on `sep`, ignoring separators inside double quotes if `quotes`.
fn split(s: &str, sep: u8, quotes: bool) -> Vec<&str> {
    let b = s.as_bytes();
    let (mut out, mut from, mut i, mut quoted) = (Vec::new(), 0, 0, false);
    while i < b.len() {
        if quotes && b[i] == b'"' {
            quoted = !quoted;
        } else if b[i] == sep && !quoted {
            out.push(&s[from..i]);
            from = i + 1;
        }
        i += 1;
    }
    out.push(&s[from..]);
    out
}

fn to_params(parts: Vec<&str>) -> Vec<Param> {
    parts
        .into_iter()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((n, v)) if !n.trim().is_empty() => Param {
                name: Some(unescape_value(n.trim()).into_owned()),
                value: unescape_value(v.trim()).into_owned(),
            },
            _ => Param {
                name: None,
                value: unescape_value(p).into_owned(),
            },
        })
        .collect()
}

/// Parse the `a=b|c` parameter list of a macro.
pub fn parse_params(s: &str) -> Vec<Param> {
    to_params(split(s, b'|', false))
}

/// Parse the `a=b, c` attribute list of an image.
pub fn parse_image_attributes(s: &str) -> Vec<Param> {
    to_params(split(s, b',', true))
}

fn join(params: &[Param], sep: &str) -> String {
    params
        .iter()
        .map(|p| match &p.name {
            Some(n) => format!("{}={}", escape_value(n), escape_value(&p.value)),
            None => escape_value(&p.value),
        })
        .collect::<Vec<_>>()
        .join(sep)
}

/// Inverse of [`parse_params`].
pub fn format_params(params: &[Param]) -> String {
    join(params, "|")
}

/// Inverse of [`parse_image_attributes`].
pub fn format_image_attributes(params: &[Param]) -> String {
    join(params, ",")
}

// ── Links, images, emoticons ──────────────────────────────────────────────────

const SCHEMES: [&str; 8] = [
    "https://", "http://", "ftp://", "file:", "irc://", "nntp://", "news:", "mailto:",
];

/// Whether `s` can be the target of a link: a URL, `#anchor`, `^attachment`, `~user`, or a
/// path from the server root.
///
/// Bracketed text with any other target is not a link in Jira.
pub fn is_link_target(s: &str) -> bool {
    match s.as_bytes().first() {
        Some(b'#' | b'~') => s.len() > 1 && !s.contains(char::is_whitespace),
        Some(b'^' | b'/') => s.len() > 1,
        _ => has_scheme(s),
    }
}

/// [`is_link_target`], except that the caller must reject whitespace after `#` and `~`.
pub(crate) fn is_target_prefix(s: &str) -> bool {
    match s.as_bytes().first() {
        Some(b'#' | b'^' | b'~' | b'/') => s.len() > 1,
        _ => has_scheme(s),
    }
}

fn has_scheme(s: &str) -> bool {
    if SCHEMES
        .iter()
        .any(|p| s.len() > p.len() && s.starts_with(p))
    {
        return true;
    }
    let n = s
        .bytes()
        .take(32)
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-'))
        .count();
    n > 0 && s.as_bytes()[0].is_ascii_alphabetic() && s[n..].starts_with("://") && s.len() > n + 3
}

pub(crate) fn is_url_char(c: char) -> bool {
    !c.is_whitespace()
        && !matches!(
            c,
            '|' | '[' | ']' | '{' | '}' | '^' | '"' | '<' | '>' | '\\'
        )
}

/// Length of the bare URL `s` starts with.
///
/// Like in Atlassian's `link-text.js`, punctuation that ends a sentence isn't part of it, and
/// `_ - + * ~ :` are. Two differences: a `)` stays if the URL also has a `(`, and a delimiter
/// for which `closes` holds, because its phrase is open around the URL, is left to the phrase.
pub(crate) fn autolink_at(s: &str, closes: impl Fn(char) -> bool) -> Option<usize> {
    let scheme = SCHEMES.iter().find(|p| s.starts_with(**p))?;
    let len = s.find(|c| !is_url_char(c)).unwrap_or(s.len());
    let mut url = &s[..len];
    let balanced = url.contains('(');
    url = url.trim_end_matches(|c| {
        matches!(c, '.' | ',' | ';' | '!' | '?' | '\'') || (c == ')' && !balanced) || closes(c)
    });
    (url.len() > scheme.len()).then_some(url.len())
}

/// Whether a URL starts here or could once more text follows `s`.
pub(crate) fn could_be_url(s: &str) -> bool {
    SCHEMES
        .iter()
        .find_map(|p| s.strip_prefix(p))
        .is_some_and(|rest| rest.chars().next().is_none_or(is_url_char))
}

/// Emoticons and their Unicode equivalents.
const EMOTICONS: [(&str, &str); 30] = [
    (":)", "\u{1f642}"),
    (":-)", "\u{1f642}"),
    (":-(", "\u{1f641}"),
    (":p", "\u{1f61b}"),
    (":-P", "\u{1f61b}"),
    (":-p", "\u{1f61b}"),
    (":-D", "\u{1f603}"),
    (";-)", "\u{1f609}"),
    (":(", "\u{1f641}"),
    (":P", "\u{1f61b}"),
    (":D", "\u{1f603}"),
    (";)", "\u{1f609}"),
    ("(y)", "\u{1f44d}"),
    ("(n)", "\u{1f44e}"),
    ("(i)", "\u{2139}"),
    ("(/)", "\u{2714}"),
    ("(x)", "\u{274c}"),
    ("(!)", "\u{2757}"),
    ("(+)", "\u{2795}"),
    ("(-)", "\u{2796}"),
    ("(?)", "\u{2753}"),
    ("(on)", "\u{1f4a1}"),
    ("(off)", "\u{1f319}"),
    ("(*)", "\u{2b50}"),
    ("(*r)", "\u{2b50}"),
    ("(*g)", "\u{2b50}"),
    ("(*b)", "\u{2b50}"),
    ("(*y)", "\u{2b50}"),
    ("(flag)", "\u{2691}"),
    ("(flagoff)", "\u{2690}"),
];

/// Length of the emoticon `s` starts with. `:Data` and `(x)y` are not emoticons.
pub(crate) fn emoticon_at(s: &str) -> Option<usize> {
    EMOTICONS
        .iter()
        .map(|(e, _)| e)
        .find(|e| s.starts_with(**e) && !is_alnum(s[e.len()..].chars().next()))
        .map(|e| e.len())
}

/// The Unicode equivalent of an emoticon such as `(/)`.
pub fn emoticon_symbol(source: &str) -> Option<&'static str> {
    EMOTICONS
        .iter()
        .find(|(e, _)| *e == source)
        .map(|(_, s)| *s)
}

/// An image `!source|attributes!` at the start of `s`: the two raw parts and the total length.
///
/// `Err(true)` means there is no further `!` on the line at all. An `{html}` tag, whose body
/// can go on for several lines, can't be in an image.
pub(crate) fn image_at(s: &str) -> Result<(&str, Option<&str>, usize), bool> {
    let b = s.as_bytes();
    let mut i = 1;
    let mut pipe = None;
    loop {
        match b.get(i) {
            None | Some(b'\n') => return Err(true),
            Some(b'!') => break,
            Some(b'\\') => i += backslash_len(&s[i..]),
            Some(b'{') if tag_at(&s[i..]).is_some_and(|t| is_html(t.name)) => return Err(false),
            Some(c) => {
                if *c == b'|' && pipe.is_none() {
                    pipe = Some(i);
                }
                i += 1;
            }
        }
    }
    let source = &s[1..pipe.unwrap_or(i)];
    if source.is_empty()
        || source.starts_with(char::is_whitespace)
        || s[..i].ends_with(char::is_whitespace)
    {
        return Err(false);
    }
    Ok((source, pipe.map(|p| &s[p + 1..i]), i + 1))
}

/// Whether a `{` at the start of `s` could begin a macro tag, also if more text follows `s`.
pub(crate) fn could_be_tag(s: &str) -> bool {
    let b = s.as_bytes();
    if !b.get(1).is_some_and(u8::is_ascii_alphabetic) {
        return false;
    }
    let name = b[1..]
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        .count();
    match b.get(1 + name) {
        None | Some(b'}') => true,
        Some(b':') => !b[2 + name..]
            .iter()
            .find(|c| matches!(c, b'}' | b'{' | b'\n'))
            .is_some_and(|c| *c != b'}'),
        _ => false,
    }
}
