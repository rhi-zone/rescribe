//! Finding MultiMarkdown's constructs in the inlines of CommonMark.
//!
//! CommonMark leaves brackets it can't resolve as text, so MultiMarkdown's inline
//! syntax shows up in the text of paragraphs, headings, table cells and terms.
//! [`Recognizer`] takes the inlines of one such leaf, matches its brackets and
//! carets, and reports what it finds to a [`Sink`]. The AST reader's sink makes
//! nodes, and that of the event stream makes events.

use std::borrow::Cow;

use rescribe_format_api::Span;

use crate::mask::Mask;
use crate::options::{HeadingStyle, NoteKind, ScriptStyle};

/// What the recognizer has to know about an inline that isn't text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Class {
    /// A soft or hard line break.
    Break,
    FootnoteReference,
    StartLink {
        autolink: bool,
    },
    EndLink,
    StartImage,
    EndImage,
    /// The start of anything else that has content.
    Start,
    End,
    Other,
}

impl Class {
    fn is_start(self) -> bool {
        matches!(
            self,
            Class::Start | Class::StartLink { .. } | Class::StartImage
        )
    }

    fn is_end(self) -> bool {
        matches!(self, Class::End | Class::EndLink | Class::EndImage)
    }
}

/// Receives what is found, in document order. Start methods get the span of the
/// whole construct.
pub(crate) trait Sink<'a> {
    /// An inline that passes through, or one end of it.
    type Node;

    fn node(&mut self, node: Self::Node, span: Span);
    /// Never called twice in a row.
    fn text(&mut self, text: Cow<'a, str>, span: Span);

    fn start_paragraph(&mut self, span: Span);
    fn end_paragraph(&mut self);
    fn start_heading(&mut self, level: u8, style: HeadingStyle, anchor: Option<String>, span: Span);
    fn end_heading(&mut self, level: u8);
    fn start_note_definition(&mut self, kind: NoteKind, label: String, span: Span);
    fn end_note_definition(&mut self);

    fn start_citation(&mut self, label: String, span: Span);
    fn end_citation(&mut self);
    fn start_note(&mut self, kind: NoteKind, span: Span);
    fn end_note(&mut self);
    fn start_cross_reference(&mut self, collapsed: bool, span: Span);
    fn end_cross_reference(&mut self);
    fn start_superscript(&mut self, style: ScriptStyle, span: Span);
    fn end_superscript(&mut self);
    fn start_subscript(&mut self, style: ScriptStyle, span: Span);
    fn end_subscript(&mut self);
}

pub(crate) struct Recognizer<'a, N> {
    mask: Mask,
    /// What spans refer to, after masking, if there are spans.
    source: Option<&'a [u8]>,
    /// The inlines of the open leaf.
    tokens: Vec<(Token<'a, N>, Span)>,
    /// Open links and images. Brackets in them are text.
    links: usize,
    images: usize,
    autolink: bool,
    /// Text of the leaf being resolved, to which more may be added.
    run: Option<(Cow<'a, str>, Span)>,
    /// What was last resolved can have a superscript or subscript.
    has_base: bool,
}

#[derive(Debug)]
enum Token<'a, N> {
    Node(N, Class),
    /// Text without special characters, still masked.
    Text(Cow<'a, str>),
    /// The text of an autolink.
    Autolink(Cow<'a, str>),
    Open,
    Close,
    Caret,
    Tilde,
    /// The colon of what may be a definition.
    Colon,
    /// Already resolved.
    Done,
}

/// What an already seen construct has decided for a later token.
#[derive(Clone, Copy)]
enum Plan {
    Undecided,
    Skip,
    End(Construct),
}

#[derive(Clone, Copy)]
enum Construct {
    Citation,
    Note,
    CrossReference,
    Superscript,
    Subscript,
}

/// A nesting level of emphasis, links and so on; brackets and carets only match
/// within one.
#[derive(Default)]
struct Level {
    opens: Vec<usize>,
    caret: Option<usize>,
    tilde: Option<usize>,
}

const NO_MATE: usize = usize::MAX;

/// The structure of a leaf.
struct Shape {
    /// The index of the token matching each opening one.
    mate: Vec<usize>,
    /// For these, element `i` counts tokens before token `i`.
    ///
    /// Tokens that can't be in a reference's text.
    brackets: Vec<usize>,
    /// Tokens that can't be in a label.
    markup: Vec<usize>,
    /// Tokens that aren't blank.
    visible: Vec<usize>,
}

impl Shape {
    fn none(counts: &[usize], from: usize, to: usize) -> bool {
        counts[from] == counts[to]
    }
}

struct Definition {
    /// The opening bracket.
    at: usize,
    kind: NoteKind,
    label: String,
    /// The token after the colon.
    content: usize,
}

impl<'a, N> Recognizer<'a, N> {
    pub fn new(mask: Mask, source: Option<&'a [u8]>) -> Self {
        Recognizer {
            mask,
            source,
            tokens: Vec::new(),
            links: 0,
            images: 0,
            autolink: false,
            run: None,
            has_base: false,
        }
    }

    /// Add an inline other than text to the leaf. Its strings are no longer
    /// masked.
    pub fn node(&mut self, node: N, class: Class, span: Span) {
        match class {
            Class::StartLink { autolink } => {
                self.links += 1;
                self.autolink = autolink;
            }
            Class::EndLink => {
                self.links -= 1;
                self.autolink = false;
            }
            Class::StartImage => self.images += 1,
            Class::EndImage => self.images -= 1,
            _ => {}
        }
        self.tokens.push((Token::Node(node, class), span));
    }

    /// Add text, still masked, to the leaf. It is split at special characters.
    pub fn text(&mut self, text: Cow<'a, str>, span: Span) {
        if self.autolink {
            self.tokens.push((Token::Autolink(text), span));
            return;
        }
        let brackets = self.links == 0 && self.images == 0;
        let scripts = self.images == 0;
        let mask = self.mask;
        // For a special character, what it stands for if it is a masked bracket.
        // Both have two bytes.
        let special = |bytes: &[u8]| match bytes[0] {
            b'[' | b']' if brackets => Some(None),
            b'^' | b'~' if scripts => Some(None),
            0xd5..=0xdc if brackets => {
                let c = std::str::from_utf8(bytes.get(..2)?).ok()?.chars().next()?;
                mask.bracket(c).map(Some)
            }
            _ => None,
        };
        let bytes = text.as_bytes();
        let found: Vec<_> = (0..bytes.len())
            .filter_map(|i| Some((i, special(&bytes[i..])?)))
            .collect();
        if found.is_empty() {
            self.tokens.push((Token::Text(text), span));
            return;
        }
        // Whatever resolves to a special character is masked, so those left
        // correspond one to one.
        let positions: Vec<usize> = match self.source.and_then(|s| s.get(span.start..span.end)) {
            Some(source) => (0..source.len())
                .filter(|&i| special(&source[i..]).is_some())
                .map(|i| span.start + i)
                .collect(),
            None => Vec::new(),
        };
        let exact = positions.len() == found.len();
        let mut start = 0;
        let mut span_start = span.start;
        for (n, (i, bracket)) in found.into_iter().enumerate() {
            let at = positions.get(n).copied().filter(|_| exact);
            if i > start {
                let span = at.map_or(span, |at| Span::new(span_start, at));
                self.tokens
                    .push((Token::Text(slice(&text, start, i)), span));
            }
            let (first, second) = match (bracket, bytes[i]) {
                (Some("]:"), _) => (Token::Close, Some(Token::Colon)),
                (Some(open), _) => (Token::Open, Some(Token::Text(Cow::Borrowed(&open[1..])))),
                (None, b'[') => (Token::Open, None),
                (None, b']') => (Token::Close, None),
                (None, b'^') => (Token::Caret, None),
                (None, _) => (Token::Tilde, None),
            };
            let len = 1 + usize::from(second.is_some());
            for (offset, token) in [Some(first), second].into_iter().flatten().enumerate() {
                let span = at.map_or(span, |at| Span::new(at + offset, at + offset + 1));
                self.tokens.push((token, span));
            }
            start = i + len;
            span_start = at.map_or(span_start, |at| at + len);
        }
        if start < text.len() {
            let rest = if exact {
                Span::new(span_start, span.end)
            } else {
                span
            };
            self.tokens
                .push((Token::Text(slice(&text, start, text.len())), rest));
        }
    }

    // ── Structure ────────────────────────────────────────────────────────────

    /// Match brackets and carets.
    fn shape(&self) -> Shape {
        let n = self.tokens.len();
        let mut shape = Shape {
            mate: vec![NO_MATE; n],
            brackets: Vec::with_capacity(n + 1),
            markup: Vec::with_capacity(n + 1),
            visible: Vec::with_capacity(n + 1),
        };
        let (mut brackets, mut markup, mut visible) = (0, 0, 0);
        let mut levels = vec![Level::default()];
        for (i, (token, _)) in self.tokens.iter().enumerate() {
            shape.brackets.push(brackets);
            shape.markup.push(markup);
            shape.visible.push(visible);
            let blank = match token {
                Token::Text(text) => text.trim().is_empty(),
                Token::Node(_, class) => *class == Class::Break,
                _ => false,
            };
            visible += usize::from(!blank);
            markup += usize::from(!matches!(
                token,
                Token::Text(_) | Token::Caret | Token::Tilde
            ));
            brackets += usize::from(matches!(
                token,
                Token::Open
                    | Token::Close
                    | Token::Node(
                        _,
                        Class::StartLink { .. } | Class::StartImage | Class::FootnoteReference
                    )
            ));

            if is_start(token) {
                levels.push(Level::default());
                continue;
            }
            if is_end(token) && levels.len() > 1 {
                levels.pop();
                continue;
            }
            let Some(level) = levels.last_mut() else {
                continue;
            };
            let script = match token {
                Token::Caret => &mut level.caret,
                Token::Tilde => &mut level.tilde,
                _ => {
                    let has_space =
                        blank || matches!(token, Token::Text(t) if t.contains(char::is_whitespace));
                    if has_space || matches!(token, Token::Open | Token::Close) {
                        level.caret = None;
                        level.tilde = None;
                    }
                    match token {
                        Token::Open => level.opens.push(i),
                        Token::Close => {
                            if let Some(open) = level.opens.pop() {
                                shape.mate[open] = i;
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
            };
            match script.take() {
                Some(open) if open + 1 < i => shape.mate[open] = i,
                _ => *script = Some(i),
            }
        }
        shape.brackets.push(brackets);
        shape.markup.push(markup);
        shape.visible.push(visible);
        shape
    }

    fn is(&self, i: usize, matches: impl Fn(&Token<'a, N>) -> bool) -> bool {
        self.tokens.get(i).is_some_and(|(token, _)| matches(token))
    }

    /// The text of tokens `from..to` if they have no markup.
    fn label(&self, shape: &Shape, from: usize, to: usize) -> Option<String> {
        if !Shape::none(&shape.markup, from, to) {
            return None;
        }
        let mut label = String::new();
        for (token, _) in &self.tokens[from..to] {
            match token {
                Token::Text(text) => {
                    label.push_str(&self.mask.restore(Cow::Borrowed(text), false));
                }
                Token::Caret => label.push('^'),
                Token::Tilde => label.push('~'),
                _ => {}
            }
        }
        Some(label)
    }

    /// The kind of note that the bracket at `open` starts.
    fn sigil(&self, open: usize) -> Option<NoteKind> {
        match self.tokens.get(open + 1) {
            Some((Token::Text(text), _)) => text.chars().next().and_then(NoteKind::from_sigil),
            _ => None,
        }
    }

    /// Whether the brackets can be a cross-reference: they hold something, no
    /// other brackets, and don't look like a footnote reference.
    fn is_reference(&self, shape: &Shape, open: usize, close: usize) -> bool {
        Shape::none(&shape.brackets, open + 1, close)
            && !Shape::none(&shape.visible, open + 1, close)
            && !self.is(open + 1, |t| matches!(t, Token::Caret))
    }

    /// Definitions start a line, and end at the next one that does.
    fn definitions(&self, shape: &Shape) -> Vec<Definition> {
        let mut found = Vec::new();
        // The furthest bracket or level end that something before `i` extends to.
        let mut covered = 0;
        let mut depth = 0usize;
        for i in 0..self.tokens.len() {
            let token = &self.tokens[i].0;
            if is_start(token) {
                depth += 1;
            } else if is_end(token) {
                depth = depth.saturating_sub(1);
            }
            let close = shape.mate[i];
            if close == NO_MATE {
                continue;
            }
            let starts_line =
                i == 0 || self.is(i - 1, |t| matches!(t, Token::Node(_, Class::Break)));
            if starts_line
                && depth == 0
                && covered <= i
                && self.is(close + 1, |t| matches!(t, Token::Colon))
                && let Some(kind) = self.sigil(i)
                && let Some(label) = self.label(shape, i + 1, close)
            {
                found.push(Definition {
                    at: i,
                    kind,
                    label: label[1..].to_string(),
                    content: close + 2,
                });
            }
            covered = covered.max(close);
        }
        found
    }

    /// A reference at the end of a heading is its label. Returns the label and
    /// where the rest of the heading ends.
    fn heading_label(&mut self, shape: &Shape) -> Option<(String, usize)> {
        let close = self.tokens.len().checked_sub(1)?;
        let open = (0..close)
            .rev()
            .find(|&i| shape.mate[i] == close || matches!(self.tokens[i].0, Token::Open))?;
        if shape.mate[open] != close
            || !self.is(close, |t| matches!(t, Token::Close))
            || self.sigil(open).is_some()
            || !self.is_reference(shape, open, close)
            || shape.visible[open] == 0
        {
            return None;
        }
        let label = self.label(shape, open + 1, close)?;
        if let (Token::Text(text), span) = &mut self.tokens[open - 1] {
            let len = text.trim_end().len();
            span.end = span.end.saturating_sub(text.len() - len).max(span.start);
            *text = slice(text, 0, len);
        }
        Some((label, open))
    }

    // ── Output ───────────────────────────────────────────────────────────────

    /// End a paragraph, which can turn out to hold note definitions.
    pub fn paragraph(&mut self, span: Span, sink: &mut impl Sink<'a, Node = N>) {
        let shape = self.shape();
        let definitions = self.definitions(&shape);
        if definitions.is_empty() {
            sink.start_paragraph(span);
            self.resolve(&shape, 0, self.tokens.len(), sink);
            sink.end_paragraph();
        } else {
            self.resolve_definitions(&shape, definitions, span, sink);
        }
        self.tokens.clear();
    }

    pub fn heading(
        &mut self,
        level: u8,
        style: HeadingStyle,
        span: Span,
        sink: &mut impl Sink<'a, Node = N>,
    ) {
        let shape = self.shape();
        let (anchor, end) = match self.heading_label(&shape) {
            Some((label, end)) => (Some(label), end),
            None => (None, self.tokens.len()),
        };
        sink.start_heading(level, style, anchor, span);
        self.resolve(&shape, 0, end, sink);
        sink.end_heading(level);
        self.tokens.clear();
    }

    /// End a leaf of another kind, whose start and end are left to the caller.
    pub fn inlines(&mut self, sink: &mut impl Sink<'a, Node = N>) {
        let shape = self.shape();
        self.resolve(&shape, 0, self.tokens.len(), sink);
        self.tokens.clear();
    }

    /// Report the pending text. Comes before every other call of the sink.
    fn flush(&mut self, sink: &mut impl Sink<'a, Node = N>) {
        if let Some((text, span)) = self.run.take() {
            sink.text(text, span);
        }
    }

    fn put_text(&mut self, text: Cow<'a, str>, span: Span) {
        let Some(last) = text.chars().next_back() else {
            return;
        };
        self.has_base = !last.is_whitespace() && !matches!(last, '^' | '~');
        let text = self.mask.restore(text, false);
        match &mut self.run {
            Some((run, run_span)) => {
                run.to_mut().push_str(&text);
                run_span.end = span.end;
            }
            None => self.run = Some((text, span)),
        }
    }

    fn end(&mut self, construct: Construct, sink: &mut impl Sink<'a, Node = N>) {
        self.flush(sink);
        self.has_base = true;
        match construct {
            Construct::Citation => sink.end_citation(),
            Construct::Note => sink.end_note(),
            Construct::CrossReference => sink.end_cross_reference(),
            Construct::Superscript => sink.end_superscript(),
            Construct::Subscript => sink.end_subscript(),
        }
    }

    /// Split a paragraph into what comes before the first definition, and the
    /// definitions.
    fn resolve_definitions(
        &mut self,
        shape: &Shape,
        definitions: Vec<Definition>,
        span: Span,
        sink: &mut impl Sink<'a, Node = N>,
    ) {
        let mut ends: Vec<usize> = definitions.iter().map(|d| d.at.saturating_sub(1)).collect();
        ends.push(self.tokens.len());
        let end_offset = |this: &Self, i: usize| match this.tokens.get(i) {
            Some((_, at_break)) => at_break.start,
            None => span.end,
        };
        if ends[0] > 0 {
            sink.start_paragraph(Span::new(span.start, end_offset(self, ends[0])));
            self.resolve(shape, 0, ends[0], sink);
            sink.end_paragraph();
        }
        for (definition, &end) in definitions.into_iter().zip(&ends[1..]) {
            let start = if definition.at == 0 {
                span.start
            } else {
                self.tokens[definition.at].1.start
            };
            let span = Span::new(start, end_offset(self, end));
            sink.start_note_definition(definition.kind, definition.label, span);
            if let Some((Token::Text(text), span)) = self.tokens.get_mut(definition.content) {
                let blank = text.len() - text.trim_start().len();
                *text = slice(text, blank, text.len());
                span.start = (span.start + blank).min(span.end);
            }
            self.resolve(shape, definition.content, end, sink);
            sink.end_note_definition();
        }
    }

    /// Resolve and report tokens `from..to`.
    fn resolve(
        &mut self,
        shape: &Shape,
        from: usize,
        to: usize,
        sink: &mut impl Sink<'a, Node = N>,
    ) {
        let mut plan = vec![Plan::Undecided; to.saturating_sub(from)];
        self.has_base = false;
        for i in from..to {
            let span = self.tokens[i].1;
            match plan[i - from] {
                Plan::Undecided => {}
                Plan::Skip => continue,
                Plan::End(construct) => {
                    self.end(construct, sink);
                    continue;
                }
            }
            let mate = Some(shape.mate[i]).filter(|&m| m < to);
            let token = std::mem::replace(&mut self.tokens[i].0, Token::Done);
            match token {
                Token::Done => {}
                Token::Node(node, class) => {
                    self.flush(sink);
                    self.has_base = class != Class::Break && !class.is_start();
                    sink.node(node, span);
                }
                Token::Autolink(text) => {
                    self.flush(sink);
                    sink.text(self.mask.restore(text, true), span);
                }
                Token::Text(text) => self.put_text(text, span),
                Token::Colon => self.put_text(":".into(), span),
                Token::Close => self.put_text("]".into(), span),
                Token::Open => {
                    let found = mate.and_then(|close| self.brackets(shape, i, close, to));
                    let Some(found) = found else {
                        self.put_text("[".into(), span);
                        // `[^1]` looks like a footnote reference.
                        self.has_base = false;
                        continue;
                    };
                    self.flush(sink);
                    self.has_base = false;
                    let close = shape.mate[i];
                    let span = Span::new(span.start, self.tokens[found.end].1.end);
                    let construct = match found.kind {
                        Bracketed::Citation { label } => {
                            sink.start_citation(label, span);
                            Construct::Citation
                        }
                        Bracketed::Note { kind } => {
                            sink.start_note(kind, span);
                            Construct::Note
                        }
                        Bracketed::CrossReference { collapsed } => {
                            sink.start_cross_reference(collapsed, span);
                            Construct::CrossReference
                        }
                    };
                    plan[close - from..=found.end - from].fill(Plan::Skip);
                    plan[close - from] = Plan::End(construct);
                }
                Token::Caret | Token::Tilde => {
                    let caret = matches!(token, Token::Caret);
                    let construct = if caret {
                        Construct::Superscript
                    } else {
                        Construct::Subscript
                    };
                    // Nothing has to precede a superscript that starts a leaf.
                    let has_base = self.has_base || caret && i == from;
                    let mut start = |this: &mut Self, style, end| {
                        this.flush(sink);
                        let span = Span::new(span.start, end);
                        if caret {
                            sink.start_superscript(style, span);
                        } else {
                            sink.start_subscript(style, span);
                        }
                    };
                    if let Some(close) = mate {
                        let end = self.tokens[close].1.end;
                        start(self, ScriptStyle::Delimited, end);
                        self.has_base = false;
                        plan[close - from] = Plan::End(construct);
                    } else if has_base
                        && i + 1 < to
                        && let Some((word, word_span)) = self.bare_script(i + 1)
                    {
                        start(self, ScriptStyle::Bare, word_span.end);
                        self.put_text(word, word_span);
                        self.end(construct, sink);
                    } else {
                        self.put_text(if caret { "^" } else { "~" }.into(), span);
                    }
                }
            }
        }
        self.flush(sink);
    }

    /// Take the word at the start of token `i`, which follows a caret or tilde.
    fn bare_script(&mut self, i: usize) -> Option<(Cow<'a, str>, Span)> {
        let (Token::Text(text), span) = &mut self.tokens[i] else {
            return None;
        };
        let len = text
            .find(|c: char| !c.is_alphanumeric())
            .unwrap_or(text.len());
        if len == 0 {
            return None;
        }
        let word = slice(text, 0, len);
        *text = slice(text, len, text.len());
        let end = (span.start + len).min(span.end);
        let word_span = Span::new(span.start, end);
        span.start = end;
        Some((word, word_span))
    }

    /// Decide what matching brackets are.
    fn brackets(&mut self, shape: &Shape, open: usize, close: usize, to: usize) -> Option<Found> {
        let sigil = self.sigil(open);
        let second = close + 1;
        if second < to
            && self.is(second, |t| matches!(t, Token::Open))
            && shape.mate[second] < to
            && sigil != Some(NoteKind::Citation)
        {
            let end = shape.mate[second];
            if self.sigil(second) == Some(NoteKind::Citation)
                && let Some(label) = self.label(shape, second + 1, end)
            {
                return Some(Found {
                    kind: Bracketed::Citation {
                        label: label[1..].to_string(),
                    },
                    end,
                });
            }
            if sigil.is_none() && end == second + 1 && self.is_reference(shape, open, close) {
                return Some(Found {
                    kind: Bracketed::CrossReference { collapsed: true },
                    end,
                });
            }
        }
        if let Some(kind) = sigil
            && let (Token::Text(text), span) = &mut self.tokens[open + 1]
            && (text.len() > 1 || close > open + 2)
        {
            *text = slice(text, 1, text.len());
            span.start = (span.start + 1).min(span.end);
            return Some(Found {
                kind: Bracketed::Note { kind },
                end: close,
            });
        }
        self.is_reference(shape, open, close).then_some(Found {
            kind: Bracketed::CrossReference { collapsed: false },
            end: close,
        })
    }
}

enum Bracketed {
    Citation { label: String },
    Note { kind: NoteKind },
    CrossReference { collapsed: bool },
}

struct Found {
    kind: Bracketed,
    /// The last token.
    end: usize,
}

fn slice<'a>(text: &Cow<'a, str>, from: usize, to: usize) -> Cow<'a, str> {
    match text {
        Cow::Borrowed(text) => Cow::Borrowed(&text[from..to]),
        Cow::Owned(text) => Cow::Owned(text[from..to].to_string()),
    }
}

fn is_start<N>(token: &Token<'_, N>) -> bool {
    matches!(token, Token::Node(_, class) if class.is_start())
}

fn is_end<N>(token: &Token<'_, N>) -> bool {
    matches!(token, Token::Node(_, class) if class.is_end())
}
