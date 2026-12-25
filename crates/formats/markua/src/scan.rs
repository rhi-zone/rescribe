//! Recognizers for single constructs. Each looks at a string from its start
//! and says what is there; none keeps state.

use crate::ast::{Alignment, Attribute, AttributeStyle};
use crate::entities;
use std::borrow::Cow;

pub(crate) fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn ws_or_end(b: Option<&u8>) -> bool {
    b.is_none_or(|&b| b == b' ' || b == b'\t')
}

pub(crate) fn skip_ws(s: &str, mut i: usize) -> usize {
    let b = s.as_bytes();
    while i < b.len() && is_ws(b[i]) {
        i += 1;
    }
    i
}

/// Trim ASCII whitespace only; the rest of Unicode's is content.
pub(crate) fn trim(s: &str) -> &str {
    trim_end(&s[skip_ws(s, 0)..])
}

pub(crate) fn trim_end(s: &str) -> &str {
    s.trim_end_matches(|c| u8::try_from(c).is_ok_and(is_ws))
}

/// Length of the run of `c` at the start of `s`.
pub(crate) fn run(s: &[u8], c: u8) -> usize {
    s.iter().take_while(|&&b| b == c).count()
}

// ── Character references and escapes ─────────────────────────────────────────

/// A character reference at the start of `s` (which starts with `&`): its
/// length and expansion.
pub(crate) fn entity(s: &str) -> Option<(usize, Cow<'static, str>)> {
    let rest = s.strip_prefix('&')?;
    let end = rest.bytes().take(34).position(|b| b == b';')?;
    let name = &rest.as_bytes()[..end];
    let expansion = if let Some(number) = name.strip_prefix(b"#") {
        let (digits, radix, max) = match number.first()? {
            b'x' | b'X' => (&number[1..], 16, 6),
            _ => (number, 10, 7),
        };
        let valid = !digits.is_empty()
            && digits.len() <= max
            && digits.iter().all(|&b| (b as char).is_digit(radix));
        if !valid {
            return None;
        }
        let code = digits.iter().fold(0, |n, &b| {
            n * radix + (b as char).to_digit(radix).unwrap_or(0)
        });
        let c = match code {
            0 => '\u{FFFD}',
            _ => char::from_u32(code).unwrap_or('\u{FFFD}'),
        };
        Cow::Owned(c.to_string())
    } else {
        Cow::Borrowed(entities::lookup(std::str::from_utf8(name).ok()?)?)
    };
    Some((end + 2, expansion))
}

/// Resolve backslash escapes and character references.
pub(crate) fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while let Some(offset) = s[i..].find(['\\', '&']) {
        let at = i + offset;
        out.push_str(&s[i..at]);
        i = at;
        if s.as_bytes()[at] == b'\\' {
            match s.as_bytes().get(at + 1) {
                Some(&b) if b.is_ascii_punctuation() => {
                    out.push(b as char);
                    i += 2;
                }
                _ => {
                    out.push('\\');
                    i += 1;
                }
            }
        } else if let Some((len, expansion)) = entity(&s[at..]) {
            out.push_str(&expansion);
            i += len;
        } else {
            out.push('&');
            i += 1;
        }
    }
    out.push_str(&s[i..]);
    out
}

// ── Attribute lists and other curly-brace lines ──────────────────────────────

/// An attribute list at the start of `s`: its pairs, and its length with both
/// braces.
pub(crate) fn attribute_list(s: &str) -> Option<(Vec<Attribute>, usize)> {
    if !s.starts_with('{') {
        return None;
    }
    let (attributes, end) = attributes(s, 1)?;
    (s.as_bytes().get(end) == Some(&b'}')).then_some((attributes, end + 1))
}

/// Comma-separated pairs from `i`, up to an unquoted `}` or the end of `s`.
fn attributes(s: &str, mut i: usize) -> Option<(Vec<Attribute>, usize)> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    loop {
        i = skip_ws(s, i);
        if i >= b.len() || (b[i] == b'}' && out.is_empty()) {
            return Some((out, i));
        }
        if b[i] == b'#' {
            let start = i + 1;
            i = start;
            while i < b.len() && !is_ws(b[i]) && !matches!(b[i], b',' | b'{' | b'}') {
                i += 1;
            }
            if i == start {
                return None;
            }
            out.push(Attribute {
                key: "id".to_string(),
                value: s[start..i].to_string(),
                style: AttributeStyle::IdSugar,
            });
        } else {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'-' | b'_')) {
                i += 1;
            }
            let key = &s[start..i];
            i = skip_ws(s, i);
            if key.is_empty() || b.get(i) != Some(&b':') {
                return None;
            }
            i = skip_ws(s, i + 1);
            let (value, style) = match b.get(i) {
                Some(&quote @ (b'"' | b'\'')) => {
                    let mut value = String::new();
                    i += 1;
                    let mut from = i;
                    loop {
                        match b.get(i)? {
                            b'\\' if b.get(i + 1) == Some(&quote) => {
                                value.push_str(&s[from..i]);
                                from = i + 1;
                                i += 2;
                            }
                            &c if c == quote => break,
                            _ => i += 1,
                        }
                    }
                    value.push_str(&s[from..i]);
                    i += 1;
                    let style = match quote {
                        b'"' => AttributeStyle::DoubleQuoted,
                        _ => AttributeStyle::SingleQuoted,
                    };
                    (trim(&value.replace('\n', " ")).to_string(), style)
                }
                _ => {
                    let start = i;
                    let end = |mut i: usize| {
                        while i < b.len() && !matches!(b[i], b',' | b'{' | b'}') {
                            i += 1;
                        }
                        i
                    };
                    i = end(i);
                    // Only `only` takes a list, as in `only: book, course`.
                    while key == "only" && b.get(i) == Some(&b',') {
                        let next = end(i + 1);
                        let target = trim(&s[i + 1..next]);
                        if target.is_empty() || target.contains([':', '#']) {
                            break;
                        }
                        i = next;
                    }
                    let value = trim(&s[start..i].replace('\n', " ")).to_string();
                    (value, AttributeStyle::Unquoted)
                }
            };
            out.push(Attribute {
                key: key.to_string(),
                value,
                style,
            });
        }
        i = skip_ws(s, i);
        match b.get(i) {
            Some(b',') => i += 1,
            Some(b'}') | None => return Some((out, i)),
            _ => return None,
        }
    }
}

/// The blocks written `{name}` … `{/name}`.
const BRACE_BLOCKS: [&str; 8] = [
    "aside",
    "blockquote",
    "blurb",
    "quiz",
    "exercise",
    "answer",
    "book",
    "course",
];

pub(crate) fn is_brace_block(name: &str) -> bool {
    BRACE_BLOCKS.contains(&name)
}

pub(crate) enum Curly<'a> {
    Attributes(Vec<Attribute>),
    Open(&'static str, Vec<Attribute>),
    Close(&'static str),
    Directive(&'a str, &'a str),
}

/// Classify a line, given without surrounding whitespace, that starts with `{`
/// and ends with `}`. `None` if it is neither an attribute list nor a
/// directive.
pub(crate) fn curly(line: &str) -> Option<Curly<'_>> {
    if let Some((list, len)) = attribute_list(line)
        && len == line.len()
    {
        return Some(Curly::Attributes(list));
    }
    let inner = line.strip_prefix('{')?.strip_suffix('}')?;
    let len = inner
        .bytes()
        .enumerate()
        .take_while(|&(i, b)| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_') || (i == 0 && b == b'/')
        })
        .count();
    let (keyword, rest) = inner.split_at(len);
    let name = keyword.strip_prefix('/').unwrap_or(keyword);
    if !name.starts_with(|c: char| c.is_ascii_alphabetic())
        || !(rest.is_empty() || rest.starts_with([' ', '\t', ',']))
    {
        return None;
    }
    let argument = trim(rest);
    if let Some(block) = BRACE_BLOCKS.into_iter().find(|&block| block == name) {
        if keyword.starts_with('/') {
            if argument.is_empty() {
                return Some(Curly::Close(block));
            }
        } else {
            let list = argument.strip_prefix(',').unwrap_or(argument);
            if let Some((list, end)) = attributes(list, 0)
                && end == argument.strip_prefix(',').unwrap_or(argument).len()
            {
                return Some(Curly::Open(block, list));
            }
        }
    }
    if argument.contains(['{', '}']) {
        return None;
    }
    Some(Curly::Directive(keyword, argument))
}

pub(crate) fn is_known_directive(keyword: &str) -> bool {
    matches!(
        keyword,
        "pagebreak"
            | "pause"
            | "default"
            | "frontmatter"
            | "mainmatter"
            | "backmatter"
            | "half-title"
            | "series-title"
            | "title-page"
            | "copyright"
            | "dedication"
            | "epigraph"
            | "toc"
            | "figures"
            | "equations"
            | "tables"
            | "listings"
            | "index"
            | "quiz-answers"
            | "exercise-answers"
            | "endnotes"
            | "begin-hanging-paragraphs"
            | "end-hanging-paragraphs"
    )
}

/// The block type of a blurb or aside letter, as in `W> `.
pub(crate) fn special_block(letter: u8) -> Option<&'static str> {
    Some(match letter {
        b'A' => "aside",
        b'B' => "blurb",
        b'C' => "center",
        b'D' => "discussion",
        b'E' => "error",
        b'I' => "information",
        b'Q' => "question",
        b'T' => "tip",
        b'W' => "warning",
        b'X' => "exercise",
        _ => return None,
    })
}

pub(crate) fn special_letter(block_type: &str) -> Option<char> {
    b"ABCDEIQTWX"
        .iter()
        .find(|&&letter| special_block(letter) == Some(block_type))
        .map(|&letter| letter as char)
}

/// A line starting `A>` and the like: the letter.
pub(crate) fn special_prefix(line: &[u8]) -> Option<u8> {
    let &letter = line.first()?;
    (line.get(1) == Some(&b'>') && ws_or_end(line.get(2)) && special_block(letter).is_some())
        .then_some(letter)
}

// ── Block starts ─────────────────────────────────────────────────────────────

/// The level of an ATX heading, which is also the length of its marker.
pub(crate) fn atx(line: &[u8]) -> Option<usize> {
    let level = run(line, b'#');
    ((1..=6).contains(&level) && ws_or_end(line.get(level))).then_some(level)
}

/// The length of a code fence opening the line.
pub(crate) fn fence(line: &[u8]) -> Option<usize> {
    let &c = line.first()?;
    if !matches!(c, b'`' | b'~') {
        return None;
    }
    let len = run(line, c);
    (len >= 3 && (c == b'~' || !line[len..].contains(&b'`'))).then_some(len)
}

pub(crate) fn thematic_break(line: &[u8]) -> bool {
    let Some(&c @ (b'*' | b'-' | b'_')) = line.first() else {
        return false;
    };
    line.iter().all(|&b| b == c || b == b' ' || b == b'\t')
        && line.iter().filter(|&&b| b == c).take(3).count() == 3
}

/// The level of a setext heading underline.
pub(crate) fn setext(line: &[u8]) -> Option<u8> {
    let &c = line.first()?;
    let level = match c {
        b'=' => 1,
        b'-' => 2,
        _ => return None,
    };
    line[run(line, c)..]
        .iter()
        .all(|&b| is_ws(b))
        .then_some(level)
}

pub(crate) struct ListMarker {
    /// `None` for bullets.
    pub number: Option<u32>,
    pub marker: u8,
    pub len: usize,
}

pub(crate) fn list_marker(line: &[u8]) -> Option<ListMarker> {
    let digits = line.iter().take_while(|b| b.is_ascii_digit()).count();
    let &marker = line.get(digits)?;
    let number = match digits {
        0 if matches!(marker, b'-' | b'+' | b'*') => None,
        1..=9 if matches!(marker, b'.' | b')') => Some(
            line[..digits]
                .iter()
                .fold(0, |n, &b| n * 10 + u32::from(b - b'0')),
        ),
        _ => return None,
    };
    ws_or_end(line.get(digits + 1)).then_some(ListMarker {
        number,
        marker,
        len: digits + 1,
    })
}

/// `[^label]:` or `[^^label]:` at the start: the label's range, whether it is
/// an endnote, and the length up to and including the colon.
pub(crate) fn footnote_definition(line: &str) -> Option<(&str, bool, usize)> {
    let (label, endnote, len) = footnote_ref(line)?;
    (line.as_bytes().get(len) == Some(&b':')).then_some((label, endnote, len + 1))
}

/// `[^label]` or `[^^label]` at the start.
pub(crate) fn footnote_ref(s: &str) -> Option<(&str, bool, usize)> {
    let rest = s.strip_prefix("[^")?;
    let (rest, endnote) = match rest.strip_prefix('^') {
        Some(rest) => (rest, true),
        None => (rest, false),
    };
    let len = rest
        .bytes()
        .take(MAX_LABEL + 1)
        .position(|b| is_ws(b) || matches!(b, b'[' | b']'))?;
    if len == 0 || rest.as_bytes()[len] != b']' {
        return None;
    }
    Some((&rest[..len], endnote, s.len() - rest.len() + len + 1))
}

/// Whether a line starts with a marker of one character, followed by
/// whitespace if by anything.
pub(crate) fn is_marked(line: &[u8], marker: u8) -> bool {
    line.first() == Some(&marker) && ws_or_end(line.get(1))
}

/// Whether the attributes of a question limit the length of its answer, which
/// makes that Markua text rather than values to compare with.
pub(crate) fn takes_written_answer(attributes: &[Attribute]) -> bool {
    attributes
        .iter()
        .any(|a| matches!(a.key.as_str(), "words" | "lines" | "pages"))
}

pub(crate) enum Quiz {
    Question,
    Answer,
    Hint,
    Choice(char),
}

/// A quiz line marker: its kind, the end of the number after `?` or `!`, and
/// the length with the separating space.
pub(crate) fn quiz(line: &[u8]) -> Option<(Quiz, usize)> {
    let digits = |more: &[u8]| {
        1 + line[1..]
            .iter()
            .take_while(|b| b.is_ascii_digit() || more.contains(b))
            .count()
    };
    let (kind, len) = match line.first()? {
        b'?' => (Quiz::Question, digits(b"")),
        b'!' => (Quiz::Answer, digits(b".")),
        b'%' => (Quiz::Hint, 1),
        &c if c.is_ascii_alphabetic() && line.get(1) == Some(&b')') => (Quiz::Choice(c as char), 2),
        _ => return None,
    };
    ws_or_end(line.get(len)).then_some((kind, len))
}

// ── Tables ───────────────────────────────────────────────────────────────────

/// The ranges between the pipes of a table row, untrimmed. A pipe right after
/// a backslash does not separate cells, even inside a code span.
pub(crate) fn table_cells(line: &str) -> Vec<(usize, usize)> {
    let b = line.as_bytes();
    let mut start = skip_ws(line, 0);
    let end = trim_end(line).len();
    if b.get(start) == Some(&b'|') {
        start += 1;
    }
    let mut cells = Vec::new();
    for i in start..end {
        if b[i] == b'|' && (i == 0 || b[i - 1] != b'\\') {
            cells.push((start, i));
            start = i + 1;
        }
    }
    if start < end || cells.is_empty() {
        cells.push((start.min(end), end));
    }
    cells
}

pub(crate) fn delimiter_row(line: &str) -> Option<Vec<Alignment>> {
    if !line
        .bytes()
        .all(|b| matches!(b, b'|' | b'-' | b':' | b' ' | b'\t'))
        || !line.contains('-')
    {
        return None;
    }
    table_cells(line)
        .into_iter()
        .map(|(a, z)| {
            let cell = trim(&line[a..z]);
            let left = cell.starts_with(':');
            let right = cell.len() > 1 && cell.ends_with(':');
            let dashes = &cell[usize::from(left)..cell.len() - usize::from(right)];
            if dashes.is_empty() || !dashes.bytes().all(|b| b == b'-') {
                return None;
            }
            Some(match (left, right) {
                (true, true) => Alignment::Center,
                (true, false) => Alignment::Left,
                (false, true) => Alignment::Right,
                (false, false) => Alignment::None,
            })
        })
        .collect()
}

// ── Links ────────────────────────────────────────────────────────────────────

/// Longest link label CommonMark allows.
const MAX_LABEL: usize = 999;

/// A link label at the start of `s`, brackets included: its length. The label
/// may be blank, as in `[]`.
pub(crate) fn label(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    if b.first() != Some(&b'[') {
        return None;
    }
    let mut i = 1;
    while i < b.len() && i <= MAX_LABEL + 1 {
        match b[i] {
            b'\\' if b.get(i + 1).is_some_and(|c| c.is_ascii_punctuation()) => i += 2,
            b']' => return Some(i + 1),
            b'[' => return None,
            _ => i += 1,
        }
    }
    None
}

/// A link destination at the start of `s`: its length and value.
fn destination(s: &str) -> Option<(usize, String)> {
    let b = s.as_bytes();
    let mut i = 0;
    if b.first() == Some(&b'<') {
        i = 1;
        loop {
            match b.get(i)? {
                b'\\' if b.get(i + 1).is_some_and(|c| c.is_ascii_punctuation()) => i += 2,
                b'>' => return Some((i + 1, unescape(&s[1..i]))),
                b'<' | b'\n' => return None,
                _ => i += 1,
            }
        }
    }
    let mut depth = 0;
    while i < b.len() {
        match b[i] {
            b'\\' if b.get(i + 1).is_some_and(|c| c.is_ascii_punctuation()) => i += 1,
            b'(' => {
                depth += 1;
                // The same bound as the reference implementation, which keeps
                // `[a](b[a](b…` linear.
                if depth > 32 {
                    return None;
                }
            }
            b')' if depth == 0 => break,
            b')' => depth -= 1,
            c if c <= b' ' || c == 0x7f => break,
            _ => {}
        }
        i += 1;
    }
    (depth == 0).then(|| (i, unescape(&s[..i])))
}

/// A link title at the start of `s`: its length and value.
fn title(s: &str) -> Option<(usize, String)> {
    let b = s.as_bytes();
    let close = match b.first()? {
        b'(' => b')',
        &c @ (b'"' | b'\'') => c,
        _ => return None,
    };
    let mut i = 1;
    loop {
        match b.get(i)? {
            b'\\' if b.get(i + 1).is_some_and(|c| c.is_ascii_punctuation()) => i += 2,
            &c if c == close => return Some((i + 1, unescape(&s[1..i]))),
            b'(' if close == b')' => return None,
            _ => i += 1,
        }
    }
}

/// `(destination "title")` at the start of `s`: length, URL and title.
pub(crate) fn link_target(s: &str) -> Option<(usize, String, Option<String>)> {
    if !s.starts_with('(') {
        return None;
    }
    let start = skip_ws(s, 1);
    let (len, url) = destination(&s[start..])?;
    let mut i = start + len;
    let after = skip_ws(s, i);
    let mut found = None;
    if after > i
        && let Some((len, value)) = title(&s[after..])
    {
        found = Some(value);
        i = after + len;
    }
    i = skip_ws(s, i);
    (s.as_bytes().get(i) == Some(&b')')).then_some((i + 1, url, found))
}

pub(crate) struct LinkDefinition {
    pub label: String,
    pub url: String,
    pub title: Option<String>,
    /// End of the definition's text.
    pub end: usize,
    /// Start of the next line.
    pub next: usize,
}

/// A link reference definition at the start of `s`, the text of a paragraph.
pub(crate) fn link_definition(s: &str) -> Option<LinkDefinition> {
    let len = label(s)?;
    let name = &s[1..len - 1];
    if name.trim().is_empty() || name.starts_with('^') || s.as_bytes().get(len) != Some(&b':') {
        return None;
    }
    let one_line_ending = |from: usize| {
        let to = skip_ws(s, from);
        (s[from..to].matches('\n').count() <= 1).then_some(to)
    };
    // The end of the line, if only whitespace remains on it.
    let line_end = |from: usize| {
        let len = s[from..].find('\n').unwrap_or(s.len() - from);
        trim(&s[from..from + len]).is_empty().then_some(from + len)
    };
    let start = one_line_ending(len + 1)?;
    let (url_len, url) = destination(&s[start..])?;
    if url_len == 0 {
        return None;
    }
    let url_end = start + url_len;
    let with_title = one_line_ending(url_end)
        .filter(|&at| at > url_end)
        .and_then(|at| {
            let (len, value) = title(&s[at..])?;
            line_end(at + len).map(|eol| (value, at + len, eol))
        });
    let (title, end, eol) = match with_title {
        Some((value, end, eol)) => (Some(value), end, eol),
        None => (None, url_end, line_end(url_end)?),
    };
    Some(LinkDefinition {
        label: name.split_whitespace().collect::<Vec<_>>().join(" "),
        url,
        title,
        end,
        next: (eol + 1).min(s.len()),
    })
}

/// `<scheme:…>` or `<user@host>` at the start of `s`: its length, and whether
/// it is an email address.
pub(crate) fn autolink(s: &str) -> Option<(usize, bool)> {
    let b = s.as_bytes();
    let end = 1 + b[1..]
        .iter()
        .position(|&c| c <= b' ' || matches!(c, b'<' | b'>' | 0x7f))?;
    if b[end] != b'>' {
        return None;
    }
    let inner = &b[1..end];
    let scheme = inner
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'.' | b'-'))
        .count();
    if (2..=32).contains(&scheme)
        && inner[0].is_ascii_alphabetic()
        && inner.get(scheme) == Some(&b':')
    {
        return Some((end + 1, false));
    }
    let at = inner.iter().position(|&c| c == b'@')?;
    let user_ok = at > 0
        && inner[..at]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_`{|}~-".contains(c));
    let host_ok = inner[at + 1..].split(|&c| c == b'.').all(|part| {
        (1..=63).contains(&part.len())
            && part.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
            && part[0] != b'-'
            && part[part.len() - 1] != b'-'
    });
    (user_ok && host_ok).then_some((end + 1, true))
}

/// `:name:` at the start of `s`: the length.
pub(crate) fn emoji(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let len = b[1..]
        .iter()
        .take(64)
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'+'))
        .count();
    let named = b[1..=len].iter().any(|c| c.is_ascii_alphabetic()) || &b[1..=len] == b"+1";
    (len > 0
        && (named || &b[1..=len] == b"-1")
        && !b[1].is_ascii_digit()
        && b.get(len + 1) == Some(&b':')
        && !s[len + 2..].starts_with(char::is_alphanumeric))
    .then_some(len + 2)
}

// ── HTML ─────────────────────────────────────────────────────────────────────

/// What ends an HTML block.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HtmlEnd {
    /// `</script>`, `</pre>`, `</style>` or `</textarea>`.
    RawText,
    Contains(&'static str),
    BlankLine,
}

impl HtmlEnd {
    pub fn is_met(self, line: &str) -> bool {
        match self {
            HtmlEnd::RawText => {
                let line = line.to_ascii_lowercase();
                RAW_TEXT_TAGS
                    .iter()
                    .any(|tag| line.contains(&format!("</{tag}>")))
            }
            HtmlEnd::Contains(end) => line.contains(end),
            HtmlEnd::BlankLine => false,
        }
    }
}

const RAW_TEXT_TAGS: [&str; 4] = ["script", "pre", "style", "textarea"];

const BLOCK_TAGS: [&str; 62] = [
    "address",
    "article",
    "aside",
    "base",
    "basefont",
    "blockquote",
    "body",
    "caption",
    "center",
    "col",
    "colgroup",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hr",
    "html",
    "iframe",
    "legend",
    "li",
    "link",
    "main",
    "menu",
    "menuitem",
    "nav",
    "noframes",
    "ol",
    "optgroup",
    "option",
    "p",
    "param",
    "section",
    "source",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "track",
    "ul",
];

/// Whether an HTML block starts the line. A block that starts with an
/// arbitrary complete tag cannot interrupt a paragraph.
pub(crate) fn html_block(line: &str, interrupts: bool) -> Option<HtmlEnd> {
    let rest = line.strip_prefix('<')?;
    if let Some(after) = rest.strip_prefix('!') {
        if after.starts_with("--") {
            return Some(HtmlEnd::Contains("-->"));
        }
        if after.starts_with("[CDATA[") {
            return Some(HtmlEnd::Contains("]]>"));
        }
        return after
            .starts_with(|c: char| c.is_ascii_alphabetic())
            .then_some(HtmlEnd::Contains(">"));
    }
    if rest.starts_with('?') {
        return Some(HtmlEnd::Contains("?>"));
    }
    let name = rest.strip_prefix('/').unwrap_or(rest);
    let len = name.bytes().take_while(u8::is_ascii_alphanumeric).count();
    let after = &name[len..];
    let tag = name[..len].to_ascii_lowercase();
    if after.is_empty() || after.starts_with([' ', '\t', '>']) {
        if RAW_TEXT_TAGS.contains(&tag.as_str()) && !rest.starts_with('/') {
            return Some(HtmlEnd::RawText);
        }
        if BLOCK_TAGS.contains(&tag.as_str()) {
            return Some(HtmlEnd::BlankLine);
        }
    }
    if after.starts_with("/>") && BLOCK_TAGS.contains(&tag.as_str()) {
        return Some(HtmlEnd::BlankLine);
    }
    if !interrupts
        && let Some(len) = html_tag(line)
        && trim(&line[len..]).is_empty()
    {
        return Some(HtmlEnd::BlankLine);
    }
    None
}

/// An open or closing tag at the start of `s`: its length.
pub(crate) fn html_tag(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let closing = b.get(1) == Some(&b'/');
    let mut i = 1 + usize::from(closing);
    if !b.get(i)?.is_ascii_alphabetic() {
        return None;
    }
    while b
        .get(i)
        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'-')
    {
        i += 1;
    }
    if closing {
        i = skip_ws(s, i);
        return (b.get(i) == Some(&b'>')).then_some(i + 1);
    }
    loop {
        let after = skip_ws(s, i);
        match b.get(after)? {
            b'>' => return Some(after + 1),
            b'/' => return (b.get(after + 1) == Some(&b'>')).then_some(after + 2),
            c if after > i && (c.is_ascii_alphabetic() || matches!(c, b'_' | b':')) => {}
            _ => return None,
        }
        i = after;
        while b
            .get(i)
            .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b':' | b'.' | b'-'))
        {
            i += 1;
        }
        let equals = skip_ws(s, i);
        if b.get(equals) != Some(&b'=') {
            continue;
        }
        i = skip_ws(s, equals + 1);
        match b.get(i)? {
            &quote @ (b'"' | b'\'') => {
                i += 2 + b[i + 1..].iter().position(|&c| c == quote)?;
            }
            _ => {
                let len = b[i..]
                    .iter()
                    .take_while(|&&c| !is_ws(c) && !b"\"'=<>`".contains(&c))
                    .count();
                if len == 0 {
                    return None;
                }
                i += len;
            }
        }
    }
}
