//! Inline parser.
//!
//! A first pass over the text finds the links, a second one all other tokens;
//! opening delimiters wait on a stack until their closing delimiter arrives.
//! The tokens that counted are then reported, with everything between them as
//! text, so a delimiter without a partner needs no undoing.
//!
//! A phrase can't contain another of its own kind and a link can't contain a
//! link, which bounds nesting. Searches for a closing marker remember where the
//! last one ended, so each byte is searched once per kind of marker.

use std::borrow::Cow;
use std::ops::Range;

use crate::ast::{Align, BlockAttrs, PhraseKind};
use crate::parse::{Source, trim};
use crate::sink::Sink;
use crate::syntax::{self, Allow, scan_attrs};

pub(crate) fn parse<'a, S: Sink<'a>>(source: &Source<'a>, range: Range<usize>, sink: &mut S) {
    Content::new(source, range).report(source, sink);
}

/// Positions of the `|` characters from `start` on that end cells. Those within
/// code, unparsed text, comments, links or images don't.
pub(crate) fn pipes(text: &str, start: usize) -> Vec<usize> {
    let mut out = Vec::new();
    Lexer::new(text, start..text.len()).scan(Some(&mut out));
    out
}

/// White space as php-textile's `\s` has it, which excludes no-break spaces.
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t'..='\r')
}

/// Whether a phrase can start after `c`.
pub(crate) fn opens_after(c: char) -> bool {
    is_space(c) || ">.,\"'?!;:‹›«»„“”‚‘’{[(".contains(c)
}

/// Whether a phrase can end before `c`.
pub(crate) fn closes_before(c: char) -> bool {
    is_space(c) || "<.,\"'?!;:‹›«»„“”‚‘’}[])".contains(c)
}

/// The characters that delimit phrases.
pub(crate) fn is_delimiter(c: char) -> bool {
    "*_-+^~%?".contains(c)
}

/// Whether code or unparsed text can start after `c`.
pub(crate) fn verbatim_after(c: char) -> bool {
    is_space(c) || "|[({>".contains(c)
}

#[derive(Debug)]
enum Token {
    Leaf(TokenLeaf),
    /// A decoded character reference.
    Char(char),
    /// Followed by the index of its [`Token::Close`], once found.
    Open {
        kind: PhraseKind,
        attrs: BlockAttrs,
        cite: Option<String>,
        bracketed: bool,
        close: Option<usize>,
    },
    /// With the index of its opening token.
    Close(usize),
    LinkOpen {
        url: String,
        title: Option<String>,
        attrs: BlockAttrs,
        bracketed: bool,
    },
    LinkClose,
    /// Turned out to be text.
    Dead,
}

#[derive(Debug)]
enum TokenLeaf {
    Code(Range<usize>),
    Raw(Range<usize>),
    Html,
    Image {
        url: String,
        alt: Option<String>,
        attrs: BlockAttrs,
        href: Option<String>,
        bracketed: bool,
    },
    FootnoteRef {
        label: String,
        linked: bool,
    },
    NoteRef {
        label: String,
        attrs: BlockAttrs,
        linked: bool,
    },
    LineBreak,
    SoftBreak,
    Acronym {
        text: String,
        title: String,
    },
}

struct Placed {
    range: Range<usize>,
    token: Token,
}

/// Searches forward for `needle`, reusing the last result while it applies.
struct Finder {
    needle: &'static str,
    from: usize,
    found: Option<usize>,
}

impl Finder {
    const fn new(needle: &'static str) -> Self {
        Finder {
            needle,
            from: usize::MAX,
            found: None,
        }
    }

    fn find(&mut self, text: &str, at: usize) -> Option<usize> {
        if at < self.from || self.found.is_some_and(|f| f < at) {
            self.from = at;
            self.found = text.get(at..)?.find(self.needle).map(|i| at + i);
        }
        self.found
    }
}

struct Lexer<'t> {
    /// Ends where the range ends.
    text: &'t str,
    start: usize,
    pos: usize,
    tokens: Vec<Placed>,
    /// Open phrases, innermost last.
    phrases: Vec<(PhraseKind, usize)>,
    /// Token index of the open phrase of each kind.
    open: [Option<usize>; PhraseKind::COUNT],

    /// Ends of the last opening delimiter, without and with its attributes.
    content_starts: [usize; 2],
    at_sign: Finder,
    equals: Finder,
    paren: Finder,
    comment: Finder,
    code: Finder,
    notextile: Finder,
    pre: Finder,
}

impl<'t> Lexer<'t> {
    fn new(text: &'t str, range: Range<usize>) -> Self {
        Lexer {
            text: &text[..range.end],
            start: range.start,
            pos: range.start,
            tokens: Vec::new(),
            phrases: Vec::new(),
            open: [None; PhraseKind::COUNT],

            content_starts: [range.start; 2],
            at_sign: Finder::new("@"),
            equals: Finder::new("=="),
            paren: Finder::new(")"),
            comment: Finder::new("-->"),
            code: Finder::new("</code>"),
            notextile: Finder::new("</notextile>"),
            pre: Finder::new("</pre>"),
        }
    }

    fn byte(&self, at: usize) -> Option<u8> {
        self.text.as_bytes().get(at).copied()
    }

    fn prev(&self) -> Option<char> {
        self.text[self.start..self.pos].chars().next_back()
    }

    fn char_at(&self, at: usize) -> Option<char> {
        self.text[at..].chars().next()
    }

    /// Like [`char_at`](Self::char_at), decoding a character reference.
    fn shown_at(&self, at: usize) -> Option<char> {
        let rest = &self.text[at..];
        syntax::reference_len(rest)
            .and_then(|len| syntax::decode_reference(&rest[..len]))
            .filter(|&c| closes_before(c))
            .or_else(|| rest.chars().next())
    }

    fn at_content_start(&self) -> bool {
        self.content_starts.contains(&self.pos)
    }

    fn push(&mut self, range: Range<usize>, token: Token) {
        self.pos = range.end;
        self.tokens.push(Placed { range, token });
    }

    /// Whether a `[` that no token uses comes right before the position.
    fn has_bracket(&self) -> bool {
        self.pos > self.start
            && self.byte(self.pos - 1) == Some(b'[')
            && self.tokens.last().is_none_or(|t| t.range.end < self.pos)
    }

    fn run(&mut self, in_link: bool) {
        let links = if in_link { Vec::new() } else { self.scan(None) };
        let mut links = links.into_iter().peekable();
        while let Some(b) = self.byte(self.pos) {
            if let Some((_, close)) = links.next_if(|&(open, _)| open == self.pos)
                && self.link(close)
            {
                continue;
            }
            while links.next_if(|&(open, _)| open < self.pos).is_some() {}
            let handled = match b {
                b'\n' => self.newline(),
                b'*' | b'_' | b'-' | b'+' | b'^' | b'~' | b'%' | b'?' => self.delimiter(b),

                b'@' | b'=' => self.verbatim_token(),
                b'<' => self.verbatim_token() || self.html(),
                b'!' => self.image(),
                b'[' => self.reference(),
                b'&' => self.entity(),
                b'A'..=b'Z' | 0x80.. => self.word(),
                _ => false,
            };
            if !handled {
                self.pos += self.char_at(self.pos).map_or(1, char::len_utf8);
            }
        }
    }

    fn newline(&mut self) -> bool {
        let b = self.text.as_bytes();
        let floor = self.tokens.last().map_or(self.start, |t| t.range.end);
        let mut start = self.pos;
        while start > floor && matches!(b[start - 1], b' ' | b'\t') {
            start -= 1;
        }
        let mut end = self.pos + 1;
        while matches!(self.byte(end), Some(b' ' | b'\t')) {
            end += 1;
        }
        let soft = end > self.pos + 1 || self.byte(end) == Some(b'|');
        let leaf = if soft {
            TokenLeaf::SoftBreak
        } else {
            TokenLeaf::LineBreak
        };
        // Phrases don't span lines.
        self.phrases.clear();
        self.open = [None; PhraseKind::COUNT];
        self.push(start..end, Token::Leaf(leaf));
        true
    }

    // ── Phrases ───────────────────────────────────────────────────────────────

    fn delimiter(&mut self, b: u8) -> bool {
        let start = self.pos;
        let len = self.text.as_bytes()[start..]
            .iter()
            .take_while(|&&c| c == b)
            .count();
        let end = start + len;
        let Some(kind) = PhraseKind::from_run(b, len) else {
            self.pos = end;
            return true;
        };
        let prev = self.prev();
        if let Some(open) = self.open[kind as usize] {
            let nonempty = start > self.tokens[open].range.end;
            if nonempty && !prev.is_some_and(is_space) && self.closes_at(kind, end) {
                self.close_phrase(open, start..end);
                return true;
            }
        } else if self.byte(end).is_some_and(|c| !is_space(c as char))
            && (self.at_content_start() || prev.is_none_or(opens_after))
        {
            let bracketed = self.has_bracket();
            let attrs_end = end + scan_attrs(&self.text[end..], Allow::Basic).used;
            self.open[kind as usize] = Some(self.tokens.len());
            self.phrases.push((kind, self.tokens.len()));
            let token = Token::Open {
                kind,
                attrs: BlockAttrs::default(),
                cite: None,
                bracketed,
                close: None,
            };
            self.push(start..end, token);
            self.content_starts = [end, attrs_end];
            return true;
        }
        self.pos = end;
        true
    }

    /// Whether a phrase can end at `at`: the text does, a suitable character
    /// follows, or other open phrases end there too.
    fn closes_at(&self, kind: PhraseKind, mut at: usize) -> bool {
        let mut seen = [false; PhraseKind::COUNT];
        seen[kind as usize] = true;
        loop {
            let Some(c) = self.shown_at(at) else {
                return true;
            };
            if closes_before(c) && !(c == '?' && self.text[at..].starts_with("??")) {
                return true;
            }
            let len = self.text[at..]
                .bytes()
                .take(3)
                .take_while(|&b| b as char == c)
                .count();
            match PhraseKind::from_run(c as u32 as u8, len.max(1)) {
                Some(k) if c.is_ascii() && self.open[k as usize].is_some() && !seen[k as usize] => {
                    seen[k as usize] = true;
                    at += len;
                }
                _ => return c == '?',
            }
        }
    }

    fn close_phrase(&mut self, open: usize, delimiter: Range<usize>) {
        while let Some((kind, index)) = self.phrases.pop() {
            self.open[kind as usize] = None;
            if index == open {
                break;
            }
        }
        let content = self.tokens[open].range.end;
        let inner = &self.text[content..delimiter.start];
        let (attrs, mut used) = content_attrs(inner);
        let delimiter_text = &self.text[delimiter.clone()];
        let cite = syntax::phrase_cite(&inner[used..], delimiter_text).map(|(url, len)| {
            used += len;
            url.to_string()
        });
        let used = if self.kill(open + 1, content..content + used) {
            used
        } else {
            0
        };
        let index = self.tokens.len();
        let mut end = delimiter.end;
        let placed = &mut self.tokens[open];
        placed.range.end += used;
        if let Token::Open {
            attrs: slot,
            cite: cite_slot,
            bracketed,
            close,
            ..
        } = &mut placed.token
        {
            *close = Some(index);
            if used > 0 {
                *slot = attrs;
                *cite_slot = cite;
            }
            *bracketed &= self.text.as_bytes().get(end) == Some(&b']');
            if *bracketed {
                placed.range.start -= 1;
                end += 1;
            }
        }
        self.push(delimiter.start..end, Token::Close(open));
    }

    /// Turn the tokens in `range`, from token `first` on, into text. Refuses if
    /// a token or a link crosses the end of the range.
    fn kill(&mut self, first: usize, range: Range<usize>) -> bool {
        let count = self.tokens[first..]
            .iter()
            .take_while(|t| t.range.start < range.end)
            .count();
        let killed = first..first + count;
        let tokens = &self.tokens[killed.clone()];
        let ends_after = tokens.last().is_some_and(|t| t.range.end > range.end);
        // Links are complete by now; one that begins here may end further on.
        let links = tokens.iter().fold(0, |n, t| match t.token {
            Token::LinkOpen { .. } => n + 1,
            Token::LinkClose => n - 1,
            _ => n,
        });
        if ends_after || links != 0 {
            return false;
        }
        for i in killed {
            if self.tokens[i].range.start < range.start {
                continue;
            }
            match std::mem::replace(&mut self.tokens[i].token, Token::Dead) {
                Token::Open {
                    close: Some(close), ..
                } => self.tokens[close].token = Token::Dead,
                Token::Close(open) => self.tokens[open].token = Token::Dead,
                _ => {}
            }
        }
        true
    }

    // ── Links ─────────────────────────────────────────────────────────────────

    /// Find the links, which take precedence over phrases, as pairs of the
    /// opening quote and the one before the URL. With `pipes`, find the `|`
    /// characters outside of links, images, comments and code as well.
    fn scan(&mut self, mut pipes: Option<&mut Vec<usize>>) -> Vec<(usize, usize)> {
        let mut links = Vec::new();
        // Since the last `":`.
        let mut quotes = Vec::new();
        let mut from = self.start;
        let mut last_end = self.start;
        while let Some(b) = self.byte(self.pos) {
            let at = self.pos;
            let skipped = match b {
                b'@' | b'=' => self.verbatim_token(),
                b'<' => {
                    let tags = pipes.is_none()
                        || ["<!--", "<pre"]
                            .iter()
                            .any(|s| self.text[at..].starts_with(s));
                    self.verbatim_token() || tags && self.html()
                }
                b'!' => {
                    let found = self.image();
                    if found
                        && let Some(Token::Leaf(TokenLeaf::Image { url, .. })) =
                            self.tokens.last().map(|t| &t.token)
                        && url.contains('"')
                    {
                        self.tokens.pop();
                        self.pos = at;
                        false
                    } else {
                        found
                    }
                }
                b'A'..=b'Z' | 0x80.. => pipes.is_none() && self.word(),
                b'"' if self.byte(at + 1) == Some(b':')
                    && self.char_at(at + 2).is_some_and(|c| !is_space(c)) =>
                {
                    let open = self.link_start(&quotes, from, at);
                    let bracket = |q: usize| q > last_end && self.text.as_bytes()[q - 1] == b'[';
                    let end = open
                        .filter(|&q| !trim(self.text, q + 1..at).is_empty())
                        .and_then(|q| Some((q, self.url_end(at + 2, bracket(q))?.0)));
                    quotes.clear();
                    from = at + 2;
                    if let Some((open, end)) = end {
                        links.push((open, at));
                        last_end = end;
                        self.pos = end;
                    }
                    end.is_some()
                }
                b'"' => {
                    quotes.push(at);
                    false
                }
                b'|' => {
                    if let Some(pipes) = &mut pipes {
                        pipes.push(at);
                    }
                    false
                }
                _ => false,
            };
            if !skipped {
                self.pos = at + self.char_at(at).map_or(1, char::len_utf8);
            }
        }
        self.tokens.clear();
        self.pos = self.start;
        links
    }

    /// php-textile's search for the quote that begins the link whose text ends
    /// at `close`: backwards over the quotes, until those that open and those
    /// that close something are in balance.
    fn link_start(&self, quotes: &[usize], from: usize, close: usize) -> Option<usize> {
        let mut balance = 0;
        let mut any_empty = false;
        let mut end = close;
        for (i, &quote) in quotes.iter().enumerate().rev() {
            let mut part = &self.text[quote + 1..end];
            if end == close {
                part = part.trim_end_matches(is_space);
            }
            if part.is_empty() {
                balance += if any_empty { -1 } else { 1 };
                any_empty = true;
                let before = i.checked_sub(1).map_or(from, |i| quotes[i] + 1);
                if self.text[before..quote].ends_with(is_space) || before == quote {
                    balance = 0;
                }
            } else {
                if !part.starts_with(is_space) || part.ends_with('=') {
                    balance -= 1;
                }
                if !part.ends_with(is_space) {
                    balance += 1;
                }
            }
            if balance <= 0 {
                return Some(quote);
            }
            end = quote;
        }
        None
    }

    /// The link that begins at the position, whose text ends at `close`.
    fn link(&mut self, close: usize) -> bool {
        let open = self.pos;
        let text = self.text;
        let bracket = self.has_bracket();
        let Some((url_end, bracketed)) = self.url_end(close + 2, bracket) else {
            return false;
        };
        let (attrs, used) = content_attrs(&text[open + 1..close]);
        let content = trim(text, open + 1 + used..close);
        let mut title = None;
        let (start, mut end) = (content.start, content.end);
        if text[start..close].ends_with(')') {
            let last = close - 1;
            let floor = text[start..last]
                .rfind(')')
                .map_or(start, |i| start + i + 1);
            if let Some(paren) = text[floor..last].find('(').map(|i| floor + i) {
                let before = trim(text, start..paren);
                if !before.is_empty() && paren + 1 < last {
                    title = Some(text[paren + 1..last].to_string());
                    end = before.end;
                }
            }
        }
        let shows_url = &text[start..end] == "$";
        let token = Token::LinkOpen {
            url: text[close + 2..url_end].to_string(),
            title,
            attrs,
            bracketed,
        };
        self.push(
            open - bracketed as usize..if shows_url { end } else { start },
            token,
        );
        if !shows_url {
            let mut content = Lexer::new(text, start..end);
            content.run(true);
            let offset = self.tokens.len();
            self.tokens
                .extend(content.tokens.into_iter().map(|mut placed| {
                    match &mut placed.token {
                        Token::Open {
                            close: Some(index), ..
                        }
                        | Token::Close(index) => *index += offset,
                        _ => {}
                    }
                    placed
                }));
        }
        self.push(end..url_end + bracketed as usize, Token::LinkClose);
        true
    }

    /// Where the URL that starts at `start` ends, and whether the `]` of a
    /// bracketed link follows it.
    fn url_end(&self, start: usize, bracket: bool) -> Option<(usize, bool)> {
        let rest = self.text.get(start..)?;
        let mut depth = 0usize;
        let mut len = rest.len();
        for (i, c) in rest.char_indices() {
            match c {
                '|' | '^' | '\'' | '"' | '*' | '<' => {}
                '[' => {
                    depth += 1;
                    continue;
                }
                ']' if depth > 0 => {
                    depth -= 1;
                    continue;
                }
                ']' => {}
                c if is_space(c) => {}
                _ => continue,
            }
            len = i;
            break;
        }
        if bracket && len > 0 && rest[len..].starts_with(']') {
            return Some((start + len, true));
        }
        // Punctuation at the end belongs to the sentence, and delimiters to the
        // phrases around the link.
        let b = &rest.as_bytes()[..len];
        let opened = b.iter().filter(|&&c| c == b'(').count();
        let mut closed = b.iter().filter(|&&c| c == b')').count();
        while len > 0 {
            match b[len - 1] {
                b'!' | b'?' | b':' | b'.' | b',' | b';' | b'>' => {}
                b'-' | b'+' | b'_' if len > 1 => {}
                b'~' if len > 1 && self.open[PhraseKind::Subscript as usize].is_some() => {}
                b'%' if len > 1 && self.open[PhraseKind::Span as usize].is_some() => {}
                b')' if closed > opened => closed -= 1,
                _ => break,
            }
            len -= 1;
        }
        (len > 0).then_some((start + len, false))
    }

    // ── Leaves ────────────────────────────────────────────────────────────────

    /// Code or unparsed text at the position, and where it ends.
    fn verbatim(&mut self) -> Option<(Placed, usize)> {
        let at = self.pos;
        let text = self.text;
        let rest = &text[at..];
        // Directly after an opening delimiter will do as well.
        let before = &text[self.start..at];
        let undelimited = before.trim_end_matches(is_delimiter);
        let after_ok = self.prev().is_none_or(|c| verbatim_after(c) || c == '"')
            || undelimited.len() < before.len()
                && undelimited
                    .chars()
                    .next_back()
                    .is_none_or(|c| opens_after(c) || c == '|');
        let (is_code, content) = if rest.starts_with('@') {
            if !after_ok {
                return None;
            }
            (true, at + 1..self.at_sign.find(text, at + 1)?)
        } else if rest.starts_with("==") {
            if !after_ok {
                return None;
            }
            (false, at + 2..self.equals.find(text, at + 2)?)
        } else if rest.starts_with("<code>") {
            (true, at + 6..self.code.find(text, at + 6)?)
        } else if rest.starts_with("<notextile>") {
            (false, at + 11..self.notextile.find(text, at + 11)?)
        } else {
            return None;
        };
        if content.is_empty() {
            return None;
        }
        let mut range = at..content.end
            + match rest.as_bytes()[0] {
                b'@' => 1,
                b'=' => 2,
                _ if is_code => 7,
                _ => 12,
            };
        if self.has_bracket() && self.byte(range.end) == Some(b']') {
            range = range.start - 1..range.end + 1;
        }
        let end = range.end;
        let leaf = if is_code {
            TokenLeaf::Code(content)
        } else {
            TokenLeaf::Raw(content)
        };
        Some((
            Placed {
                range,
                token: Token::Leaf(leaf),
            },
            end,
        ))
    }

    fn verbatim_token(&mut self) -> bool {
        match self.verbatim() {
            Some((placed, end)) => {
                self.tokens.push(placed);
                self.pos = end;
                true
            }
            None => false,
        }
    }

    fn html(&mut self) -> bool {
        let at = self.pos;
        let rest = &self.text[at..];
        let end = if rest.starts_with("<!--") {
            self.comment.find(self.text, at + 4).map(|i| i + 3)
        } else if rest.starts_with("<pre>") || rest.starts_with("<pre ") {
            self.pre.find(self.text, at).map(|i| i + 6)
        } else {
            let b = rest.as_bytes();
            let name = 1 + (b.get(1) == Some(&b'/')) as usize;
            let after = name
                + b[name..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || **c == b'-')
                    .count();
            if !b.get(name).is_some_and(u8::is_ascii_alphabetic)
                || !matches!(b.get(after), Some(b' ' | b'\t' | b'\n' | b'/' | b'>'))
            {
                return false;
            }
            let len = b[1..].iter().position(|&c| c == b'<' || c == b'>');
            len.filter(|&i| b[1 + i] == b'>').map(|i| at + i + 2)
        };
        let Some(end) = end else {
            return false;
        };
        self.push(at..end, Token::Leaf(TokenLeaf::Html));
        true
    }

    /// `!<(class)url(alt)!:href`
    fn image(&mut self) -> bool {
        let at = self.pos;
        let text = self.text;
        let mut i = at + 1;
        let align = match self.byte(i) {
            Some(b'<') => Some(Align::Left),
            Some(b'>') => Some(Align::Right),
            Some(b'=') => Some(Align::Center),
            _ => None,
        };
        i += align.is_some() as usize;
        let scanned = scan_attrs(&text[i..], Allow::Basic);
        i += scanned.used;
        if text[i..].starts_with(". ") {
            i += 2;
        }
        let len = text[i..]
            .find(|c: char| is_space(c) || c == '(' || c == '!')
            .unwrap_or(text.len() - i);
        if len == 0 {
            return false;
        }
        let url = i..i + len;
        i = url.end;
        i += self.byte(i).is_some_and(|c| is_space(c as char)) as usize;
        let mut alt = None;
        if self.byte(i) == Some(b'(') {
            let Some(end) = self.paren.find(text, i + 1).filter(|&end| end > i + 1) else {
                return false;
            };
            alt = Some(i + 1..end);
            i = end + 1;
        }
        if self.byte(i) != Some(b'!') {
            return false;
        }
        i += 1;
        let bracket = self.has_bracket();
        let mut bracketed = false;
        let mut href = None;
        if self.byte(i) == Some(b':')
            && let Some((end, closed)) = self.url_end(i + 1, bracket)
        {
            href = Some(text[i + 1..end].to_string());
            bracketed = closed;
            i = end;
        } else if bracket && self.byte(i) == Some(b']') {
            bracketed = true;
        }
        if href.is_none() && !bracketed && !self.closes_at_any(i) {
            return false;
        }
        let mut attrs = scanned.attrs;
        attrs.align = align;
        let leaf = TokenLeaf::Image {
            url: text[url].to_string(),
            alt: alt.map(|r| text[r].to_string()),
            attrs,
            href,
            bracketed,
        };
        self.push(
            at - bracketed as usize..i + bracketed as usize,
            Token::Leaf(leaf),
        );
        true
    }

    /// Whether an image can end at `at`.
    fn closes_at_any(&self, at: usize) -> bool {
        match self.shown_at(at) {
            None | Some('|') => true,
            Some(c) if closes_before(c) => true,
            Some(_) => self.phrases.iter().any(|&(kind, _)| {
                self.text[at..].starts_with(kind.delimiter())
                    && self.closes_at(kind, at + kind.delimiter().len())
            }),
        }
    }

    /// `[1]` or `[#label]`
    fn reference(&mut self) -> bool {
        let at = self.pos;
        let rest = &self.text[at + 1..];
        let b = rest.as_bytes();
        let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
        let after_text = !self.at_content_start() && self.prev().is_some_and(|c| !is_space(c));
        if digits > 0 && after_text {
            let linked = b.get(digits) != Some(&b'!');
            let end = digits + !linked as usize;
            if b.get(end) == Some(&b']') {
                let leaf = TokenLeaf::FootnoteRef {
                    label: rest[..digits].to_string(),
                    linked,
                };
                self.push(at..at + end + 2, Token::Leaf(leaf));
                return true;
            }
        }
        let scanned = scan_attrs(rest, Allow::Basic);
        let Some(label) = rest[scanned.used..].strip_prefix('#') else {
            return false;
        };
        let len = label.find(['[', ']', '!', '\n']).unwrap_or(label.len());
        let linked = label.as_bytes().get(len) != Some(&b'!');
        let end = len + !linked as usize;
        if len == 0 || label.as_bytes().get(end) != Some(&b']') {
            return false;
        }
        let leaf = TokenLeaf::NoteRef {
            label: label[..len].to_string(),
            attrs: scanned.attrs,
            linked,
        };
        let end = at + 1 + scanned.used + 1 + end + 1;
        self.push(at..end, Token::Leaf(leaf));
        true
    }

    fn entity(&mut self) -> bool {
        let at = self.pos;
        let rest = &self.text[at..];
        let Some(len) = syntax::reference_len(rest) else {
            return false;
        };
        let token = match syntax::decode_reference(&rest[..len]) {
            Some(c) => Token::Char(c),
            None => Token::Leaf(TokenLeaf::Html),
        };
        self.push(at..at + len, token);
        true
    }

    /// An acronym, or past the capitals that start a word.
    fn word(&mut self) -> bool {
        let at = self.pos;
        if !self.char_at(at).is_some_and(char::is_uppercase) || self.prev().is_some_and(is_word) {
            return false;
        }
        let len = acronym_len(&self.text[at..]);
        let end = at + len.0;
        if len.1 >= 3
            && self.byte(end) == Some(b'(')
            && let Some(close) = self.paren.find(self.text, end + 1)
            && close > end + 1
        {
            let leaf = TokenLeaf::Acronym {
                text: self.text[at..end].to_string(),
                title: self.text[end + 1..close].to_string(),
            };
            self.push(at..close + 1, Token::Leaf(leaf));
        } else {
            self.pos = end;
        }
        true
    }
}

pub(crate) fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Length, in bytes and in characters, of the capitals and digits at the start.
pub(crate) fn acronym_len(s: &str) -> (usize, usize) {
    s.chars()
        .take_while(|c| c.is_uppercase() || c.is_numeric())
        .fold((0, 0), |(bytes, n), c| (bytes + c.len_utf8(), n + 1))
}

/// The attributes at the start of a phrase's or link's content. They can't be
/// all of it: the last one is then the content.
fn content_attrs(content: &str) -> (BlockAttrs, usize) {
    let scanned = scan_attrs(content, Allow::Basic);
    if scanned.used < content.len() {
        return (scanned.attrs, scanned.used);
    }
    let scanned = scan_attrs(&content[..scanned.last_start], Allow::Basic);
    (scanned.attrs, scanned.used)
}

/// Text gathered between tokens; borrowed as long as it is one slice.
#[derive(Default)]
struct Run {
    range: Range<usize>,
    owned: Option<String>,
}

impl Run {
    fn add(&mut self, source: &Source<'_>, range: Range<usize>, decoded: Option<char>) {
        if range.is_empty() {
            return;
        }
        if self.range.is_empty() {
            self.range = range.clone();
            self.owned = decoded.map(String::from);
            return;
        }
        let owned = self
            .owned
            .get_or_insert_with(|| source.text()[self.range.clone()].to_string());
        match decoded {
            Some(c) => owned.push(c),
            None => owned.push_str(&source.text()[range.clone()]),
        }
        self.range.end = range.end;
    }

    fn flush<'a, S: Sink<'a>>(&mut self, source: &Source<'a>, sink: &mut S) {
        let run = std::mem::take(self);
        if run.range.is_empty() {
            return;
        }
        let span = source.span(run.range.clone());
        let text = match run.owned {
            Some(s) => Cow::Owned(s),
            None => source.slice(run.range),
        };
        sink.text(text, span);
    }
}

/// Inline content whose markup has been found, but not reported yet.
pub(crate) struct Content {
    range: Range<usize>,
    tokens: Vec<Placed>,
}

impl Content {
    pub fn new(source: &Source<'_>, range: Range<usize>) -> Self {
        let mut lexer = Lexer::new(source.text(), range.clone());
        lexer.run(false);
        Content {
            range,
            tokens: lexer.tokens,
        }
    }

    /// Whether there is a tag of a block element among the HTML.
    pub fn has_block_tag(&self, source: &Source<'_>) -> bool {
        self.tokens.iter().any(|t| {
            matches!(t.token, Token::Leaf(TokenLeaf::Html))
                && syntax::is_block_tag(&source.text()[t.range.clone()])
        })
    }

    pub fn report<'a, S: Sink<'a>>(self, source: &Source<'a>, sink: &mut S) {
        let mut at = self.range.start;
        let mut run = Run::default();
        for Placed { range, token } in self.tokens {
            if range.start < at {
                continue;
            }
            match &token {
                Token::Dead => continue,
                Token::Open { close: None, .. } => {
                    sink.diagnostic(
                        source.span(range),
                        "textile::unclosed-phrase",
                        "opening delimiter without a closing one; read as text",
                    );
                    continue;
                }
                _ => {}
            }
            run.add(source, at..range.start, None);
            at = range.end;
            if let Token::Char(c) = token {
                run.add(source, range, Some(c));
                continue;
            }
            run.flush(source, sink);
            let start = source.start(range.start);
            match token {
                Token::Open {
                    kind,
                    attrs,
                    cite,
                    bracketed,
                    ..
                } => sink.phrase(kind, attrs, cite, bracketed, start),
                Token::LinkOpen {
                    url,
                    title,
                    attrs,
                    bracketed,
                } => sink.link(url, title, attrs, bracketed, start),
                Token::Leaf(leaf) => report_leaf(source, range, leaf, sink),
                Token::Close(_) | Token::LinkClose => sink.close(source.end(range.end)),
                Token::Char(_) | Token::Dead => {}
            }
        }
        run.add(source, at..self.range.end, None);
        run.flush(source, sink);
    }
}

fn report_leaf<'a, S: Sink<'a>>(
    source: &Source<'a>,
    range: Range<usize>,
    leaf: TokenLeaf,
    sink: &mut S,
) {
    let span = source.span(range.clone());
    match leaf {
        TokenLeaf::Code(content) => sink.code(source.slice(content), span),
        TokenLeaf::Raw(content) => sink.raw(source.slice(content), span),
        TokenLeaf::Html => sink.html(source.slice(range), span),
        TokenLeaf::Image {
            url,
            alt,
            attrs,
            href,
            bracketed,
        } => sink.image(url, alt, attrs, href, bracketed, span),
        TokenLeaf::FootnoteRef { label, linked } => sink.footnote_ref(label, linked, span),
        TokenLeaf::NoteRef {
            label,
            attrs,
            linked,
        } => sink.note_ref(label, attrs, linked, span),
        TokenLeaf::LineBreak => sink.line_break(span),
        TokenLeaf::SoftBreak => sink.soft_break(span),
        TokenLeaf::Acronym { text, title } => sink.acronym(text, title, span),
    }
}

#[cfg(test)]
mod tests {
    use crate::ast::{Block, Inline, PhraseKind};

    /// The inline content as a compact string: `{Strong|text}`, `<url|text>`.
    fn show(input: &str) -> String {
        fn go(inlines: &[Inline], out: &mut String) {
            for inline in inlines {
                match inline {
                    Inline::Text(s, _) => out.push_str(s),
                    Inline::Phrase { kind, children, .. } => {
                        out.push_str(&format!("{{{kind:?}|"));
                        go(children, out);
                        out.push('}');
                    }
                    Inline::Link { url, children, .. } => {
                        out.push_str(&format!("<{url}|"));
                        go(children, out);
                        out.push('>');
                    }
                    Inline::Code(s, _) => out.push_str(&format!("`{s}`")),
                    other => out.push_str(&format!("({other:?})")),
                }
            }
        }
        let doc = crate::parse::parse(input).0.strip_spans();
        let [Block::Paragraph { inlines, .. }] = &doc.blocks[..] else {
            panic!("{doc:?}")
        };
        let mut out = String::new();
        go(inlines, &mut out);
        out
    }

    #[test]
    fn phrases() {
        for (input, expected) in [
            ("a *b* c", "a {Strong|b} c"),
            ("**b** __i__", "{Bold|b} {Italic|i}"),
            ("*_+word+_*", "{Strong|{Emphasis|{Inserted|word}}}"),
            ("H~2~O", "H~2~O"),
            ("H[~2~]O", "H{Subscript|2}O"),
            ("snake_case_name 2 * 3 * 4", "snake_case_name 2 * 3 * 4"),
            ("*a _b* c_", "{Strong|a _b} c_"),
            ("*a", "*a"),
            ("a -- b --- c", "a -- b --- c"),
            ("??c??", "{Citation|c}"),
            ("*(k)b*", "{Strong|b}"),
            ("*(k)*", "{Strong|(k)}"),
            ("*@x@* @*y*@", "{Strong|`x`} `*y*`"),
        ] {
            assert_eq!(show(input), expected, "{input}");
        }
    }

    #[test]
    fn links() {
        for (input, expected) in [
            ("\"a\":http://x.org/.", "<http://x.org/|a>."),
            ("(\"a\":http://x.org/b_(c))", "(<http://x.org/b_(c)|a>)"),
            ("[\"a\":http://x.org]b", "<http://x.org|a>b"),
            ("say \"hi\" \"*a* b(t)\":/u", "say \"hi\" </u|{Strong|a} b>"),
            ("\"a \"b\" c\":u", "<u|a \"b\" c>"),
            ("_\"a\":http://x.org/_", "{Emphasis|<http://x.org/|a>}"),
            ("\"\":u \"x\": y", "\"\":u \"x\": y"),
            // Links take precedence over phrases.
            ("*a \"b* c\":http://x.org/", "*a <http://x.org/|b* c>"),
            ("*a \"b* c\":u d*", "{Strong|a <u|b* c> d}"),
            ("\"_a_ @\"@ b\":u \"c\":v", "<u|{Emphasis|a} `\"` b> <v|c>"),
            ("\"$\":u \"$\":v", "<u|> <v|>"),
            ("\"Hi!\":http://x.org/!", "<http://x.org/|Hi!>!"),
            ("\"a \"b\":u c\":v", "\"a <u|b> c\":v"),
        ] {
            assert_eq!(show(input), expected, "{input}");
        }
    }

    #[test]
    fn pipes_in_other_constructs_do_not_end_cells() {
        for (text, count) in [
            ("a|b|", 2),
            ("\"a|b\":http://x.org|c|", 2),
            ("<!-- a | b -->|c|", 2),
            ("!a.png(x|y)!|c|", 2),
            ("*@a|b@*|c|", 2),
            ("==a|b==|c|", 2),
            ("say \"a|b\"|", 2),
        ] {
            assert_eq!(super::pipes(text, 0).len(), count, "{text}");
        }
    }

    #[test]
    fn a_phrase_can_have_a_source() {
        let doc = crate::parse::parse("??(c):http://x.org/a_b/ T?? _:) x_").0;
        let [Block::Paragraph { inlines, .. }] = &doc.blocks[..] else {
            panic!("{doc:?}")
        };
        let cites: Vec<_> = inlines
            .iter()
            .filter_map(|i| match i {
                Inline::Phrase { cite, .. } => Some(cite.as_deref()),
                _ => None,
            })
            .collect();
        assert_eq!(cites, [Some("http://x.org/a_b/"), None]);
        assert_eq!(show("??:http://x.org/ T??"), "{Citation|T}");
    }

    #[test]
    fn references_are_decoded() {
        assert_eq!(show("a &amp; &#42;b*"), "a & *b*");
    }

    #[test]
    fn kinds_match_their_delimiters() {
        for kind in [PhraseKind::Strong, PhraseKind::Bold, PhraseKind::Citation] {
            let d = kind.delimiter();
            assert_eq!(PhraseKind::from_run(d.as_bytes()[0], d.len()), Some(kind));
        }
    }
}
