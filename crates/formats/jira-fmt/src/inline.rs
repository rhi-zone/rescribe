//! Inline parser.
//!
//! One pass over the text yields tokens and resolves links and colors, which can contain
//! phrases (`*bold*`) but not overlap them. A pass over the tokens pairs phrase delimiters using
//! one stack per delimiter. A last pass reports the constructs, merging adjacent text. Each is linear.

use std::borrow::Cow;
use std::ops::Range;

use crate::ast::{Diagnostic, LinkForm, Param, Severity, Span};
use crate::block::too_deep;
use crate::entities;
use crate::sink::{Construct, Sink};
use crate::syntax::{self, BLANK, Backslash, Tag, is_alnum, is_space};

/// Limit on nested inline markup; see [`crate::block::MAX_CONTAINERS`].
const MAX_DEPTH: usize = 100;

/// The delimiters that style a phrase within one line.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Phrase {
    Bold,
    Italic,
    Underline,
    Strikethrough,
    Superscript,
    Subscript,
    Citation,
}

pub(crate) const PHRASES: usize = 7;

impl Phrase {
    fn from_byte(b: u8) -> Option<Phrase> {
        Some(match b {
            b'*' => Phrase::Bold,
            b'_' => Phrase::Italic,
            b'+' => Phrase::Underline,
            b'-' => Phrase::Strikethrough,
            b'^' => Phrase::Superscript,
            b'~' => Phrase::Subscript,
            _ => return None,
        })
    }

    pub(crate) fn from_char(c: char) -> Option<Phrase> {
        u8::try_from(c).ok().and_then(Phrase::from_byte)
    }
}

enum Token<'s> {
    /// Source text, including delimiters that turn out not to delimit anything.
    Text,
    /// Text that differs from its source.
    Literal(&'s str),
    Delimiter {
        phrase: Phrase,
        opens: bool,
        closes: bool,
    },
    Newline,
    Autolink,
    Leaf(Leaf<'s>),
    Open(Open<'s>),
    Close(Construct),
}

enum Leaf<'s> {
    Text(Cow<'s, str>),
    Code(Cow<'s, str>),
    Image {
        url: Cow<'s, str>,
        attributes: Vec<Param>,
    },
    Mention(Cow<'s, str>),
    Anchor(Cow<'s, str>),
    LineBreak,
    EnDash,
    EmDash,
    Emoticon,
    Entity,
    Macro,
}

enum Open<'s> {
    Phrase(Phrase),
    Link {
        url: Cow<'s, str>,
        title: Option<Cow<'s, str>>,
        form: LinkForm,
    },
    Color(Cow<'s, str>),
}

struct Tokenizer<'s> {
    s: &'s str,
    tokens: Vec<(Token<'s>, Range<usize>)>,
    /// Token indices of the unmatched `[` on this line.
    brackets: Vec<usize>,
    /// Token indices of the `|` after the first unmatched `[`.
    pipes: Vec<usize>,
    /// Token index and value of each `{color:value}` that may still be closed.
    colors: Vec<(usize, &'s str)>,
    /// Whether an `{html}` tag can start a macro with a body.
    html: bool,
    /// End of the last `{html}` tag or macro seen.
    last_html: usize,
    /// Closing tags of `{html}`, as spelled, that don't occur any more.
    no_closer: Vec<String>,
    /// Whether a phrase may be open, and so end after a URL.
    phrases: [bool; PHRASES],
    /// End of the last whitespace seen.
    last_space: usize,
    /// No image can end between here and the end of the line at this position.
    no_bang_before: usize,
    /// No monospaced text that starts before this position can end.
    no_code_before: usize,
}

/// Parse the text of a block, which starts at `base` in the input. `html` tells whether an
/// `{html}` tag can start a macro with a body.
pub(crate) fn parse<'s>(s: &'s str, base: usize, html: bool, sink: &mut impl Sink<'s>) {
    let mut t = Tokenizer {
        s,
        tokens: Vec::new(),
        brackets: Vec::new(),
        pipes: Vec::new(),
        colors: Vec::new(),
        html,
        last_html: 0,
        no_closer: Vec::new(),
        phrases: [false; PHRASES],
        last_space: 0,
        no_bang_before: 0,
        no_code_before: 0,
    };
    t.run();
    let mut tokens = t.tokens;
    pair_phrases(&mut tokens);
    emit(s, base, tokens, sink);
}

impl<'s> Tokenizer<'s> {
    fn push(&mut self, token: Token<'s>, range: Range<usize>) {
        let last = self.tokens.len().wrapping_sub(1);
        // `[`, `|` and color tokens are referred to by index and must stay apart.
        let referenced = self.brackets.last() == Some(&last)
            || self.pipes.last() == Some(&last)
            || self.colors.last().is_some_and(|c| c.0 == last);
        if matches!(token, Token::Text)
            && !referenced
            && let Some((Token::Text, text)) = self.tokens.last_mut()
        {
            text.end = range.end;
            return;
        }
        self.tokens.push((token, range));
    }

    fn run(&mut self) {
        let len = self.s.len();
        let mut i = 0;
        while i < len {
            let from = i;
            i = self.token(i);
            debug_assert!(i > from);
            if let Some((Token::Newline, _)) = self.tokens.last() {
                self.brackets.clear();
                self.pipes.clear();
                self.phrases = [false; PHRASES];
            }
        }
        self.keep_colors(0);
    }

    /// Give up on the open colors from token `from` on. Their tags are kept verbatim: they may
    /// belong to a color around several blocks.
    fn keep_colors(&mut self, from: usize) {
        while let Some((t, _)) = self.colors.pop_if(|c| c.0 >= from) {
            self.tokens[t].0 = Token::Leaf(Leaf::Macro);
        }
    }

    /// Read the token at `i` and return its end.
    fn token(&mut self, i: usize) -> usize {
        let s = self.s;
        let rest = &s[i..];
        let b = rest.as_bytes();
        let prev = s[..i].chars().next_back();
        let one = |t: &mut Self, token, len| {
            t.push(token, i..i + len);
            i + len
        };
        match b[0] {
            b'\n' | b'\r' | b' ' | b'\t' => {
                let len = rest
                    .find(|c| c != '\n' && !BLANK.contains(&c))
                    .unwrap_or(rest.len());
                self.last_space = i + len;
                if rest[..len].contains('\n') {
                    return one(self, Token::Newline, len);
                }
                if let Some(end) = self.line_break(i, i + len) {
                    return end;
                }
                return one(self, Token::Text, len);
            }
            b'\\' => match syntax::backslash_at(rest) {
                Backslash::Escape => return one(self, Token::Literal(&rest[1..2]), 2),
                Backslash::Break => return self.line_break(i, i).unwrap_or(i + 2),
                Backslash::Literal(n) => return one(self, Token::Text, n),
            },
            b'{' => {
                if let Some(end) = self.brace(i, prev) {
                    return end;
                }
            }
            b'?' if rest.starts_with("??") => {
                let token = self.delimiter(Phrase::Citation, prev, rest[2..].chars().next());
                return one(self, token, 2);
            }
            b'-' if is_space(prev) => {
                let n = b.iter().take(4).take_while(|&&c| c == b'-').count();
                if is_space(rest[n..].chars().next()) {
                    match n {
                        2 => return one(self, Token::Leaf(Leaf::EnDash), 2),
                        3 => return one(self, Token::Leaf(Leaf::EmDash), 3),
                        _ => {}
                    }
                }
            }
            b'&' => {
                if let Some((len, c)) = syntax::punctuation_ref_at(rest) {
                    return one(self, Token::Literal(syntax::punctuation(c)), len);
                }
                if let Some((len, _)) = entities::entity_at(rest) {
                    return one(self, Token::Leaf(Leaf::Entity), len);
                }
            }
            b'(' | b':' | b';' => {
                if let Some(len) = syntax::emoticon_at(rest) {
                    return one(self, Token::Leaf(Leaf::Emoticon), len);
                }
            }
            b'!' if i >= self.no_bang_before => {
                if let Some(end) = self.image(i) {
                    return end;
                }
            }
            b'[' => {
                self.tokens.push((Token::Text, i..i + 1));
                self.brackets.push(self.tokens.len() - 1);
                return i + 1;
            }
            b'|' if !self.brackets.is_empty() => {
                self.tokens.push((Token::Text, i..i + 1));
                self.pipes.push(self.tokens.len() - 1);
                return i + 1;
            }
            b']' => {
                if let Some(open) = self.brackets.pop() {
                    let linked = self.link(open, i);
                    if linked {
                        self.brackets.clear();
                    }
                    let keep = if linked { 0 } else { open };
                    while self.pipes.last().is_some_and(|&p| p > keep) {
                        self.pipes.pop();
                    }
                    if linked {
                        return i + 1;
                    }
                }
            }
            _ if !is_alnum(prev) => {
                let closes = |c| Phrase::from_char(c).is_some_and(|p| self.phrases[p as usize]);
                if let Some(len) = syntax::autolink_at(rest, closes) {
                    return one(self, Token::Autolink, len);
                }
            }
            _ => {}
        }
        if let Some(phrase) = Phrase::from_byte(b[0]) {
            let token = self.delimiter(phrase, prev, rest[1..].chars().next());
            return one(self, token, 1);
        }
        // Anything from here to the next character that could start a token is text.
        let mut chars = rest.char_indices();
        let mut before = chars.next().map(|(_, c)| c);
        let len = chars
            .find(|&(_, c)| {
                let stop = if c.is_ascii() {
                    !c.is_ascii_alphanumeric() || !is_alnum(before)
                } else {
                    c.is_whitespace()
                };
                before = Some(c);
                stop
            })
            .map_or(rest.len(), |(n, _)| n);
        if rest[..len].ends_with(char::is_whitespace) {
            self.last_space = i + len;
        }
        one(self, Token::Text, len)
    }

    /// The `\\` at `at`, together with the blanks from `start` to it and those after it, which
    /// don't show.
    fn line_break(&mut self, start: usize, at: usize) -> Option<usize> {
        let rest = self.s[at..].strip_prefix(r"\\")?;
        if !matches!(syntax::backslash_at(&self.s[at..]), Backslash::Break) {
            return None;
        }
        let after = rest.trim_start_matches(BLANK);
        let end = if after.starts_with('\n') {
            at + 2
        } else {
            self.s.len() - after.len()
        };
        self.last_space = end;
        self.push(Token::Leaf(Leaf::LineBreak), start..end);
        Some(end)
    }

    fn delimiter(&mut self, phrase: Phrase, prev: Option<char>, next: Option<char>) -> Token<'s> {
        let opens = !is_alnum(prev) && !is_space(next);
        let closes = !is_space(prev) && !is_alnum(next);
        self.note(phrase, opens, closes);
        Token::Delimiter {
            phrase,
            opens,
            closes,
        }
    }

    fn note(&mut self, phrase: Phrase, opens: bool, closes: bool) {
        let open = &mut self.phrases[phrase as usize];
        *open = if *open { !closes } else { opens };
    }

    fn brace(&mut self, i: usize, prev: Option<char>) -> Option<usize> {
        let s = self.s;
        let rest = &s[i..];
        if rest.starts_with("{{") {
            let start = syntax::code_start(rest, prev)?;
            if i < self.no_code_before {
                return None;
            }
            return match syntax::code_end(s, i + start, None) {
                Ok((content_end, end)) => {
                    let content = &s[i + start..content_end];
                    if content.is_empty() {
                        return None;
                    }
                    let code = Leaf::Code(syntax::unescape_code(content));
                    Some(self.verbatim(code, i, end))
                }
                Err(at) => {
                    self.no_code_before = at;
                    None
                }
            };
        }
        let forced = if rest.starts_with("{??}") {
            Some((Phrase::Citation, 4))
        } else if rest.as_bytes().get(2) == Some(&b'}') {
            Phrase::from_byte(rest.as_bytes()[1]).map(|p| (p, 3))
        } else {
            None
        };
        if let Some((phrase, len)) = forced {
            self.note(phrase, true, true);
            let token = Token::Delimiter {
                phrase,
                opens: true,
                closes: true,
            };
            self.push(token, i..i + len);
            return Some(i + len);
        }
        // As in `{{toc}`, where the first brace is text.
        if s[..i].ends_with('{') && !s[..i].ends_with(r"\{") {
            return None;
        }
        let tag = syntax::tag_at(rest)?;
        let end = i + tag.len;
        match (tag.name, tag.params) {
            ("color", None) => self.close_color(i, end),
            ("color", Some(value)) => {
                self.tokens.push((Token::Text, i..end));
                self.colors.push((self.tokens.len() - 1, value));
            }
            (name, params) if name.eq_ignore_ascii_case("anchor") => {
                let name = params.filter(|p| !p.trim().is_empty())?;
                let anchor = Leaf::Anchor(syntax::unescape_value(name));
                return Some(self.verbatim(anchor, i, end));
            }
            (name, _) if syntax::is_block_macro(name) => return None,
            _ => {
                let end = self.html_end(i, &tag).unwrap_or(end);
                if syntax::is_html(tag.name) {
                    self.last_html = end;
                }
                return Some(self.verbatim(Leaf::Macro, i, end));
            }
        }
        Some(end)
    }

    /// The end of the macro whose opening `tag` is at `i`, if it is `{html}` and is closed.
    fn html_end(&mut self, i: usize, tag: &Tag<'_>) -> Option<usize> {
        if !self.html || !syntax::is_html(tag.name) {
            return None;
        }
        let closer = tag.closer();
        if self.no_closer.contains(&closer) {
            return None;
        }
        let from = i + tag.len;
        let len = syntax::find_closer(&self.s[from..], &closer);
        if len.is_none() {
            self.no_closer.push(closer);
        }
        Some(from + len?)
    }

    /// Push a leaf for source in which nothing else is markup.
    fn verbatim(&mut self, leaf: Leaf<'s>, start: usize, end: usize) -> usize {
        if self.s[start..end].contains(char::is_whitespace) {
            self.last_space = end;
        }
        self.push(Token::Leaf(leaf), start..end);
        end
    }

    fn close_color(&mut self, start: usize, end: usize) {
        let Some((open, value)) = self.colors.pop() else {
            self.tokens.push((Token::Leaf(Leaf::Macro), start..end));
            return;
        };
        // A link can't start inside the color and end outside it.
        while self.brackets.last().is_some_and(|&t| t > open) {
            self.brackets.pop();
        }
        self.tokens[open].0 = Token::Open(Open::Color(syntax::unescape_value(value)));
        self.tokens
            .push((Token::Close(Construct::Color), start..end));
    }

    fn image(&mut self, i: usize) -> Option<usize> {
        match syntax::image_at(&self.s[i..]) {
            Ok((source, attributes, len)) => {
                // An image can't reach out of the brackets around it.
                if !self.brackets.is_empty() && self.s[i..i + len].contains(']') {
                    return None;
                }
                let image = Leaf::Image {
                    url: syntax::unescape_value(source),
                    attributes: attributes
                        .map(syntax::parse_image_attributes)
                        .unwrap_or_default(),
                };
                self.push(Token::Leaf(image), i..i + len);
                Some(i + len)
            }
            Err(none_left) => {
                if none_left {
                    let line = self.s[i..].find('\n').unwrap_or(self.s.len() - i);
                    self.no_bang_before = i + line;
                }
                None
            }
        }
    }

    /// Turn the tokens from the `[` at token `open` into a link if the source up to the `]` at
    /// `end` is one.
    fn link(&mut self, open: usize, end: usize) -> bool {
        let s = self.s;
        let start = self.tokens[open].1.start;
        let is_target = |from: usize, to: usize| {
            syntax::is_target_prefix(&s[from..to])
                && self.last_html <= from
                && (self.last_space <= from || !s[from..to].starts_with(['#', '~']))
        };
        let first = self.pipes.partition_point(|&p| p < open);
        let pipes = &self.pipes[first..];
        let after = |p: usize| self.tokens[p].1.end;

        // The token of the `|` before the target, the target, and the title.
        let (pipe, target, title) = match *pipes {
            [] if is_target(start + 1, end) => (None, start + 1..end, None),
            [.., p, q] if is_target(after(p), after(q) - 1) => {
                (Some(p), after(p)..after(q) - 1, Some(after(q)..end))
            }
            [.., p] if is_target(after(p), end) => (Some(p), after(p)..end, None),
            _ => return false,
        };
        let url = syntax::unescape_value(&s[target.clone()]);
        let has_alias =
            pipe.is_some_and(|p| !s[start + 1..self.tokens[p].1.start].trim().is_empty());
        let content = open + 1;

        if !has_alias {
            self.drop_from(open);
            if title.is_none()
                && let Some(name) = url.strip_prefix('~')
            {
                let mention = Leaf::Mention(Cow::Owned(name.to_string()));
                self.tokens.push((Token::Leaf(mention), start..end + 1));
                return true;
            }
            let skip = usize::from(url.starts_with('^'))
                + usize::from(url.starts_with("mailto:")) * "mailto:".len();
            let label = match &url {
                Cow::Borrowed(u) => Cow::Borrowed(&u[skip..]),
                Cow::Owned(u) => Cow::Owned(u[skip..].to_string()),
            };
            let link = Open::Link {
                url,
                title: title.map(|t| syntax::unescape_value(&s[t])),
                form: LinkForm::Bare,
            };
            self.tokens.push((Token::Open(link), start..start));
            let label_range = target.start + skip..target.end;
            self.tokens
                .push((Token::Leaf(Leaf::Text(label)), label_range));
            self.tokens
                .push((Token::Close(Construct::Link), target.end..end + 1));
            return true;
        }

        let pipe = pipe.unwrap_or(open);
        let close_start = self.tokens[pipe].1.start;
        self.drop_from(pipe);
        self.keep_colors(open);
        for (token, _) in &mut self.tokens[content..] {
            if matches!(token, Token::Autolink) {
                *token = Token::Text;
            }
        }
        self.tokens[open].0 = Token::Open(Open::Link {
            url,
            title: title.map(|t| syntax::unescape_value(&s[t])),
            form: LinkForm::Alias,
        });
        self.tokens
            .push((Token::Close(Construct::Link), close_start..end + 1));
        true
    }

    /// Forget the tokens from index `n`, because their source has been read another way.
    fn drop_from(&mut self, n: usize) {
        self.tokens.truncate(n);
        while self.colors.last().is_some_and(|c| c.0 >= n) {
            self.colors.pop();
        }
    }
}

fn pair_phrases(tokens: &mut [(Token<'_>, Range<usize>)]) {
    let mut open: [Vec<usize>; PHRASES] = Default::default();
    // Links and colors open around the current token. A phrase can't cross their edges.
    let mut scopes: Vec<usize> = Vec::new();
    let close_after = |open: &mut [Vec<usize>; PHRASES], limit: usize| {
        for stack in open {
            while stack.last().is_some_and(|&t| t > limit) {
                stack.pop();
            }
        }
    };
    for i in 0..tokens.len() {
        match tokens[i].0 {
            Token::Newline => open.iter_mut().for_each(Vec::clear),
            Token::Open(_) => scopes.push(i),
            Token::Close(_) => {
                if let Some(scope) = scopes.pop() {
                    close_after(&mut open, scope);
                }
            }
            Token::Delimiter {
                phrase,
                opens,
                closes,
            } => {
                let opener = open[phrase as usize]
                    .last()
                    .copied()
                    .filter(|&t| closes && t + 1 < i && scopes.last().is_none_or(|&s| t > s));
                if let Some(t) = opener {
                    open[phrase as usize].pop();
                    close_after(&mut open, t);
                    tokens[t].0 = Token::Open(Open::Phrase(phrase));
                    tokens[i].0 = Token::Close(Construct::Phrase(phrase));
                } else if opens {
                    open[phrase as usize].push(i);
                }
            }
            _ => {}
        }
    }
}

/// A run of text being merged.
struct Run<'s> {
    s: &'s str,
    base: usize,
    range: Range<usize>,
    /// Set once the text differs from its source.
    owned: Option<String>,
}

impl<'s> Run<'s> {
    fn add(&mut self, text: &str, is_source: bool, range: Range<usize>) {
        if self.range.is_empty() {
            self.range = range.start..range.start;
        }
        if !is_source && self.owned.is_none() {
            self.owned = Some(self.s[self.range.clone()].to_string());
        }
        if let Some(owned) = &mut self.owned {
            owned.push_str(text);
        }
        self.range.end = range.end;
    }

    fn flush(&mut self, sink: &mut impl Sink<'s>) {
        if self.range.is_empty() {
            return;
        }
        let range = std::mem::take(&mut self.range);
        let text = match self.owned.take() {
            Some(text) => Cow::Owned(text),
            None => Cow::Borrowed(&self.s[range.clone()]),
        };
        let span = Span::new(self.base + range.start, self.base + range.end);
        sink.text(text, span);
    }
}

fn emit<'s>(
    s: &'s str,
    base: usize,
    tokens: Vec<(Token<'s>, Range<usize>)>,
    sink: &mut impl Sink<'s>,
) {
    let mut run = Run {
        s,
        base,
        range: 0..0,
        owned: None,
    };
    // Start of each open construct, or `None` for one that is kept as text.
    let mut open: Vec<Option<usize>> = Vec::new();
    for (token, range) in tokens {
        let source = &s[range.clone()];
        let span = Span::new(base + range.start, base + range.end);
        match token {
            Token::Text | Token::Delimiter { .. } => run.add(source, true, range),
            Token::Literal(text) => run.add(text, false, range),
            Token::Newline => {
                run.flush(sink);
                sink.newline(span);
            }
            Token::Leaf(leaf) => {
                run.flush(sink);
                match leaf {
                    Leaf::Text(text) => sink.text(text, span),
                    Leaf::Code(content) => sink.code(content, span),
                    Leaf::Image { url, attributes } => sink.image(url, attributes, span),
                    Leaf::Mention(name) => sink.mention(name, span),
                    Leaf::Anchor(name) => sink.anchor(name, span),
                    Leaf::LineBreak => sink.line_break(span),
                    Leaf::EnDash => sink.en_dash(span),
                    Leaf::EmDash => sink.em_dash(span),
                    Leaf::Emoticon => sink.emoticon(source, span),
                    Leaf::Entity => sink.entity(source, span),
                    Leaf::Macro => {
                        if source == "{color}" || source.starts_with("{color:") {
                            sink.diagnostic(unmatched_color(span));
                        }
                        sink.raw_macro(source, span);
                    }
                }
            }
            Token::Autolink => {
                run.flush(sink);
                sink.start_link(Cow::Borrowed(source), None, LinkForm::Auto, span.start);
                sink.text(Cow::Borrowed(source), span);
                sink.end(Construct::Link, span);
            }
            Token::Open(construct) => {
                if open.len() >= MAX_DEPTH {
                    sink.diagnostic(too_deep(span.start));
                    open.push(None);
                    run.add(source, true, range);
                } else {
                    run.flush(sink);
                    open.push(Some(span.start));
                    match construct {
                        Open::Phrase(phrase) => sink.start_phrase(phrase, span.start),
                        Open::Link { url, title, form } => {
                            sink.start_link(url, title, form, span.start);
                        }
                        Open::Color(color) => sink.start_color(color, span.start),
                    }
                }
            }
            Token::Close(construct) => match open.pop().flatten() {
                Some(start) => {
                    run.flush(sink);
                    sink.end(construct, Span::new(start, span.end));
                }
                None => run.add(source, true, range),
            },
        }
    }
    run.flush(sink);
}

fn unmatched_color(span: Span) -> Diagnostic {
    Diagnostic::new(Severity::Warning, "color tag has no match in its paragraph")
        .with_span(span)
        .with_code("jira::unmatched-color")
}

#[cfg(all(test, feature = "reader-ast"))]
mod tests {
    use crate::{Block, Inline, LinkForm, parse_str};

    fn inlines(s: &str) -> Vec<Inline> {
        match parse_str(s).0.strip_spans().blocks.pop() {
            Some(Block::Paragraph { inlines, .. }) => inlines,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn literal_text() {
        for (s, expected) in [
            (r"C:\.git", r"C:\.git"),
            (r#"\$HOME \" \/"#, r#"\$HOME \" \/"#),
            (r"\*a\* \{b} \@", "*a* {b} @"),
            (r"\\server\share", r"\\server\share"),
            (r"\\\*", r"\\\*"),
            ("H~2~O mc^2^", "H~2~O mc^2^"),
            ("h1&#46; x", "h1. x"),
            ("[0] a[1]", "[0] a[1]"),
        ] {
            assert!(
                matches!(&inlines(s)[..], [Inline::Text(t, _)] if t == expected),
                "{s:?}: {:?}",
                inlines(s)
            );
        }
    }

    #[test]
    fn line_breaks() {
        for s in [r"a\\b", r"a\\ b\c", r"a \\b", r"a\\\*b"] {
            let has_break = inlines(s).iter().any(|i| matches!(i, Inline::LineBreak(_)));
            assert_eq!(has_break, s != r"a\\\*b", "{s:?}");
        }
    }

    #[test]
    fn nothing_is_markup_in_monospaced_text() {
        let list = inlines(r"{{*args* [a|http://b] \} &lt; C:\d}}");
        assert!(
            matches!(&list[..], [Inline::Code(s, _)] if s == r"*args* [a|http://b] } < C:\d"),
            "{list:?}"
        );
    }

    #[test]
    fn url_ends() {
        for (s, expected) in [
            ("https://a.b/x_", "https://a.b/x_"),
            ("https://a.b/x-~.", "https://a.b/x-~"),
            ("https://a.b/x?!", "https://a.b/x"),
            ("(https://a.b/x)", "https://a.b/x"),
            ("https://a.b/x_(y)", "https://a.b/x_(y)"),
        ] {
            let found = inlines(s).into_iter().find_map(|i| match i {
                Inline::Link { url, form, .. } if form == LinkForm::Auto => Some(url),
                _ => None,
            });
            assert_eq!(found.as_deref(), Some(expected), "{s:?}");
        }
        assert!(matches!(
            &inlines("_https://a.b_")[..],
            [Inline::Italic(..)]
        ));
    }

    #[test]
    fn only_html_has_a_verbatim_body() {
        let list = inlines("Replace {id} with *the id* in {id}");
        assert!(
            matches!(
                &list[..],
                [Inline::Text(..), Inline::Macro(a, _), Inline::Text(..), Inline::Bold(..),
                 Inline::Text(..), Inline::Macro(b, _)] if a == "{id}" && b == "{id}"
            ),
            "{list:?}"
        );
        let list = inlines("{html}*a* \\{html} {HTML}{html}*b*");
        assert!(
            matches!(&list[..], [Inline::Macro(m, _), Inline::Bold(..)] if m.ends_with("{HTML}{html}")),
            "{list:?}"
        );
    }

    #[test]
    fn emoticons() {
        for s in [":)", ":-)", ":-(", ":-P", ":p", ":-p", ":-D", ";-)", "(/)"] {
            assert!(
                matches!(&inlines(s)[..], [Inline::Emoticon(e, _)] if e == s),
                "{s}"
            );
        }
    }
}
