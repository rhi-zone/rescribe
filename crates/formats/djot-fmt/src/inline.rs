//! Inline parser.
//!
//! One left-to-right pass produces a flat token list. Potential openers are
//! kept on a stack; a closer looks up the nearest opener of its own type in
//! constant time, rewrites that opener's token in place, and drops every
//! opener in between, so nothing is rescanned. A second pass attaches
//! attributes, and a third reports the result to the sink.

use crate::ast::*;
use crate::attr::{AttrParser, Step, unescape};
use crate::sink::{Close, Delimited, Leaf, Open, Sink};
use std::borrow::Cow;

/// Containers nested deeper than this are read as text. The Djot syntax
/// reference sanctions such a limit; it bounds recursion over the AST.
pub(crate) const MAX_NESTING: usize = 256;

/// A window of the input; positions are byte offsets into the whole input.
#[derive(Clone, Copy)]
pub(crate) struct Source<'s> {
    pub(crate) text: &'s str,
    /// Offset of `text` in the input.
    pub(crate) base: usize,
}

impl<'s> Source<'s> {
    pub(crate) fn slice(&self, start: usize, end: usize) -> &'s str {
        &self.text[start - self.base..end - self.base]
    }

    pub(crate) fn byte(&self, pos: usize) -> u8 {
        self.text.as_bytes()[pos - self.base]
    }
}

/// The part of a line that belongs to a leaf block.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Segment {
    pub(crate) start: usize,
    pub(crate) end: usize,
    /// Start of the next line.
    pub(crate) next: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Node {
    Delimited(Delimited),
    Link,
    Image,
    Span,
    BareSpan,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Verb {
    Code,
    MathInline,
    MathDisplay,
    Raw,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Text,
    /// Backslash plus the character it makes literal.
    Escaped,
    SoftBreak,
    HardBreak,
    NonBreakingSpace,
    Smart(SmartPunct),
    Symbol,
    Autolink {
        is_email: bool,
    },
    Verb(Verb),
    FootnoteRef,
    /// `after_bracket`: directly follows `]`, which it makes a span.
    Attributes {
        after_bracket: bool,
    },
    Open(Node),
    Close(Node),
    Dead,
}

const NO_ATTR: usize = usize::MAX;

#[derive(Clone, Copy, Debug)]
struct Token {
    kind: Kind,
    start: usize,
    end: usize,
    braced: bool,
    /// Index into `attrs`, or `NO_ATTR`.
    attr: usize,
    /// `Open(Link | Image)`: index into `targets`. `Verb`: index into `verbs`.
    data: usize,
}

#[derive(Clone, Copy)]
struct VerbData {
    content: (usize, usize),
    format: (usize, usize),
}

enum Target {
    Url(usize, usize),
    Reference(usize, usize),
}

const DELIMITERS: &[u8] = b"_*^~'\"+-=";
const BRACKET: usize = DELIMITERS.len() * 2;
const TYPES: usize = BRACKET + 1;

#[derive(Clone, Copy)]
struct Opener {
    /// Index into `by_type`; `None` once the opener can no longer match.
    ty: Option<usize>,
    token: usize,
    end: usize,
    image: bool,
    /// Set by `][`: the next `]` ends the reference label.
    in_label: bool,
    /// Token index and position of the `]` that ended the link text.
    text_end: (usize, usize),
}

struct Tokenizer<'a, 's> {
    src: Source<'s>,
    segs: &'a [Segment],
    in_cell: bool,
    seg: usize,
    pos: usize,
    tokens: Vec<Token>,
    openers: Vec<Opener>,
    by_type: [Vec<usize>; TYPES],
    /// The opener whose `(destination` is being read, and its open parens.
    destination: Option<(usize, usize)>,
    /// Braces before this position are known not to start attributes.
    no_attr_before: usize,
    /// No `]` follows the current position, so no footnote label can end.
    no_more_notes: bool,
    attrs: Vec<Attr>,
    verbs: Vec<VerbData>,
    targets: Vec<Target>,
}

const SPECIAL: [bool; 256] = {
    let mut table = [false; 256];
    let bytes = b"\\`$<_*^~'\"{+=-:.![]()";
    let mut i = 0;
    while i < bytes.len() {
        table[bytes[i] as usize] = true;
        i += 1;
    }
    table
};

fn is_blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t')
}

fn trim_blank_end(s: &str) -> &str {
    s.trim_end_matches([' ', '\t'])
}

/// Parse the inline content in `segs` and report it to `sink`.
///
/// `in_cell`: a table cell has no line structure, so a trailing backslash in
/// one is not a line break.
pub(crate) fn parse_inlines<'s, S: Sink<'s>>(
    src: Source<'s>,
    segs: &[Segment],
    in_cell: bool,
    sink: &mut S,
) {
    let Some(first) = segs.first() else {
        return;
    };
    let mut tokenizer = Tokenizer {
        src,
        segs,
        in_cell,
        seg: 0,
        pos: first.start,
        tokens: Vec::new(),
        openers: Vec::new(),
        by_type: std::array::from_fn(|_| Vec::new()),
        destination: None,
        no_attr_before: 0,
        no_more_notes: false,
        attrs: Vec::new(),
        verbs: Vec::new(),
        targets: Vec::new(),
    };
    tokenizer.run();
    let tokens = tokenizer.attach_attributes(sink);
    tokenizer.report(&tokens, sink);
}

impl<'s> Tokenizer<'_, 's> {
    fn push(&mut self, kind: Kind, start: usize, end: usize) {
        self.tokens.push(Token {
            kind,
            start,
            end,
            braced: false,
            attr: NO_ATTR,
            data: 0,
        });
    }

    /// The byte at `pos` if it is on the current line.
    fn peek(&self, pos: usize) -> Option<u8> {
        (pos < self.segs[self.seg].end).then(|| self.src.byte(pos))
    }

    fn run(&mut self) {
        loop {
            let seg = self.segs[self.seg];
            if self.pos >= seg.end {
                if self.seg + 1 == self.segs.len() {
                    break;
                }
                self.push(Kind::SoftBreak, seg.end, seg.next);
                self.next_line();
                continue;
            }
            let bytes = self.src.slice(self.pos, seg.end).as_bytes();
            let plain = bytes
                .iter()
                .position(|&b| SPECIAL[b as usize])
                .unwrap_or(bytes.len());
            if plain > 0 {
                self.push(Kind::Text, self.pos, self.pos + plain);
                self.pos += plain;
            } else {
                self.special(bytes[0]);
            }
        }
        self.trim_trailing_blanks();
    }

    fn next_line(&mut self) {
        self.seg += 1;
        self.pos = self.segs[self.seg].start;
    }

    fn trim_trailing_blanks(&mut self) {
        if let Some(last) = self.tokens.last_mut()
            && last.kind == Kind::Text
        {
            last.end = last.start + trim_blank_end(self.src.slice(last.start, last.end)).len();
            if last.end == last.start {
                self.tokens.pop();
            }
        }
    }

    fn text(&mut self, len: usize) {
        self.push(Kind::Text, self.pos, self.pos + len);
        self.pos += len;
    }

    fn special(&mut self, c: u8) {
        let pos = self.pos;
        match c {
            b'\\' => self.backslash(),
            b'`' => self.verbatim(pos, pos, Verb::Code),
            b'$' => match (self.peek(pos + 1), self.peek(pos + 2)) {
                (Some(b'`'), _) => self.verbatim(pos, pos + 1, Verb::MathInline),
                (Some(b'$'), Some(b'`')) => self.verbatim(pos, pos + 2, Verb::MathDisplay),
                _ => self.text(1),
            },
            b'<' => self.autolink(),
            b'_' | b'*' | b'^' | b'~' | b'\'' | b'"' => self.delimiter(c, false),
            b'+' | b'=' if self.peek(pos + 1) == Some(b'}') => self.delimiter(c, false),
            b'-' if self.peek(pos + 1) == Some(b'}') => self.delimiter(c, false),
            b'-' => self.dashes(),
            b'{' => match self.peek(pos + 1) {
                Some(next) if DELIMITERS.contains(&next) => {
                    self.pos += 1;
                    self.delimiter(next, true);
                }
                _ => {
                    if !self.attributes(false) {
                        self.text(1);
                    }
                }
            },
            b':' => self.symbol(),
            b'.' if self.peek(pos + 1) == Some(b'.') && self.peek(pos + 2) == Some(b'.') => {
                self.push(Kind::Smart(SmartPunct::Ellipsis), pos, pos + 3);
                self.pos += 3;
            }
            b'!' if self.peek(pos + 1) == Some(b'[') && self.peek(pos + 2) != Some(b'^') => {
                self.text(1);
                self.open_bracket(true);
            }
            b'[' if self.peek(pos + 1) == Some(b'^') && self.footnote_ref() => {}
            b'[' => self.open_bracket(false),
            b']' => self.close_bracket(),
            b'(' => {
                if let Some((_, parens)) = &mut self.destination {
                    *parens += 1;
                }
                self.text(1);
            }
            b')' => match &mut self.destination {
                Some((opener, 0)) => {
                    let opener = *opener;
                    let start = self.openers[opener].text_end.1 + 2;
                    self.finish_link(opener, Target::Url(start, pos));
                }
                Some((_, parens)) => {
                    *parens -= 1;
                    self.text(1);
                }
                None => self.text(1),
            },
            _ => self.text(1),
        }
    }

    fn backslash(&mut self) {
        let pos = self.pos;
        let seg = self.segs[self.seg];
        let rest = self.src.slice(pos + 1, seg.end);
        if !self.in_cell && trim_blank_end(rest).is_empty() {
            self.trim_trailing_blanks();
            if self.seg + 1 < self.segs.len() {
                self.push(Kind::HardBreak, pos, seg.next);
                self.next_line();
            } else {
                self.push(Kind::HardBreak, pos, pos + 1);
                self.pos = seg.end;
            }
            return;
        }
        match rest.as_bytes().first() {
            Some(b' ') => self.push(Kind::NonBreakingSpace, pos, pos + 2),
            Some(c) if c.is_ascii_punctuation() => self.push(Kind::Escaped, pos, pos + 2),
            _ => return self.text(1),
        }
        self.pos += 2;
    }

    /// `start` is where the construct begins, `ticks` where its backticks do.
    fn verbatim(&mut self, start: usize, ticks: usize, verb: Verb) {
        let run_at = |this: &Self, seg: usize, pos: usize| {
            this.src
                .slice(pos, this.segs[seg].end)
                .bytes()
                .take_while(|&b| b == b'`')
                .count()
        };
        let len = run_at(self, self.seg, ticks);
        let content_start = ticks + len;
        let mut pos = content_start;
        let data = self.verbs.len();
        while self.seg < self.segs.len() {
            let end = self.segs[self.seg].end;
            while let Some(offset) = self.src.slice(pos, end).find('`') {
                pos += offset;
                let run = run_at(self, self.seg, pos);
                if run != len {
                    pos += run;
                    continue;
                }
                let mut verb = verb;
                let mut after = pos + run;
                let mut format = (0, 0);
                if verb == Verb::Code
                    && let Some(format_len) = raw_format_len(self.src.slice(after, end))
                {
                    verb = Verb::Raw;
                    format = (after + 2, after + 2 + format_len);
                    after = format.1 + 1;
                }
                self.verbs.push(VerbData {
                    content: (content_start, pos),
                    format,
                });
                self.push(Kind::Verb(verb), start, after);
                self.tokens.last_mut().unwrap().data = data;
                self.pos = after;
                return;
            }
            self.seg += 1;
            if let Some(next) = self.segs.get(self.seg) {
                pos = next.start;
            }
        }
        // Unclosed verbatim extends to the end of the block.
        self.seg = self.segs.len() - 1;
        let seg = self.segs[self.seg];
        let from = seg.start.max(content_start);
        let end = from + trim_blank_end(self.src.slice(from, seg.end)).len();
        self.verbs.push(VerbData {
            content: (content_start, end),
            format: (0, 0),
        });
        self.push(Kind::Verb(verb), start, end);
        self.tokens.last_mut().unwrap().data = data;
        self.pos = seg.end;
    }

    fn autolink(&mut self) {
        let rest = self.src.slice(self.pos + 1, self.segs[self.seg].end);
        let len = rest
            .find(|c: char| matches!(c, '<' | '>') || c.is_whitespace())
            .filter(|&len| len > 0 && rest.as_bytes()[len] == b'>');
        let Some(len) = len else {
            return self.text(1);
        };
        let body = &rest[..len];
        let is_email = body
            .find([':', '@'])
            .is_some_and(|i| i > 0 && body.as_bytes()[i] == b'@');
        let is_url = body.starts_with(|c: char| c.is_ascii_alphabetic())
            && body
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')))
                .is_some_and(|i| body.as_bytes()[i] == b':');
        if !is_email && !is_url {
            return self.text(1);
        }
        self.push(Kind::Autolink { is_email }, self.pos, self.pos + len + 2);
        self.pos += len + 2;
    }

    fn symbol(&mut self) {
        let rest = self.src.slice(self.pos + 1, self.segs[self.seg].end);
        let len = rest
            .bytes()
            .take_while(|&b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-'))
            .count();
        if len > 0 && rest.as_bytes().get(len) == Some(&b':') {
            self.push(Kind::Symbol, self.pos, self.pos + len + 2);
            self.pos += len + 2;
        } else {
            self.text(1);
        }
    }

    fn dashes(&mut self) {
        let end = self.segs[self.seg].end;
        let mut count = self
            .src
            .slice(self.pos, end)
            .bytes()
            .take_while(|&b| b == b'-')
            .count();
        // The last hyphen of `--}` closes a deletion.
        if self.peek(self.pos + count) == Some(b'}') {
            count -= 1;
        }
        let all_em = count.is_multiple_of(3);
        let all_en = count.is_multiple_of(2);
        while count > 0 {
            let len = if all_em {
                3
            } else if all_en {
                2
            } else if count >= 3 && (count % 2 != 0 || count > 4) {
                3
            } else {
                count.min(2)
            };
            let kind = match len {
                3 => Kind::Smart(SmartPunct::EmDash),
                2 => Kind::Smart(SmartPunct::EnDash),
                _ => Kind::Text,
            };
            self.push(kind, self.pos, self.pos + len);
            self.pos += len;
            count -= len;
        }
    }

    /// Handle the delimiter character at `self.pos`; `marked` if a `{`
    /// precedes it, forcing it to be an opener.
    fn delimiter(&mut self, c: u8, marked: bool) {
        let pos = self.pos;
        let index = DELIMITERS.iter().position(|&d| d == c).unwrap() * 2;
        let next = self.peek(pos + 1);
        let prev = (pos > self.segs[self.seg].start).then(|| self.src.byte(pos - 1));
        let closes_brace = !marked && next == Some(b'}');
        let braces_required = matches!(c, b'+' | b'-' | b'=');
        let can_open = marked
            || !closes_brace
                && !braces_required
                && next.is_some_and(|b| !is_blank(b))
                && (c != b'\''
                    || prev.is_none_or(|b| {
                        matches!(b, b' ' | b'\t' | b'"' | b'\'' | b'-' | b'(' | b'[')
                    }));
        let can_close = !marked && (closes_brace || prev.is_some_and(|b| !is_blank(b)));
        let start = if marked { pos - 1 } else { pos };
        let end = if closes_brace { pos + 2 } else { pos + 1 };
        let braced = marked || closes_brace;
        let ty = index + braced as usize;

        let smart = match c {
            b'\'' if marked => Some(SmartPunct::LeftSingleQuote),
            b'\'' => Some(SmartPunct::RightSingleQuote),
            b'"' if closes_brace => Some(SmartPunct::RightDoubleQuote),
            b'"' => Some(SmartPunct::LeftDoubleQuote),
            _ => None,
        };

        if can_close
            && let Some(&index) = self.by_type[ty].last()
            && self.openers[index].end != pos
        {
            // Inside a link target, only openers from within it count.
            if self.target_opener().is_none_or(|link| index > link) {
                let kind = match c {
                    b'_' => Delimited::Emphasis,
                    b'*' => Delimited::Strong,
                    b'^' => Delimited::Superscript,
                    b'~' => Delimited::Subscript,
                    b'\'' => Delimited::Quoted(QuoteKind::Single),
                    b'"' => Delimited::Quoted(QuoteKind::Double),
                    b'+' => Delimited::Insert,
                    b'-' => Delimited::Delete,
                    _ => Delimited::Highlight,
                };
                let node = Node::Delimited(kind);
                let open = &mut self.tokens[self.openers[index].token];
                open.kind = Kind::Open(node);
                self.push(Kind::Close(node), start, end);
                self.drop_openers(index);
            } else {
                self.push(smart.map_or(Kind::Text, Kind::Smart), start, end);
                self.tokens.last_mut().unwrap().braced = braced;
            }
            self.pos = end;
            return;
        }
        if can_open {
            self.push_opener(ty, end, false);
        }
        self.push(smart.map_or(Kind::Text, Kind::Smart), start, end);
        self.tokens.last_mut().unwrap().braced = braced;
        self.pos = end;
    }

    /// The link whose destination or label is being read.
    fn target_opener(&self) -> Option<usize> {
        self.destination.map(|(link, _)| link).or_else(|| {
            let &index = self.by_type[BRACKET].last()?;
            self.openers[index].in_label.then_some(index)
        })
    }

    /// Register the token about to be pushed as an opener.
    fn push_opener(&mut self, ty: usize, end: usize, image: bool) {
        self.by_type[ty].push(self.openers.len());
        self.openers.push(Opener {
            ty: Some(ty),
            token: self.tokens.len(),
            end,
            image,
            in_label: false,
            text_end: (0, 0),
        });
    }

    /// Drop the opener at `index` and everything above it.
    fn drop_openers(&mut self, index: usize) {
        while self.openers.len() > index {
            if let Some(ty) = self.openers.pop().and_then(|o| o.ty) {
                self.by_type[ty].pop();
            }
        }
        if self.destination.is_some_and(|(link, _)| link >= index) {
            self.destination = None;
        }
    }

    /// Read `[^label]` at `self.pos`.
    fn footnote_ref(&mut self) -> bool {
        if self.no_more_notes {
            return false;
        }
        let start = self.pos;
        let mut from = start + 2;
        for seg in self.seg..self.segs.len() {
            from = from.max(self.segs[seg].start);
            if let Some(offset) = self.src.slice(from, self.segs[seg].end).find(']') {
                let end = from + offset;
                if normalize_label(&self.joined(start + 2, end)).is_empty() {
                    return false;
                }
                self.push(Kind::FootnoteRef, start, end + 1);
                self.tokens.last_mut().unwrap().data = self.targets.len();
                self.targets.push(Target::Reference(start + 2, end));
                self.seg = seg;
                self.pos = end + 1;
                return true;
            }
        }
        self.no_more_notes = true;
        false
    }

    fn open_bracket(&mut self, image: bool) {
        self.push_opener(BRACKET, self.pos + 1, image);
        self.text(1);
    }

    fn close_bracket(&mut self) {
        let pos = self.pos;
        let Some(&index) = self.by_type[BRACKET].last() else {
            return self.text(1);
        };
        let opener = self.openers[index];
        let next = self.peek(pos + 1);
        if self.destination.is_some_and(|(link, _)| link == index) {
            return self.text(1);
        }
        if opener.in_label {
            return self.finish_link(index, Target::Reference(opener.text_end.1 + 2, pos));
        } else if let Some(b'[' | b'(') = next {
            self.drop_openers(index + 1);
            let text_end = (self.tokens.len(), pos);
            self.openers[index].text_end = text_end;
            self.text(1);
            self.text(1);
            if next == Some(b'[') {
                self.openers[index].in_label = true;
            } else {
                self.destination = Some((index, 0));
            }
            return;
        } else if next == Some(b'{') && self.peek(pos + 2).is_none_or(|b| !DELIMITERS.contains(&b))
        {
            self.pos += 1;
            let close = self.tokens.len();
            self.push(Kind::Text, pos, pos + 1);
            if self.attributes(true) {
                self.tokens[opener.token].kind = Kind::Open(Node::Span);
                self.tokens[close].kind = Kind::Close(Node::Span);
                self.drop_openers(index);
            } else {
                self.retire_bracket(index);
            }
            return;
        }
        self.retire_bracket(index);
        self.text(1);
    }

    /// The innermost bracket pair is plain text; let an outer `[` match next.
    fn retire_bracket(&mut self, index: usize) {
        self.by_type[BRACKET].pop();
        self.openers[index].ty = None;
    }

    /// `self.pos` is at the closing `)` or `]`.
    fn finish_link(&mut self, index: usize, target: Target) {
        let opener = self.openers[index];
        let node = if opener.image {
            Node::Image
        } else {
            Node::Link
        };
        self.tokens.truncate(opener.text_end.0);
        let open = &mut self.tokens[opener.token];
        open.kind = Kind::Open(node);
        open.data = self.targets.len();
        if opener.image {
            open.start -= 1;
            self.tokens[opener.token - 1].kind = Kind::Dead;
        }
        self.targets.push(target);
        self.push(Kind::Close(node), opener.text_end.1, self.pos + 1);
        self.drop_openers(index);
        self.pos += 1;
    }

    /// Try to read an attribute specifier at `self.pos`.
    fn attributes(&mut self, after_bracket: bool) -> bool {
        let start = self.pos;
        if start < self.no_attr_before {
            return false;
        }
        let mut parser = AttrParser::new();
        let mut pos = start;
        for seg in self.seg..self.segs.len() {
            let line = self.segs[seg];
            for (offset, c) in self.src.slice(pos, line.end).char_indices() {
                match parser.feed(c) {
                    Step::More => {}
                    Step::Done => {
                        let end = pos + offset + 1;
                        self.push(Kind::Attributes { after_bracket }, start, end);
                        self.tokens.last_mut().unwrap().attr = self.attrs.len();
                        self.attrs.push(parser.finish());
                        self.seg = seg;
                        self.pos = end;
                        return true;
                    }
                    Step::Fail => {
                        self.no_attr_before = pos + offset;
                        return false;
                    }
                }
            }
            if seg + 1 < self.segs.len() {
                if parser.feed('\n') == Step::Fail {
                    self.no_attr_before = line.end;
                    return false;
                }
                pos = self.segs[seg + 1].start;
            }
        }
        self.no_attr_before = start + 1;
        false
    }

    /// The pieces of `start..end` that belong to this block, one per line.
    fn pieces(&self, start: usize, end: usize) -> impl Iterator<Item = &'s str> {
        let first = self.segs.partition_point(|seg| seg.end < start);
        let src = self.src;
        self.segs[first..]
            .iter()
            // A closing delimiter can be the first thing on its line.
            .take_while(move |seg| seg.start <= end)
            .map(move |seg| {
                let from = seg.start.max(start);
                src.slice(from, seg.end.min(end).max(from))
            })
    }

    fn joined(&self, start: usize, end: usize) -> Cow<'s, str> {
        let mut pieces = self.pieces(start, end);
        let first = pieces.next().unwrap_or("");
        let mut out = Cow::Borrowed(first);
        for piece in pieces {
            let out = out.to_mut();
            out.push('\n');
            out.push_str(piece);
        }
        out
    }

    fn verbatim_content(&self, content: (usize, usize)) -> Cow<'s, str> {
        let mut text = self.joined(content.0, content.1);
        if text.starts_with(" `") {
            text = match text {
                Cow::Borrowed(s) => Cow::Borrowed(&s[1..]),
                Cow::Owned(s) => Cow::Owned(s[1..].to_string()),
            };
        }
        if text.ends_with("` ") {
            text = match text {
                Cow::Borrowed(s) => Cow::Borrowed(&s[..s.len() - 1]),
                Cow::Owned(mut s) => {
                    s.pop();
                    Cow::Owned(s)
                }
            };
        }
        text
    }

    fn attach_attributes<S: Sink<'s>>(&mut self, sink: &mut S) -> Vec<Token> {
        let tokens = std::mem::take(&mut self.tokens);
        let mut out: Vec<Token> = Vec::with_capacity(tokens.len());
        // Indices into `out`; `None` for containers past the nesting limit.
        let mut open: Vec<Option<usize>> = Vec::new();
        for mut token in tokens {
            match token.kind {
                Kind::Dead => continue,
                Kind::Open(_) => {
                    if open.len() < MAX_NESTING {
                        open.push(Some(out.len()));
                    } else {
                        if open.len() == MAX_NESTING {
                            sink.diagnostic(
                                Diagnostic::new(
                                    Severity::Warning,
                                    "inline markup nested too deeply",
                                )
                                .with_span(Span::new(token.start, token.end))
                                .with_code("djot::nesting-limit"),
                            );
                        }
                        open.push(None);
                        token.kind = Kind::Text;
                    }
                }
                Kind::Close(_) => match open.pop().flatten() {
                    Some(index) => token.data = index,
                    None => token.kind = Kind::Text,
                },
                Kind::Attributes { after_bracket } => {
                    if self.attach(token, after_bracket, &mut out) {
                        continue;
                    }
                    if self.attrs[token.attr].has_attributes() {
                        sink.diagnostic(
                            Diagnostic::new(Severity::Warning, "attributes attach to nothing")
                                .with_span(Span::new(token.start, token.end))
                                .with_code("djot::unattached-attributes"),
                        );
                    }
                }
                _ => {}
            }
            out.push(token);
        }
        out
    }

    /// Attach an attribute token to what precedes it in `out`.
    fn attach(&mut self, token: Token, after_bracket: bool, out: &mut Vec<Token>) -> bool {
        // A comment on its own is not an attribute of anything.
        if !after_bracket && !self.attrs[token.attr].has_attributes() {
            return false;
        }
        let Some(last) = out.last().copied() else {
            return false;
        };
        let word = match last.kind {
            Kind::Close(_) => {
                self.add_attr(&mut out[last.data], token.attr);
                out.last_mut().unwrap().end = token.end;
                return true;
            }
            Kind::Verb(_) | Kind::FootnoteRef | Kind::Symbol | Kind::Autolink { .. } => {
                let last = out.last_mut().unwrap();
                self.add_attr(last, token.attr);
                last.end = token.end;
                return true;
            }
            Kind::Smart(_) | Kind::NonBreakingSpace => out.len() - 1,
            Kind::Text | Kind::Escaped => {
                let Some(word) = self.split_last_word(out) else {
                    return false;
                };
                word
            }
            _ => return false,
        };
        let start = out[word].start;
        let mut open = token;
        open.kind = Kind::Open(Node::BareSpan);
        open.start = start;
        open.end = start;
        out.insert(word, open);
        let mut close = token;
        close.kind = Kind::Close(Node::BareSpan);
        close.data = word;
        close.attr = NO_ATTR;
        out.push(close);
        true
    }

    fn add_attr(&mut self, token: &mut Token, attr: usize) {
        if token.attr == NO_ATTR {
            token.attr = attr;
        } else {
            let later = std::mem::take(&mut self.attrs[attr]);
            self.attrs[token.attr].merge(later);
        }
    }

    /// Make the last whitespace-delimited word of the trailing text start at a
    /// token boundary, and return that token's index.
    fn split_last_word(&self, out: &mut Vec<Token>) -> Option<usize> {
        let mut word = out.len();
        while word > 0 {
            let token = out[word - 1];
            match token.kind {
                Kind::Escaped => {}
                Kind::Text => {
                    let text = self.src.slice(token.start, token.end);
                    if let Some((i, c)) = text.char_indices().rev().find(|(_, c)| c.is_whitespace())
                    {
                        let split = token.start + i + c.len_utf8();
                        if split < token.end {
                            out[word - 1].end = split;
                            let mut tail = token;
                            tail.start = split;
                            out.insert(word, tail);
                        }
                        break;
                    }
                }
                _ => break,
            }
            word -= 1;
        }
        (word < out.len()).then_some(word)
    }

    fn take_attr(&mut self, token: &Token) -> Attr {
        match token.attr {
            NO_ATTR => Attr::default(),
            index => std::mem::take(&mut self.attrs[index]),
        }
    }

    fn report<S: Sink<'s>>(&mut self, tokens: &[Token], sink: &mut S) {
        let mut text = TextRun::default();
        for (index, token) in tokens.iter().enumerate() {
            let span = Span::new(token.start, token.end);
            match token.kind {
                Kind::Text => {
                    text.push(self.src, (token.start, token.end), span);
                    continue;
                }
                Kind::Escaped => {
                    text.push(self.src, (token.start + 1, token.end), span);
                    continue;
                }
                _ => text.flush(sink),
            }
            let attr = self.take_attr(token);
            let leaf = match token.kind {
                Kind::Open(node) => {
                    let open = match node {
                        Node::Delimited(kind) => Open::Delimited {
                            kind,
                            braced: token.braced,
                        },
                        Node::Link => Open::Link(self.target(tokens, index)),
                        Node::Image => Open::Image(self.target(tokens, index)),
                        Node::Span => Open::Span { bare: false },
                        Node::BareSpan => Open::Span { bare: true },
                    };
                    sink.open(open, attr, token.start);
                    continue;
                }
                Kind::Close(node) => {
                    let close = match node {
                        Node::Delimited(kind) => Close::Delimited(kind),
                        Node::Link => Close::Link,
                        Node::Image => Close::Image,
                        Node::Span | Node::BareSpan => Close::Span,
                    };
                    sink.close(close, token.end);
                    continue;
                }
                Kind::SoftBreak => Leaf::SoftBreak,
                Kind::HardBreak => Leaf::HardBreak,
                Kind::NonBreakingSpace => Leaf::NonBreakingSpace,
                Kind::Smart(kind) => Leaf::SmartPunct(kind, token.braced),
                Kind::Symbol => {
                    let rest = self.src.slice(token.start + 1, token.end);
                    let name = rest.split(':').next().unwrap_or("");
                    Leaf::Symbol(name.to_string())
                }
                Kind::Autolink { is_email } => {
                    let rest = self.src.slice(token.start + 1, token.end);
                    let url = rest.split('>').next().unwrap_or("").to_string();
                    Leaf::Autolink { url, is_email }
                }
                Kind::Verb(verb) => {
                    let data = self.verbs[token.data];
                    let content = self.verbatim_content(data.content);
                    match verb {
                        Verb::Code => Leaf::Verbatim(content),
                        Verb::MathInline => Leaf::MathInline(content),
                        Verb::MathDisplay => Leaf::MathDisplay(content),
                        Verb::Raw => Leaf::RawInline {
                            format: self.src.slice(data.format.0, data.format.1).to_string(),
                            content,
                        },
                    }
                }
                Kind::FootnoteRef => {
                    let (Target::Reference(start, end) | Target::Url(start, end)) =
                        self.targets[token.data];
                    Leaf::FootnoteRef(normalize_label(&self.joined(start, end)))
                }
                Kind::Attributes { .. } => Leaf::InlineAttributes,
                Kind::Text | Kind::Escaped | Kind::Dead => continue,
            };
            sink.leaf(leaf, attr, span);
        }
        text.flush(sink);
    }

    fn target(&self, tokens: &[Token], open: usize) -> LinkTarget {
        match self.targets[tokens[open].data] {
            Target::Url(start, end) => LinkTarget::Url(
                self.pieces(start, end)
                    .map(|piece| unescape(piece.trim()))
                    .collect(),
            ),
            Target::Reference(start, end) => {
                let label = normalize_label(&unescape(&self.joined(start, end)));
                if !label.is_empty() {
                    return LinkTarget::Reference(label);
                }
                let mut text = String::new();
                for token in &tokens[open + 1..] {
                    match token.kind {
                        Kind::Close(_) if token.data == open => break,
                        Kind::Text => text.push_str(&self.joined(token.start, token.end)),
                        Kind::Escaped => {
                            text.push_str(self.src.slice(token.start + 1, token.end));
                        }
                        Kind::SoftBreak | Kind::HardBreak | Kind::NonBreakingSpace => {
                            text.push(' ');
                        }
                        Kind::Smart(kind) => text.push_str(plain_punct(kind)),
                        Kind::Verb(_) => {
                            text.push_str(&self.verbatim_content(self.verbs[token.data].content));
                        }
                        Kind::Autolink { .. } => {
                            let rest = self.src.slice(token.start + 1, token.end);
                            text.push_str(rest.split('>').next().unwrap_or(""));
                        }
                        _ => {}
                    }
                }
                LinkTarget::Collapsed(normalize_label(&text))
            }
        }
    }
}

/// How smart punctuation reads in a label or heading identifier.
pub(crate) fn plain_punct(kind: SmartPunct) -> &'static str {
    match kind {
        SmartPunct::LeftSingleQuote | SmartPunct::RightSingleQuote => "'",
        SmartPunct::LeftDoubleQuote | SmartPunct::RightDoubleQuote => "\"",
        SmartPunct::Ellipsis => "...",
        SmartPunct::EnDash => "--",
        SmartPunct::EmDash => "---",
    }
}

pub(crate) fn normalize_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    for word in label.split([' ', '\t', '\r', '\n']) {
        if !word.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(word);
        }
    }
    out
}

/// Length of `FORMAT` if `s` starts with `{=FORMAT}`.
fn raw_format_len(s: &str) -> Option<usize> {
    let rest = s.strip_prefix("{=")?;
    let len = rest.find(|c: char| matches!(c, '{' | '}' | '`') || c.is_whitespace())?;
    (len > 0 && rest.as_bytes()[len] == b'}').then_some(len)
}

/// Adjacent text tokens, borrowed from the input while they are contiguous.
#[derive(Default)]
struct TextRun<'s> {
    text: Cow<'s, str>,
    start: usize,
    end: usize,
    /// Input range `text` was taken from, if it is borrowed.
    source: (usize, usize),
}

impl<'s> TextRun<'s> {
    /// Append the input range `piece`, produced by the source at `span`.
    fn push(&mut self, src: Source<'s>, piece: (usize, usize), span: Span) {
        if self.text.is_empty() {
            self.start = span.start;
            self.source = piece;
            self.text = Cow::Borrowed(src.slice(piece.0, piece.1));
        } else if matches!(self.text, Cow::Borrowed(_)) && self.source.1 == piece.0 {
            self.source.1 = piece.1;
            self.text = Cow::Borrowed(src.slice(self.source.0, piece.1));
        } else {
            self.text.to_mut().push_str(src.slice(piece.0, piece.1));
        }
        self.end = span.end;
    }

    fn flush<S: Sink<'s>>(&mut self, sink: &mut S) {
        if !self.text.is_empty() {
            let text = std::mem::take(&mut self.text);
            sink.leaf(
                Leaf::Text(text),
                Attr::default(),
                Span::new(self.start, self.end),
            );
        }
    }
}
