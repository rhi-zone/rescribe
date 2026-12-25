//! Reading the content of standard directives that is not reStructuredText.

use crate::ast::DirectiveHead;

/// How a `csv-table` is written, according to its options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CsvDialect {
    pub delimiter: char,
    pub quote: char,
    /// The character that escapes a quote; without one, quotes are doubled.
    pub escape: Option<char>,
    /// Whether spaces after a delimiter belong to the field.
    pub keep_space: bool,
}

impl Default for CsvDialect {
    fn default() -> Self {
        CsvDialect {
            delimiter: ',',
            quote: '"',
            escape: None,
            keep_space: false,
        }
    }
}

impl CsvDialect {
    /// The dialect that the options `delim`, `quote`, `escape` and `keepspace`
    /// describe.
    pub fn from_options(head: &DirectiveHead<'_>) -> Self {
        let get = |name: &str| match head.option(name)?.trim() {
            "tab" => Some('\t'),
            "space" => Some(' '),
            code if code.chars().nth(1).is_some() => unicode_text(code).chars().next(),
            char => char.chars().next(),
        };
        let usual = CsvDialect::default();
        CsvDialect {
            delimiter: get("delim").unwrap_or(usual.delimiter),
            quote: get("quote").unwrap_or(usual.quote),
            escape: get("escape"),
            keep_space: head.option("keepspace").is_some(),
        }
    }

    /// The rows of a `csv-table` body or `:header:` option.
    pub fn read(&self, content: &str) -> Vec<Vec<String>> {
        let mut rows = Vec::new();
        let mut row = Vec::new();
        let mut field = String::new();
        let mut quoted = false;
        // Whether the field has begun, which a quote at its start does too.
        let mut begun = false;
        let mut chars = content.chars().peekable();
        while let Some(c) = chars.next() {
            if Some(c) == self.escape {
                field.extend(chars.next());
                begun = true;
            } else if quoted {
                if c != self.quote {
                    field.push(c);
                } else if self.escape.is_none() && chars.next_if_eq(&self.quote).is_some() {
                    field.push(c);
                } else {
                    quoted = false;
                }
            } else if c == self.delimiter {
                row.push(std::mem::take(&mut field));
                begun = false;
            } else if c == '\n' {
                if begun || !row.is_empty() {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                begun = false;
            } else if c == self.quote && !begun {
                quoted = true;
                begun = true;
            } else if begun || c != ' ' || self.keep_space {
                field.push(c);
                begun = true;
            }
        }
        if begun || !row.is_empty() {
            row.push(field);
            rows.push(row);
        }
        rows
    }

    /// Write rows so that [`read`](Self::read) gives them back.
    pub fn write(&self, rows: &[Vec<String>]) -> String {
        let mut out = String::new();
        for (i, row) in rows.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            for (i, field) in row.iter().enumerate() {
                if i > 0 {
                    out.push(self.delimiter);
                }
                out.push(self.quote);
                for c in field.chars() {
                    if c == self.quote || Some(c) == self.escape {
                        out.push(self.escape.unwrap_or(c));
                    }
                    out.push(c);
                }
                out.push(self.quote);
            }
        }
        out
    }
}

/// The text a `unicode` directive stands for: character codes, other words
/// verbatim, up to a ` .. ` comment.
pub fn unicode_text(argument: &str) -> String {
    let mut out = String::new();
    for word in argument.split_whitespace().take_while(|w| *w != "..") {
        let hex = ["0x", "x", "\\x", "U+", "u", "\\u"]
            .iter()
            .find_map(|p| word.strip_prefix(p))
            .or_else(|| word.strip_prefix("&#x")?.strip_suffix(';'));
        let code = match hex {
            Some(digits) => u32::from_str_radix(digits, 16).ok(),
            None => word.parse().ok(),
        };
        match code.and_then(char::from_u32) {
            Some(c) => out.push(c),
            None => out.push_str(word),
        }
    }
    out
}
