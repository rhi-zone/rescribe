//! Inline parser: one left-to-right scan producing tokens, with an open-delimiter table, then one
//! pass sending them on. VimWiki markup never continues past the end of a line.

use std::ops::Range;

use crate::ast::{CodeDelimiter, CommentStyle, Diagnostic, Severity};
use crate::line::{COMMENT_CLOSE, COMMENT_OPEN, Source, find};
use crate::sink::{Construct, Sink, Style};

/// `g:vimwiki_valid_html_tags`, matched without regard to case.
const HTML_TAGS: &[&str] = &[
    "b", "i", "s", "u", "sub", "sup", "kbd", "br", "hr", "div", "center", "strong", "em",
];
const LONGEST_HTML_TAG: usize = 6;
/// `rx_todo`.
const KEYWORDS: &[&str] = &["TODO", "DONE", "STARTED", "FIXME", "FIXED", "XXX"];

/// `g:vimwiki_schemes_web`: recognized as a raw URL when followed by `://`.
const WEB_SCHEMES: &[&str] = &[
    "http",
    "https",
    "file",
    "ftp",
    "gopher",
    "telnet",
    "nntp",
    "ldap",
    "rsync",
    "imap",
    "pop",
    "irc",
    "ircs",
    "cvs",
    "svn",
    "svn+ssh",
    "git",
    "ssh",
    "fish",
    "sftp",
    "thunderlink",
    "message",
];
/// `g:vimwiki_schemes_any`: recognized when followed by `:`.
const ANY_SCHEMES: &[&str] = &[
    "mailto", "matrix", "news", "xmpp", "sip", "sips", "doi", "urn", "tel", "data",
];
const LONGEST_SCHEME: usize = 11;

/// Send the comment at `range`, which includes its markers.
pub(crate) fn send_comment<'a, S: Sink<'a>>(
    source: &Source<'_, 'a>,
    range: Range<usize>,
    style: CommentStyle,
    sink: &mut S,
) {
    let (start, end) = (
        range.start + COMMENT_OPEN.len(),
        range.end - COMMENT_CLOSE.len(),
    );
    sink.start_comment(style, source.span(range.start..start));
    sink.comment_line(source.slice(start..end), source.span(start..end));
    sink.end(Construct::Comment, source.span(end..range.end));
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Opaque {
    Code(CodeDelimiter),
    Math,
    Link,
    Image,
}

/// Finds the closers of constructs whose content is not scanned for delimiters.
///
/// Queries must come with non-decreasing positions. Each closer's last found position is kept, so
/// a run of unclosed openers costs one search, not one per opener.
pub(crate) struct Closers<'a> {
    src: &'a [u8],
    end: usize,
    tick: usize,
    dollar: usize,
    bracket: usize,
    brace: usize,
    triple: usize,
    angle: usize,
}

impl<'a> Closers<'a> {
    pub(crate) fn new(src: &'a [u8], end: usize) -> Self {
        Closers {
            src,
            end,
            tick: 0,
            dollar: 0,
            bracket: 0,
            brace: 0,
            triple: 0,
            angle: 0,
        }
    }

    /// First position at or after `from` where `matches` holds, else `end`.
    fn seek(
        src: &[u8],
        end: usize,
        cached: &mut usize,
        from: usize,
        matches: impl Fn(&[u8]) -> bool,
    ) -> usize {
        if *cached < from {
            *cached = (from..end).find(|&i| matches(&src[i..end])).unwrap_or(end);
        }
        *cached
    }

    /// The construct opening at `at`: its kind, content range and end position.
    pub(crate) fn opaque(&mut self, at: usize) -> Option<(Opaque, Range<usize>, usize)> {
        let (src, end) = (self.src, self.end);
        let rest = &src[at..end];
        let (kind, start, close, len) = match rest[0] {
            b'`' => {
                let p = Self::seek(src, end, &mut self.tick, at + 1, |s| s[0] == b'`');
                (Opaque::Code(CodeDelimiter::Backtick), at + 1, p, 1)
            }
            b'$' => {
                let p = Self::seek(src, end, &mut self.dollar, at + 1, |s| {
                    matches!(s[0], b'$' | b'`')
                });
                if p < end && src[p] != b'$' {
                    return None;
                }
                (Opaque::Math, at + 1, p, 1)
            }
            b'[' if rest.starts_with(b"[[") => {
                let p = Self::seek(src, end, &mut self.bracket, at + 2, |s| {
                    matches!(s[0], b']' | b'\\')
                });
                if !src[p..end].starts_with(b"]]") || src[at + 2] == b'|' {
                    return None;
                }
                (Opaque::Link, at + 2, p, 2)
            }
            b'{' if rest.starts_with(b"{{{") => {
                let p = Self::seek(src, end, &mut self.triple, at + 3, |s| {
                    s.starts_with(b"}}}")
                });
                (Opaque::Code(CodeDelimiter::Braces), at + 3, p, 3)
            }
            b'{' if rest.starts_with(b"{{") => {
                let p = Self::seek(src, end, &mut self.brace, at + 2, |s| {
                    matches!(s[0], b'}' | b'\\')
                });
                if !src[p..end].starts_with(b"}}") {
                    return None;
                }
                (Opaque::Image, at + 2, p, 2)
            }
            _ => return None,
        };
        (close < end && close > start).then(|| (kind, start..close, close + len))
    }

    /// End of the HTML tag that starts at `at`.
    fn html(&mut self, at: usize) -> Option<usize> {
        let (src, end) = (self.src, self.end);
        let name = at + 1 + usize::from(src[at..end].starts_with(b"</"));
        let len = src[name..end]
            .iter()
            .take(LONGEST_HTML_TAG + 1)
            .take_while(|b| b.is_ascii_alphanumeric())
            .count();
        let after = name + len;
        HTML_TAGS
            .iter()
            .find(|tag| tag.as_bytes().eq_ignore_ascii_case(&src[name..after]))?;
        match src[after..end].first()? {
            b'>' => Some(after + 1),
            b'/' if src[after..end].starts_with(b"/>") => Some(after + 2),
            b if b.is_ascii_whitespace() => {
                let close = Self::seek(src, end, &mut self.angle, after, |s| s[0] == b'>');
                (close < end).then_some(close + 1)
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    /// Not (yet) paired; stays part of the surrounding text.
    Literal,
    Open,
    Close,
}

enum TokenKind {
    Delimiter(Style, Role),
    Opaque(Opaque, Range<usize>),
    Url,
    Tags,
    Html,
    Keyword,
    Comment,
}

/// Text is what lies between tokens.
struct Token {
    start: usize,
    end: usize,
    kind: TokenKind,
}

/// Parse part of a line, in which every comment is closed. `in_link` disables links and raw URLs,
/// which cannot nest in a link's description.
pub(crate) fn parse_inlines<'a, S: Sink<'a>>(
    source: &Source<'_, 'a>,
    range: Range<usize>,
    in_link: bool,
    diagnostics: &mut Vec<Diagnostic>,
    sink: &mut S,
) {
    let line = source.text;
    let tokens = scan(source, range.clone(), in_link, diagnostics);
    let mut text_start = range.start;
    for token in tokens {
        if matches!(token.kind, TokenKind::Delimiter(_, Role::Literal)) {
            continue;
        }
        if text_start < token.start {
            let text = text_start..token.start;
            sink.text(source.slice(text.clone()), source.span(text));
        }
        text_start = token.end;
        let whole = token.start..token.end;
        let span = source.span(whole.clone());
        match token.kind {
            TokenKind::Delimiter(style, Role::Open) => sink.start_style(style, span),
            TokenKind::Delimiter(style, _) => sink.end(Construct::Style(style), span),
            TokenKind::Url => sink.url(source.slice(whole), span),
            TokenKind::Tags => sink.tags(source.slice(token.start + 1..token.end - 1), span),
            TokenKind::Html => sink.html(source.slice(whole), span),
            TokenKind::Keyword => sink.keyword(source.slice(whole), span),
            TokenKind::Comment => send_comment(source, whole, CommentStyle::Inline, sink),
            TokenKind::Opaque(Opaque::Code(delimiter), inner) => {
                sink.code(source.slice(inner), delimiter, span);
            }
            TokenKind::Opaque(Opaque::Math, inner) => sink.math(source.slice(inner), span),
            TokenKind::Opaque(Opaque::Image, inner) => {
                let bar = |from: usize| line[from..inner.end].find('|').map(|p| from + p);
                let first = bar(inner.start);
                let second = first.and_then(|b| bar(b + 1));
                sink.image(
                    source.slice(inner.start..first.unwrap_or(inner.end)),
                    first.map(|b| source.slice(b + 1..second.unwrap_or(inner.end))),
                    second.map(|b| source.slice(b + 1..inner.end)),
                    span,
                );
            }
            TokenKind::Opaque(Opaque::Link, inner) => {
                let bar = line[inner.clone()].find('|').map(|p| inner.start + p);
                sink.start_link(
                    source.slice(inner.start..bar.unwrap_or(inner.end)),
                    bar.is_some(),
                    source.span(token.start..bar.map_or(inner.end, |b| b + 1)),
                );
                if let Some(bar) = bar {
                    parse_inlines(source, bar + 1..inner.end, true, diagnostics, sink);
                }
                sink.end(Construct::Link, source.span(inner.end..token.end));
            }
        }
    }
    if text_start < range.end {
        let text = text_start..range.end;
        sink.text(source.slice(text.clone()), source.span(text));
    }
}

fn scan(
    source: &Source<'_, '_>,
    range: Range<usize>,
    in_link: bool,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<Token> {
    let line = source.text;
    let src = line.as_bytes();
    let (start, end) = (range.start, range.end);
    let mut tokens: Vec<Token> = Vec::new();
    let mut open = OpenDelimiters::default();
    // Comments win over every other construct, so nothing opaque may reach past the next one.
    let mut segment_end = find(src, start, end, COMMENT_OPEN).unwrap_or(end);
    let mut closers = Closers::new(src, segment_end);
    let mut warn = |at: usize, len: usize, message: &str, code: &'static str| {
        diagnostics.push(
            Diagnostic::new(Severity::Warning, message)
                .with_span(source.span(at..at + len))
                .with_code(code),
        );
    };

    let mut i = start;
    while i < end {
        if i == segment_end {
            let after = find(src, i + COMMENT_OPEN.len(), end, COMMENT_CLOSE)
                .map_or(end, |p| p + COMMENT_CLOSE.len());
            tokens.push(Token {
                start: i,
                end: after,
                kind: TokenKind::Comment,
            });
            i = after;
            segment_end = find(src, i, end, COMMENT_OPEN).unwrap_or(end);
            closers = Closers::new(src, segment_end);
            continue;
        }

        let rest = &src[i..segment_end];
        let delimiter = match rest[0] {
            b'*' => Some((Style::Bold, 1)),
            b'_' => Some((Style::Italic, 1)),
            b'^' => Some((Style::Superscript, 1)),
            b'~' if rest.starts_with(b"~~") => Some((Style::Strikethrough, 2)),
            b',' if rest.starts_with(b",,") => Some((Style::Subscript, 2)),
            _ => None,
        };
        if let Some((style, len)) = delimiter {
            let previous = line[start..i].chars().next_back();
            let next = line[i + len..end].chars().next();
            open.delimiter(&mut tokens, style, i, i + len, previous, next);
            i += len;
            continue;
        }

        let token = match rest[0] {
            b'`' | b'$' | b'{' => closers.opaque(i),
            b'[' if !in_link => closers.opaque(i),
            _ => None,
        }
        .map(|(kind, inner, after)| (TokenKind::Opaque(kind, inner), after))
        .or_else(|| match rest[0] {
            b':' => tags_end(line, i, start, segment_end, end).map(|e| (TokenKind::Tags, e)),
            b'a'..=b'z' if !in_link => {
                url_end(line, i, start, segment_end).map(|e| (TokenKind::Url, e))
            }
            b'<' => closers.html(i).map(|e| (TokenKind::Html, e)),
            b'T' | b'D' | b'S' | b'F' | b'X' => {
                keyword_end(line, i, start, end).map(|e| (TokenKind::Keyword, e))
            }
            _ => None,
        });
        if let Some((kind, after)) = token {
            tokens.push(Token {
                start: i,
                end: after,
                kind,
            });
            i = after;
        } else if !in_link && rest.starts_with(b"[[") {
            warn(i, 2, "link is never closed", "vimwiki::unclosed-link");
            i += 2;
        } else if rest.starts_with(b"{{") && !rest.starts_with(b"{{{") {
            warn(
                i,
                2,
                "transclusion is never closed",
                "vimwiki::unclosed-transclusion",
            );
            i += 2;
        } else {
            i += 1;
        }
    }
    tokens
}

/// The unpaired opener of each style, as token indexes, and the order they opened in.
#[derive(Default)]
struct OpenDelimiters {
    stack: Vec<(Style, usize)>,
}

impl OpenDelimiters {
    fn delimiter(
        &mut self,
        tokens: &mut Vec<Token>,
        style: Style,
        start: usize,
        end: usize,
        previous: Option<char>,
        next: Option<char>,
    ) {
        let flanked = matches!(style, Style::Bold | Style::Italic);
        let mut role = Role::Literal;
        if let Some(position) = self.stack.iter().position(|(s, _)| *s == style) {
            let opener = self.stack[position].1;
            let closes = tokens[opener].end < start
                && (!flanked
                    || (previous.is_some_and(|c| !c.is_whitespace())
                        && !next.is_some_and(char::is_alphanumeric)));
            if closes {
                tokens[opener].kind = TokenKind::Delimiter(style, Role::Open);
                role = Role::Close;
                self.stack.truncate(position);
            } else {
                // Content cannot contain its own delimiter, so this opener never pairs.
                self.stack.remove(position);
            }
        }
        if role == Role::Literal {
            let opens = next.is_some()
                && (!flanked
                    || (!previous.is_some_and(char::is_alphanumeric)
                        && next.is_some_and(|c| !c.is_whitespace())));
            if opens {
                self.stack.push((style, tokens.len()));
            }
        }
        tokens.push(Token {
            start,
            end,
            kind: TokenKind::Delimiter(style, role),
        });
    }
}

fn word_end(line: &str, from: usize, end: usize, stop: impl Fn(char) -> bool) -> usize {
    line[from..end].find(stop).map_or(end, |p| from + p)
}

fn keyword_end(line: &str, at: usize, start: usize, end: usize) -> Option<usize> {
    let in_word = |c: char| c.is_alphanumeric() || c == '_';
    if line[start..at].chars().next_back().is_some_and(in_word) {
        return None;
    }
    let word = KEYWORDS.iter().find(|w| line[at..end].starts_with(*w))?;
    let after = at + word.len();
    (!line[after..end].chars().next().is_some_and(in_word)).then_some(after)
}

fn url_end(line: &str, at: usize, start: usize, end: usize) -> Option<usize> {
    let src = line.as_bytes();
    if at > start && (src[at - 1].is_ascii_alphanumeric() || src[at - 1] == b'_') {
        return None;
    }
    let colon = (at..end.min(at + LONGEST_SCHEME + 1))
        .find(|&i| !matches!(src[i], b'a'..=b'z' | b'+'))
        .filter(|&i| src[i] == b':')?;
    let scheme = &line[at..colon];
    let body = if WEB_SCHEMES.contains(&scheme) && src[colon..end].starts_with(b"://") {
        colon + 3
    } else if ANY_SCHEMES.contains(&scheme) {
        colon + 1
    } else {
        return None;
    };
    let first = line[body..end]
        .chars()
        .next()
        .filter(|c| !c.is_whitespace())?;
    Some(word_end(line, body + first.len_utf8(), end, |c| {
        c.is_whitespace() || matches!(c, '<' | '>')
    }))
}

/// `end` is the end of the text, `segment_end` where a comment interrupts it.
fn tags_end(line: &str, at: usize, start: usize, segment_end: usize, end: usize) -> Option<usize> {
    if line[start..at]
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace())
    {
        return None;
    }
    let after = word_end(line, at, segment_end, char::is_whitespace);
    let word = &line[at..after];
    let ends = after < segment_end || segment_end == end;
    (ends && word.len() > 2 && word.ends_with(':') && !word.contains("::")).then_some(after)
}
