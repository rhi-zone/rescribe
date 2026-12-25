//! Inline parser.
//!
//! One pass over a paragraph's text finds the constructs. As in Asciidoctor,
//! each kind of formatting is matched independently of the others, and a mark
//! of a given kind can't open inside itself, so nesting depth is bounded by the
//! number of kinds. An opening mark stays text until its closing mark arrives.
//!
//! Asciidoctor writes interleaved tags for formatting that overlaps, as in
//! `*a _b* c_`. A tree can't, so [`Scanner::resolve`] splits one of the two.

use crate::ast::*;
use crate::attrs;
use crate::block::{parse_directive, resolve_references};
use crate::sink::{InlineSink, rebase_inline};
use crate::source::{SpanMap, normalize_newlines, unescape};
use crate::tree::Builder;
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

pub(crate) type DocAttrs = HashMap<String, Attribute>;

/// The value of a document attribute.
#[derive(Clone)]
pub(crate) struct Attribute {
    pub value: Arc<str>,
    /// The value as parsed inline content; empty if it is only text.
    pub content: Arc<[Inline]>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Newlines {
    Soft,
    /// The `hardbreaks` option.
    Hard,
    /// Part of the text, as in a verse.
    Keep,
}

/// The substitutions to apply.
/// <https://docs.asciidoctor.org/asciidoc/latest/subs/>
#[derive(Clone, Copy, Default)]
pub(crate) struct Subs {
    /// Special characters are text, not markup of the output format.
    pub special: bool,
    pub quotes: bool,
    pub attributes: bool,
    pub replacements: bool,
    pub macros: bool,
    pub post: bool,
    /// Passthroughs, which Asciidoctor takes out before the substitutions.
    pub passthroughs: bool,
}

impl Subs {
    pub(crate) const NORMAL: Subs = Subs {
        special: true,
        quotes: true,
        attributes: true,
        replacements: true,
        macros: true,
        post: true,
        passthroughs: true,
    };

    /// What still applies to an attribute's value once it is in the text.
    const VALUE: Subs = Subs {
        quotes: false,
        attributes: false,
        post: false,
        passthroughs: false,
        ..Subs::NORMAL
    };

    /// The substitutions of a `pass:names[]` macro.
    fn named(names: &str) -> Subs {
        let mut subs = Subs::default();
        for name in names.split(',') {
            match name {
                "n" | "normal" => {
                    subs = Subs {
                        passthroughs: false,
                        ..Subs::NORMAL
                    }
                }
                "c" | "specialchars" | "specialcharacters" | "v" | "verbatim" => {
                    subs.special = true
                }
                "q" | "quotes" => subs.quotes = true,
                "a" | "attributes" => subs.attributes = true,
                "r" | "replacements" => subs.replacements = true,
                "m" | "macros" => subs.macros = true,
                "p" | "post_replacements" => subs.post = true,
                _ => {}
            }
        }
        subs
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Context<'c> {
    pub attrs: &'c DocAttrs,
    pub newlines: Newlines,
    /// Whether comment and directive lines are recognized.
    pub lines: bool,
    pub subs: Subs,
    pub in_link: bool,
    pub in_footnote: bool,
}

impl<'c> Context<'c> {
    pub(crate) fn new(attrs: &'c DocAttrs, newlines: Newlines, lines: bool) -> Self {
        Context {
            attrs,
            newlines,
            lines,
            subs: Subs::NORMAL,
            in_link: false,
            in_footnote: false,
        }
    }
}

/// What the scanner found besides the content.
#[derive(Default)]
pub(crate) struct Notes {
    /// Positions of backslashes that were dropped because they escape something.
    pub escapes: Vec<usize>,
    /// Ranges of `{counter:…}` and `{set:…}`.
    pub actions: Vec<Range<usize>>,
}

/// Parse `text`, located at `base` in the input.
pub(crate) fn scan<'s>(
    text: &'s str,
    base: usize,
    context: &Context<'_>,
    out: &mut dyn InlineSink<'s>,
    notes: &mut Notes,
) {
    Scanner {
        text,
        bytes: text.as_bytes(),
        base,
        context,
        tokens: Vec::new(),
        openers: Vec::new(),
        open: [None; KINDS],
        run: 0,
        finders: [Finder::default(); NEEDLES],
        last_double: [None; 4],
        spent_double: None,
        brackets: None,
        notes,
    }
    .run(out);
}

/// Parse an attribute's value, whose references are already replaced.
pub(crate) fn attribute(value: &str) -> Attribute {
    let mut subs = Subs::VALUE;
    let mut text = value;
    // `:name: pass:q[value]`
    if let Some((names, content)) = value
        .strip_prefix("pass:")
        .and_then(|rest| rest.strip_suffix(']'))
        .and_then(|rest| rest.split_once('['))
        && names.bytes().all(|b| b.is_ascii_lowercase() || b == b',')
    {
        let own = Subs::named(names);
        subs.special = own.special;
        subs.quotes = own.quotes;
        text = content;
    }
    let attrs = DocAttrs::new();
    let context = Context {
        subs,
        ..Context::new(&attrs, Newlines::Keep, false)
    };
    let mut builder = Builder::default();
    scan(text, 0, &context, &mut builder, &mut Notes::default());
    let mut content = builder.finish_inlines();
    if matches!(content.as_slice(), [] | [Inline::Text { .. }]) {
        content.clear();
    }
    let content: Vec<Inline> = content.iter().map(Inline::strip_spans).collect();
    Attribute {
        value: Arc::from(text),
        content: Arc::from(content),
    }
}

// ── Formatting kinds ──────────────────────────────────────────────────────────

/// Kinds with a doubled form are at even indexes, followed by that form.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Strong = 0,
    StrongDouble,
    Emphasis,
    EmphasisDouble,
    Code,
    CodeDouble,
    Mark,
    MarkDouble,
    Superscript,
    Subscript,
    DoubleQuotes,
    SingleQuotes,
}
const KINDS: usize = 12;

impl Kind {
    fn is_quotes(self) -> bool {
        matches!(self, Kind::DoubleQuotes | Kind::SingleQuotes)
    }

    fn can_double(self) -> bool {
        !self.is_quotes() && !matches!(self, Kind::Superscript | Kind::Subscript)
    }
}

fn kinds_of(mark: u8) -> Option<(Kind, Kind)> {
    Some(match mark {
        b'*' => (Kind::Strong, Kind::StrongDouble),
        b'_' => (Kind::Emphasis, Kind::EmphasisDouble),
        b'`' => (Kind::Code, Kind::CodeDouble),
        b'#' => (Kind::Mark, Kind::MarkDouble),
        _ => return None,
    })
}

fn is_mark(byte: u8) -> bool {
    matches!(byte, b'*' | b'_' | b'`' | b'#' | b'^' | b'~')
}

/// The element for formatting, without children. `split` is set for the parts
/// of overlapping formatting; their marks need the doubled form.
fn formatting(kind: Kind, attrs: Option<&str>, split: bool, span: Span) -> Inline {
    let double = matches!(
        kind,
        Kind::StrongDouble | Kind::EmphasisDouble | Kind::CodeDouble | Kind::MarkDouble
    );
    let mut mark = Mark {
        double: double || (split && kind.can_double()),
        attrs: attrs.map(str::to_string),
    };
    let children = Vec::new();
    match kind {
        Kind::Strong | Kind::StrongDouble => Inline::Strong(children, mark, span),
        Kind::Emphasis | Kind::EmphasisDouble => Inline::Emphasis(children, mark, span),
        Kind::Code | Kind::CodeDouble => Inline::Code(children, mark, span),
        Kind::Superscript => Inline::Superscript(children, mark, span),
        Kind::Subscript => Inline::Subscript(children, mark, span),
        Kind::DoubleQuotes | Kind::SingleQuotes => Inline::Quoted {
            quote_type: if kind == Kind::DoubleQuotes {
                QuoteType::Double
            } else {
                QuoteType::Single
            },
            children,
            mark,
            span,
        },
        Kind::Mark | Kind::MarkDouble => {
            let role = attrs.map(|a| a.strip_prefix('.').unwrap_or(a));
            if attrs.is_some_and(|a| a.starts_with('.')) && role.is_some_and(is_named_role) {
                mark.attrs = None;
            }
            match role {
                None => Inline::Highlight(children, mark, span),
                Some("line-through") => Inline::Strikeout(children, mark, span),
                Some("underline") => Inline::Underline(children, mark, span),
                Some("small-caps") => Inline::SmallCaps(children, mark, span),
                Some(_) => Inline::Styled(children, mark, span),
            }
        }
    }
}

fn is_named_role(role: &str) -> bool {
    matches!(role, "line-through" | "underline" | "small-caps")
}

// ── Searches ──────────────────────────────────────────────────────────────────

/// Things searched for ahead of the scan position.
#[derive(Clone, Copy)]
enum Needle {
    Plus,
    DoublePlus,
    TriplePlus,
    Dollars,
    OpenBracket,
    CloseBracket,
    Space,
    Newline,
    XrefEnd,
    AnchorEnd,
    BibliographyEnd,
    IndexEnd,
    Greater,
    CloseBrace,
}
const NEEDLES: usize = 14;

/// Result of the last search for one needle. It answers every later search
/// that starts between the two positions, so that all searches for a needle
/// together take time linear in the text.
#[derive(Clone, Copy, Default)]
struct Finder {
    searched: bool,
    from: usize,
    found: Option<usize>,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
}

fn matches_needle(bytes: &[u8], at: usize, needle: Needle, text: &str) -> bool {
    let rest = &bytes[at..];
    match needle {
        Needle::Plus => {
            rest[0] == b'+'
                && at > 0
                && !is_space(bytes[at - 1])
                && !text[at + 1..]
                    .chars()
                    .next()
                    .is_some_and(|c| is_word(c) || c == '+')
        }
        Needle::DoublePlus => rest.starts_with(b"++"),
        Needle::TriplePlus => rest.starts_with(b"+++"),
        Needle::Dollars => rest.starts_with(b"$$"),
        Needle::OpenBracket => rest[0] == b'[',
        Needle::CloseBracket => rest[0] == b']' && (at == 0 || bytes[at - 1] != b'\\'),
        Needle::Space => is_space(rest[0]),
        Needle::Newline => rest[0] == b'\n',
        Needle::XrefEnd => rest.starts_with(b">>"),
        Needle::AnchorEnd => rest.starts_with(b"]]"),
        Needle::BibliographyEnd => rest.starts_with(b"]]]"),
        Needle::IndexEnd => rest.starts_with(b"))") && rest.get(2) != Some(&b')'),
        Needle::Greater => rest[0] == b'>',
        Needle::CloseBrace => rest[0] == b'}',
    }
}

// ── Scanner ───────────────────────────────────────────────────────────────────

struct Opener {
    kind: Kind,
    /// Including backslashes and attributes.
    start: usize,
    marker: usize,
    end: usize,
    escaped: bool,
    attrs: Option<Range<usize>>,
    /// Range of the closing mark.
    close: Option<Range<usize>>,
    /// Whether it overlaps formatting of another kind.
    overlaps: bool,
}

enum Token<'s> {
    Text(Range<usize>),
    /// Index into the openers.
    Open(usize),
    Close(usize),
    Item(Item<'s>),
}

/// A piece of finished inline content.
enum Item<'s> {
    Text(Cow<'s, str>, Span),
    Leaf(Inline),
    /// An element without the children, which follow up to its `End`.
    Start(Inline),
    End(Span),
}

impl Item<'_> {
    fn rebased(self, map: &SpanMap) -> Item<'static> {
        let rebase = |mut inline| {
            rebase_inline(&mut inline, map);
            inline
        };
        match self {
            Item::Text(text, span) => Item::Text(Cow::Owned(text.into_owned()), map.span(span)),
            Item::Leaf(inline) => Item::Leaf(rebase(inline)),
            Item::Start(inline) => Item::Start(rebase(inline)),
            Item::End(span) => Item::End(map.span(span)),
        }
    }
}

impl<'s> InlineSink<'s> for Vec<Item<'s>> {
    fn text(&mut self, text: Cow<'s, str>, span: Span) {
        self.push(Item::Text(text, span));
    }

    fn inline(&mut self, inline: Inline) {
        self.push(Item::Leaf(inline));
    }

    fn open_inline(&mut self, inline: Inline) {
        self.push(Item::Start(inline));
    }

    fn close(&mut self, span: Span) {
        self.push(Item::End(span));
    }
}

/// A construct other than a formatting mark.
struct Atom<'s> {
    items: Vec<Item<'s>>,
    end: usize,
}

/// What precedes a formatting mark and belongs to it.
struct Prefix {
    start: usize,
    escaped: bool,
    attrs: Option<Range<usize>>,
}

struct Scanner<'s, 'c, 'e> {
    text: &'s str,
    bytes: &'s [u8],
    base: usize,
    context: &'c Context<'c>,
    tokens: Vec<Token<'s>>,
    openers: Vec<Opener>,
    /// The open mark of each kind.
    open: [Option<usize>; KINDS],
    /// Start of the text not yet in `tokens`.
    run: usize,
    finders: [Finder; NEEDLES],
    /// Last position of `**`, `__`, ` `` ` and `##`, once looked up.
    last_double: [Option<Option<usize>>; 4],
    /// Position of a doubled mark that belongs to an escaped one before it.
    spent_double: Option<usize>,
    /// Matching ends of the brackets of nested macros, once looked up.
    brackets: Option<HashMap<usize, usize>>,
    notes: &'e mut Notes,
}

impl<'s> Scanner<'s, '_, '_> {
    fn run(mut self, out: &mut dyn InlineSink<'s>) {
        let subs = self.context.subs;
        let mut at = 0;
        while at < self.bytes.len() {
            at = match self.bytes[at] {
                b'\n' => self.newline(at),
                b' ' | b'\t' => {
                    self.close_scripts();
                    at + 1
                }
                b'\\' => self.backslash(at),
                b'[' => self.bracket(at),
                b'"' | b'\'' => match self.open_quotes(at, at, false) {
                    Some(next) => next,
                    None => self.push_symbol(at),
                },
                b':' if subs.macros || subs.passthroughs => self.colon(at),
                b'@' if subs.macros => self.email(at),
                byte if is_mark(byte) => {
                    let prefix = Prefix {
                        start: at,
                        escaped: false,
                        attrs: None,
                    };
                    match self.mark(at, prefix) {
                        Some(next) => next,
                        None => self.push_symbol(at),
                    }
                }
                b'+' | b'$' | b'{' | b'<' | b'(' | b'.' | b'-' | b'=' | b'&' => {
                    match self.atom(at) {
                        Some(atom) => self.push_atom(at, atom),
                        None => at + 1,
                    }
                }
                _ => at + 1,
            };
        }
        let end = self.bytes.len();
        match self.hard_break(end) {
            Some(start) => {
                self.flush(start);
                let span = self.base_span(start..end);
                self.push(Inline::LineBreak { span }, end);
            }
            None => self.flush(end),
        }
        self.resolve(out);
    }

    /// Find formatting that overlaps, as `*a _b* c_`.
    fn mark_overlaps(&mut self) {
        let mut open: Vec<usize> = Vec::new();
        for token in &self.tokens {
            match *token {
                Token::Open(opener) if self.openers[opener].close.is_some() => open.push(opener),
                Token::Close(opener) => {
                    if let Some(at) = open.iter().position(|&o| o == opener) {
                        open.remove(at);
                        for &inner in &open[at..] {
                            self.openers[inner].overlaps = true;
                            self.openers[opener].overlaps = true;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Send the tokens to `out`, joining adjacent text.
    ///
    /// Where formatting overlaps, what is still open at a closing mark ends
    /// there and begins again after it: `*a _b* c_` is a strong `a _b_` and an
    /// emphasized ` c`. Curved quotes can't be split without adding quotation
    /// marks, so what ends inside of them is split at the opening quote.
    fn resolve(mut self, out: &mut dyn InlineSink<'s>) {
        self.mark_overlaps();
        let tokens = std::mem::take(&mut self.tokens);
        let mut resolver = Resolver {
            scanner: &self,
            out,
            stack: Vec::new(),
            run: Run::default(),
            skip: 0,
        };
        let mut tokens = tokens.into_iter().peekable();
        while let Some(token) = tokens.next() {
            match token {
                Token::Text(range) => resolver.text(range),
                Token::Open(opener) if self.openers[opener].close.is_none() => {
                    let next_is_text = matches!(tokens.peek(), Some(Token::Text(_)));
                    resolver.unmatched(&self.openers[opener], next_is_text);
                }
                Token::Open(opener) => resolver.open(opener),
                Token::Close(opener) => resolver.close(opener),
                Token::Item(item) => resolver.item(item),
            }
        }
        resolver.flush();
    }

    fn base_span(&self, range: Range<usize>) -> Span {
        Span::new(self.base + range.start, self.base + range.end)
    }

    fn flush(&mut self, end: usize) {
        if self.run < end {
            self.tokens.push(Token::Text(self.run..end));
        }
        self.run = end;
    }

    fn push(&mut self, inline: Inline, end: usize) {
        self.run = end;
        self.tokens.push(Token::Item(Item::Leaf(inline)));
    }

    fn push_atom(&mut self, start: usize, atom: Atom<'s>) -> usize {
        self.flush(start);
        self.tokens.extend(atom.items.into_iter().map(Token::Item));
        self.run = atom.end;
        atom.end
    }

    fn push_symbol(&mut self, at: usize) -> usize {
        match self.symbol(at) {
            Some(atom) => self.push_atom(at, atom),
            None => at + 1,
        }
    }

    /// Drop the backslash at `at`.
    fn escape(&mut self, at: usize) {
        self.flush(at);
        self.notes.escapes.push(self.base + at);
        self.run = at + 1;
    }

    fn single(&self, inline: Inline, end: usize) -> Option<Atom<'s>> {
        Some(Atom {
            end,
            items: vec![Item::Leaf(inline)],
        })
    }

    fn find(&mut self, needle: Needle, from: usize) -> Option<usize> {
        let finder = self.finders[needle as usize];
        if finder.searched && finder.from <= from && finder.found.is_none_or(|at| at >= from) {
            return finder.found;
        }
        let found =
            (from..self.bytes.len()).find(|&at| matches_needle(self.bytes, at, needle, self.text));
        self.finders[needle as usize] = Finder {
            searched: true,
            from,
            found,
        };
        found
    }

    fn char_before(&self, at: usize) -> Option<char> {
        self.text[..at].chars().next_back()
    }

    fn word_at(&self, at: usize) -> bool {
        self.text[at..].chars().next().is_some_and(is_word)
    }

    fn space_at(&self, at: usize) -> bool {
        self.bytes.get(at).is_none_or(|&b| is_space(b))
    }

    fn space_before(&self, at: usize) -> bool {
        at == 0 || is_space(self.bytes[at - 1])
    }

    fn starts_with(&self, at: usize, text: &str) -> bool {
        self.bytes[at..].starts_with(text.as_bytes())
    }

    // ── Line ends ─────────────────────────────────────────────────────────────

    /// Start of the ` +` that ends the line ending at `end`, and spaces before it.
    fn hard_break(&self, end: usize) -> Option<usize> {
        if !self.context.subs.post {
            return None;
        }
        let line = self.text[self.run..end].trim_end_matches([' ', '\t', '\r']);
        let before = line.strip_suffix('+')?;
        let kept = before.trim_end_matches([' ', '\t']);
        (kept.len() < before.len()).then_some(self.run + kept.len())
    }

    fn newline(&mut self, at: usize) -> usize {
        self.close_scripts();
        if let Some(start) = self.hard_break(at) {
            self.flush(start);
            let span = self.base_span(start..at + 1);
            self.push(Inline::LineBreak { span }, at + 1);
        } else if self.context.newlines == Newlines::Keep {
            return at + 1;
        } else {
            let line = self.text[self.run..at].trim_end_matches([' ', '\t', '\r']);
            let end = self.run + line.len();
            self.flush(end);
            let span = self.base_span(end..at + 1);
            let inline = if self.context.newlines == Newlines::Hard {
                Inline::LineBreak { span }
            } else {
                Inline::SoftBreak { span }
            };
            self.push(inline, at + 1);
        }
        let mut next = at + 1;
        while self.context.lines && next < self.bytes.len() {
            let newline = self.find(Needle::Newline, next);
            let end = newline.map_or(self.bytes.len(), |n| n + 1);
            let line = self.text[next..end].trim_ascii_end();
            let span = self.base_span(next..end);
            let inline = if let Some(text) = comment_line(line) {
                Inline::Comment {
                    text: text.to_string(),
                    span,
                }
            } else if let Some((name, target, text)) = parse_directive(line) {
                Inline::Directive {
                    name: name.to_string(),
                    target: target.to_string(),
                    text: text.to_string(),
                    span,
                }
            } else {
                break;
            };
            self.push(inline, end);
            next = end;
        }
        next
    }

    // ── Formatting marks ──────────────────────────────────────────────────────

    fn is_open(&self, kind: Kind) -> bool {
        self.open[kind as usize].is_some()
    }

    /// Whether a mark of `kind` is open and has content before `at`.
    fn can_close(&self, kind: Kind, at: usize) -> bool {
        self.open[kind as usize].is_some_and(|opener| self.openers[opener].end < at)
    }

    /// Superscript and subscript can't contain spaces.
    fn close_scripts(&mut self) {
        self.open[Kind::Superscript as usize] = None;
        self.open[Kind::Subscript as usize] = None;
    }

    fn open(&mut self, kind: Kind, marker: usize, len: usize, prefix: Prefix) -> usize {
        self.flush(prefix.start);
        self.open[kind as usize] = Some(self.openers.len());
        self.run = marker + len;
        self.tokens.push(Token::Open(self.openers.len()));
        self.openers.push(Opener {
            kind,
            start: prefix.start,
            marker,
            end: marker + len,
            escaped: prefix.escaped,
            attrs: prefix.attrs,
            close: None,
            overlaps: false,
        });
        marker + len
    }

    fn close(&mut self, kind: Kind, at: usize, len: usize) -> usize {
        let end = at + len;
        let Some(index) = self.open[kind as usize].take() else {
            return end;
        };
        if kind.is_quotes() {
            // Quotes that overlap other quotes have no place in a tree.
            for other in [Kind::DoubleQuotes, Kind::SingleQuotes] {
                if self.open[other as usize].is_some_and(|opener| opener > index) {
                    self.open[other as usize] = None;
                }
            }
        }
        self.flush(at);
        let opener = &mut self.openers[index];
        if opener.escaped {
            // Stays unmatched, without its backslashes.
            let dropped = opener.start..opener.marker;
            opener.start = opener.marker;
            let base = self.base;
            self.notes.escapes.extend(dropped.map(|at| base + at));
            self.tokens.push(Token::Text(at..end));
        } else {
            opener.close = Some(at..end);
            self.tokens.push(Token::Close(index));
        }
        self.run = end;
        end
    }

    fn has_double_after(&mut self, mark: u8, at: usize) -> bool {
        let slot = match mark {
            b'*' => 0,
            b'_' => 1,
            b'`' => 2,
            _ => 3,
        };
        let last = *self.last_double[slot]
            .get_or_insert_with(|| self.bytes.windows(2).rposition(|w| w == [mark, mark]));
        last.is_some_and(|last| last >= at)
    }

    /// Open or close formatting at the mark at `at`; `None` if it is text.
    fn mark(&mut self, at: usize, prefix: Prefix) -> Option<usize> {
        if !self.context.subs.quotes {
            return None;
        }
        let mark = self.bytes[at];
        let plain = !prefix.escaped && prefix.attrs.is_none();
        let next = self.bytes.get(at + 1).copied();
        let Some((single, double)) = kinds_of(mark) else {
            let kind = if mark == b'^' {
                Kind::Superscript
            } else {
                Kind::Subscript
            };
            if plain && self.can_close(kind, at) {
                return Some(self.close(kind, at, 1));
            }
            let opens = !self.is_open(kind) && next.is_some_and(|b| !is_space(b) && b != mark);
            return opens.then(|| self.open(kind, at, 1, prefix));
        };
        if mark == b'`' && plain {
            let quotes = match next {
                Some(b'"') => Some(Kind::DoubleQuotes),
                Some(b'\'') => Some(Kind::SingleQuotes),
                _ => None,
            };
            if let Some(kind) = quotes
                && self.can_close(kind, at)
                && !self.space_before(at)
                && !self.word_at(at + 2)
            {
                return Some(self.close(kind, at, 2));
            }
        }
        if next == Some(mark) && self.spent_double != Some(at) {
            if plain && self.can_close(double, at) {
                return Some(self.close(double, at, 2));
            }
            if !self.is_open(double) && self.has_double_after(mark, at + 3) {
                return Some(self.open(double, at, 2, prefix));
            }
        }
        let quote_follows = mark == b'`' && matches!(next, Some(b'"' | b'\'' | b'`'));
        if plain
            && self.can_close(single, at)
            && !self.space_before(at)
            && !self.word_at(at + 1)
            && !quote_follows
        {
            return Some(self.close(single, at, 1));
        }
        let boundary = prefix.escaped || self.constrained(mark, prefix.start);
        if !self.is_open(single) && boundary && !self.space_at(at + 1) {
            return Some(self.open(single, at, 1, prefix));
        }
        None
    }

    /// Whether the character before `start` allows a single `mark` to open.
    fn constrained(&self, mark: u8, start: usize) -> bool {
        self.char_before(start).is_none_or(|c| {
            !is_word(c)
                && !matches!(c, ';' | ':' | '}')
                && !(mark == b'#' && c == '&')
                && !(mark == b'`' && matches!(c, '"' | '\'' | '`'))
        })
    }

    /// Open `` "` `` or `` '` `` at `at`.
    fn open_quotes(&mut self, at: usize, start: usize, escaped: bool) -> Option<usize> {
        if !self.context.subs.quotes {
            return None;
        }
        let kind = match self.bytes[at] {
            b'"' => Kind::DoubleQuotes,
            _ => Kind::SingleQuotes,
        };
        let boundary = escaped
            || self.char_before(start).is_none_or(|c| {
                !is_word(c)
                    && !matches!(c, ';' | ':' | '}')
                    && !(kind == Kind::SingleQuotes && c == '`')
            });
        let opens = self.bytes.get(at + 1) == Some(&b'`')
            && !self.is_open(kind)
            && boundary
            && !self.space_at(at + 2);
        opens.then(|| {
            let prefix = Prefix {
                start,
                escaped,
                attrs: None,
            };
            self.open(kind, at, 2, prefix)
        })
    }

    /// End of the attributes that start at `at`, if a mark follows them.
    fn mark_attrs(&self, at: usize) -> Option<usize> {
        let len = self.bytes[at + 1..]
            .iter()
            .position(|b| matches!(b, b'[' | b']'))?;
        let end = at + 1 + len;
        let follows = self.bytes.get(end + 1).is_some_and(|&b| is_mark(b));
        (len > 0 && self.bytes[end] == b']' && follows).then_some(end)
    }

    fn bracket(&mut self, at: usize) -> usize {
        if let Some(atom) = self.anchor(at) {
            return self.push_atom(at, atom);
        }
        let Some(end) = self.mark_attrs(at) else {
            return at + 1;
        };
        let prefix = Prefix {
            start: at,
            escaped: false,
            attrs: Some(at + 1..end),
        };
        self.mark(end + 1, prefix).unwrap_or(at + 1)
    }

    fn backslash(&mut self, at: usize) -> usize {
        let next = at + 1;
        let Some(&byte) = self.bytes.get(next) else {
            return next;
        };
        if let Some(end) = self.escaped_double(at) {
            return end;
        }
        let prefix = Prefix {
            start: at,
            escaped: true,
            attrs: None,
        };
        let double = self.bytes.get(at + 2).copied();
        if byte == b'\\'
            && let Some(mark) = double
            && kinds_of(mark).is_some()
            && self.bytes.get(at + 3) == Some(&mark)
        {
            return self.mark(at + 2, prefix).unwrap_or(next);
        }
        if is_mark(byte)
            && let Some(end) = self.mark(next, prefix)
        {
            return end;
        }
        match byte {
            b'"' | b'\'' if self.starts_with(at + 2, "`") => {
                self.open_quotes(next, at, true).unwrap_or(next)
            }
            b'[' => {
                if let Some(atom) = self.anchor(next) {
                    self.escape(at);
                    atom.end
                } else if let Some(end) = self.mark_attrs(next) {
                    self.escape(at);
                    end + 1
                } else {
                    next
                }
            }
            b'{' => match self.attribute_name(next) {
                Some(end) => {
                    self.escape(at);
                    end
                }
                None => next,
            },
            b'+' | b'$' => match self.atom(next) {
                Some(_) => {
                    self.escape(at);
                    let marker = self.bytes[next..].iter().take_while(|&&b| b == byte);
                    next + marker.count().min(3)
                }
                None => next,
            },
            b'<' | b'(' | b'.' | b'-' | b'=' | b'&' | b'\'' | b'`' => match self.atom(next) {
                Some(atom) => {
                    self.escape(at);
                    atom.end
                }
                None => next,
            },
            _ => next,
        }
    }

    /// `\**text**`: one backslash only rules out the doubled mark, so that the
    /// outer marks can still open and close as single ones.
    fn escaped_double(&mut self, at: usize) -> Option<usize> {
        let next = at + 1;
        let mark = self.bytes[next];
        let (single, double) = kinds_of(mark)?;
        let applies = self.context.subs.quotes
            && self.bytes.get(at + 2) == Some(&mark)
            && !self.is_open(single)
            && !self.is_open(double)
            && self.has_double_after(mark, at + 4)
            && self.constrained(mark, at);
        if !applies {
            return None;
        }
        self.escape(at);
        let mut rest = self.bytes[at + 4..].windows(2);
        let closing = rest.position(|pair| pair == [mark, mark]);
        self.spent_double = closing.map(|n| at + 4 + n);
        let prefix = Prefix {
            start: next,
            escaped: false,
            attrs: None,
        };
        self.open(single, next, 1, prefix);
        Some(at + 3)
    }

    // ── Other constructs ──────────────────────────────────────────────────────

    fn atom(&mut self, at: usize) -> Option<Atom<'s>> {
        let macros = self.context.subs.macros;
        match self.bytes[at] {
            b'+' | b'$' => self.passthrough(at),
            b'{' => self.attribute(at),
            b'<' if macros && self.starts_with(at, "<<") => self.xref(at),
            b'<' if macros && self.scheme_at(at + 1) => self.angle_url(at),
            b'(' if macros && self.starts_with(at, "((") => self.index_term(at),
            _ => self.symbol(at),
        }
    }

    /// `{name}`. References are replaced before macros are recognized, so one
    /// can be the start of a URL.
    fn attribute(&mut self, at: usize) -> Option<Atom<'s>> {
        let end = self.attribute_name(at)?;
        let name = &self.text[at + 1..end - 1];
        let span = self.base_span(at..end);
        if name.contains(':') {
            self.notes.actions.push(span.start..span.end);
            let inline = Inline::AttributeRef {
                name: name.to_string(),
                value: Arc::from(&self.text[at..end]),
                content: Arc::from([]),
                span,
            };
            return self.single(inline, end);
        }
        let key = name.to_lowercase();
        let known = match self.context.attrs.get(&key) {
            Some(known) => known.clone(),
            None => Attribute {
                value: Arc::from(intrinsic_attribute(&key)?),
                content: Arc::from([]),
            },
        };
        if self.context.subs.macros
            && self.begins_url(&known.value, end)
            && let Some(link) = self.url(at, end, false)
        {
            return Some(link);
        }
        let has_link = |inline: &Inline| matches!(inline, Inline::Link { .. });
        let content = if self.context.in_link && known.content.iter().any(has_link) {
            Arc::from([])
        } else {
            known.content
        };
        let inline = Inline::AttributeRef {
            name: name.to_string(),
            value: known.value,
            content,
            span,
        };
        self.single(inline, end)
    }

    /// Whether `value` with the text at `end` after it begins with the scheme
    /// of a URL and has nothing that would end the URL.
    fn begins_url(&self, value: &str, end: usize) -> bool {
        const LONGEST: usize = "https://".len();
        if value.contains(|c: char| c.is_ascii_whitespace() || "[]<>".contains(c)) {
            return false;
        }
        let mut start: Vec<u8> = value.bytes().take(LONGEST).collect();
        start.extend(self.bytes[end..].iter().take(LONGEST - start.len()));
        SCHEMES
            .iter()
            .any(|scheme| start.starts_with(scheme.as_bytes()))
    }

    /// `target` with its references replaced, if it has any.
    fn resolved(&self, target: &str) -> Option<String> {
        match resolve_references(target, self.context.attrs) {
            Cow::Borrowed(_) => None,
            Cow::Owned(resolved) => Some(resolved),
        }
    }

    fn symbol(&self, at: usize) -> Option<Atom<'s>> {
        if !self.context.subs.replacements {
            return None;
        }
        let symbol = |source: &str, text: &str| {
            let end = at + source.len();
            let inline = Inline::Symbol {
                source: source.to_string(),
                text: text.to_string(),
                span: self.base_span(at..end),
            };
            self.single(inline, end)
        };
        if self.starts_with(at, "`'") {
            return symbol("`'", "\u{2019}");
        }
        if self.bytes[at] == b'\'' {
            let before = self.text[..at]
                .strip_suffix('\\')
                .unwrap_or(&self.text[..at]);
            let in_word = before.ends_with(char::is_alphanumeric)
                && self.text[at + 1..].starts_with(char::is_alphabetic);
            return if in_word {
                symbol("'", "\u{2019}")
            } else {
                None
            };
        }
        const FIXED: [(&str, &str); 8] = [
            ("(C)", "\u{a9}"),
            ("(R)", "\u{ae}"),
            ("(TM)", "\u{2122}"),
            ("...", "\u{2026}"),
            ("->", "\u{2192}"),
            ("=>", "\u{21d2}"),
            ("<-", "\u{2190}"),
            ("<=", "\u{21d0}"),
        ];
        if let Some((source, text)) = FIXED
            .iter()
            .find(|(source, _)| self.starts_with(at, source))
        {
            return symbol(source, text);
        }
        if self.starts_with(at, "--") {
            let escaped = self.char_before(at) == Some('\\');
            let spaced = (escaped || self.space_before(at)) && self.space_at(at + 2);
            let joined =
                (escaped || self.char_before(at).is_some_and(is_word)) && self.word_at(at + 2);
            return if spaced || joined {
                symbol("--", "\u{2014}")
            } else {
                None
            };
        }
        if self.bytes[at] == b'&' {
            let len = self.bytes[at..].iter().take(12).position(|&b| b == b';')?;
            let source = self.text.get(at..at + len + 1)?;
            return symbol(source, &character_reference(&source[1..len])?);
        }
        None
    }

    fn passthrough(&mut self, at: usize) -> Option<Atom<'s>> {
        if !self.context.subs.passthroughs {
            return None;
        }
        let (needle, len, form) = if self.starts_with(at, "+++") {
            (Needle::TriplePlus, 3, PassForm::TriplePlus)
        } else if self.starts_with(at, "++") {
            (Needle::DoublePlus, 2, PassForm::DoublePlus)
        } else if self.starts_with(at, "$$") {
            (Needle::Dollars, 2, PassForm::Dollars)
        } else if self.bytes[at] == b'+' {
            let boundary = self
                .char_before(at)
                .is_none_or(|c| !is_word(c) && !matches!(c, ';' | ':'));
            if !boundary || self.space_at(at + 1) {
                return None;
            }
            (Needle::Plus, 1, PassForm::Plus)
        } else {
            return None;
        };
        let start = at + len;
        let end = self.find(needle, start + 1)?;
        let inline = Inline::Passthrough {
            content: normalize_newlines(&self.text[start..end]).into_owned(),
            form,
            children: Vec::new(),
            span: self.base_span(at..end + len),
        };
        self.single(inline, end + len)
    }

    /// End of the `{name}`, `{counter:…}` or `{set:…}` at `at`.
    fn attribute_name(&mut self, at: usize) -> Option<usize> {
        if !self.context.subs.attributes {
            return None;
        }
        let name = &self.text[at + 1..];
        if ["counter:", "counter2:", "set:"]
            .iter()
            .any(|action| name.starts_with(action))
        {
            let end = self.find(Needle::CloseBrace, at)?;
            let newline = self.find(Needle::Newline, at);
            let valid = newline.is_none_or(|newline| end < newline) && self.bytes[end - 1] != b':';
            return valid.then_some(end + 1);
        }
        let len = name
            .find(|c| !is_word(c) && c != '-')
            .filter(|&len| len > 0 && !name.starts_with('-'))?;
        (name.as_bytes()[len] == b'}').then_some(at + len + 2)
    }

    /// Length of the id at `at`.
    fn id_len(&self, at: usize) -> usize {
        let rest = &self.text[at..];
        if !rest.starts_with(|c: char| c.is_alphabetic() || matches!(c, '_' | ':')) {
            return 0;
        }
        rest.find(|c| !is_word(c) && !matches!(c, '-' | ':' | '.'))
            .unwrap_or(rest.len())
    }

    /// `[[id,reftext]]` or `[[[id,reftext]]]`
    fn anchor(&mut self, at: usize) -> Option<Atom<'s>> {
        let (len, needle, form) = if !self.context.subs.macros {
            return None;
        } else if self.starts_with(at, "[[[") {
            (3, Needle::BibliographyEnd, AnchorForm::Bibliography)
        } else if self.starts_with(at, "[[") {
            (2, Needle::AnchorEnd, AnchorForm::Brackets)
        } else {
            return None;
        };
        let start = at + len;
        let id_end = start + self.id_len(start);
        if id_end == start {
            return None;
        }
        let end = self.find(needle, id_end)?;
        let reftext = match &self.text[id_end..end] {
            "" => None,
            rest if rest.contains('\n') => return None,
            rest => {
                Some(rest.strip_prefix(',')?.trim_ascii().to_string()).filter(|t| !t.is_empty())
            }
        };
        let inline = Inline::Anchor {
            id: self.text[start..id_end].to_string(),
            reftext,
            form,
            span: self.base_span(at..end + len),
        };
        self.single(inline, end + len)
    }

    /// `<<id>>` or `<<id,text>>`
    fn xref(&mut self, at: usize) -> Option<Atom<'s>> {
        let start = at + 2;
        let first = self.text[start..].chars().next()?;
        if self.context.in_link || !(is_word(first) || matches!(first, '#' | '/' | '.' | ':' | '{'))
        {
            return None;
        }
        let end = self.find(Needle::XrefEnd, start)?;
        let content = &self.text[start..end];
        let id_len = content.find(',').unwrap_or(content.len());
        let children = if id_len < content.len() {
            let text = content[id_len + 1..].trim_ascii();
            let from = end - content[id_len + 1..].trim_ascii_start().len();
            self.nested(from..from + text.len(), b"", true)
        } else {
            Vec::new()
        };
        let url = content[..id_len].trim_ascii_end();
        self.link(url, LinkForm::Xref, LinkContent::new(children), at..end + 2)
    }

    fn link(
        &self,
        url: &str,
        form: LinkForm,
        content: LinkContent<'s>,
        range: Range<usize>,
    ) -> Option<Atom<'s>> {
        let end = range.end;
        let span = self.base_span(range);
        let link = Inline::Link {
            url: url.to_string(),
            resolved: self.resolved(url),
            children: Vec::new(),
            target: content.target,
            form,
            attrs: content.attrs,
            span,
        };
        let mut items = vec![Item::Start(link)];
        items.extend(content.items);
        items.push(Item::End(span));
        Some(Atom { items, end })
    }

    fn index_term(&mut self, at: usize) -> Option<Atom<'s>> {
        let end = self.find(Needle::IndexEnd, at + 3)?;
        let content = &self.text[at + 2..end];
        let concealed = content
            .strip_prefix('(')
            .and_then(|c| c.strip_suffix(')'))
            .filter(|c| !c.is_empty());
        let terms = match concealed {
            Some(terms) => terms
                .split(',')
                .map(|t| t.trim_ascii().to_string())
                .collect(),
            None => vec![content.to_string()],
        };
        let inline = Inline::IndexTerm {
            terms,
            visible: concealed.is_none(),
            span: self.base_span(at..end + 2),
        };
        self.single(inline, end + 2)
    }

    /// Parse the part `range` of the text as the content of a macro.
    fn nested(&mut self, range: Range<usize>, escapable: &[u8], in_link: bool) -> Vec<Item<'s>> {
        let context = Context {
            lines: false,
            in_link: self.context.in_link || in_link,
            in_footnote: self.context.in_footnote || !in_link,
            ..*self.context
        };
        self.nested_in(range, escapable, &context)
    }

    fn nested_in(
        &mut self,
        range: Range<usize>,
        escapable: &[u8],
        context: &Context<'_>,
    ) -> Vec<Item<'s>> {
        let base = self.base + range.start;
        let text = &self.text[range];
        let mut out = Vec::new();
        match unescape(text, base, escapable, false) {
            None => scan(text, base, context, &mut out, self.notes),
            Some((text, map)) => {
                let mut items: Vec<Item<'_>> = Vec::new();
                let mut notes = Notes::default();
                scan(&text, 0, context, &mut items, &mut notes);
                out.extend(items.into_iter().map(|item| item.rebased(&map)));
                let position = |at| map.span(Span::new(at, at)).start;
                let escapes = notes.escapes.into_iter().map(position);
                self.notes.escapes.extend(escapes);
                let actions = notes.actions.into_iter();
                self.notes
                    .actions
                    .extend(actions.map(|range| position(range.start)..position(range.end)));
            }
        }
        out
    }

    /// What `pass:names[…]` with the content `range` means.
    fn substituted(&mut self, range: Range<usize>, names: &str) -> Vec<Inline> {
        let context = Context {
            lines: false,
            subs: Subs::named(names),
            newlines: Newlines::Keep,
            ..*self.context
        };
        let mut builder = Builder::default();
        for item in self.nested_in(range, b"]", &context) {
            match item {
                Item::Text(text, span) => builder.text(text, span),
                Item::Leaf(inline) => builder.inline(inline),
                Item::Start(inline) => builder.open_inline(inline),
                Item::End(span) => builder.close(span),
            }
        }
        builder.finish_inlines()
    }

    /// The bracket that closes the macro bracket at `open`: the first unescaped
    /// one that isn't the end of a macro or a mark's attributes in between.
    fn closing_bracket(&mut self, open: usize) -> Option<usize> {
        if self.brackets.is_none() {
            self.brackets = Some(self.match_brackets());
        }
        let matched = self.brackets.as_ref().and_then(|b| b.get(&open).copied());
        matched.or_else(|| self.find(Needle::CloseBracket, open + 1))
    }

    fn match_brackets(&self) -> HashMap<usize, usize> {
        let mut matches = HashMap::new();
        let mut open = Vec::new();
        let mut in_macro = false;
        let mut at = 0;
        while at < self.bytes.len() {
            match self.bytes[at] {
                b'\\' if self.bytes.get(at + 1) == Some(&b']') => at += 1,
                b':' => in_macro = true,
                b'[' if in_macro => {
                    open.push(at);
                    in_macro = false;
                }
                b'[' => {
                    if let Some(end) = self.mark_attrs(at) {
                        at = end;
                    }
                }
                b']' => {
                    if let Some(start) = open.pop() {
                        matches.insert(start, at);
                    }
                }
                byte if is_space(byte) => in_macro = false,
                _ => {}
            }
            at += 1;
        }
        matches
    }

    // ── Macros and URLs ───────────────────────────────────────────────────────

    fn scheme_at(&self, at: usize) -> bool {
        SCHEMES.iter().any(|scheme| self.starts_with(at, scheme))
    }

    fn colon(&mut self, at: usize) -> usize {
        let word = self.bytes[self.run..at]
            .iter()
            .rev()
            .take_while(|b| b.is_ascii_alphanumeric())
            .count();
        let mut start = at - word;
        let url = self.context.subs.macros && self.scheme_at(start);
        if !url {
            // As in Asciidoctor, text may directly precede the name.
            let Some(name) = macro_name(&self.text[start..at]) else {
                return at + 1;
            };
            let subs = self.context.subs;
            if !(if name == "pass" {
                subs.passthroughs
            } else {
                subs.macros
            }) {
                return at + 1;
            }
            start = at - name.len();
        }
        let escaped = start > self.run && self.bytes[start - 1] == b'\\';
        let atom = if url {
            self.url(start, at + 3, escaped)
        } else {
            self.inline_macro(start, at)
        };
        match atom {
            Some(_) if escaped => {
                self.escape(start - 1);
                if url { at + 3 } else { at + 1 }
            }
            Some(atom) => self.push_atom(start, atom),
            None => at + 1,
        }
    }

    /// A URL that starts at `start` and goes on at least up to `from`.
    fn url(&mut self, start: usize, from: usize, escaped: bool) -> Option<Atom<'s>> {
        let boundary = escaped
            || start == self.run
            || matches!(
                self.bytes[start - 1],
                b' ' | b'\t'
                    | b'\n'
                    | b'<'
                    | b'>'
                    | b'('
                    | b')'
                    | b'['
                    | b']'
                    | b';'
                    | b'"'
                    | b'\''
            );
        if self.context.in_link || !boundary {
            return None;
        }
        let mut end = from;
        while let Some(&byte) = self.bytes.get(end) {
            if is_space(byte) || matches!(byte, b'[' | b']' | b'<' | b'>') || self.closes(end) {
                break;
            }
            end += 1;
        }
        if self.bytes.get(end) == Some(&b'[')
            && (end > from || self.bytes[from - 1] == b'}')
            && let Some(close) = self.closing_bracket(end)
        {
            let content = self.link_text(end + 1..close, false);
            return self.link(
                &self.text[start..end],
                LinkForm::Url,
                content,
                start..close + 1,
            );
        }
        let url = self.text[start..end].trim_end_matches([',', '.', '?', '!', ':', ';', ')']);
        if url.len() <= from - start {
            return None;
        }
        let range = start..start + url.len();
        self.link(url, LinkForm::Bare, LinkContent::default(), range)
    }

    /// Whether the byte at `at`, inside a URL, closes open formatting.
    fn closes(&self, at: usize) -> bool {
        let byte = self.bytes[at];
        let open = match kinds_of(byte) {
            Some((single, double)) => {
                self.is_open(single)
                    || self.is_open(double)
                    || (byte == b'`'
                        && (self.is_open(Kind::DoubleQuotes) || self.is_open(Kind::SingleQuotes)))
            }
            None if byte == b'^' => self.is_open(Kind::Superscript),
            None if byte == b'~' => self.is_open(Kind::Subscript),
            None => false,
        };
        open && !self.word_at(at + 1)
    }

    fn angle_url(&mut self, at: usize) -> Option<Atom<'s>> {
        let end = self.find(Needle::Greater, at)?;
        if self.context.in_link
            || self
                .find(Needle::Space, at)
                .is_some_and(|space| space < end)
        {
            return None;
        }
        let url = &self.text[at + 1..end];
        self.link(url, LinkForm::Angle, LinkContent::default(), at..end + 1)
    }

    fn email(&mut self, at: usize) -> usize {
        let local = self.bytes[self.run..at]
            .iter()
            .rev()
            .take_while(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'%' | b'+' | b'&')
            })
            .count();
        let skipped = self.bytes[at - local..at]
            .iter()
            .take_while(|b| !b.is_ascii_alphanumeric() && **b != b'_')
            .count();
        let start = at - local + skipped;
        let before = (start > 0).then(|| self.bytes[start - 1]);
        if start == at
            || self.context.in_link
            || matches!(before, Some(b'>' | b':' | b'/'))
            || self.char_before(start).is_some_and(is_word)
        {
            return at + 1;
        }
        let domain_len = self.bytes[at + 1..]
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            .count();
        let mut domain = &self.text[at + 1..at + 1 + domain_len];
        let valid = loop {
            let Some((host, tld)) = domain.rsplit_once('.') else {
                break false;
            };
            if (2..=5).contains(&tld.len()) && tld.bytes().all(|b| b.is_ascii_alphabetic()) {
                break host.starts_with(|c: char| c.is_ascii_alphanumeric());
            }
            domain = host;
        };
        if !valid {
            return at + 1;
        }
        let end = at + 1 + domain.len();
        if before == Some(b'\\') && start > self.run {
            self.escape(start - 1);
            return end;
        }
        let url = &self.text[start..end];
        match self.link(url, LinkForm::Email, LinkContent::default(), start..end) {
            Some(atom) => self.push_atom(start, atom),
            None => at + 1,
        }
    }

    fn inline_macro(&mut self, start: usize, colon: usize) -> Option<Atom<'s>> {
        let name = &self.text[start..colon];
        let from = colon + 1;
        if self.bytes.get(from) == Some(&b':') {
            return None;
        }
        // `link:++url++[text]` allows any character in the URL.
        let quoted_end = if name == "link" && self.starts_with(from, "++") {
            self.find(Needle::DoublePlus, from + 2)
                .filter(|&end| self.bytes.get(end + 2) == Some(&b'['))
        } else {
            None
        };
        let (target, open) = match quoted_end {
            Some(end) => (from + 2..end, end + 2),
            None => {
                let open = self.find(Needle::OpenBracket, from)?;
                (from..open, open)
            }
        };
        let quoted = quoted_end.is_some();
        let spaced = !quoted && self.find(Needle::Space, from).is_some_and(|at| at < open);
        let multiline = spaced && self.find(Needle::Newline, from).is_some_and(|at| at < open);
        let target = &self.text[target];
        if multiline || (spaced && (self.space_at(from) || self.space_before(open))) {
            return None;
        }
        let close = self.closing_bracket(open)?;
        let content = open + 1..close;
        let text = &self.text[content.clone()];
        let end = close + 1;
        let range = start..end;
        let span = self.base_span(range.clone());
        let generic = || Inline::Macro {
            name: name.to_string(),
            target: target.to_string(),
            text: text.to_string(),
            span,
        };
        match name {
            "kbd" | "btn" | "indexterm" | "indexterm2" => {
                (target.is_empty() && !text.is_empty()).then(|| self.single(generic(), end))?
            }
            "menu" | "icon" => (!target.is_empty()).then(|| self.single(generic(), end))?,
            "image" => {
                if target.is_empty() {
                    return None;
                }
                let mut image = attrs::image(target, &unescape_brackets(text));
                image.resolved = self.resolved(target);
                self.single(Inline::Image(image, span), end)
            }
            "stem" | "latexmath" | "asciimath" => {
                if !target.is_empty() {
                    return None;
                }
                let content = unescape_brackets(text).into_owned();
                let inline = Inline::MathInline {
                    content,
                    flavor: Some(name.to_string()),
                    span,
                };
                self.single(inline, end)
            }
            "pass" => {
                let subs = |b: u8| b.is_ascii_lowercase() || matches!(b, b',' | b'-');
                if !target.bytes().all(subs) {
                    return None;
                }
                let children = match target {
                    "" => Vec::new(),
                    names => self.substituted(content, names),
                };
                let inline = Inline::Passthrough {
                    content: unescape_brackets(text).into_owned(),
                    form: PassForm::Macro(target.to_string()),
                    children,
                    span,
                };
                self.single(inline, end)
            }
            "anchor" => {
                if target.is_empty() || self.id_len(from) != target.len() {
                    return None;
                }
                let reftext = Some(unescape_brackets(text).into_owned()).filter(|t| !t.is_empty());
                let inline = Inline::Anchor {
                    id: target.to_string(),
                    reftext,
                    form: AnchorForm::Macro,
                    span,
                };
                self.single(inline, end)
            }
            "footnote" | "footnoteref" => {
                if self.context.in_footnote || !target.chars().all(|c| is_word(c) || c == '-') {
                    return None;
                }
                let (label, content) = if name == "footnote" {
                    (target, content)
                } else if target.is_empty() {
                    match text.find(',') {
                        Some(comma) => {
                            (text[..comma].trim_ascii(), content.start + comma + 1..close)
                        }
                        None => (text.trim_ascii(), close..close),
                    }
                } else {
                    return None;
                };
                let label = Some(label.to_string()).filter(|l| !l.is_empty());
                if content.is_empty() {
                    let label = label?;
                    return self.single(Inline::FootnoteRef { label, span }, end);
                }
                let mut items = vec![Item::Start(Inline::FootnoteDef {
                    label,
                    children: Vec::new(),
                    span,
                })];
                items.extend(self.nested(content, b"]", false));
                items.push(Item::End(span));
                Some(Atom { items, end })
            }
            _ => {
                if self.context.in_link {
                    return None;
                }
                let form = match name {
                    "xref" => LinkForm::XrefMacro,
                    "mailto" => LinkForm::Mailto,
                    _ => LinkForm::Macro,
                };
                if form != LinkForm::Macro && target.is_empty()
                    || form != LinkForm::XrefMacro && spaced
                {
                    return None;
                }
                let content = self.link_text(content, name == "mailto");
                let mut atom = self.link(target, form, content, range)?;
                if quoted
                    && let Some(Item::Start(Inline::Link { resolved, .. })) = atom.items.first_mut()
                {
                    *resolved = None;
                }
                Some(atom)
            }
        }
    }

    /// Split the content of a link macro's brackets into link text, window and
    /// other attributes. As in Asciidoctor, it is an attribute list only if it
    /// has an equals sign (or, for `mailto`, a comma).
    fn link_text(&mut self, range: Range<usize>, mailto: bool) -> LinkContent<'s> {
        let source = &self.text[range.clone()];
        let mut attrs = AttrList::default();
        let mut text = range.clone();
        let mut escapable: &[u8] = b"]";
        if source.contains('=') || (mailto && source.contains(',')) {
            text = range.start..range.start;
            let entries = attrs::split(source);
            if let Some(first) = entries.first().filter(|entry| entry.key.is_none()) {
                text = range.start + first.value.start..range.start + first.value.end;
                if first.quote == Some(b'"') {
                    escapable = b"]\"";
                }
            }
            attrs = attrs::parse(&unescape_brackets(source));
            if !attrs.positional.is_empty() {
                attrs.positional.remove(0);
            }
        }
        let mut target = attrs.take("window");
        let mut children = self.nested(text.clone(), escapable, true);
        if let Some(Item::Text(last, _)) = children.last()
            && last.ends_with('^')
            && target.is_none()
        {
            target = Some("_blank".to_string());
            children = self.nested(text.start..text.end - 1, escapable, true);
        }
        LinkContent {
            items: children,
            target,
            attrs,
        }
    }
}

/// What the brackets of a link macro hold.
#[derive(Default)]
struct LinkContent<'s> {
    items: Vec<Item<'s>>,
    target: Option<String>,
    attrs: AttrList,
}

impl<'s> LinkContent<'s> {
    fn new(items: Vec<Item<'s>>) -> Self {
        LinkContent {
            items,
            ..LinkContent::default()
        }
    }
}

// ── Resolving ─────────────────────────────────────────────────────────────────

/// Adjacent text, copied only if parts of the source between it are dropped.
#[derive(Default)]
struct Run {
    joined: String,
    start: usize,
    /// Text that isn't in `joined` yet.
    last: Range<usize>,
}

/// Formatting that is open in the output.
#[derive(Clone, Copy)]
struct Part {
    opener: usize,
    /// Where it begins, or begins again.
    from: usize,
    /// Its span once it has content; formatting without any is dropped.
    span: Option<Span>,
}

struct Resolver<'r, 's, 'c, 'e> {
    scanner: &'r Scanner<'s, 'c, 'e>,
    out: &'r mut dyn InlineSink<'s>,
    stack: Vec<Part>,
    run: Run,
    /// Text before this position is already part of a symbol.
    skip: usize,
}

impl<'s> Resolver<'_, 's, '_, '_> {
    fn opener(&self, index: usize) -> &Opener {
        &self.scanner.openers[index]
    }

    /// Range of the closing mark of an opener that has one.
    fn closing(&self, index: usize) -> Range<usize> {
        self.opener(index).close.clone().unwrap_or(0..0)
    }

    fn text(&mut self, range: Range<usize>) {
        let range = range.start.max(self.skip)..range.end;
        if range.is_empty() {
            return;
        }
        let run = &mut self.run;
        if run.last.is_empty() {
            run.start = range.start;
            run.last = range;
        } else if run.last.end == range.start {
            run.last.end = range.end;
        } else {
            run.joined.push_str(&self.scanner.text[run.last.clone()]);
            run.last = range;
        }
    }

    /// Begin the open formatting that had no content so far.
    fn begin(&mut self) {
        let mut limit = usize::MAX;
        for index in 0..self.stack.len() {
            let Part { opener, from, span } = self.stack[index];
            let closing = self.closing(opener);
            if span.is_none() {
                let own = self.opener(opener);
                let span = self
                    .scanner
                    .base_span(from..closing.end.min(limit).max(from));
                let attrs = own.attrs.clone().map(|range| &self.scanner.text[range]);
                self.out
                    .open_inline(formatting(own.kind, attrs, own.overlaps, span));
                self.stack[index].span = Some(span);
            }
            limit = limit.min(closing.start);
        }
    }

    fn flush(&mut self) {
        let Run {
            mut joined,
            start,
            last,
        } = std::mem::take(&mut self.run);
        if last.is_empty() {
            return;
        }
        let end = last.end;
        let source: &'s str = self.scanner.text;
        let last = &source[last];
        let text = if joined.is_empty() {
            normalize_newlines(last)
        } else {
            joined.push_str(last);
            Cow::Owned(normalize_newlines(&joined).into_owned())
        };
        self.begin();
        let span = self.scanner.base_span(start..end);
        // Without the substitution of special characters, `<` is output markup.
        if self.scanner.context.subs.special || !text.contains(['<', '>', '&']) {
            self.out.text(text, span);
        } else {
            self.out.inline(Inline::RawInline {
                format: "html".to_string(),
                content: text.into_owned(),
                span,
            });
        }
    }

    fn item(&mut self, item: Item<'s>) {
        self.flush();
        self.begin();
        match item {
            Item::Text(text, span) => self.out.text(text, span),
            Item::Leaf(inline) => self.out.inline(inline),
            Item::Start(inline) => self.out.open_inline(inline),
            Item::End(span) => self.out.close(span),
        }
    }

    /// A mark that isn't closed.
    fn unmatched(&mut self, opener: &Opener, next_is_text: bool) {
        let end = opener.end;
        // `` `' `` is an apostrophe if it isn't part of code.
        let apostrophe = opener.kind == Kind::Code
            && !opener.escaped
            && opener.attrs.is_none()
            && next_is_text
            && self.scanner.starts_with(end, "'")
            && self.scanner.context.subs.replacements;
        if !apostrophe {
            self.text(opener.start..end);
            return;
        }
        self.skip = end + 1;
        self.item(Item::Leaf(Inline::Symbol {
            source: "`'".to_string(),
            text: "\u{2019}".to_string(),
            span: self.scanner.base_span(opener.start..end + 1),
        }));
    }

    /// End the parts from `len` on, returning their openers.
    fn end_parts(&mut self, len: usize) -> Vec<usize> {
        let parts = self.stack.split_off(len);
        for span in parts.iter().rev().filter_map(|part| part.span) {
            self.out.close(span);
        }
        parts.into_iter().map(|part| part.opener).collect()
    }

    fn push(&mut self, opener: usize, from: usize) {
        self.stack.push(Part {
            opener,
            from,
            span: None,
        });
    }

    fn open(&mut self, opener: usize) {
        self.flush();
        let start = self.opener(opener).start;
        if !self.opener(opener).kind.is_quotes() {
            self.push(opener, start);
            return;
        }
        let end = self.closing(opener).start;
        let ends_inside = |closing: Range<usize>| closing.start < end;
        let split = (0..self.stack.len())
            .find(|&at| ends_inside(self.closing(self.stack[at].opener)))
            .unwrap_or(self.stack.len());
        let (inside, outside): (Vec<usize>, Vec<usize>) = self
            .end_parts(split)
            .into_iter()
            .partition(|&other| ends_inside(self.closing(other)));
        for other in outside {
            self.push(other, start);
        }
        self.push(opener, start);
        for other in inside {
            self.push(other, self.opener(opener).end);
        }
    }

    fn close(&mut self, opener: usize) {
        self.flush();
        let Some(at) = self.stack.iter().position(|part| part.opener == opener) else {
            return;
        };
        let from = self.closing(opener).end;
        let ended = self.end_parts(at);
        for other in ended.into_iter().skip(1) {
            self.push(other, from);
        }
    }
}

const SCHEMES: [&str; 5] = ["https://", "http://", "ftp://", "irc://", "file://"];

/// A name that another one ends with comes after it.
const MACROS: [&str; 17] = [
    "footnoteref",
    "indexterm2",
    "indexterm",
    "latexmath",
    "asciimath",
    "footnote",
    "mailto",
    "anchor",
    "image",
    "xref",
    "link",
    "menu",
    "icon",
    "stem",
    "pass",
    "kbd",
    "btn",
];

/// The macro name that `word` ends with.
fn macro_name(word: &str) -> Option<&'static str> {
    let mut names = MACROS.into_iter();
    names.find(|name| word.ends_with(name))
}

pub(crate) fn unescape_brackets(text: &str) -> Cow<'_, str> {
    if text.contains("\\]") {
        Cow::Owned(text.replace("\\]", "]"))
    } else {
        Cow::Borrowed(text)
    }
}

/// The text of a `//` comment line.
pub(crate) fn comment_line(line: &str) -> Option<&str> {
    line.strip_prefix("//")
        .filter(|text| !text.starts_with('/'))
}

fn character_reference(name: &str) -> Option<String> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => number.parse(),
        };
        return char::from_u32(code.ok()?).map(String::from);
    }
    let valid = name.len() >= 2
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.bytes().all(|b| b.is_ascii_alphanumeric());
    let known = match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{a0}",
        "copy" => "\u{a9}",
        "reg" => "\u{ae}",
        "trade" => "\u{2122}",
        "deg" => "\u{b0}",
        "hellip" => "\u{2026}",
        "ndash" => "\u{2013}",
        "mdash" => "\u{2014}",
        "lsquo" => "\u{2018}",
        "rsquo" => "\u{2019}",
        "ldquo" => "\u{201c}",
        "rdquo" => "\u{201d}",
        "laquo" => "\u{ab}",
        "raquo" => "\u{bb}",
        "times" => "\u{d7}",
        "auml" => "\u{e4}",
        "ouml" => "\u{f6}",
        "uuml" => "\u{fc}",
        "Auml" => "\u{c4}",
        "Ouml" => "\u{d6}",
        "Uuml" => "\u{dc}",
        "szlig" => "\u{df}",
        "eacute" => "\u{e9}",
        "egrave" => "\u{e8}",
        "agrave" => "\u{e0}",
        "ccedil" => "\u{e7}",
        "ntilde" => "\u{f1}",
        // The reference itself, so that a name missing above stays visible.
        _ => return valid.then(|| format!("&{name};")),
    };
    Some(known.to_string())
}

/// Attributes that are always defined.
/// <https://docs.asciidoctor.org/asciidoc/latest/attributes/character-replacement-ref/>
fn intrinsic_attribute(name: &str) -> Option<&'static str> {
    Some(match name {
        "empty" | "blank" => "",
        "sp" => " ",
        "nbsp" => "\u{a0}",
        "zwsp" => "\u{200b}",
        "wj" => "\u{2060}",
        "apos" => "'",
        "quot" => "\"",
        "lsquo" => "\u{2018}",
        "rsquo" => "\u{2019}",
        "ldquo" => "\u{201c}",
        "rdquo" => "\u{201d}",
        "deg" => "\u{b0}",
        "plus" => "+",
        "brvbar" => "\u{a6}",
        "vbar" => "|",
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "startsb" => "[",
        "endsb" => "]",
        "caret" => "^",
        "asterisk" => "*",
        "tilde" => "~",
        "backslash" => "\\",
        "backtick" => "`",
        "two-colons" => "::",
        "two-semicolons" => ";;",
        "cpp" => "C++",
        "cxx" => "C++",
        "pp" => "++",
        _ => return None,
    })
}
