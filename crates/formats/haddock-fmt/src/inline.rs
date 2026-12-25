//! Inline scanner.
//!
//! Haddock finds the closer of `@`, `/`, `__` and `[` by looking for the next
//! unescaped occurrence, whatever markup it is in, and then parses the text in
//! between on its own. Hence no container can hold another of its kind, which
//! bounds the nesting depth. Closer positions are memoized, so that openers
//! without a closer don't each scan the rest of the passage.
//!
//! Markup is recognized only where a run of ordinary characters doesn't cover
//! it: `a\(` is an escaped parenthesis, while `\(` after a space opens math.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::Range;

use crate::ast::{ImageSyntax, LinkSyntax};
use crate::source::{indent_len, is_blank, is_space};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContainerKind {
    Code,
    Strong,
    Emphasis,
    Link,
    Image,
    ModuleLink,
}

pub(crate) enum Container {
    Code,
    Strong,
    Emphasis,
    Link { url: String, syntax: LinkSyntax },
    Image { url: String, syntax: ImageSyntax },
    ModuleLink { module: String, labeled: bool },
}

impl Container {
    pub fn kind(&self) -> ContainerKind {
        match self {
            Container::Code => ContainerKind::Code,
            Container::Strong => ContainerKind::Strong,
            Container::Emphasis => ContainerKind::Emphasis,
            Container::Link { .. } => ContainerKind::Link,
            Container::Image { .. } => ContainerKind::Image,
            Container::ModuleLink { .. } => ContainerKind::ModuleLink,
        }
    }
}

/// Offsets are relative to the scanned passage.
pub(crate) enum InlineTok<'t> {
    Open { container: Container, start: usize },
    Close { kind: ContainerKind, end: usize },
    Text(Cow<'t, str>, Range<usize>),
    Identifier(Identifier<'t>, Range<usize>),
    Anchor(&'t str, Range<usize>),
    MathInline(&'t str, Range<usize>),
    MathDisplay(&'t str, Range<usize>),
}

pub(crate) struct Identifier<'t> {
    pub namespace: Option<char>,
    pub open: char,
    pub name: &'t str,
    pub close: char,
}

/// What to search for; closers are searched for with escapes skipped.
#[derive(Clone, Copy)]
enum Find {
    At,
    Slash,
    Greater,
    Bracket,
    Paren,
    Hash,
    Underscores,
    Greaters,
    MathParen,
    MathBracket,
    Newline,
    Space,
    UnescapedSpace,
}

const FIND_COUNT: usize = Find::UnescapedSpace as usize + 1;

impl Find {
    fn width(self) -> usize {
        match self {
            Find::Underscores | Find::Greaters | Find::MathParen | Find::MathBracket => 2,
            _ => 1,
        }
    }

    fn search(self, s: &str, from: usize) -> Option<usize> {
        let bytes = s.as_bytes();
        let unescaped = |found: &dyn Fn(usize) -> bool| {
            let mut i = from;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                } else if found(i) {
                    return Some(i);
                } else {
                    i += 1;
                }
            }
            None
        };
        let single = |c: u8| unescaped(&|i| bytes[i] == c);
        let double = |c: u8| unescaped(&|i| bytes[i] == c && bytes.get(i + 1) == Some(&c));
        // The reference parser restarts its match after a mismatch, which
        // makes `\\` followed by any character a unit.
        let math = |c: u8| {
            let mut i = from;
            while i < bytes.len() {
                if bytes[i] != b'\\' {
                    i += 1;
                } else if bytes.get(i + 1) == Some(&c) {
                    return Some(i);
                } else if bytes.get(i + 1) == Some(&b'\\') {
                    i += 3;
                } else {
                    i += 2;
                }
            }
            None
        };
        match self {
            Find::At => single(b'@'),
            Find::Slash => single(b'/'),
            Find::Greater => single(b'>'),
            Find::Bracket => single(b']'),
            Find::Paren => single(b')'),
            Find::Hash => single(b'#'),
            Find::Underscores => double(b'_'),
            Find::Greaters => double(b'>'),
            Find::MathParen => math(b')'),
            Find::MathBracket => math(b']'),
            Find::Newline => s[from..].find('\n').map(|i| from + i),
            Find::Space => s[from..].find(is_space).map(|i| from + i),
            Find::UnescapedSpace => {
                let mut escaped = false;
                s[from..]
                    .char_indices()
                    .find(|&(_, c)| {
                        let hit = !escaped && is_space(c);
                        escaped = !escaped && c == '\\';
                        hit
                    })
                    .map(|(i, _)| from + i)
            }
        }
    }
}

/// Result of a search from `from`. It also answers every search from a later
/// position up to `to`.
#[derive(Clone, Copy)]
struct Memo {
    from: usize,
    to: Option<usize>,
}

pub(crate) enum LinkTarget {
    /// Still escaped.
    Url(Range<usize>),
    Module(Range<usize>),
}

pub(crate) struct LinkParts {
    pub label: Range<usize>,
    pub target: LinkTarget,
    pub end: usize,
}

struct Open {
    kind: ContainerKind,
    content_end: usize,
    end: usize,
}

/// Pull scanner over a passage. It holds no reference to the text, so that it
/// can be stored next to it; every call must get the same text.
pub(crate) struct Scanner {
    pos: usize,
    end: usize,
    stack: Vec<Open>,
    memos: [Option<Memo>; FIND_COUNT],
    /// The link target after the label closer at this offset.
    target: Option<(usize, Option<(Range<usize>, usize)>)>,
}

impl Scanner {
    pub fn new(range: Range<usize>) -> Self {
        Scanner {
            pos: range.start,
            end: range.end,
            stack: Vec::new(),
            memos: [None; FIND_COUNT],
            target: None,
        }
    }

    /// Whether all of `raw`, on its own, is one piece of markup.
    pub fn recognizes(raw: &str) -> bool {
        let mut scanner = Self::new(0..raw.len());
        !raw.is_empty()
            && scanner
                .markup(raw, raw.len(), &mut VecDeque::new())
                .is_some()
            && scanner.pos == raw.len()
    }

    /// Append the next tokens to `out`; returns false at the end.
    pub fn advance<'t>(&mut self, s: &'t str, out: &mut VecDeque<InlineTok<'t>>) -> bool {
        let start = self.pos;
        let mut decoded: Option<String> = None;
        loop {
            let end = self.stack.last().map_or(self.end, |o| o.content_end);
            let at = self.pos;
            let queued = out.len();
            let markup = at < end && self.markup(s, end, out).is_some();
            if at == end || markup {
                if at > start {
                    let text = match decoded {
                        Some(text) => Cow::Owned(text),
                        None => Cow::Borrowed(&s[start..at]),
                    };
                    let tok = InlineTok::Text(text, start..at);
                    out.insert(queued, tok);
                    return true;
                }
                if markup {
                    return true;
                }
                return match self.stack.pop() {
                    Some(open) => {
                        self.pos = open.end;
                        out.push_back(InlineTok::Close {
                            kind: open.kind,
                            end: open.end,
                        });
                        true
                    }
                    None => false,
                };
            }
            self.text(s, start, end, &mut decoded);
        }
    }

    fn find(&mut self, s: &str, what: Find, from: usize, end: usize) -> Option<usize> {
        let memo = match self.memos[what as usize] {
            Some(memo) if memo.from <= from && memo.to.is_none_or(|to| from <= to) => memo,
            _ => Memo {
                from,
                to: what.search(s, from),
            },
        };
        self.memos[what as usize] = Some(memo);
        memo.to.filter(|to| to + what.width() <= end)
    }

    /// Content between a delimiter ending at `from` and its closer. Empty
    /// content is not markup.
    fn enclosed(
        &mut self,
        s: &str,
        closer: Find,
        from: usize,
        end: usize,
        multiline: bool,
    ) -> Option<Range<usize>> {
        let close = self.find(s, closer, from, end).filter(|&c| c > from)?;
        if !multiline && self.find(s, Find::Newline, from, close).is_some() {
            return None;
        }
        Some(from..close)
    }

    fn open<'t>(
        &mut self,
        out: &mut VecDeque<InlineTok<'t>>,
        container: Container,
        content: Range<usize>,
        end: usize,
    ) {
        self.stack.push(Open {
            kind: container.kind(),
            content_end: content.end,
            end,
        });
        out.push_back(InlineTok::Open {
            container,
            start: self.pos,
        });
        self.pos = content.start;
    }

    /// Parse markup at the current position, or return `None` and leave the
    /// position alone.
    fn markup<'t>(
        &mut self,
        s: &'t str,
        end: usize,
        out: &mut VecDeque<InlineTok<'t>>,
    ) -> Option<()> {
        let at = self.pos;
        let rest = &s[at..end];
        let bytes = rest.as_bytes();
        match bytes[0] {
            b'@' => {
                let content = self.enclosed(s, Find::At, at + 1, end, true)?;
                let after = content.end + 1;
                self.open(out, Container::Code, content, after);
            }
            b'/' => {
                let content = self.enclosed(s, Find::Slash, at + 1, end, false)?;
                let after = content.end + 1;
                self.open(out, Container::Emphasis, content, after);
            }
            b'_' if rest.starts_with("__") => {
                let content = self.enclosed(s, Find::Underscores, at + 2, end, false)?;
                let after = content.end + 2;
                self.open(out, Container::Strong, content, after);
            }
            b'#' => {
                let name = self.enclosed(s, Find::Hash, at + 1, end, true)?;
                let space = self.find(s, Find::UnescapedSpace, name.start, name.end);
                if space.is_some() {
                    return None;
                }
                self.pos = name.end + 1;
                out.push_back(InlineTok::Anchor(&s[name], at..self.pos));
            }
            b'\'' | b'`' | b'v' | b't' => {
                let (identifier, len) = take_identifier(rest)?;
                self.pos = at + len;
                out.push_back(InlineTok::Identifier(identifier, at..self.pos));
            }
            b'"' => {
                let len = module_name(&rest[1..])?;
                if bytes.get(1 + len) != Some(&b'"') {
                    return None;
                }
                self.pos = at + len + 2;
                out.push_back(InlineTok::Open {
                    container: Container::ModuleLink {
                        module: rest[1..1 + len].to_string(),
                        labeled: false,
                    },
                    start: at,
                });
                out.push_back(InlineTok::Close {
                    kind: ContainerKind::ModuleLink,
                    end: self.pos,
                });
            }
            b'<' => {
                if rest.starts_with("<<")
                    && let Some(content) = self.enclosed(s, Find::Greaters, at + 2, end, false)
                {
                    let after = content.end + 2;
                    self.labeled(s, content, after, out, |url| Container::Image {
                        url,
                        syntax: ImageSyntax::Angle,
                    });
                } else {
                    let content = self.enclosed(s, Find::Greater, at + 1, end, false)?;
                    let after = content.end + 1;
                    self.labeled(s, content, after, out, |url| Container::Link {
                        url,
                        syntax: LinkSyntax::Angle,
                    });
                }
            }
            b'\\' => {
                let (closer, display) = match bytes.get(1) {
                    Some(b'[') => (Find::MathBracket, true),
                    Some(b'(') => (Find::MathParen, false),
                    _ => return None,
                };
                let content = self.enclosed(s, closer, at + 2, end, display)?;
                self.pos = content.end + 2;
                let tex = &s[content];
                out.push_back(if display {
                    InlineTok::MathDisplay(tex, at..self.pos)
                } else {
                    InlineTok::MathInline(tex, at..self.pos)
                });
            }
            b'!' if rest.starts_with("![") => {
                let link = self.link(s, at + 1, end, false)?;
                let LinkTarget::Url(url) = link.target else {
                    return None;
                };
                let container = Container::Image {
                    url: unescape(&s[url]),
                    syntax: ImageSyntax::Markdown,
                };
                self.open(out, container, link.label, link.end);
            }
            b'[' => {
                let link = self.link(s, at, end, true)?;
                let container = match link.target {
                    LinkTarget::Url(url) => Container::Link {
                        url: unescape(&s[url]),
                        syntax: LinkSyntax::Markdown,
                    },
                    LinkTarget::Module(module) => Container::ModuleLink {
                        module: s[module].to_string(),
                        labeled: true,
                    },
                };
                self.open(out, container, link.label, link.end);
            }
            b'h' | b'f' => {
                let scheme = URL_SCHEMES.into_iter().find(|p| rest.starts_with(p))?;
                let from = at + scheme.len();
                let mut stop = self.find(s, Find::Space, from, end).unwrap_or(end);
                if stop == from {
                    return None;
                }
                if s[..stop].ends_with(URL_TRAILERS) {
                    stop -= 1;
                }
                self.pos = stop;
                out.push_back(InlineTok::Open {
                    container: Container::Link {
                        url: s[at..stop].to_string(),
                        syntax: LinkSyntax::Auto,
                    },
                    start: at,
                });
                out.push_back(InlineTok::Close {
                    kind: ContainerKind::Link,
                    end: stop,
                });
            }
            _ => return None,
        }
        Some(())
    }

    /// Queue the tokens of `<url label>` or `<<url label>>`.
    fn labeled<'t>(
        &mut self,
        s: &'t str,
        content: Range<usize>,
        end: usize,
        out: &mut VecDeque<InlineTok<'t>>,
        container: impl FnOnce(String) -> Container,
    ) {
        let content = trim_range(s, content);
        let text = &s[content.clone()];
        let mut split = text.len();
        let mut chars = text.char_indices();
        while let Some((i, c)) = chars.next() {
            // An escaped space separates as well.
            let c = if c == '\\' {
                chars.next().map_or(c, |(_, c)| c)
            } else {
                c
            };
            if is_space(c) {
                split = i;
                break;
            }
        }
        let container = container(unescape(&text[..split]));
        let kind = container.kind();
        out.push_back(InlineTok::Open {
            container,
            start: self.pos,
        });
        let label = unescape(&text[split..]);
        let label = label.trim_start_matches(is_space);
        if !label.is_empty() {
            let range = trim_range(s, content.start + split..content.end);
            out.push_back(InlineTok::Text(Cow::Owned(label.to_string()), range));
        }
        out.push_back(InlineTok::Close { kind, end });
        self.pos = end;
    }

    /// Parse `[label](target)` with the bracket at `at`.
    pub fn link(&mut self, s: &str, at: usize, end: usize, modules: bool) -> Option<LinkParts> {
        let label = self.enclosed(s, Find::Bracket, at + 1, end, true)?;
        let after = label.end + 1;
        let label = trim_range(s, label);
        if modules && let Some((module, end)) = module_target(s, after, end) {
            return Some(LinkParts {
                label,
                target: LinkTarget::Module(module),
                end,
            });
        }
        let target = match &self.target {
            Some((at, target)) if *at == after => target.clone(),
            _ => {
                let target = self.url_target(s, after, end);
                self.target = Some((after, target.clone()));
                target
            }
        };
        let (url, end) = target?;
        Some(LinkParts {
            label,
            target: LinkTarget::Url(url),
            end,
        })
    }

    /// Parse `(url)`, possibly after white space with at most one line break.
    pub fn url_target(
        &mut self,
        s: &str,
        from: usize,
        end: usize,
    ) -> Option<(Range<usize>, usize)> {
        let rest = &s[from..end];
        let gap = indent_len(rest);
        if rest[..gap].matches('\n').count() > 1 || !rest[gap..].starts_with('(') {
            return None;
        }
        let url = self.enclosed(s, Find::Paren, from + gap + 1, end, true)?;
        if self.find(s, Find::Space, url.start, url.end).is_some() {
            return None;
        }
        let after = url.end + 1;
        Some((url, after))
    }

    /// Consume ordinary text: a character reference, one delimiter that turned
    /// out not to be markup, or a run without delimiters.
    fn text(&mut self, s: &str, start: usize, end: usize, decoded: &mut Option<String>) {
        let at = self.pos;
        let rest = &s[at..end];
        if let Some((c, len)) = character_reference(rest) {
            decoded
                .get_or_insert_with(|| s[start..at].to_string())
                .push(c);
            self.pos += len;
            return;
        }
        let mut chars = rest.char_indices();
        let mut plain = 0;
        let mut stop = rest.len();
        while let Some((i, c)) = chars.next() {
            if is_special(c) {
                stop = i.max(1);
                break;
            }
            if c == '\\' && chars.next().is_some() {
                let text = decoded.get_or_insert_with(|| s[start..at].to_string());
                text.push_str(&rest[plain..i]);
                plain = i + 1;
            }
        }
        if let Some(text) = decoded {
            text.push_str(&rest[plain..stop]);
        }
        self.pos = at + stop;
    }
}

pub(crate) const URL_SCHEMES: [&str; 3] = ["http://", "https://", "ftp://"];

/// One of these at the end of a bare URL is not part of it.
pub(crate) const URL_TRAILERS: [char; 4] = [',', '.', '!', '?'];

/// Characters that end a run of ordinary text. All are ASCII.
fn is_special(c: char) -> bool {
    matches!(
        c,
        '_' | '/' | '<' | '@' | '"' | '&' | '\'' | '`' | '#' | '[' | ' '
    )
}

fn trim_range(s: &str, range: Range<usize>) -> Range<usize> {
    let text = &s[range.clone()];
    let start = range.start + indent_len(text);
    let end = range.start + text.trim_end_matches(is_space).len();
    start..end.max(start)
}

/// Remove the backslashes of escapes.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            out.push(chars.next().unwrap_or(c));
        } else {
            out.push(c);
        }
    }
    out
}

/// `&#955;` or `&#x3bb;`; returns the character and the length.
fn character_reference(s: &str) -> Option<(char, usize)> {
    let digits = s.strip_prefix("&#")?;
    let (digits, radix) = match digits.strip_prefix(['x', 'X']) {
        Some(digits) => (digits, 16),
        None => (digits, 10),
    };
    let len = digits
        .find(|c: char| !c.is_digit(radix))
        .filter(|&len| digits[len..].starts_with(';'))?;
    let c = u32::from_str_radix(&digits[..len], radix)
        .ok()
        .and_then(char::from_u32)?;
    Some((c, s.len() - digits.len() + len + 1))
}

/// Length of a module name with an optional `#anchor` or `\#anchor`.
fn module_name(s: &str) -> Option<usize> {
    let mut at = 0;
    loop {
        let part = &s[at..];
        if !part.starts_with(char::is_uppercase) {
            return None;
        }
        at += part
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(part.len());
        if !s[at..].starts_with('.') {
            break;
        }
        at += 1;
    }
    let rest = &s[at..];
    if rest.starts_with('#') || rest.starts_with("\\#") {
        at += rest
            .find(|c: char| c == '"' || is_space(c))
            .unwrap_or(rest.len());
    }
    Some(at)
}

/// `("Module")`; returns the range of the name and the end.
fn module_target(s: &str, from: usize, end: usize) -> Option<(Range<usize>, usize)> {
    let skip_horizontal = |at: usize| {
        s[at..end]
            .find(|c: char| c == '\n' || !is_space(c))
            .map_or(end, |i| at + i)
    };
    if !s[from..end].starts_with('(') {
        return None;
    }
    let quote = skip_horizontal(from + 1);
    if !s[quote..end].starts_with('"') {
        return None;
    }
    let start = quote + 1;
    let name = start..start + module_name(&s[start..end])?;
    if !s[name.end..end].starts_with('"') {
        return None;
    }
    let close = skip_horizontal(name.end + 1);
    s[close..end].starts_with(')').then_some((name, close + 1))
}

/// Characters of Haskell operators. Outside ASCII this accepts anything that
/// isn't alphanumeric, white space or a control character, since the standard
/// library has no tables of Unicode's symbol categories.
fn is_operator_char(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_punctuation()
            && !matches!(
                c,
                '(' | ')' | ',' | ';' | '[' | ']' | '`' | '{' | '}' | '_' | '\'' | '"'
            )
    } else {
        !c.is_alphanumeric() && !is_space(c) && !c.is_control()
    }
}

fn is_quote(c: char) -> bool {
    c == '\'' || c == '`'
}

/// Parse a quoted Haskell identifier or operator; returns its length too.
///
/// Quotes may occur in identifiers, so the longest match counts.
fn take_identifier(s: &str) -> Option<(Identifier<'_>, usize)> {
    let namespace = s.chars().next().filter(|c| matches!(c, 'v' | 't'));
    let open_at = namespace.map_or(0, char::len_utf8);
    let open = s[open_at..].chars().next().filter(|&c| is_quote(c))?;
    let body = &s[open_at + 1..];
    let wrapped = |closer: char| {
        name_length(&body[1..], |rest| {
            rest.strip_prefix(closer)
                .is_some_and(|rest| rest.starts_with(is_quote))
        })
        .map(|len| len + 2)
    };
    let len = match body.chars().next()? {
        '(' if body[1..].starts_with([',', ')']) => {
            let commas = body[1..].find(|c| c != ',')?;
            body[1 + commas..].starts_with(')').then_some(commas + 2)?
        }
        '(' => wrapped(')')?,
        '`' => wrapped('`')?,
        _ => name_length(body, |rest| rest.starts_with(is_quote))?,
    };
    let close = body[len..].chars().next().filter(|&c| is_quote(c))?;
    let identifier = Identifier {
        namespace,
        open,
        name: &body[..len],
        close,
    };
    Some((identifier, open_at + 1 + len + 1))
}

/// Length of the longest optionally qualified name or operator at the start of
/// `s` that `accept` allows, given the text after it.
fn name_length(s: &str, accept: impl Fn(&str) -> bool) -> Option<usize> {
    let mut at = 0;
    let mut best = None;
    let mut operators = true;
    loop {
        let rest = &s[at..];
        if rest.starts_with(|c: char| c.is_alphabetic() || c == '_') {
            let word = rest
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .unwrap_or(rest.len());
            let hashes = rest.len() - word - rest[word..].trim_start_matches('#').len();
            at += word + hashes;
            let rest = &s[at..];
            match rest.chars().next() {
                Some('.') => {
                    at += 1;
                    operators = true;
                    continue;
                }
                Some('\'') => {
                    let quotes = rest.len() - rest.trim_start_matches(is_quote).len();
                    // The last quote may be the closer.
                    if accept(&rest[quotes - 1..]) {
                        best = Some(at + quotes - 1);
                    }
                    at += quotes;
                    operators = false;
                    continue;
                }
                Some('`' | ')') if accept(rest) => best = Some(at),
                _ => {}
            }
        } else if operators && rest.starts_with(is_operator_char) {
            let len = rest
                .find(|c: char| !is_operator_char(c))
                .unwrap_or(rest.len());
            if accept(&rest[len..]) {
                best = Some(at + len);
            }
        }
        return best;
    }
}

/// If a paragraph consists of a single `@...@`, the range of its content.
pub(crate) fn sole_code(text: &str) -> Option<Range<usize>> {
    if !text.starts_with('@') {
        return None;
    }
    let close = Find::At.search(text, 1).filter(|&close| close > 1)?;
    is_blank(&text[close + 1..]).then_some(1..close)
}
