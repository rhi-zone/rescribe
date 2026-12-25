//! Attribute declarations in a doctype's internal subset (XML 1.0 section 3.3).

use std::collections::HashMap;

use crate::names::{SPACE, is_name_char};

pub(crate) struct Declaration {
    pub(crate) name: String,
    /// Any type but `CDATA`: leading, trailing and repeated spaces in the value mean nothing.
    pub(crate) is_tokenized: bool,
    /// The value of the attribute where a tag doesn't have it, as written.
    pub(crate) default: Option<String>,
}

/// The declared attributes of each element.
pub(crate) type Declarations = HashMap<String, Vec<Declaration>>;

/// Read the `<!ATTLIST>` declarations of `subset`. Those that depend on parameter entities are not
/// expanded; a declaration is read up to what can't be understood.
pub(crate) fn parse(subset: &str) -> Declarations {
    let mut declarations = Declarations::new();
    let mut rest = subset;
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        let end = if rest.starts_with("<!--") {
            rest.find("-->").map(|i| i + 3)
        } else if rest.starts_with("<?") {
            rest.find("?>").map(|i| i + 2)
        } else {
            declaration_end(rest)
        };
        let end = end.unwrap_or(rest.len());
        if let Some(body) = rest[..end].strip_prefix("<!ATTLIST") {
            attributes(body.trim_end_matches('>'), &mut declarations);
        }
        rest = &rest[end..];
    }
    declarations
}

/// Where the markup declaration that `text` starts with ends; a `>` in quotes doesn't end it.
fn declaration_end(text: &str) -> Option<usize> {
    let mut quote = None;
    for (i, b) in text.bytes().enumerate() {
        match (quote, b) {
            (Some(q), _) if q == b => quote = None,
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'>') => return Some(i + 1),
            _ => {}
        }
    }
    None
}

fn attributes(body: &str, declarations: &mut Declarations) {
    let mut tokens = Tokens { rest: body };
    let Some(element) = tokens.next() else {
        return;
    };
    let known = declarations.entry(element.to_string()).or_default();
    while let Some(attribute) = read(&mut tokens) {
        // The first declaration of an attribute counts.
        if known.iter().all(|other| other.name != attribute.name) {
            known.push(attribute);
        }
    }
}

fn read(tokens: &mut Tokens<'_>) -> Option<Declaration> {
    let name = tokens
        .next()
        .filter(|name| name.chars().all(is_name_char))?
        .to_string();
    let kind = tokens.next()?;
    if kind == "NOTATION" {
        tokens.next()?;
    }
    let mut default = tokens.next()?;
    if default == "#FIXED" {
        default = tokens.next()?;
    }
    let value = default
        .strip_prefix(['"', '\''])
        .map(|value| value[..value.len() - 1].to_string());
    if value.is_none() && !matches!(default, "#REQUIRED" | "#IMPLIED") {
        return None;
    }
    Some(Declaration {
        name,
        is_tokenized: kind != "CDATA",
        default: value,
    })
}

/// Words, quoted literals and parenthesized groups, with their delimiters.
struct Tokens<'a> {
    rest: &'a str,
}

impl<'a> Iterator for Tokens<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        let rest = self.rest.trim_start_matches(SPACE);
        let close = match rest.chars().next()? {
            quote @ ('"' | '\'') => Some(quote),
            '(' => Some(')'),
            _ => None,
        };
        let end = match close {
            Some(close) => rest[1..].find(close)? + 2,
            None => rest
                .find(|c| SPACE.contains(&c) || matches!(c, '"' | '\'' | '('))
                .unwrap_or(rest.len()),
        };
        let (token, rest) = rest.split_at(end);
        self.rest = rest;
        Some(token)
    }
}
