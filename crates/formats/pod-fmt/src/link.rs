//! Interpretation of `L<...>` targets.

use crate::ast::collect_inline_text;
use crate::inline::{Token, is_space, token};
use crate::parse::parse_link_part;

/// What sort of thing a link's name is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    Url,
    /// A POD page, or a section of the current one.
    Pod,
    /// A Unix manual page, like `crontab(5)`.
    Man,
}

/// Where a link points, with escapes resolved and formatting removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkTarget {
    pub kind: LinkKind,
    /// The URL or page name; `None` for a section of the current page.
    pub name: Option<String>,
    pub section: Option<String>,
}

impl LinkTarget {
    /// Interpret the source of a link target, which is an `L<...>` code's
    /// content after any `text|`.
    ///
    /// The deprecated `L<"section">` and `L<some section>` are understood as
    /// sections, by perlpodspec's rule that a name can't contain whitespace.
    pub fn parse(source: &str) -> Self {
        let source = source.trim();
        if is_url(source) {
            return LinkTarget {
                kind: LinkKind::Url,
                name: Some(expand(source)),
                section: None,
            };
        }
        let (name, section) = match find_slash(source.as_bytes()) {
            Some(i) => (&source[..i], Some(unquote(&source[i + 1..]))),
            None if unquote(source).len() < source.len()
                || source.contains(char::is_whitespace) =>
            {
                ("", Some(unquote(source)))
            }
            None => (source, None),
        };
        let name = Some(expand(name)).filter(|n| !n.is_empty());
        LinkTarget {
            kind: match &name {
                Some(n) if is_man_page(n) => LinkKind::Man,
                _ => LinkKind::Pod,
            },
            name,
            section: section.map(expand),
        }
    }

    /// The text perlpodspec prescribes for a link without its own.
    pub fn inferred_text(&self) -> String {
        match (&self.name, &self.section) {
            (Some(name), Some(section)) => format!("\"{section}\" in {name}"),
            (None, Some(section)) => format!("\"{section}\""),
            (Some(name), None) => name.clone(),
            (None, None) => String::new(),
        }
    }

    /// Escape a literal URL, page name, or `name/section` for use as a link
    /// target. The section starts at the first `/`, except in a URL.
    pub fn escape(literal: &str) -> String {
        if is_url(&literal.replace(char::is_whitespace, "_")) {
            Self::escape_parts(literal, "/", false)
        } else {
            Self::escape_parts(literal, "/", true)
        }
    }

    /// Escape a literal name, such as the relative URL `/docs/x.html`, so that no
    /// part of it is read as a section.
    pub fn escape_name(literal: &str) -> String {
        Self::escape_parts(literal, "E<sol>", false)
    }

    fn escape_parts(literal: &str, slash: &str, has_section: bool) -> String {
        let mut out = String::with_capacity(literal.len());
        // Whitespace makes a name read as a section.
        let mut in_name = true;
        for c in literal.chars() {
            match c {
                '<' => out.push_str("E<lt>"),
                '>' => out.push_str("E<gt>"),
                '|' => out.push_str("E<verbar>"),
                '"' => out.push_str("E<quot>"),
                '/' => out.push_str(slash),
                c if c.is_whitespace() && in_name => {
                    out.push_str(&format!("E<{}>", u32::from(c)));
                }
                '\n' | '\r' | '\t' => out.push(' '),
                c => out.push(c),
            }
            in_name &= !has_section || c != '/';
        }
        out
    }
}

/// Escape text so that it holds no formatting codes.
#[cfg(all(feature = "rescribe", feature = "reader-ast"))]
pub(crate) fn escape_text(literal: &str) -> String {
    let mut out = String::with_capacity(literal.len());
    for c in literal.chars() {
        match c {
            '<' => out.push_str("E<lt>"),
            '>' => out.push_str("E<gt>"),
            c => out.push(c),
        }
    }
    out
}

/// perlpodspec's test for URLs: `m/\A\w+:[^:\s]\S*\z/`.
fn is_url(s: &str) -> bool {
    let Some((scheme, rest)) = s.split_once(':') else {
        return false;
    };
    !scheme.is_empty()
        && scheme.chars().all(|c| c.is_alphanumeric() || c == '_')
        && !rest.is_empty()
        && !rest.starts_with(':')
        && !rest.contains(char::is_whitespace)
}

fn is_man_page(name: &str) -> bool {
    name.strip_suffix(')')
        .and_then(|n| n.rsplit_once('('))
        .is_some_and(|(page, section)| {
            !page.is_empty()
                && !section.is_empty()
                && section
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

fn unquote(s: &str) -> &str {
    s.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(s)
}

fn expand(source: &str) -> String {
    if source.contains('<') {
        collect_inline_text(&parse_link_part(source))
    } else {
        source.to_string()
    }
}

/// The first `/` outside any formatting code.
fn find_slash(b: &[u8]) -> Option<usize> {
    let mut stack = Vec::new();
    let mut i = 0;
    while i < b.len() {
        i = match token(b, i, stack.last().copied().unwrap_or(0)) {
            Token::Open { brackets, next, .. } => {
                stack.push(brackets);
                next
            }
            Token::Close { next } => {
                stack.pop();
                next
            }
            Token::Text { next } => {
                if stack.is_empty()
                    && let Some(j) = b[i..next].iter().position(|&c| c == b'/')
                {
                    return Some(i + j);
                }
                next
            }
        };
    }
    None
}

/// Where an `L<...>` code's parts are.
pub(crate) struct LinkExtent {
    /// The first `|` outside nested codes.
    pub pipe: Option<usize>,
    pub content_end: usize,
    /// Just past the closing brackets.
    pub end: usize,
    /// Brackets missing from the end of the content to close its codes.
    pub unclosed: String,
}

/// Find the parts of the link whose content starts at `start`. An
/// unterminated link extends to the end of `b`.
pub(crate) fn link_extent(b: &[u8], start: usize, brackets: usize) -> LinkExtent {
    let mut stack = vec![brackets];
    let mut pipe = None;
    let mut i = start;
    while i < b.len() {
        i = match token(b, i, stack[stack.len() - 1]) {
            Token::Open { brackets, next, .. } => {
                stack.push(brackets);
                next
            }
            Token::Close { next } => {
                stack.pop();
                if stack.is_empty() {
                    let mut content_end = i;
                    if brackets > 1 {
                        while content_end > start && is_space(b[content_end - 1]) {
                            content_end -= 1;
                        }
                    }
                    return LinkExtent {
                        pipe,
                        content_end,
                        end: next,
                        unclosed: String::new(),
                    };
                }
                next
            }
            Token::Text { next } => {
                if stack.len() == 1 && pipe.is_none() {
                    pipe = b[i..next].iter().position(|&c| c == b'|').map(|j| i + j);
                }
                next
            }
        };
    }
    let mut unclosed = String::new();
    for &brackets in stack[1..].iter().rev() {
        if brackets > 1 {
            unclosed.push(' ');
        }
        unclosed.extend(std::iter::repeat_n('>', brackets));
    }
    LinkExtent {
        pipe,
        content_end: b.len(),
        end: b.len(),
        unclosed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaped_targets_read_back() {
        for (literal, name, section) in [
            ("my file.html", Some("my file.html"), None),
            ("http://x/a b|c", Some("http://x/a b|c"), None),
            ("\"q\"", Some("\"q\""), None),
            ("perlvar/$< and $>", Some("perlvar"), Some("$< and $>")),
            ("/a/b c", None, Some("a/b c")),
        ] {
            let target = LinkTarget::parse(&LinkTarget::escape(literal));
            assert_eq!(target.name.as_deref(), name);
            assert_eq!(target.section.as_deref(), section);
        }
    }

    #[test]
    fn escaped_names_have_no_section() {
        for name in ["/docs/x.html", "//host/x y", "a/b", "#a/B"] {
            let target = LinkTarget::parse(&LinkTarget::escape_name(name));
            assert_eq!((target.name.as_deref(), target.section), (Some(name), None));
        }
    }

    #[test]
    fn perlpodspec_examples() {
        for (source, kind, name, section, inferred) in [
            (
                "Foo::Bar",
                LinkKind::Pod,
                Some("Foo::Bar"),
                None,
                "Foo::Bar",
            ),
            (
                "perlport/Newlines",
                LinkKind::Pod,
                Some("perlport"),
                Some("Newlines"),
                "\"Newlines\" in perlport",
            ),
            (
                "crontab(5)/\"DESCRIPTION\"",
                LinkKind::Man,
                Some("crontab(5)"),
                Some("DESCRIPTION"),
                "\"DESCRIPTION\" in crontab(5)",
            ),
            (
                "/Object Attributes",
                LinkKind::Pod,
                None,
                Some("Object Attributes"),
                "\"Object Attributes\"",
            ),
            (
                "https://www.perl.org/",
                LinkKind::Url,
                Some("https://www.perl.org/"),
                None,
                "https://www.perl.org/",
            ),
            (
                "somedoc/About the C<-M> Operator",
                LinkKind::Pod,
                Some("somedoc"),
                Some("About the -M Operator"),
                "\"About the -M Operator\" in somedoc",
            ),
        ] {
            let target = LinkTarget::parse(source);
            assert_eq!(target.kind, kind, "{source}");
            assert_eq!(target.name.as_deref(), name, "{source}");
            assert_eq!(target.section.as_deref(), section, "{source}");
            assert_eq!(target.inferred_text(), inferred, "{source}");
        }
    }
}
