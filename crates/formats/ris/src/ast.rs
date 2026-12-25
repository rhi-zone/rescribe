//! RIS AST types.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// The line ending a document uses, taken from its first line. Files that mix
/// line endings are written back with this one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LineEnding {
    #[default]
    Lf,
    CrLf,
    Cr,
}

impl LineEnding {
    pub const fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
            LineEnding::Cr => "\r",
        }
    }
}

/// A parsed RIS document.
///
/// Blank lines are only kept inside field values.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RisDoc {
    pub entries: Vec<RisEntry>,
    /// Lines after the last entry that belong to none.
    pub trailing: Vec<StrayLine>,
    /// Whether the input starts with a UTF-8 byte order mark.
    pub bom: bool,
    pub line_ending: LineEnding,
    pub span: Span,
}

impl RisDoc {
    /// Reset all spans to [`Span::NONE`].
    pub fn strip_spans(mut self) -> Self {
        self.span = Span::NONE;
        for entry in &mut self.entries {
            *entry = std::mem::take(entry).strip_spans();
        }
        for line in &mut self.trailing {
            line.span = Span::NONE;
        }
        self
    }
}

/// A non-blank line outside any entry, such as a database's export banner.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StrayLine {
    pub text: String,
    pub span: Span,
}

/// A single RIS bibliographic entry, from `TY` to `ER`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RisEntry {
    /// Lines between the previous entry and this one that belong to neither.
    pub leading: Vec<StrayLine>,
    /// The value of the `TY` tag.
    pub entry_type: String,
    /// All other fields, in source order.
    pub fields: Vec<RisField>,
    /// From the `TY` line to the `ER` line, or to the last field if there is
    /// no `ER`.
    pub span: Span,
}

/// A tag and its value.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RisField {
    /// `[A-Z][A-Z0-9]` other than `TY` and `ER`, or empty for untagged text directly after the `TY`
    /// line.
    pub tag: String,
    /// The text after `XX  - `, verbatim. Following lines that carry no tag
    /// continue the value, joined with `\n`.
    pub value: String,
    pub span: Span,
}

impl RisEntry {
    pub fn new(entry_type: &str) -> Self {
        Self {
            entry_type: entry_type.to_string(),
            ..Self::default()
        }
    }

    /// Reset all spans to [`Span::NONE`].
    pub fn strip_spans(mut self) -> Self {
        self.span = Span::NONE;
        for line in &mut self.leading {
            line.span = Span::NONE;
        }
        for field in &mut self.fields {
            field.span = Span::NONE;
        }
        self
    }

    pub fn add_field(&mut self, tag: &str, value: &str) {
        self.fields.push(RisField {
            tag: tag.to_string(),
            value: value.to_string(),
            span: Span::NONE,
        });
    }

    pub fn get_first(&self, tag: &str) -> Option<&str> {
        self.values(tag).next()
    }

    pub fn get_all(&self, tag: &str) -> Vec<&str> {
        self.values(tag).collect()
    }

    fn values(&self, tag: &str) -> impl Iterator<Item = &str> {
        self.fields
            .iter()
            .filter(move |f| f.tag == tag)
            .map(|f| f.value.as_str())
    }

    /// The `ID` field, or else a key made of the first author and the year.
    pub fn generate_cite_key(&self) -> String {
        if let Some(id) = self
            .get_first("ID")
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            return id.to_string();
        }
        let author = self.get_first("AU").or_else(|| self.get_first("A1"));
        let author = author.map_or_else(
            || "unknown".to_string(),
            |author| {
                let last_name = author.split(',').next().unwrap_or(author);
                last_name
                    .chars()
                    .filter(|c| c.is_alphanumeric())
                    .take(8)
                    .collect::<String>()
                    .to_lowercase()
            },
        );
        let date = self.get_first("PY").or_else(|| self.get_first("Y1"));
        let year = date.and_then(|d| d.split('/').next()).unwrap_or_default();
        format!("{author}{}", year.trim())
    }
}
