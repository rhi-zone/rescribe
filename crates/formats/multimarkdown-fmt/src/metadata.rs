//! The metadata block: `Key: value` lines at the very start of a document, up to
//! the first blank line.
//!
//! - A key starts with an ASCII letter or digit and continues with letters,
//!   digits, spaces, tabs, `-`, `_` or `.`.
//! - Any other line continues the value before it.
//! - A line of at least three dashes can come first, and can end the block early.
//!   So can `...`, if there was such a line.
//! - Without dashes, the first value can't be empty.
//!
//! This is what MultiMarkdown 6 accepts, except for `...`, which is from YAML.

#[cfg(any(feature = "reader-ast", feature = "reader-streaming"))]
use crate::options::{MetadataEntry, MetadataStyle};
#[cfg(any(feature = "reader-ast", feature = "reader-streaming"))]
use rescribe_format_api::Span;

#[cfg(any(feature = "reader-ast", feature = "reader-streaming"))]
pub(crate) struct Metadata {
    pub entries: Vec<MetadataEntry>,
    pub style: MetadataStyle,
    /// Where the rest of the document starts: at the line ending before the
    /// blank line, or the one after the closing delimiter. A `---` after the
    /// metadata is thus not at the start, where it would open front matter.
    pub end: usize,
}

#[cfg(any(feature = "reader-ast", feature = "reader-streaming"))]
impl Metadata {
    const NONE: Metadata = Metadata {
        entries: Vec::new(),
        style: MetadataStyle::None,
        end: 0,
    };
}

#[cfg(any(feature = "reader-ast", feature = "reader-streaming"))]
pub(crate) fn extract(input: &[u8]) -> Metadata {
    let is_dashes = |line: &[u8]| line.len() >= 3 && line.iter().all(|&b| b == b'-');
    let mut lines = input.split_inclusive(|&b| b == b'\n');
    let mut pos = 0;
    let mut delimited = lines
        .clone()
        .next()
        .is_some_and(|line| is_dashes(line.trim_ascii_end()));
    if delimited {
        pos = lines.next().map_or(0, <[u8]>::len);
    }

    let mut entries: Vec<MetadataEntry> = Vec::new();
    let mut end = input.len();
    for line in lines {
        let trimmed = line.trim_ascii_end();
        let line_end = pos + trimmed.len();
        if trimmed.is_empty() {
            end = pos;
            break;
        }
        if !entries.is_empty() && (is_dashes(trimmed) || delimited && trimmed == b"...") {
            delimited = true;
            end = line_end;
            break;
        }
        match (split_entry(line), entries.last_mut()) {
            (Some((_, value)), None) if value.is_empty() && !delimited => return Metadata::NONE,
            (Some((key, value)), _) => entries.push(MetadataEntry {
                key,
                value,
                span: Span::new(pos, line_end),
            }),
            (None, Some(entry)) => {
                entry.value.push('\n');
                entry
                    .value
                    .push_str(&String::from_utf8_lossy(line.trim_ascii()));
                entry.span.end = line_end;
            }
            (None, None) => return Metadata::NONE,
        }
        pos += line.len();
    }
    if entries.is_empty() {
        return Metadata::NONE;
    }
    Metadata {
        entries,
        style: if delimited {
            MetadataStyle::Delimited
        } else {
            MetadataStyle::Bare
        },
        end,
    }
}

fn split_entry(line: &[u8]) -> Option<(String, String)> {
    let colon = line.iter().position(|&b| b == b':')?;
    let (key, value) = (&line[..colon], &line[colon + 1..]);
    // A URL.
    if value.starts_with(b"//") {
        return None;
    }
    if !is_key(key) {
        return None;
    }
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes.trim_ascii()).into_owned();
    Some((text(key), text(value)))
}

pub(crate) fn is_key(key: &[u8]) -> bool {
    key.first().is_some_and(u8::is_ascii_alphanumeric)
        && key
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'\t' | b'-' | b'_' | b'.'))
}

/// Whether a document without metadata would seem to have some if it started
/// with `text`. A blank line before it prevents that.
#[cfg(feature = "writer-streaming")]
pub(crate) fn looks_like_metadata(text: &[u8]) -> bool {
    let line = text.split(|&b| b == b'\n').next().unwrap_or_default();
    split_entry(line).is_some_and(|(_, value)| !value.is_empty())
}

#[cfg(feature = "writer-streaming")]
pub(crate) fn write_entry(key: &str, value: &str, out: &mut String) {
    out.push_str(key);
    out.push(':');
    let mut lines = value.split('\n');
    if let Some(first) = lines.next().filter(|l| !l.is_empty()) {
        out.push(' ');
        out.push_str(first);
    }
    out.push('\n');
    // A blank line would end the metadata.
    for line in lines.filter(|l| !l.trim().is_empty()) {
        out.push_str("    ");
        out.push_str(line);
        out.push('\n');
    }
}

#[cfg(all(test, any(feature = "reader-ast", feature = "reader-streaming")))]
mod tests {
    use super::*;

    fn check(input: &str, style: MetadataStyle, entries: &[(&str, &str)], rest: &str) {
        let found = extract(input.as_bytes());
        assert_eq!(found.style, style, "{input:?}");
        let pairs: Vec<_> = found
            .entries
            .iter()
            .map(|e| (e.key.as_str(), e.value.as_str()))
            .collect();
        assert_eq!(pairs, entries, "{input:?}");
        assert_eq!(&input[found.end..], rest, "{input:?}");
    }

    #[test]
    fn styles() {
        let entries = [("Title", "My Document"), ("Author", "Jane")];
        check(
            "Title: My Document\nAuthor: Jane\n\nBody\n",
            MetadataStyle::Bare,
            &entries,
            "\nBody\n",
        );
        for close in ["---", "..."] {
            check(
                &format!("---\nTitle: My Document\r\nAuthor: Jane\n{close}\nBody\n"),
                MetadataStyle::Delimited,
                &entries,
                "\nBody\n",
            );
        }
        check("---\na:", MetadataStyle::Delimited, &[("a", "")], "");
        check(
            "---\na: b\n\nBody\n",
            MetadataStyle::Delimited,
            &[("a", "b")],
            "\nBody\n",
        );
        check(
            "a: b\n---\nBody\n",
            MetadataStyle::Delimited,
            &[("a", "b")],
            "\nBody\n",
        );
    }

    #[test]
    fn continuation_lines() {
        check(
            "Note: one\n    two: three\n\nBody\n",
            MetadataStyle::Bare,
            &[("Note", "one\ntwo: three")],
            "\nBody\n",
        );
        check(
            "foo: bar\nfoo bar\n- # x\na.b: c\nhttp://d.e\n\nBody\n",
            MetadataStyle::Bare,
            &[("foo", "bar\nfoo bar\n- # x"), ("a.b", "c\nhttp://d.e")],
            "\nBody\n",
        );
    }

    #[test]
    fn not_metadata() {
        for input in [
            "",
            "# Heading\n",
            "\nTitle: x\n",
            "---\n\nParagraph\n",
            "---\n---\n",
            "---\n\"a\": b\n---\n",
            "a:\nb: c\n",
            "https://example.com\n",
        ] {
            check(input, MetadataStyle::None, &[], input);
        }
    }
}
