//! What well-formed XML allows, for the readers to clean up input and the writer to check events.

use std::borrow::Cow;

pub(crate) const REPLACEMENT: char = '\u{FFFD}';

pub(crate) fn is_char(c: char) -> bool {
    !matches!(c, '\0'..='\x08' | '\x0B' | '\x0C' | '\x0E'..='\x1F' | '\u{FFFE}' | '\u{FFFF}')
}

/// `text` with the characters that XML can't represent, not even as references, replaced.
pub(crate) fn legal_text(text: Cow<'_, str>) -> Cow<'_, str> {
    if text.chars().all(is_char) {
        return text;
    }
    text.chars()
        .map(|c| if is_char(c) { c } else { REPLACEMENT })
        .collect::<String>()
        .into()
}

fn starts_name(c: char) -> bool {
    matches!(c,
        ':' | '_' | 'A'..='Z' | 'a'..='z'
        | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}'
        | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

fn continues_name(c: char) -> bool {
    starts_name(c)
        || matches!(c, '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}' | '\u{2040}')
}

pub(crate) fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(starts_name) && chars.all(continues_name)
}

/// `name` with `_` in place of what a name can't contain.
pub(crate) fn legal_name(name: Cow<'_, str>) -> Cow<'_, str> {
    if is_name(&name) {
        return name;
    }
    let mut legal: String = name
        .chars()
        .map(|c| if continues_name(c) { c } else { '_' })
        .collect();
    if !legal.starts_with(starts_name) {
        legal.insert(0, '_');
    }
    legal.into()
}

/// `text` with a space after each `-` that a comment can't have there: before another one, and at
/// the end.
pub(crate) fn legal_comment(text: Cow<'_, str>) -> Cow<'_, str> {
    if !text.contains("--") && !text.ends_with('-') {
        return text;
    }
    let mut legal = String::with_capacity(text.len() + 1);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        legal.push(c);
        if c == '-' && chars.peek().is_none_or(|&next| next == '-') {
            legal.push(' ');
        }
    }
    legal.into()
}

/// Whether `text`, what stands between `<?` and `?>`, names a target other than the reserved `xml`.
pub(crate) fn is_instruction(text: &str) -> bool {
    let target = text
        .split(|c: char| c.is_ascii_whitespace())
        .next()
        .unwrap_or_default();
    is_name(target) && !target.eq_ignore_ascii_case("xml") && !text.contains("?>")
}

/// Finds the `>` that ends a doctype, over any number of calls.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum DoctypeScan {
    Outside,
    Quoted(u8),
    /// Between the brackets of the internal subset.
    Subset,
    SubsetDeclaration,
    SubsetQuoted(u8),
    SubsetComment,
    SubsetInstruction,
}

impl DoctypeScan {
    /// Advance over the last byte of `seen`, which starts anywhere before the previous three. True
    /// if the doctype ends there.
    pub(crate) fn step(&mut self, seen: &[u8]) -> bool {
        use DoctypeScan::*;
        let Some(&b) = seen.last() else {
            return false;
        };
        *self = match (*self, b) {
            (Outside, b'>') => return true,
            (Outside, b'"' | b'\'') => Quoted(b),
            (Outside, b'[') => Subset,
            (Quoted(quote), _) if b == quote => Outside,
            (Subset, b']') => Outside,
            (Subset, b'<') => SubsetDeclaration,
            (SubsetDeclaration, b'>') => Subset,
            (SubsetDeclaration, b'"' | b'\'') => SubsetQuoted(b),
            (SubsetDeclaration, b'-') if seen.ends_with(b"<!--") => SubsetComment,
            (SubsetDeclaration, b'?') if seen.ends_with(b"<?") => SubsetInstruction,
            (SubsetInstruction, b'>') if seen.ends_with(b"?>") => Subset,
            (SubsetQuoted(quote), _) if b == quote => SubsetDeclaration,
            (SubsetComment, b'>') if seen.ends_with(b"-->") => Subset,
            (scan, _) => scan,
        };
        false
    }
}

/// Whether `text`, what stands between `<!DOCTYPE` and `>`, names a root element and ends where it
/// should.
pub(crate) fn is_doctype(text: &str) -> bool {
    let name = text
        .trim_start_matches(|c: char| c.is_ascii_whitespace())
        .split(|c: char| c.is_ascii_whitespace() || c == '[')
        .next()
        .unwrap_or_default();
    if !text.starts_with(|c: char| c.is_ascii_whitespace()) || !is_name(name) {
        return false;
    }
    let mut scan = DoctypeScan::Outside;
    let bytes = text.as_bytes();
    (1..=bytes.len()).all(|end| !scan.step(&bytes[..end])) && scan == DoctypeScan::Outside
}
