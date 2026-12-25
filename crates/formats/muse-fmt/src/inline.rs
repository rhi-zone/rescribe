//! The inline parser: one pass over a paragraph (or heading, cell, ...) with a
//! stack of open markup.
//!
//! Punctuation and tags share the stack. A closer closes the nearest opener it
//! matches, and the openers in between become text, so markup never overlaps.

use std::borrow::Cow;

use crate::ast::{MarkupSyntax, Span, SpanKind};
use crate::machine::{Lines, MAX_NESTING, Window, evaluated, warn};
use crate::scan::*;
use crate::sink::Sink;

/// Where `#name` at the start of a line is an anchor.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Anchors {
    Nowhere,
    EachLine,
    AfterFirstLine,
}

/// The text to parse, and where its lines are in the input.
pub(crate) struct Source<'a> {
    window: Window<'a>,
    text: Cow<'a, [u8]>,
    /// Position in `text` and in the input of each run of unmodified source.
    runs: Vec<(usize, usize)>,
}

impl<'a> Source<'a> {
    pub fn line(window: Window<'a>, start: usize, end: usize) -> Self {
        Source {
            window,
            text: Cow::Borrowed(window.get(start, end)),
            runs: vec![(0, start)],
        }
    }

    pub fn lines(window: Window<'a>, lines: Lines) -> Self {
        if let [(start, end)] = lines.0[..] {
            return Self::line(window, start, end);
        }
        let mut text = Vec::new();
        let mut runs = Vec::with_capacity(lines.0.len());
        for (start, end) in lines.0 {
            if !runs.is_empty() {
                text.push(b'\n');
            }
            runs.push((text.len(), start));
            text.extend_from_slice(window.get(start, end));
        }
        Source {
            window,
            text: Cow::Owned(text),
            runs,
        }
    }

    fn run_at(&self, p: usize) -> (usize, usize) {
        self.runs[self.runs.partition_point(|r| r.0 <= p).max(1) - 1]
    }

    /// The input span of a non-empty range of the text.
    fn span(&self, start: usize, end: usize) -> Span {
        let last = end.saturating_sub(1).max(start);
        let (at, input) = self.run_at(last);
        Span::new(self.input(start), input + (end - at.min(end)))
    }

    fn input(&self, p: usize) -> usize {
        let (at, input) = self.run_at(p);
        input + (p - at)
    }

    /// Text without line breaks.
    fn str(&self, start: usize, end: usize) -> Cow<'a, str> {
        if start == end {
            return Cow::Borrowed("");
        }
        let from = self.input(start);
        self.window.str(from, from + (end - start))
    }

    /// The input itself, including the indentation of further lines.
    fn raw(&self, start: usize, end: usize) -> Cow<'a, str> {
        let span = self.span(start, end);
        self.window.str(span.start, span.end)
    }

    /// Text in which line breaks become spaces.
    fn joined(&self, start: usize, end: usize) -> Cow<'a, str> {
        if self.text[start..end].contains(&b'\n') {
            let s = String::from_utf8_lossy(&self.text[start..end]);
            Cow::Owned(s.replace('\n', " "))
        } else {
            self.str(start, end)
        }
    }
}

#[derive(Clone)]
enum Markup<'a> {
    Italic(MarkupSyntax),
    Bold(MarkupSyntax),
    /// `***`
    BoldItalic,
    Underline,
    Superscript,
    Subscript,
    Strikethrough,
    Span(SpanKind),
    Link(Cow<'a, str>),
    Image(Cow<'a, str>, Option<Cow<'a, str>>),
}

impl<'a> Markup<'a> {
    fn from_tag(tag: &Tag<'_>) -> Option<Self> {
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        if tag.is_language {
            return Some(Markup::Span(SpanKind::Language(text(tag.name))));
        }
        if tag.name == b"class" {
            let name = tag.only_attr("name").ok()?;
            if name.is_none() && !tag.close {
                return None;
            }
            return Some(Markup::Span(SpanKind::Class(text(name.unwrap_or(b"")))));
        }
        if !tag.attrs.is_empty() {
            return None;
        }
        Some(match tag.name {
            b"em" => Markup::Italic(MarkupSyntax::Tag),
            b"strong" => Markup::Bold(MarkupSyntax::Tag),
            b"sup" => Markup::Superscript,
            b"sub" => Markup::Subscript,
            b"del" | b"strike" => Markup::Strikethrough,
            b"sc" => Markup::Span(SpanKind::SmallCaps),
            b"sf" => Markup::Span(SpanKind::SansSerif),
            _ => return None,
        })
    }

    fn closed_by(&self, closer: &Markup<'_>) -> bool {
        match (self, closer) {
            (Markup::Italic(a), Markup::Italic(b)) | (Markup::Bold(a), Markup::Bold(b)) => a == b,
            (Markup::Span(SpanKind::Class(_)), Markup::Span(SpanKind::Class(_))) => true,
            (Markup::Span(a), Markup::Span(b)) => a == b,
            _ => std::mem::discriminant(self) == std::mem::discriminant(closer),
        }
    }

    fn is_link(&self) -> bool {
        matches!(self, Markup::Link(_) | Markup::Image(..))
    }
}

/// Markup without markup in it.
enum Leaf<'a> {
    SoftBreak,
    NonBreakingSpace,
    LineBreak,
    Code(Cow<'a, str>, MarkupSyntax),
    FootnoteRef(Cow<'a, str>, bool),
    Anchor(Cow<'a, str>),
    Ruby(Cow<'a, str>, Cow<'a, str>),
    Math(Cow<'a, str>),
    Literal(Option<String>, bool, Cow<'a, str>),
    Cite(Option<String>, Cow<'a, str>),
    Evaluated(Cow<'a, str>),
}

impl<'a> Leaf<'a> {
    fn send(self, span: Span, sink: &mut impl Sink<'a>) {
        match self {
            Leaf::SoftBreak => sink.soft_break(span),
            Leaf::NonBreakingSpace => sink.no_break_space(span),
            Leaf::LineBreak => sink.line_break(span),
            Leaf::Code(content, syntax) => sink.code(content, syntax, span),
            Leaf::FootnoteRef(label, secondary) => sink.footnote_ref(label, secondary, span),
            Leaf::Anchor(name) => sink.anchor(name, span),
            Leaf::Ruby(base, text) => sink.ruby(base, text, span),
            Leaf::Math(content) => sink.math(content, span),
            Leaf::Literal(style, exact, content) => sink.literal(style, exact, content, span),
            Leaf::Cite(kind, content) => sink.cite(kind, content, span),
            Leaf::Evaluated(source) => {
                sink.diagnostic(evaluated(span));
                sink.evaluated(source, span);
            }
        }
    }
}

enum Token<'a> {
    /// A range of the text.
    Text,
    /// The content of a `<verbatim>`, whose range excludes the tags.
    Verbatim(usize, usize),
    Leaf(Leaf<'a>),
    /// Markup that nothing has closed yet. Text if nothing does.
    Pending(Markup<'a>),
    Open(Markup<'a>),
    /// Closes the markup that starts at this position of the text.
    Close(Markup<'a>, usize),
}

struct Parser<'s, 'a> {
    source: &'s Source<'a>,
    t: &'s [u8],
    closers: Closers<'s>,
    tokens: Vec<(Token<'a>, usize, usize)>,
    /// Indices of pending tokens.
    open: Vec<usize>,
    /// End of the text already in `tokens`.
    done: usize,
    /// Whether a link is among the open markup.
    in_link: bool,
}

/// Parse inline markup.
pub(crate) fn parse<'a>(source: &Source<'a>, anchors: Anchors, sink: &mut impl Sink<'a>) {
    let t = &source.text[..];
    let mut p = Parser {
        source,
        t,
        closers: Closers::new(t),
        tokens: Vec::new(),
        open: Vec::new(),
        done: 0,
        in_link: false,
    };
    let mut i = 0;
    while i < t.len() {
        i = match t[i] {
            b'#' if match i {
                0 => anchors == Anchors::EachLine,
                _ => anchors != Anchors::Nowhere && t[i - 1] == b'\n',
            } =>
            {
                p.anchor(i)
            }
            b'\n' => p.leaf(Leaf::SoftBreak, i, i + 1),
            b'*' => p.stars(i),
            b'_' => p.underscore(i),
            b'=' => p.code(i),
            b'~' if t[i..].starts_with(b"~~") => p.leaf(Leaf::NonBreakingSpace, i, i + 2),
            b'[' | b'{' => p.bracket(i),
            b']' if p.in_link && t[i..].starts_with(b"]]") => p.link_end(i),
            b'<' => p.tag(i, sink),
            b'>' if t[i..].starts_with(b">>>") => {
                p.direction(SpanKind::RightToLeft, SpanKind::LeftToRight, i)
            }
            _ => i + 1,
        };
    }
    p.text_until(t.len());
    p.send(sink);
}

impl<'s, 'a> Parser<'s, 'a> {
    fn text_until(&mut self, end: usize) {
        if self.done < end {
            self.tokens.push((Token::Text, self.done, end));
            self.done = end;
        }
    }

    fn token(&mut self, token: Token<'a>, start: usize, end: usize) -> usize {
        self.text_until(start);
        self.tokens.push((token, start, end));
        self.done = end;
        end
    }

    fn leaf(&mut self, leaf: Leaf<'a>, start: usize, end: usize) -> usize {
        self.token(Token::Leaf(leaf), start, end)
    }

    fn open(&mut self, markup: Markup<'a>, start: usize, end: usize) -> usize {
        if self.open.len() == MAX_NESTING {
            self.open.remove(0);
            self.find_link();
        }
        self.token(Token::Pending(markup), start, end);
        self.open.push(self.tokens.len() - 1);
        end
    }

    fn find_link(&mut self) {
        self.in_link = self
            .open
            .iter()
            .any(|&i| matches!(&self.tokens[i].0, Token::Pending(m) if m.is_link()));
    }

    /// Close the nearest matching open markup. Markup outside a link can't be
    /// closed inside it.
    fn close(&mut self, closer: &Markup<'_>, start: usize, end: usize) -> bool {
        for at in (0..self.open.len()).rev() {
            let token = self.open[at];
            let (Token::Pending(markup), open_start, _) = &self.tokens[token] else {
                continue;
            };
            if markup.closed_by(closer) {
                let (markup, open_start) = (markup.clone(), *open_start);
                self.open.truncate(at);
                self.tokens[token].0 = Token::Open(markup.clone());
                self.token(Token::Close(markup, open_start), start, end);
                self.find_link();
                return true;
            }
            if markup.is_link() {
                return false;
            }
        }
        false
    }

    fn anchor(&mut self, i: usize) -> usize {
        let Some(end) = anchor_name(self.t, i + 1) else {
            return i + 1;
        };
        let name = self.source.str(i + 1, end);
        self.leaf(Leaf::Anchor(name), i, end);
        self.done = skip_space(self.t, end);
        self.done
    }

    /// Handle punctuation that opens markup before a word and closes it after.
    fn flanked(&mut self, markup: Markup<'a>, i: usize, end: usize) -> usize {
        let can_close = !is_gap(i.checked_sub(1).map(|p| &self.t[p])) && !alnum_at(self.t, end);
        if can_close && self.close(&markup, i, end) {
            return end;
        }
        if !alnum_before(self.t, i) && !is_gap(self.t.get(end)) {
            return self.open(markup, i, end);
        }
        end
    }

    fn stars(&mut self, i: usize) -> usize {
        let syntax = MarkupSyntax::Punctuation;
        let len = run(self.t, i, b'*');
        let markup = match len {
            1 => Markup::Italic(syntax),
            2 => Markup::Bold(syntax),
            3 => Markup::BoldItalic,
            _ => return i + len,
        };
        self.flanked(markup, i, i + len)
    }

    fn underscore(&mut self, i: usize) -> usize {
        match run(self.t, i, b'_') {
            1 => self.flanked(Markup::Underline, i, i + 1),
            len => i + len,
        }
    }

    fn code(&mut self, i: usize) -> usize {
        let Some(close) = self.closers.code_end(i) else {
            return i + 1;
        };
        let content = self.source.joined(i + 1, close);
        self.leaf(Leaf::Code(content, MarkupSyntax::Punctuation), i, close + 1)
    }

    fn bracket(&mut self, i: usize) -> usize {
        if let Some((target, close)) = self.closers.link(i) {
            if self.in_link {
                // Links don't nest, so the link before this one wasn't one.
                let link = self
                    .open
                    .iter()
                    .position(|&t| matches!(&self.tokens[t].0, Token::Pending(m) if m.is_link()));
                if let Some(link) = link {
                    self.open.remove(link);
                }
                self.in_link = false;
            }
            return self.link(i, target, close);
        }
        if !self.in_link
            && let Some(end) = note_marker(self.t, i)
        {
            let label = self.source.str(i + 1, end - 1);
            return self.leaf(Leaf::FootnoteRef(label, self.t[i] == b'{'), i, end);
        }
        i + 1
    }

    fn link(&mut self, i: usize, target_end: usize, close: usize) -> usize {
        let target = self.source.str(i + 2, target_end);
        let markup = match image_target(&target) {
            Some((src, options)) => {
                let src_end = i + 2 + src.len();
                let options = options.map(|o| Cow::Owned(o.to_owned()));
                Markup::Image(self.source.str(i + 2, src_end), options)
            }
            None if target.len() > 4 && target.starts_with("URL:") => {
                Markup::Link(self.source.str(i + 6, target_end))
            }
            None => Markup::Link(target),
        };
        if close == target_end {
            let end = close + 2;
            self.token(Token::Open(markup.clone()), i, end);
            self.tokens.push((Token::Close(markup, i), i, end));
            return end;
        }
        let description = &self.t[target_end + 2..close];
        if matches!(markup, Markup::Link(_))
            && !description.iter().any(|b| b" <[]\n\t\r".contains(b))
            && has_image_name(description)
        {
            // "Links to images may be used in either the target or the
            // description, or both."
            let src = self.source.str(target_end + 2, close);
            let image = Markup::Image(src, None);
            self.token(Token::Open(markup.clone()), i, target_end + 2);
            self.token(Token::Open(image.clone()), target_end + 2, close);
            self.tokens
                .push((Token::Close(image, target_end + 2), close, close));
            return self.token(Token::Close(markup, i), close, close + 2);
        }
        self.open(markup, i, target_end + 2);
        self.in_link = true;
        target_end + 2
    }

    fn link_end(&mut self, i: usize) -> usize {
        let link = self.open.iter().find_map(|&t| match &self.tokens[t].0 {
            Token::Pending(m) if m.is_link() => Some(m.clone()),
            _ => None,
        });
        match link {
            Some(link) if self.close(&link, i, i + 2) => i + 2,
            _ => i + 1,
        }
    }

    fn direction(&mut self, closes: SpanKind, opens: SpanKind, i: usize) -> usize {
        if self.close(&Markup::Span(closes), i, i + 3) {
            return i + 3;
        }
        self.open(Markup::Span(opens), i, i + 3)
    }

    fn tag(&mut self, i: usize, sink: &mut impl Sink<'a>) -> usize {
        if self.t[i..].starts_with(b"<<<") {
            return self.direction(SpanKind::LeftToRight, SpanKind::RightToLeft, i);
        }
        if let Some((kind, tag, close, end)) = self.closers.raw(i) {
            return self.raw(kind, &tag, i, close, end);
        }
        let Some(tag) = tag_at(self.t, i) else {
            return i + 1;
        };
        if tag.name == b"br" && !tag.close && tag.plain() {
            return self.leaf(Leaf::LineBreak, i, tag.end);
        }
        if let Some(markup) = Markup::from_tag(&tag) {
            if !tag.close {
                return self.open(markup, i, tag.end);
            }
            if self.close(&markup, i, tag.end) {
                return tag.end;
            }
            sink.diagnostic(warn(
                "muse::unmatched-tag",
                self.source.span(i, tag.end),
                "closing tag doesn't match an open one; kept as text",
            ));
        } else if !tag.close {
            match tag.name {
                b"contents" => return self.source_leaf(i, tag.end),
                b"include" if tag.attrs.iter().any(|a| a.0 == b"file") => {
                    return self.source_leaf(i, tag.end);
                }
                name if could_be_tag(self.t, i) && name != b"include" => sink.diagnostic(warn(
                    "muse::text-tag",
                    self.source.span(i, tag.end),
                    "tag is unclosed, misplaced or has unknown attributes; kept as text",
                )),
                _ => {}
            }
        }
        tag.end
    }

    fn source_leaf(&mut self, start: usize, end: usize) -> usize {
        let source = self.source.raw(start, end);
        self.leaf(Leaf::Evaluated(source), start, end)
    }

    fn raw(&mut self, kind: Raw, tag: &Tag<'_>, i: usize, close: usize, end: usize) -> usize {
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        let start = tag.end;
        let content = |start, end| self.source.joined(start, end);
        let leaf = match kind {
            Raw::Verbatim => return self.token(Token::Verbatim(start, close), i, end),
            Raw::Evaluated => return self.source_leaf(i, end),
            Raw::Code => Leaf::Code(content(start, close), MarkupSyntax::Tag),
            Raw::Math => Leaf::Math(content(start, close)),
            Raw::Literal => {
                let (style, exact) = tag.literal_attrs().unwrap_or_default();
                Leaf::Literal(style.map(text), exact, content(start, close))
            }
            Raw::Cite => {
                let kind = tag.attrs.first().map(|a| text(a.1));
                Leaf::Cite(kind, content(start, close))
            }
            Raw::Ruby => {
                let bar = start
                    + self.t[start..close]
                        .iter()
                        .take_while(|&&b| b != b'|')
                        .count();
                Leaf::Ruby(content(start, bar), content(bar + 1, close))
            }
        };
        self.leaf(leaf, i, end)
    }

    fn send(self, sink: &mut impl Sink<'a>) {
        let source = self.source;
        let mut text = PendingText {
            source,
            content: None,
        };
        for (token, start, end) in self.tokens {
            match token {
                Token::Text => text.add((start, end), (start, end)),
                Token::Pending(_) => {
                    if start < end {
                        sink.diagnostic(warn(
                            "muse::unclosed-markup",
                            source.span(start, end),
                            "markup is never closed; kept as text",
                        ));
                    }
                    text.add((start, end), (start, end));
                }
                Token::Verbatim(from, to) => {
                    let mut from = from;
                    for (n, line) in self.t[from..to].split(|&b| b == b'\n').enumerate() {
                        if n > 0 {
                            text.flush(sink);
                            sink.soft_break(source.span(from - 1, from));
                        }
                        if !line.is_empty() {
                            text.add((from, from + line.len()), (start, end));
                        }
                        from += line.len() + 1;
                    }
                }
                Token::Leaf(leaf) => {
                    text.flush(sink);
                    leaf.send(source.span(start, end), sink);
                }
                Token::Open(markup) => {
                    text.flush(sink);
                    send_open(&markup, sink);
                }
                Token::Close(markup, from) => {
                    text.flush(sink);
                    send_close(markup, source.span(from, end), sink);
                }
            }
        }
        text.flush(sink);
    }
}

fn has_image_name(description: &[u8]) -> bool {
    std::str::from_utf8(description).is_ok_and(|s| image_target(s).is_some())
}

fn send_open<'a>(markup: &Markup<'a>, sink: &mut impl Sink<'a>) {
    match markup {
        Markup::Italic(syntax) => sink.start_italic(*syntax),
        Markup::Bold(syntax) => sink.start_bold(*syntax),
        Markup::BoldItalic => {
            sink.start_bold(MarkupSyntax::Punctuation);
            sink.start_italic(MarkupSyntax::Punctuation);
        }
        Markup::Underline => sink.start_underline(),
        Markup::Superscript => sink.start_superscript(),
        Markup::Subscript => sink.start_subscript(),
        Markup::Strikethrough => sink.start_strikethrough(),
        Markup::Span(kind) => sink.start_span(kind),
        Markup::Link(url) => sink.start_link(url),
        Markup::Image(src, options) => sink.start_image(src, options.as_ref()),
    }
}

fn send_close<'a>(markup: Markup<'a>, span: Span, sink: &mut impl Sink<'a>) {
    match markup {
        Markup::Italic(syntax) => sink.end_italic(syntax, span),
        Markup::Bold(syntax) => sink.end_bold(syntax, span),
        Markup::BoldItalic => {
            let inner = Span::new(span.start + 2, span.end - 2);
            sink.end_italic(MarkupSyntax::Punctuation, inner);
            sink.end_bold(MarkupSyntax::Punctuation, span);
        }
        Markup::Underline => sink.end_underline(span),
        Markup::Superscript => sink.end_superscript(span),
        Markup::Subscript => sink.end_subscript(span),
        Markup::Strikethrough => sink.end_strikethrough(span),
        Markup::Span(kind) => sink.end_span(kind, span),
        Markup::Link(url) => sink.end_link(url, span),
        Markup::Image(src, options) => sink.end_image(src, options, span),
    }
}

/// Joins adjacent text. Copies only when joining pieces that aren't next to
/// each other in the source.
struct PendingText<'s, 'a> {
    source: &'s Source<'a>,
    content: Option<Piece>,
}

struct Piece {
    /// Text that comes before `range`.
    before: String,
    range: (usize, usize),
    /// What the piece covers, including `<verbatim>` tags.
    covers: (usize, usize),
}

impl<'a> PendingText<'_, 'a> {
    fn add(&mut self, range: (usize, usize), covers: (usize, usize)) {
        match &mut self.content {
            None => {
                self.content = Some(Piece {
                    before: String::new(),
                    range,
                    covers,
                });
            }
            Some(piece) => {
                if piece.range.1 == range.0 {
                    piece.range.1 = range.1;
                } else {
                    let (start, end) = piece.range;
                    piece.before.push_str(&self.source.str(start, end));
                    piece.range = range;
                }
                piece.covers.1 = covers.1;
            }
        }
    }

    fn flush(&mut self, sink: &mut impl Sink<'a>) {
        let Some(piece) = self.content.take() else {
            return;
        };
        let last = self.source.str(piece.range.0, piece.range.1);
        let text = if piece.before.is_empty() {
            last
        } else {
            Cow::Owned(piece.before + &last)
        };
        if !text.is_empty() {
            let span = self.source.span(piece.covers.0, piece.covers.1);
            sink.text(text, span);
        }
    }
}
