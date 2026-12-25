//! XML tokenizing and printing: everything here is independent of which
//! elements a format defines.
//!
//! The tokenizer recovers instead of failing. Markup that is not well-formed
//! (`<`, `<a b>`, an end tag that matches nothing, a comment that never ends)
//! is character data, reported with a [`Diagnostic`]. All scans resume where
//! they stopped and rejected markup is never looked at again, so the total
//! work is linear in the input however it is split into chunks.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::io::{self, Write};

use xml_entities::{DtdEntities, EntityDeclKind, EntityResolver, Resolution};

use crate::ast::{AttrValue, Diagnostic, LeafKind, Severity, Span};
use crate::encoding::{Encoding, Window, utf16_len};

pub(crate) const WHITESPACE: [char; 4] = [' ', '\t', '\n', '\r'];

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// Unlike `trim_ascii_start`, this keeps form feeds, which aren't whitespace in XML.
fn trim_start(raw: &[u8]) -> &[u8] {
    let len = raw.iter().take_while(|&&b| is_space(b)).count();
    &raw[len..]
}

fn trim_end(raw: &[u8]) -> &[u8] {
    let len = raw.iter().rev().take_while(|&&b| is_space(b)).count();
    &raw[..raw.len() - len]
}

/// Whether `b` can be in a [`Name`](is_name), or be part of a character that can.
fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'-' | b'.') || b >= 0x80
}

/// Like [`is_name_byte`], for the start of a name.
fn is_name_start(b: u8) -> bool {
    is_name_byte(b) && !b.is_ascii_digit() && !matches!(b, b'-' | b'.')
}

/// The `Name` production.
pub(crate) fn is_name(s: &str) -> bool {
    s.starts_with(is_name_start_char) && s.chars().all(is_name_char)
}

fn is_name_start_char(c: char) -> bool {
    matches!(c,
        ':' | '_' | 'A'..='Z' | 'a'..='z'
        | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}'
        | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

fn is_name_char(c: char) -> bool {
    is_name_start_char(c)
        || matches!(c,
            '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}

/// The `Char` production: what a document can contain at all.
fn is_char(c: char) -> bool {
    !matches!(c, '\0'..='\x08' | '\x0B' | '\x0C' | '\x0E'..='\x1F' | '\u{FFFE}' | '\u{FFFF}')
}

/// Replace what XML doesn't allow.
fn allowed(s: Cow<'_, str>) -> (Cow<'_, str>, bool) {
    if s.chars().all(is_char) {
        return (s, true);
    }
    let clean = |c| {
        if is_char(c) {
            c
        } else {
            char::REPLACEMENT_CHARACTER
        }
    };
    (s.chars().map(clean).collect(), false)
}

/// The value of `encoding` in the content of a processing instruction that was
/// meant as an XML declaration.
fn declared_label(content: &[u8]) -> Option<&str> {
    let after = content.strip_prefix(b"xml")?;
    if !after.first().is_some_and(|&b| is_space(b)) {
        return None;
    }
    let mut label = None;
    walk_attrs(content, 3, |name, value, _| {
        if name == b"encoding" {
            label = std::str::from_utf8(value).ok();
        }
    });
    label
}

/// Whether a value in the XML declaration consists of characters that occur in
/// versions and names of encodings.
fn is_plain(value: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':');
    !value.is_empty() && value.chars().all(plain)
}

/// Hostile input can have a problem in every byte.
const MAX_DIAGNOSTICS: usize = 1000;

pub(crate) fn report(
    diagnostics: &mut Vec<Diagnostic>,
    severity: Severity,
    span: Span,
    message: impl Into<String>,
) {
    match diagnostics.len().cmp(&MAX_DIAGNOSTICS) {
        Ordering::Less => diagnostics.push(Diagnostic::new(severity, message).with_span(span)),
        Ordering::Equal => diagnostics.push(
            Diagnostic::new(
                Severity::Warning,
                "too many problems; the rest aren't reported",
            )
            .with_span(span),
        ),
        Ordering::Greater => {}
    }
}

fn warn(diagnostics: &mut Vec<Diagnostic>, span: Span, message: impl Into<String>) {
    report(diagnostics, Severity::Warning, span, message);
}

// ── Finding where a token ends ──────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    Start,
    End,
    Leaf(LeafKind),
}

#[derive(Clone, Copy, Debug, Default)]
enum Mode {
    #[default]
    Text,
    /// At a `<` whose kind of markup isn't known yet.
    Markup,
    /// `quote` is the open quote character, or 0.
    Tag {
        quote: u8,
    },
    Until {
        end: &'static [u8],
        kind: LeafKind,
    },
    Doctype {
        quote: u8,
        subset: bool,
        /// Inside a comment or processing instruction, what ends it.
        skip_to: &'static [u8],
    },
}

/// Finds the end of the token at the start of a buffer. Offsets are relative
/// to that buffer, which may grow between calls.
#[derive(Debug, Default)]
struct Scanner {
    /// Everything before this offset is character data; markup being scanned
    /// starts here.
    text: usize,
    /// Next byte to look at.
    pos: usize,
    mode: Mode,
}

impl Scanner {
    /// The shape and length of the first token, or `None` if `buf` doesn't
    /// hold all of it. With `eof`, `None` means `buf` is empty.
    fn scan<K>(
        &mut self,
        buf: &[u8],
        eof: bool,
        at: usize,
        encoding: Encoding,
        nesting: &Nesting<K>,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Option<(Shape, usize)> {
        loop {
            let found = match self.mode {
                Mode::Text => match buf[self.pos..].iter().position(|&b| b == b'<') {
                    Some(i) => {
                        self.text = self.pos + i;
                        self.mode = Mode::Markup;
                        continue;
                    }
                    None if eof && !buf.is_empty() => {
                        return Some(self.finish(Shape::Leaf(LeafKind::Text), buf.len()));
                    }
                    None => {
                        self.pos = buf.len();
                        return None;
                    }
                },
                Mode::Markup => {
                    match markup_mode(&buf[self.text..]) {
                        Some((mode, skip)) => {
                            self.mode = mode;
                            self.pos = self.text + skip;
                        }
                        None if !eof && could_be_markup(&buf[self.text..]) => return None,
                        None => self.reject(self.text + 1, at, diagnostics),
                    }
                    continue;
                }
                Mode::Tag { mut quote } => {
                    let stop = buf[self.pos..].iter().position(|&b| match b {
                        b'<' => true,
                        b'>' => quote == 0,
                        b'"' | b'\'' if quote == 0 => {
                            quote = b;
                            false
                        }
                        _ => {
                            if b == quote {
                                quote = 0;
                            }
                            false
                        }
                    });
                    self.mode = Mode::Tag { quote };
                    match stop.map(|i| self.pos + i) {
                        Some(i) if buf[i] == b'<' => {
                            self.reject(i, at, diagnostics);
                            continue;
                        }
                        Some(i) if buf[self.text + 1] == b'/' => Some((Shape::End, i + 1)),
                        Some(i) => Some((Shape::Start, i + 1)),
                        None => None,
                    }
                }
                Mode::Until { end, kind } => {
                    let hit = buf[self.pos..].windows(end.len()).position(|w| w == end);
                    if hit.is_none() {
                        self.pos = self.pos.max((buf.len() + 1).saturating_sub(end.len()));
                    }
                    hit.map(|i| (Shape::Leaf(kind), self.pos + i + end.len()))
                }
                Mode::Doctype { .. } => self
                    .doctype_end(buf)
                    .map(|end| (Shape::Leaf(LeafKind::Doctype), end)),
            };
            match found {
                None if eof => self.reject(buf.len(), at, diagnostics),
                None => {
                    if let Mode::Tag { .. } = self.mode {
                        self.pos = buf.len();
                    }
                    return None;
                }
                Some((shape, end)) => {
                    let raw = &buf[self.text..end];
                    let is_name = |raw| {
                        let (name, valid) = encoding.decode(raw);
                        valid && is_name(&name)
                    };
                    let valid = match shape {
                        Shape::Start => {
                            let mut names = true;
                            walk_tag(raw, |name, _, _| names &= is_name(name))
                                .is_some_and(|tag| names && is_name(tag.name))
                        }
                        Shape::End => end_name(raw).is_some_and(|name| nesting.is_open(name)),
                        Shape::Leaf(LeafKind::Pi) => {
                            let content = &raw[2..raw.len() - 2];
                            let target = content.iter().position(|&b| is_space(b));
                            is_name(&content[..target.unwrap_or(content.len())])
                        }
                        Shape::Leaf(_) => true,
                    };
                    if !valid {
                        self.reject(end, at, diagnostics);
                    } else if self.text > 0 {
                        // The markup is scanned once more, as the next token.
                        return Some(self.finish(Shape::Leaf(LeafKind::Text), self.text));
                    } else {
                        return Some(self.finish(shape, end));
                    }
                }
            }
        }
    }

    fn finish(&mut self, shape: Shape, len: usize) -> (Shape, usize) {
        *self = Scanner::default();
        (shape, len)
    }

    fn reject(&mut self, to: usize, at: usize, diagnostics: &mut Vec<Diagnostic>) {
        warn(
            diagnostics,
            Span::new(at + self.text, at + to),
            "malformed or unmatched markup kept as text",
        );
        self.text = to;
        self.pos = to;
        self.mode = Mode::Text;
    }

    fn doctype_end(&mut self, buf: &[u8]) -> Option<usize> {
        let Mode::Doctype {
            mut quote,
            mut subset,
            mut skip_to,
        } = self.mode
        else {
            return None;
        };
        while let Some(&b) = buf.get(self.pos) {
            let seen = &buf[..=self.pos];
            self.pos += 1;
            if !skip_to.is_empty() {
                if seen.ends_with(skip_to) {
                    skip_to = b"";
                }
            } else if quote != 0 {
                if b == quote {
                    quote = 0;
                }
            } else {
                match b {
                    b'"' | b'\'' => quote = b,
                    b'[' => subset = true,
                    b']' => subset = false,
                    b'-' if seen.ends_with(b"<!--") => skip_to = b"-->",
                    b'?' if seen.ends_with(b"<?") => skip_to = b"?>",
                    b'>' if !subset => return Some(self.pos),
                    _ => {}
                }
            }
        }
        self.mode = Mode::Doctype {
            quote,
            subset,
            skip_to,
        };
        None
    }
}

const COMMENT: &[u8] = b"<!--";
const CDATA: &[u8] = b"<![CDATA[";
const DOCTYPE: &[u8] = b"<!DOCTYPE";

/// How to scan the markup `rest` starts with, and how much of it to skip.
fn markup_mode(rest: &[u8]) -> Option<(Mode, usize)> {
    let until = |end, kind| Mode::Until { end, kind };
    match rest.get(1)? {
        b'/' => Some((Mode::Tag { quote: 0 }, 2)),
        b'?' => Some((until(b"?>", LeafKind::Pi), 2)),
        b'!' if rest.starts_with(COMMENT) => Some((until(b"-->", LeafKind::Comment), 4)),
        b'!' if rest.starts_with(CDATA) => Some((until(b"]]>", LeafKind::CData), 9)),
        b'!' if rest.starts_with(DOCTYPE) => Some((
            Mode::Doctype {
                quote: 0,
                subset: false,
                skip_to: b"",
            },
            9,
        )),
        &b if is_name_start(b) => Some((Mode::Tag { quote: 0 }, 1)),
        _ => None,
    }
}

/// Whether more input could turn `rest` into markup.
fn could_be_markup(rest: &[u8]) -> bool {
    [COMMENT, CDATA, DOCTYPE]
        .iter()
        .any(|open| open.starts_with(rest))
}

/// The name in `</name>`.
fn end_name(raw: &[u8]) -> Option<&[u8]> {
    let name = trim_end(&raw[2..raw.len() - 1]);
    (is_name_start(*name.first()?) && name.iter().all(|&b| is_name_byte(b))).then_some(name)
}

struct Tag<'a> {
    name: &'a [u8],
    self_closing: bool,
    missing_space: bool,
}

/// Check a start tag, calling `attr` with the name, value and value offset of
/// each attribute. `None` if the tag isn't well-formed.
fn walk_tag<'a>(raw: &'a [u8], attr: impl FnMut(&'a [u8], &'a [u8], usize)) -> Option<Tag<'a>> {
    let inner = &raw[..raw.len() - 1];
    let self_closing = inner.ends_with(b"/");
    let inner = &inner[..inner.len() - usize::from(self_closing)];
    let end = 1 + inner[1..].iter().take_while(|&&b| is_name_byte(b)).count();
    if inner.get(end).is_some_and(|&b| !is_space(b)) {
        return None;
    }
    Some(Tag {
        name: &inner[1..end],
        self_closing,
        missing_space: walk_attrs(inner, end, attr)?,
    })
}

/// Walk `name="value"` pairs from `pos` on. The result says whether some pair
/// had no whitespace before it.
fn walk_attrs<'a>(
    raw: &'a [u8],
    mut pos: usize,
    mut attr: impl FnMut(&'a [u8], &'a [u8], usize),
) -> Option<bool> {
    let run = |from: usize, test: fn(u8) -> bool| {
        from + raw[from..].iter().take_while(|&&b| test(b)).count()
    };
    let mut missing_space = false;
    loop {
        let start = run(pos, is_space);
        if start == raw.len() {
            return Some(missing_space);
        }
        missing_space |= start == pos;
        if !is_name_start(raw[start]) {
            return None;
        }
        let name_end = run(start, is_name_byte);
        let eq = run(name_end, is_space);
        if raw.get(eq) != Some(&b'=') {
            return None;
        }
        let open = run(eq + 1, is_space);
        let quote = *raw.get(open)?;
        if quote != b'"' && quote != b'\'' {
            return None;
        }
        let value = open + 1;
        let len = raw[value..].iter().position(|&b| b == quote)?;
        attr(&raw[start..name_end], &raw[value..value + len], value);
        pos = value + len + 1;
    }
}

// ── Open elements ───────────────────────────────────────────────────────────

/// The stack of open elements, with constant-time lookup of whether an end tag
/// matches any of them.
#[derive(Debug)]
pub(crate) struct Nesting<K> {
    ids: HashMap<Box<[u8]>, usize>,
    /// How many elements are open under each id.
    open: Vec<usize>,
    unused_ids: Vec<usize>,
    stack: Vec<(usize, K)>,
}

impl<K> Default for Nesting<K> {
    fn default() -> Self {
        Nesting {
            ids: HashMap::new(),
            open: Vec::new(),
            unused_ids: Vec::new(),
            stack: Vec::new(),
        }
    }
}

impl<K> Nesting<K> {
    pub(crate) fn push(&mut self, name: &[u8], kind: K) {
        let id = match self.ids.get(name) {
            Some(&id) => id,
            None => self.new_id(name),
        };
        self.open[id] += 1;
        self.stack.push((id, kind));
    }

    fn new_id(&mut self, name: &[u8]) -> usize {
        // Forget names now and then, in case the input keeps using new ones.
        if self.ids.len() > 1000 + 2 * self.stack.len() {
            let (open, unused) = (&self.open, &mut self.unused_ids);
            self.ids.retain(|_, id| {
                if open[*id] == 0 {
                    unused.push(*id);
                }
                open[*id] > 0
            });
        }
        let id = self.unused_ids.pop().unwrap_or_else(|| {
            self.open.push(0);
            self.open.len() - 1
        });
        self.ids.insert(name.into(), id);
        id
    }

    pub(crate) fn pop(&mut self) -> Option<K> {
        let (id, kind) = self.stack.pop()?;
        self.open[id] -= 1;
        Some(kind)
    }

    pub(crate) fn top(&self) -> Option<&K> {
        self.stack.last().map(|(_, kind)| kind)
    }

    pub(crate) fn depth(&self) -> usize {
        self.stack.len()
    }

    fn is_open(&self, name: &[u8]) -> bool {
        self.ids.get(name).is_some_and(|&id| self.open[id] > 0)
    }

    /// How many elements `</name>` closes: the innermost one of that name and
    /// everything left open inside it.
    pub(crate) fn closed_by(&self, name: &[u8]) -> usize {
        let id = self.ids.get(name);
        self.stack
            .iter()
            .rev()
            .position(|(open, _)| Some(open) == id)
            .map_or(0, |i| i + 1)
    }
}

pub(crate) fn warn_unclosed(diagnostics: &mut Vec<Diagnostic>, at: usize) {
    warn(diagnostics, Span::new(at, at), "element has no end tag");
}

// ── Tokens ──────────────────────────────────────────────────────────────────

/// Names and values in source order.
pub(crate) type Attrs<'a> = Vec<(Cow<'a, str>, AttrValue<'a>)>;

pub(crate) enum Token<'a> {
    Decl {
        version: Cow<'a, str>,
        encoding: Option<Cow<'a, str>>,
        standalone: Option<Cow<'a, str>>,
    },
    Start {
        /// The name's bytes, for [`Nesting`].
        raw_name: &'a [u8],
        name: Cow<'a, str>,
        attrs: Attrs<'a>,
        self_closing: bool,
    },
    /// Always matches an open element.
    End {
        raw_name: &'a [u8],
    },
    Leaf(LeafKind, Cow<'a, str>),
}

/// Reads tokens from a window onto the input. Two text tokens never follow
/// each other.
///
/// Positions count bytes of what the window shows. In UTF-16 input those aren't
/// offsets into the input, so spans are translated on the way out.
#[derive(Debug, Default)]
pub(crate) struct Cursor {
    scanner: Scanner,
    encoding: Encoding,
    /// The input is known to be UTF-8, whatever its XML declaration says.
    transcoded: bool,
    /// The input isn't a whole document.
    fragment: bool,
    /// A token has been read, so an XML declaration is no longer possible.
    started: bool,
    seen_doctype: bool,
    seen_root: bool,
    /// Length of the byte order mark, if there was one.
    bom: usize,
    /// Position of the window's first byte.
    origin: usize,
    /// Position of the next token.
    pos: usize,
    /// What is left of a stretch of character data.
    run: Option<Run>,
    entities: Entities,
    utf16: bool,
    /// `pos` as of the last token, with the input offset it stands for.
    source_pos: (usize, usize),
    /// Like `source_pos`, for the last position that was translated.
    source_mark: (usize, usize),
}

#[derive(Clone, Copy, Debug)]
struct Run {
    /// Where the text ends.
    end: usize,
    /// Where the next token starts, after whitespace that is layout.
    next: usize,
}

impl Cursor {
    #[cfg(feature = "rescribe")]
    pub(crate) fn transcoded() -> Self {
        Cursor {
            transcoded: true,
            ..Cursor::default()
        }
    }

    /// For content that isn't a whole document.
    #[cfg(feature = "rescribe")]
    pub(crate) fn fragment() -> Self {
        Cursor {
            fragment: true,
            started: true,
            ..Cursor::transcoded()
        }
    }

    /// Input offset of the end of the last token.
    pub(crate) fn pos(&self) -> usize {
        if self.utf16 {
            self.source_pos.1
        } else {
            self.pos
        }
    }

    /// Move the window past the tokens already read. Returns how many bytes to
    /// drop from its front.
    pub(crate) fn advance_window(&mut self) -> usize {
        let consumed = self.pos - self.origin;
        self.origin = self.pos;
        consumed
    }

    /// The next token and its span, or `None` if `window` doesn't hold all of
    /// it. At the end of the input, `None` means that it is used up.
    ///
    /// `layout` says that whitespace around text in the current element is
    /// layout and not content.
    pub(crate) fn next<'a, K>(
        &mut self,
        window: Window<'a>,
        layout: bool,
        nesting: &Nesting<K>,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Option<(Token<'a>, Span)> {
        self.utf16 = window.utf16;
        let known = diagnostics.len();
        let token = self.token(window, layout, nesting, diagnostics);
        if !self.utf16 {
            return token;
        }
        for diagnostic in &mut diagnostics[known..] {
            diagnostic.span = self.source_span(window.bytes, diagnostic.span);
        }
        let token = token.map(|(token, span)| (token, self.source_span(window.bytes, span)));
        if self.pos > self.source_pos.0 {
            self.source_pos = (self.pos, self.source_offset(window.bytes, self.pos));
        }
        token
    }

    fn source_span(&mut self, window: &[u8], span: Span) -> Span {
        let start = self.source_offset(window, span.start);
        Span::new(start, self.source_offset(window, span.end))
    }

    /// Positions mostly come in ascending order, so counting on from the last
    /// one keeps this linear.
    fn source_offset(&mut self, window: &[u8], pos: usize) -> usize {
        if pos < self.source_mark.0 || self.source_mark.0 < self.source_pos.0 {
            self.source_mark = self.source_pos;
        }
        let (from, offset) = self.source_mark;
        let between = &window[from - self.origin..pos - self.origin];
        self.source_mark = (pos, offset + utf16_len(between));
        self.source_mark.1
    }

    fn token<'a, K>(
        &mut self,
        window: Window<'a>,
        layout: bool,
        nesting: &Nesting<K>,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Option<(Token<'a>, Span)> {
        const BOM: &[u8] = b"\xEF\xBB\xBF";
        let Window { bytes, eof, .. } = window;
        if self.pos == 0 && !self.fragment {
            if bytes.starts_with(BOM) {
                self.bom = BOM.len();
                self.pos = self.bom;
            } else if !eof && BOM.starts_with(bytes) {
                return None;
            }
        }
        let outside = nesting.depth() == 0 && !self.fragment;
        loop {
            if let Some(run) = self.run {
                if self.pos < run.end {
                    let raw = &bytes[self.pos - self.origin..run.end - self.origin];
                    let at = self.pos;
                    let (token, len) = self.text(raw, at, diagnostics);
                    self.pos += len;
                    if matches!(&token, Token::Leaf(_, text) if text.is_empty()) {
                        continue;
                    }
                    self.started = true;
                    return Some((token, Span::new(at, self.pos)));
                }
                self.pos = run.next;
                self.run = None;
            }
            let rest = &bytes[self.pos - self.origin..];
            let at = self.pos;
            let (shape, len) =
                self.scanner
                    .scan(rest, eof, at, self.encoding, nesting, diagnostics)?;
            let raw = &rest[..len];
            let span = Span::new(at, at + len);
            let token = match shape {
                Shape::Start => {
                    if outside && self.seen_root {
                        warn(diagnostics, span, "more than one root element");
                    }
                    self.seen_root = true;
                    self.start_tag(raw, at, diagnostics)?
                }
                Shape::End => Token::End {
                    raw_name: end_name(raw)?,
                },
                Shape::Leaf(LeafKind::Text) => {
                    let mut text = raw;
                    if layout {
                        text = trim_start(raw);
                        self.pos += raw.len() - text.len();
                        text = trim_end(text);
                    }
                    let end = self.pos + text.len();
                    self.run = Some(Run {
                        end,
                        next: at + len,
                    });
                    if outside && !text.is_empty() {
                        warn(
                            diagnostics,
                            Span::new(self.pos, end),
                            "text outside the root element",
                        );
                    }
                    if let Some(i) = text.windows(3).position(|w| w == b"]]>") {
                        let start = self.pos + i;
                        warn(diagnostics, Span::new(start, start + 3), "`]]>` in text");
                    }
                    continue;
                }
                Shape::Leaf(kind) => self.markup(kind, raw, at, outside, diagnostics),
            };
            self.pos += len;
            self.started = true;
            return Some((token, span));
        }
    }

    /// A comment, CDATA section, processing instruction, document type
    /// declaration or XML declaration.
    fn markup<'a>(
        &mut self,
        kind: LeafKind,
        raw: &'a [u8],
        at: usize,
        outside: bool,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Token<'a> {
        let span = Span::new(at, at + raw.len());
        let (open, close) = match kind {
            LeafKind::Comment => (4, 3),
            LeafKind::CData => (9, 3),
            LeafKind::Doctype => (9, 1),
            LeafKind::Pi | LeafKind::Text | LeafKind::EntityRef => (2, 2),
        };
        let raw = &raw[open..raw.len() - close];
        if kind == LeafKind::Pi {
            if !self.started
                && let Some(declaration) = self.declaration(raw, span, diagnostics)
            {
                return declaration;
            }
            let target = raw.iter().take_while(|&&b| is_name_byte(b)).count();
            if raw[..target].eq_ignore_ascii_case(b"xml") {
                warn(diagnostics, span, "malformed or misplaced XML declaration");
                // Its encoding is still the best guess.
                if !self.started
                    && let Some(label) = declared_label(raw)
                {
                    self.use_label(label, span, diagnostics);
                }
            }
        }
        let content = normalize_newlines(self.decode(raw, at + open, diagnostics));
        match kind {
            LeafKind::Comment if content.contains("--") || content.ends_with('-') => {
                warn(diagnostics, span, "`--` in a comment");
            }
            LeafKind::CData if outside => {
                warn(diagnostics, span, "text outside the root element");
            }
            LeafKind::Doctype => {
                if !outside || self.seen_root || self.seen_doctype {
                    warn(diagnostics, span, "misplaced document type declaration");
                } else {
                    self.entities = Entities::declared_in(&content, span, diagnostics);
                }
                self.seen_doctype = true;
            }
            _ => {}
        }
        Token::Leaf(kind, content)
    }

    fn start_tag<'a>(
        &mut self,
        raw: &'a [u8],
        at: usize,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Option<Token<'a>> {
        let mut attrs = Attrs::new();
        let tag = walk_tag(raw, |name, value, offset| {
            let value = self.attribute(value, at + offset, diagnostics);
            attrs.push((self.encoding.decode(name).0, value));
        })?;
        let span = Span::new(at, at + raw.len());
        if tag.missing_space {
            warn(diagnostics, span, "no whitespace between attributes");
        }
        if attrs.len() > 1 {
            let mut names: Vec<&str> = attrs.iter().map(|(name, _)| name.as_ref()).collect();
            names.sort_unstable();
            if names.windows(2).any(|pair| pair[0] == pair[1]) {
                warn(diagnostics, span, "duplicate attribute");
            }
        }
        Some(Token::Start {
            raw_name: tag.name,
            name: self.encoding.decode(tag.name).0,
            attrs,
            self_closing: tag.self_closing,
        })
    }

    /// Read `content` as an XML declaration and switch to the encoding it
    /// names. `None` if it is some other processing instruction or malformed.
    fn declaration<'a>(
        &mut self,
        content: &'a [u8],
        span: Span,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Option<Token<'a>> {
        if !content.starts_with(b"xml") || !content.get(3).is_some_and(|&b| is_space(b)) {
            return None;
        }
        let mut values = [None; 3];
        let mut next = 0;
        let mut valid = true;
        walk_attrs(content, 3, |name, value, _| {
            let known: [&[u8]; 3] = [b"version", b"encoding", b"standalone"];
            match known.iter().position(|&k| k == name) {
                Some(i) if i >= next => {
                    values[i] = std::str::from_utf8(value).ok().filter(|v| is_plain(v));
                    valid &= values[i].is_some();
                    next = i + 1;
                }
                _ => valid = false,
            }
        })?;
        let [Some(version), encoding, standalone] = values else {
            return None;
        };
        if !valid {
            return None;
        }
        if span.start > self.bom {
            warn(diagnostics, span, "whitespace before the XML declaration");
        }
        let minor = version.strip_prefix("1.").unwrap_or_default();
        if minor.is_empty() || !minor.bytes().all(|b| b.is_ascii_digit()) {
            warn(diagnostics, span, "unknown version of XML");
        }
        if standalone.is_some_and(|s| s != "yes" && s != "no") {
            warn(diagnostics, span, "`standalone` is neither yes nor no");
        }
        let encoding = encoding.map(|label| {
            if self.use_label(label, span, diagnostics) {
                label
            } else {
                "UTF-8"
            }
        });
        Some(Token::Decl {
            version: version.into(),
            encoding: encoding.map(Cow::from),
            standalone: standalone.map(Cow::from),
        })
    }

    /// Switch to the encoding with this label. False if the input can't be in
    /// it or it isn't supported.
    fn use_label(&mut self, label: &str, span: Span, diagnostics: &mut Vec<Diagnostic>) -> bool {
        let encoding = Encoding::from_label(label);
        if self.transcoded {
            return encoding.is_some();
        }
        let is_utf16 = matches!(encoding, Some(Encoding::Utf16 { .. }));
        match encoding {
            None => {
                let message = format!("unsupported encoding {label:?}; read as UTF-8");
                warn(diagnostics, span, message);
                false
            }
            _ if is_utf16 != self.utf16 => {
                let message = format!("the input isn't in the declared encoding {label:?}");
                warn(diagnostics, span, message);
                !is_utf16
            }
            Some(encoding) if self.bom > 0 && !is_utf16 && encoding != Encoding::Utf8 => {
                let message = format!("the byte order mark contradicts the encoding {label:?}");
                warn(diagnostics, span, message);
                true
            }
            Some(encoding) => {
                self.encoding = encoding;
                true
            }
        }
    }

    fn decode<'a>(
        &self,
        raw: &'a [u8],
        at: usize,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Cow<'a, str> {
        let (text, valid) = self.encoding.decode(raw);
        let span = Span::new(at, at + raw.len());
        if !valid {
            warn(diagnostics, span, "bytes that aren't valid in the encoding");
        }
        let (text, valid) = allowed(text);
        if !valid {
            let message = "characters XML doesn't allow replaced with U+FFFD";
            warn(diagnostics, span, message);
        }
        text
    }

    /// The first token in `raw`, which is character data, and its length.
    fn text<'a>(
        &mut self,
        raw: &'a [u8],
        at: usize,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> (Token<'a>, usize) {
        let mut out = String::new();
        let mut from = 0;
        let mut end = raw.len();
        let special = |b: &u8| matches!(b, b'&' | b'\r');
        while let Some(i) = raw[from..].iter().position(special).map(|i| from + i) {
            let mut len = 1;
            let mut resolved = Cow::Borrowed("\n");
            if raw[i] == b'&' {
                let reference = self.reference(&raw[i..], at + i);
                len = reference.len;
                match reference.meaning {
                    Ok(text) => resolved = text,
                    // It becomes a token of its own.
                    Err(_) if i > 0 => {
                        end = i;
                        break;
                    }
                    Err(problem) => {
                        warn(diagnostics, Span::new(at, at + len), problem);
                        return (Token::Leaf(LeafKind::EntityRef, reference.name), len);
                    }
                }
                if reference.stray {
                    let span = Span::new(at + i, at + i + 1);
                    warn(diagnostics, span, "`&` that starts no reference");
                }
            } else if raw.get(i + 1) == Some(&b'\n') {
                len = 2;
            }
            out.push_str(&self.decode(&raw[from..i], at + from, diagnostics));
            out.push_str(&resolved);
            from = i + len;
        }
        let tail = self.decode(&raw[from..end], at + from, diagnostics);
        let text = if from == 0 {
            tail
        } else {
            Cow::Owned(out + &tail)
        };
        (Token::Leaf(LeafKind::Text, text), end)
    }

    /// Normalizes whitespace (XML 1.0 section 3.3.3).
    fn attribute<'a>(
        &mut self,
        raw: &'a [u8],
        at: usize,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> AttrValue<'a> {
        let mut out = AttrValue::default();
        let mut from = 0;
        let special = |b: &u8| matches!(b, b'&' | b'\r' | b'\t' | b'\n');
        while let Some(i) = raw[from..].iter().position(special).map(|i| from + i) {
            out.push_str(&self.decode(&raw[from..i], at + from, diagnostics));
            let mut len = 1;
            if raw[i] == b'&' {
                let reference = self.reference(&raw[i..], at + i);
                len = reference.len;
                let span = Span::new(at + i, at + i + len);
                match reference.meaning {
                    Ok(text) if reference.entity => {
                        out.push_str(&text.replace(['\t', '\n', '\r'], " "));
                    }
                    Ok(text) => out.push_str(&text),
                    Err(problem) => {
                        warn(diagnostics, span, problem);
                        out.push_reference(&reference.name);
                    }
                }
                if reference.stray {
                    warn(diagnostics, span, "`&` that starts no reference");
                }
            } else {
                if raw[i..].starts_with(b"\r\n") {
                    len = 2;
                }
                out.push_str(" ");
            }
            from = i + len;
        }
        let tail = self.decode(&raw[from..], at + from, diagnostics);
        if from == 0 {
            return tail.into();
        }
        out.push_str(&tail);
        out
    }

    /// Resolve the reference that `raw` starts with.
    fn reference<'a>(&mut self, raw: &'a [u8], at: usize) -> Reference<'a> {
        let mut reference = Reference {
            len: 1,
            name: Cow::Borrowed(""),
            meaning: Ok(Cow::Borrowed("&")),
            entity: false,
            stray: true,
        };
        let is_part = |b: &&u8| is_name_byte(**b) || **b == b'#';
        let end = 1 + raw[1..].iter().take_while(is_part).count();
        if raw.get(end) != Some(&b';') {
            return reference;
        }
        let (name, valid) = self.encoding.decode(&raw[1..end]);
        let predefined = match name.as_ref() {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => name.strip_prefix('#').and_then(numbered_char),
        };
        if let Some(c) = predefined {
            reference.meaning = Ok(Cow::Owned(c.to_string()));
        } else if valid && is_name(&name) {
            // Growing with the input keeps the total work linear in it.
            let limit = (1 << 20) + 8 * at;
            reference.meaning = self.entities.expand(&name, limit).map(Cow::Owned);
            reference.entity = true;
            reference.name = name;
        } else {
            return reference;
        }
        reference.stray = false;
        reference.len = end + 1;
        reference
    }
}

struct Reference<'a> {
    len: usize,
    name: Cow<'a, str>,
    /// What it stands for, or why that isn't known.
    meaning: Result<Cow<'static, str>, String>,
    /// To an entity other than the predefined ones.
    entity: bool,
    /// An `&` that is just that.
    stray: bool,
}

/// The character that `&#number;` stands for.
fn numbered_char(number: &str) -> Option<char> {
    let (digits, radix) = match number.strip_prefix('x') {
        Some(hex) => (hex, 16),
        None => (number, 10),
    };
    // `from_str_radix` would accept a sign.
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let c = char::from_u32(u32::from_str_radix(digits, radix).ok()?)?;
    is_char(c).then_some(c)
}

fn normalize_newlines(s: Cow<'_, str>) -> Cow<'_, str> {
    if s.contains('\r') {
        Cow::Owned(s.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        s
    }
}

// ── Entities ────────────────────────────────────────────────────────────────

/// The entities that the document type declaration declares.
#[derive(Debug, Default)]
struct Entities {
    resolver: Option<EntityResolver>,
    /// Whether the text of an entity is known and has no markup.
    plain: HashMap<String, bool>,
    /// Why the other entities can't be used, so that it is worked out only once.
    failed: HashMap<String, String>,
    /// Total length of what was expanded so far.
    expanded: usize,
    exhausted: bool,
}

impl Entities {
    fn declared_in(doctype: &str, span: Span, diagnostics: &mut Vec<Diagnostic>) -> Self {
        let (declared, problems) = DtdEntities::parse_doctype(doctype);
        for problem in problems {
            let message = format!("document type declaration: {}", problem.message);
            warn(diagnostics, span, message);
        }
        if doctype.contains("<!ATTLIST") {
            let message =
                "default attribute values in the document type declaration aren't applied";
            warn(diagnostics, span, message);
        }
        Entities {
            resolver: (!declared.is_empty()).then(|| EntityResolver::new(declared)),
            ..Entities::default()
        }
    }

    /// The text of an entity, or why it can't be used. `limit` applies to all
    /// expansions together.
    fn expand(&mut self, name: &str, limit: usize) -> Result<String, String> {
        let resolver = self.resolver.as_ref();
        let Some(resolver) = resolver.filter(|r| r.declared().get(name).is_some()) else {
            return Err(format!("entity {name:?} isn't declared"));
        };
        if self.exhausted {
            return Err(format!("too much text in entities to expand {name:?}"));
        }
        if let Some(problem) = self.failed.get(name) {
            return Err(problem.clone());
        }
        let text = match resolver.try_resolve(name) {
            Ok(Resolution::Resolved { text, .. }) => {
                if is_plain_entity(resolver, name, &mut self.plain) {
                    Ok(text)
                } else {
                    let message = "contains markup or a reference that can't be resolved";
                    Err(format!("entity {name:?} {message}"))
                }
            }
            Ok(_) => Err(format!("entity {name:?} is in another file")),
            Err(error) => Err(format!("{name:?}: {error}")),
        }
        .inspect_err(|problem| {
            self.failed.insert(name.to_string(), problem.clone());
        })?;
        if self.expanded + text.len() > limit {
            self.exhausted = true;
            return Err(format!("too much text in entities to expand {name:?}"));
        }
        self.expanded += text.len();
        Ok(allowed(text).0.into_owned())
    }
}

/// The resolver doesn't tell `<` from `&lt;` in the text it returns, nor
/// `&unknown;` from `&amp;unknown;`. Recursion is as deep as entities are
/// nested, which the resolver limits.
fn is_plain_entity(
    resolver: &EntityResolver,
    name: &str,
    known: &mut HashMap<String, bool>,
) -> bool {
    if matches!(name, "amp" | "lt" | "gt" | "quot" | "apos") {
        return true;
    }
    if let Some(&plain) = known.get(name) {
        return plain;
    }
    let plain = match resolver.declared().get(name).map(|decl| &decl.kind) {
        Some(EntityDeclKind::Internal(value)) => {
            !value.contains('<')
                && value
                    .split('&')
                    .skip(1)
                    .filter_map(|after| after.split_once(';'))
                    .filter(|(name, _)| is_name(name))
                    .all(|(name, _)| is_plain_entity(resolver, name, known))
        }
        _ => false,
    };
    known.insert(name.to_string(), plain);
    plain
}

// ── Printing ────────────────────────────────────────────────────────────────

struct Open {
    name: Box<str>,
    self_closing: bool,
    layout: bool,
    filled: bool,
}

/// Writes XML to a sink as it is told about it. The end of a start tag is held
/// back until it is known whether the element is empty.
///
/// What XML can't express is replaced and remembered as an error. A document
/// that was read never has any of that.
pub(crate) struct Printer<W: Write> {
    sink: W,
    encoding: Encoding,
    /// Put each child of a layout element on its own line.
    indent: bool,
    open: Vec<Open>,
    in_start_tag: bool,
    /// The last thing written was text or a reference to an entity.
    in_text: bool,
    started: bool,
    sink_error: Option<io::Error>,
    content_error: Option<io::Error>,
}

impl<W: Write> Printer<W> {
    pub(crate) fn new(sink: W, indent: bool) -> Self {
        Printer {
            sink,
            encoding: Encoding::Utf8,
            indent,
            open: Vec::new(),
            in_start_tag: false,
            in_text: false,
            started: false,
            sink_error: None,
            content_error: None,
        }
    }

    pub(crate) fn error(&self) -> Option<&io::Error> {
        self.sink_error.as_ref().or(self.content_error.as_ref())
    }

    /// Whether whitespace in the current element is layout. See
    /// [`Cursor::next`].
    pub(crate) fn in_layout(&self) -> bool {
        self.open.last().is_none_or(|open| open.layout)
    }

    /// After a failed write the output is already broken, so nothing more is
    /// written.
    fn attempt(&mut self, write: impl FnOnce(&mut W, Encoding) -> io::Result<()>) {
        if self.sink_error.is_none() {
            self.sink_error = write(&mut self.sink, self.encoding).err();
        }
    }

    fn put(&mut self, s: &str) {
        self.attempt(|sink, encoding| encoding.write(sink, s));
    }

    fn invalid(&mut self, message: &str) {
        self.content_error
            .get_or_insert_with(|| io::Error::new(io::ErrorKind::InvalidData, message));
    }

    /// Write something that can't have references.
    fn put_raw(&mut self, s: &str) {
        let (s, valid) = allowed(Cow::Borrowed(s));
        if !valid || !s.chars().all(|c| self.encoding.has(c)) {
            self.invalid("character that XML or the encoding doesn't have");
        }
        self.put(&s);
    }

    /// Write a name, and return it as written.
    fn put_name(&mut self, name: &str) -> Box<str> {
        let valid = |c: char| is_name_char(c) && self.encoding.has(c);
        let mut name = Cow::Borrowed(name);
        if !is_name(&name) || !name.chars().all(valid) {
            name = name
                .chars()
                .map(|c| if valid(c) { c } else { '_' })
                .collect();
            if !is_name(&name) {
                name = Cow::Owned(format!("_{name}"));
            }
            self.invalid("name that XML or the encoding doesn't allow");
        }
        self.put(&name);
        name.into()
    }

    fn put_reference(&mut self, name: &str) {
        self.put("&");
        self.put_name(name);
        self.put(";");
    }

    /// Write character data. `edges` escapes leading and trailing whitespace,
    /// where a parser would take it for layout.
    fn put_text(&mut self, s: &str, attr: bool, edges: bool) {
        let (s, valid) = allowed(Cow::Borrowed(s));
        if !valid {
            self.invalid("character that XML doesn't have");
        }
        self.attempt(|sink, encoding| escape(sink, encoding, &s, attr, edges));
    }

    fn new_line(&mut self) {
        // Indentation proportional to depth would make the output quadratic.
        const MAX_INDENT: &str = "                                ";
        let width = (self.open.len() * 2).min(MAX_INDENT.len());
        self.put("\n");
        self.put(&MAX_INDENT[..width]);
    }

    fn before_child(&mut self, is_text: bool) {
        if self.in_start_tag {
            self.in_start_tag = false;
            self.put(">");
        }
        // Between text and a reference, whitespace would be content.
        let joined = is_text && self.in_text;
        if self.indent && self.started && self.in_layout() && !joined {
            self.new_line();
        }
        self.started = true;
        self.in_text = is_text;
        if let Some(open) = self.open.last_mut() {
            open.filled = true;
        }
    }

    pub(crate) fn decl(&mut self, version: &str, encoding: Option<&str>, standalone: Option<&str>) {
        let label = encoding.map(|label| {
            let encoding = Encoding::from_label(label).filter(|_| is_plain(label));
            if !self.started {
                self.encoding = encoding.unwrap_or_default();
            }
            // Whatever can't be written is written as UTF-8.
            if encoding.is_some() { label } else { "UTF-8" }
        });
        let endian = label.is_some_and(|label| {
            let label = label.to_ascii_lowercase();
            label.ends_with("be") || label.ends_with("le")
        });
        if matches!(self.encoding, Encoding::Utf16 { .. }) && !self.started && !endian {
            self.put("\u{FEFF}");
        }
        self.before_child(false);
        self.put("<?xml");
        for (name, value) in [
            ("version", Some(version)),
            ("encoding", label),
            ("standalone", standalone),
        ] {
            let Some(mut value) = value else { continue };
            if !is_plain(value) {
                self.invalid("invalid value in the XML declaration");
                value = if name == "version" { "1.0" } else { "no" };
            }
            for part in [" ", name, "=\"", value, "\""] {
                self.put(part);
            }
        }
        self.put("?>");
    }

    pub(crate) fn start<'s, 'v: 's>(
        &mut self,
        name: &str,
        attrs: impl IntoIterator<Item = (&'s str, &'s AttrValue<'v>)>,
        self_closing: bool,
        layout: bool,
    ) {
        self.before_child(false);
        self.put("<");
        let name = self.put_name(name);
        for (name, value) in attrs {
            self.put(" ");
            self.put_name(name);
            self.put("=\"");
            for (text, reference) in value.pieces() {
                self.put_text(text, true, false);
                if let Some(name) = reference {
                    self.put_reference(name);
                }
            }
            self.put("\"");
        }
        self.in_start_tag = true;
        self.open.push(Open {
            name,
            self_closing,
            layout,
            filled: false,
        });
    }

    pub(crate) fn end(&mut self) {
        let Some(open) = self.open.pop() else {
            return;
        };
        self.in_text = false;
        if self.in_start_tag {
            self.in_start_tag = false;
            if open.self_closing {
                self.put("/>");
                return;
            }
            self.put(">");
        } else if self.indent && open.layout && open.filled {
            self.new_line();
        }
        self.put("</");
        self.put(&open.name);
        self.put(">");
    }

    pub(crate) fn leaf(&mut self, kind: LeafKind, content: &str) {
        if kind == LeafKind::Text && content.is_empty() {
            return;
        }
        let layout = self.in_layout();
        let first = !self.started;
        self.before_child(matches!(kind, LeafKind::Text | LeafKind::EntityRef));
        match kind {
            LeafKind::Text => {
                let mut content = content;
                // A reader would take it for a byte order mark.
                if first && let Some(rest) = content.strip_prefix('\u{FEFF}') {
                    self.put("&#65279;");
                    content = rest;
                }
                self.put_text(content, false, layout);
            }
            LeafKind::EntityRef => self.put_reference(content),
            LeafKind::CData => self.cdata(content),
            LeafKind::Comment => {
                self.put("<!--");
                if content.contains("-->") {
                    self.invalid("`-->` in a comment");
                }
                self.put_raw(&content.replace("-->", "-- >"));
                self.put("-->");
            }
            LeafKind::Pi => {
                if first && let Some(label) = declared_label(content.as_bytes()) {
                    self.encoding = Encoding::from_label(label).unwrap_or_default();
                    if matches!(self.encoding, Encoding::Utf16 { .. }) {
                        self.put("\u{FEFF}");
                    }
                }
                let target = content.find(WHITESPACE).unwrap_or(content.len());
                self.put("<?");
                self.put_name(&content[..target]);
                if content.contains("?>") {
                    self.invalid("`?>` in a processing instruction");
                }
                self.put_raw(&content[target..].replace("?>", "? >"));
                self.put("?>");
            }
            LeafKind::Doctype => {
                let markup = format!("<!DOCTYPE{content}>");
                let mut scanner = Scanner {
                    text: 0,
                    pos: DOCTYPE.len(),
                    mode: Mode::Doctype {
                        quote: 0,
                        subset: false,
                        skip_to: b"",
                    },
                };
                if scanner.doctype_end(markup.as_bytes()) == Some(markup.len()) {
                    self.put_raw(&markup);
                } else {
                    self.invalid("document type declaration with unbalanced delimiters");
                }
            }
        }
    }

    /// Characters that a CDATA section can't hold are put between two sections.
    fn cdata(&mut self, content: &str) {
        let (content, valid) = allowed(Cow::Borrowed(content));
        if !valid {
            self.invalid("character that XML doesn't have");
        }
        self.put("<![CDATA[");
        let mut from = 0;
        for (i, c) in content.char_indices() {
            if c == '>' && content[from..i].ends_with("]]") {
                self.put(&content[from..i]);
                self.put("]]><![CDATA[");
                from = i;
            } else if c == '\r' || !self.encoding.has(c) {
                self.put(&content[from..i]);
                self.put(&format!("]]>&#{};<![CDATA[", u32::from(c)));
                from = i + c.len_utf8();
            }
        }
        self.put(&content[from..]);
        self.put("]]>");
    }

    /// Close whatever is still open, flush, and hand back the sink with the
    /// first error.
    pub(crate) fn finish(mut self) -> (W, Option<io::Error>) {
        while !self.open.is_empty() {
            self.end();
        }
        self.attempt(|sink, _| sink.flush());
        (self.sink, self.sink_error.or(self.content_error))
    }
}

fn escape(
    sink: &mut impl Write,
    encoding: Encoding,
    s: &str,
    attr: bool,
    edges: bool,
) -> io::Result<()> {
    let start = s.len() - s.trim_start_matches(WHITESPACE).len();
    let end = s.trim_end_matches(WHITESPACE).len();
    let mut from = 0;
    for (i, c) in s.char_indices() {
        let entity = match c {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' if attr => "&quot;",
            _ => "",
        };
        let number = match c {
            '\r' => true,
            '\t' | '\n' if attr => true,
            _ => (edges && (i < start || i >= end)) || !encoding.can_encode(c),
        };
        if entity.is_empty() && !number {
            continue;
        }
        encoding.write(sink, &s[from..i])?;
        if number {
            encoding.write(sink, &format!("&#{};", u32::from(c)))?;
        } else {
            encoding.write(sink, entity)?;
        }
        from = i + c.len_utf8();
    }
    encoding.write(sink, &s[from..])
}
