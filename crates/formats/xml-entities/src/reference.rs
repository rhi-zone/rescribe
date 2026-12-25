//! Splitting text at its `&...;` references (XML 1.0 section 4.1).

/// A part of a text that may contain references.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Piece<'a> {
    Text(&'a str),
    /// The character that a character reference stands for.
    Char(char),
    /// `&name;`
    Entity(&'a str),
    /// An `&` that doesn't start a reference.
    StrayAmpersand,
}

/// Runs in time linear in the text, however malformed.
pub(crate) struct Pieces<'a> {
    rest: &'a str,
}

impl<'a> Pieces<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        Pieces { rest: text }
    }
}

impl<'a> Iterator for Pieces<'a> {
    type Item = Piece<'a>;

    fn next(&mut self) -> Option<Piece<'a>> {
        if self.rest.is_empty() {
            return None;
        }
        let Some(after) = self.rest.strip_prefix('&') else {
            let end = self.rest.find('&').unwrap_or(self.rest.len());
            let (text, rest) = self.rest.split_at(end);
            self.rest = rest;
            return Some(Piece::Text(text));
        };
        let (piece, rest) = reference(after).unwrap_or((Piece::StrayAmpersand, after));
        self.rest = rest;
        Some(piece)
    }
}

/// Parse a reference, given what follows its `&`.
fn reference(after: &str) -> Option<(Piece<'_>, &str)> {
    let Some(number) = after.strip_prefix('#') else {
        let name = &after[..name_len(after)];
        let rest = after[name.len()..].strip_prefix(';')?;
        return (!name.is_empty()).then_some((Piece::Entity(name), rest));
    };
    let (number, radix) = match number.strip_prefix('x') {
        Some(hex) => (hex, 16),
        None => (number, 10),
    };
    let len = number
        .find(|c: char| !c.is_digit(radix))
        .unwrap_or(number.len());
    let rest = number[len..].strip_prefix(';')?;
    let c = char::from_u32(u32::from_str_radix(&number[..len], radix).ok()?)?;
    is_xml_char(c).then_some((Piece::Char(c), rest))
}

/// The `Char` production.
fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | ' '..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

/// The length of the `Name` that `text` starts with, 0 if there is none.
pub(crate) fn name_len(text: &str) -> usize {
    if !text.starts_with(is_name_start_char) {
        return 0;
    }
    text.find(|c| !is_name_char(c)).unwrap_or(text.len())
}

/// The `NameStartChar` production.
fn is_name_start_char(c: char) -> bool {
    matches!(c,
        ':' | '_' | 'A'..='Z' | 'a'..='z'
        | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}'
        | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

/// The `NameChar` production.
fn is_name_char(c: char) -> bool {
    is_name_start_char(c)
        || matches!(c,
            '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}

/// The character that a predefined entity stands for (section 4.6).
pub(crate) fn predefined(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "apos" => Some('\''),
        "quot" => Some('"'),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_text_and_references() {
        let pieces: Vec<_> = Pieces::new("a&b;&#65;&#x42;c&").collect();
        assert_eq!(
            pieces,
            [
                Piece::Text("a"),
                Piece::Entity("b"),
                Piece::Char('A'),
                Piece::Char('B'),
                Piece::Text("c"),
                Piece::StrayAmpersand,
            ]
        );
    }

    #[test]
    fn malformed_references_are_not_references() {
        for text in [
            "&;",
            "& a;",
            "&a b;",
            "&1a;",
            "&#;",
            "&#x;",
            "&#X41;",
            "&#+65;",
            "&#0;",
            "&#xD800;",
            "&#x110000;",
            "&#99999999999;",
        ] {
            assert_eq!(
                Pieces::new(text).next(),
                Some(Piece::StrayAmpersand),
                "{text}"
            );
        }
    }
}
