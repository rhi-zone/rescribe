//! The parts of objects that the tree keeps as source text.

use crate::block::BLANKS;
use crate::inline::is_citation_key_byte;

/// One `prefix @key suffix` of a citation. Blanks are significant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CitationReference<'a> {
    pub prefix: &'a str,
    /// Without the `@`.
    pub key: &'a str,
    pub suffix: &'a str,
}

/// The body of an [`Inline::Citation`](crate::Inline::Citation), taken apart.
/// Prefixes and suffixes are Org source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CitationParts<'a> {
    pub global_prefix: Option<&'a str>,
    pub references: Vec<CitationReference<'a>>,
    pub global_suffix: Option<&'a str>,
}

impl<'a> CitationParts<'a> {
    pub fn parse(body: &'a str) -> Self {
        // Blanks at either end of the body are not significant.
        let body = body.trim_matches(['\n', BLANKS[0], BLANKS[1]]);
        let sections: Vec<&str> = body.split(';').collect();
        let mut parts = CitationParts {
            global_prefix: None,
            references: Vec::new(),
            global_suffix: None,
        };
        for (index, section) in sections.iter().copied().enumerate() {
            match split_reference(section) {
                Some(reference) => parts.references.push(reference),
                None if index == 0 && sections.len() > 1 => parts.global_prefix = Some(section),
                None if index + 1 == sections.len() => {
                    parts.global_suffix = Some(section).filter(|s| !s.is_empty());
                }
                // Org has no place for text between references. It belongs to
                // the reference before it as far as a reader is concerned.
                None => {
                    if let Some(last) = parts.references.last_mut() {
                        let start = last.suffix.as_ptr() as usize - body.as_ptr() as usize;
                        let end = section.as_ptr() as usize - body.as_ptr() as usize;
                        last.suffix = &body[start..end + section.len()];
                    }
                }
            }
        }
        parts
    }
}

fn split_reference(section: &str) -> Option<CitationReference<'_>> {
    let (at, length) = section.match_indices('@').find_map(|(at, _)| {
        let rest = &section.as_bytes()[at + 1..];
        let length = rest
            .iter()
            .take_while(|b| is_citation_key_byte(**b))
            .count();
        (length > 0).then_some((at, length))
    })?;
    let end = at + 1 + length;
    Some(CitationReference {
        prefix: &section[..at],
        key: &section[at + 1..end],
        suffix: &section[end..],
    })
}

/// One half of an [`Inline::Timestamp`](crate::Inline::Timestamp), or a value in
/// a planning line without its brackets, taken apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimestampParts<'a> {
    /// `YYYY-MM-DD`
    pub date: &'a str,
    pub day_name: Option<&'a str>,
    /// `H:MM`
    pub start_time: Option<&'a str>,
    /// The second time of `H:MM-H:MM`.
    pub end_time: Option<&'a str>,
    /// `+1w`, `++1d`, `.+1m`, or with a second interval, `.+2d/3d`.
    pub repeater: Option<&'a str>,
    /// `-3d` or `--3d`
    pub delay: Option<&'a str>,
}

impl<'a> TimestampParts<'a> {
    /// `None` for a diary timestamp (`%%(…)`).
    pub fn parse(value: &'a str) -> Option<Self> {
        let mut words = value.split_whitespace();
        let mut parts = TimestampParts {
            date: words.next().filter(|word| !word.starts_with("%%("))?,
            day_name: None,
            start_time: None,
            end_time: None,
            repeater: None,
            delay: None,
        };
        for word in words {
            if word.starts_with(['+', '.']) {
                parts.repeater = Some(word);
            } else if word.starts_with('-') {
                parts.delay = Some(word);
            } else if word.starts_with(|c: char| c.is_ascii_digit()) {
                match word.split_once('-') {
                    Some((start, end)) => {
                        parts.start_time = Some(start);
                        parts.end_time = Some(end);
                    }
                    None => parts.start_time = Some(word),
                }
            } else {
                parts.day_name = Some(word);
            }
        }
        Some(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn citation_parts() {
        let parts = CitationParts::parse(" see;@one p. 7;cf. @two:x;by /others/");
        assert_eq!(parts.global_prefix, Some("see"));
        assert_eq!(parts.global_suffix, Some("by /others/"));
        assert_eq!(
            parts.references,
            [
                CitationReference {
                    prefix: "",
                    key: "one",
                    suffix: " p. 7",
                },
                CitationReference {
                    prefix: "cf. ",
                    key: "two:x",
                    suffix: "",
                },
            ]
        );
        let single = CitationParts::parse("@k");
        assert_eq!((single.global_prefix, single.global_suffix), (None, None));
    }

    #[test]
    fn timestamp_parts() {
        let parts = TimestampParts::parse("2024-01-05 Fri 9:00-10:30 .+2d/3d -1d").unwrap();
        assert_eq!(
            parts,
            TimestampParts {
                date: "2024-01-05",
                day_name: Some("Fri"),
                start_time: Some("9:00"),
                end_time: Some("10:30"),
                repeater: Some(".+2d/3d"),
                delay: Some("-1d"),
            }
        );
        assert_eq!(TimestampParts::parse("%%(diary-float t 4 2)"), None);
    }
}
