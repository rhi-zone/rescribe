//! Conversion between other languages and their form inside Texinfo.
//!
//! The contents of `@html`, `@inlineraw`, `@math` and their like are still Texinfo, with `@` for
//! commands: `@@` stands for `@`, `@{` and `@}` for braces. Braces need that only if unpaired.
//!
//! In mathematics, which is TeX, a brace is syntax and `\{` is the character. There `@{` stands
//! for `\{`, `@}` for `\}`, and `@\` for `\backslash{}`, as `texi2any` has it for LaTeX and
//! MathJax.

/// The raw text that `source` stands for; `None` if it has commands other than escapes, whose
/// meaning depends on the output or on the rest of the document.
///
/// ```
/// use texinfo::raw::{decode, encode};
///
/// assert_eq!(decode("<a href=\"mailto:x@@y.z\">").as_deref(), Some("<a href=\"mailto:x@y.z\">"));
/// assert_eq!(decode("@value{X}"), None);
/// assert_eq!(encode("x@y.z {a} }"), "x@@y.z {a} @}");
/// ```
pub fn decode(source: &str) -> Option<String> {
    decode_with(source, |escaped| match escaped {
        '@' => Some("@"),
        '{' => Some("{"),
        '}' => Some("}"),
        '\\' => Some("\\"),
        _ => None,
    })
}

/// Like [`decode`], for the contents of `@math` and `@displaymath`.
///
/// ```
/// use texinfo::raw::{decode_math, encode_math};
///
/// assert_eq!(decode_math(r"a @\ \left@{ b").as_deref(), Some(r"a \backslash{} \left\{ b"));
/// assert_eq!(encode_math(r"\left\{ x_{1}"), r"\left@{ x_{1}");
/// ```
pub fn decode_math(source: &str) -> Option<String> {
    decode_with(source, |escaped| match escaped {
        '@' => Some("@"),
        '{' => Some("\\{"),
        '}' => Some("\\}"),
        '\\' => Some("\\backslash{}"),
        _ => None,
    })
}

fn decode_with(source: &str, escape: fn(char) -> Option<&'static str>) -> Option<String> {
    let mut text = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(at) = rest.find('@') {
        text.push_str(&rest[..at]);
        let escaped = rest[at + 1..].chars().next()?;
        text.push_str(escape(escaped)?);
        rest = &rest[at + 1 + escaped.len_utf8()..];
    }
    text.push_str(rest);
    Some(text)
}

/// The source for `text`, in which `@` and unpaired braces are escaped.
pub fn encode(text: &str) -> String {
    encode_with(text, false)
}

/// Like [`encode`], for the contents of `@math` and `@displaymath`.
pub fn encode_math(text: &str) -> String {
    encode_with(text, true)
}

fn encode_with(text: &str, math: bool) -> String {
    let mut open = Vec::new();
    let mut unpaired = Vec::new();
    for (at, b) in text.bytes().enumerate() {
        match b {
            b'{' => open.push(at),
            b'}' if open.pop().is_none() => unpaired.push(at),
            _ => {}
        }
    }
    unpaired.append(&mut open);
    unpaired.sort_unstable();
    let mut unpaired = unpaired.into_iter().peekable();
    let mut source = String::with_capacity(text.len());
    // Whether an odd number of backslashes precedes, the last of which escapes this character.
    let mut escaped = false;
    for (at, c) in text.char_indices() {
        let unpaired = unpaired.next_if_eq(&at).is_some();
        if unpaired && math && escaped {
            source.pop();
        }
        if c == '@' || unpaired {
            source.push('@');
        }
        source.push(c);
        escaped = c == '\\' && !escaped;
    }
    source
}
