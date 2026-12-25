//! Inline parser: one scan over the text of a block with a stack of brackets
//! and a stack of delimiter runs, as in CommonMark's "parsing strategy"
//! appendix, then one pass that hands the result to the sink in order.

use crate::MAX_NESTING;
use crate::ast::{Attribute, Delimiter, MathFormat, ReferenceForm, Span, Substitution};
use crate::content::Content;
use crate::punctuation::is_punctuation;
use crate::scan;
use crate::settings::SettingValue;
use crate::sink::{Sink, Style};
use std::borrow::Cow;
use std::collections::HashMap;
use std::mem::take;

/// The document settings that change how inlines parse.
#[derive(Clone, Copy)]
pub(crate) struct Options {
    pub italicize_underlines: bool,
    pub two_space_hack: bool,
}

impl Options {
    /// Apply a document setting.
    pub fn set(&mut self, key: &str, value: &str) {
        match key {
            "italicize-underlines" => self.italicize_underlines = value != "false",
            "two-space-hack" => self.two_space_hack = value != "false",
            _ => {}
        }
    }

    pub fn set_all(&mut self, entries: &[(String, SettingValue)]) {
        for (key, value) in entries {
            if let SettingValue::Text(value) = value {
                self.set(key, value);
            }
        }
    }
}

impl Default for Options {
    fn default() -> Self {
        Options {
            italicize_underlines: true,
            two_space_hack: true,
        }
    }
}

enum Token {
    /// Verbatim text.
    Text(usize, usize),
    /// Text that differs from its source.
    Decoded(Cow<'static, str>, usize, usize),
    /// Index into `runs`.
    Run(usize),
    /// `[` or `![`, opening the pair if there is one.
    Bracket(usize, usize, Option<usize>),
    /// The end of a bracketed pair, from its `]`.
    Close(usize, usize, usize),
    Leaf(Leaf, usize, usize),
}

enum Leaf {
    SoftBreak,
    LineBreak { backslash: bool },
    Emoji(String),
    Substitution(Substitution),
    Attributes(Vec<Attribute>),
    FootnoteRef { label: String, endnote: bool },
    Blank(usize),
    Code(String),
    Math(String, MathFormat),
    Autolink { url: String, email: bool },
    Html(String),
}

/// What is between a pair of delimiters.
enum Inner {
    Style(Style),
    Span,
    Link {
        url: String,
        title: Option<String>,
    },
    Image {
        url: String,
        title: Option<String>,
    },
    Reference {
        label: String,
        form: ReferenceForm,
        image: bool,
    },
}

struct Pair {
    inner: Inner,
    from: usize,
    to: usize,
    kind: PairKind,
    /// Decided when the pair opens: write its delimiters as text.
    literal: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum PairKind {
    Link,
    /// A shortcut reference, which gives way to a link around it.
    Shortcut,
    Other,
}

/// A delimiter run. Pairs it closes take characters from its left end, and
/// pairs it opens from its right end; what is left between them is text.
struct Run {
    ch: u8,
    from: usize,
    len: usize,
    remaining: usize,
    closed: usize,
    can_open: bool,
    can_close: bool,
    /// Pairs in matching order, with their delimiter lengths.
    closes: Vec<(usize, usize)>,
    opens: Vec<(usize, usize)>,
    /// Neighbors on the delimiter stack.
    prev: Option<usize>,
    next: Option<usize>,
}

struct Bracket {
    token: usize,
    from: usize,
    image: bool,
    /// Top of the delimiter stack when the bracket opened.
    run: Option<usize>,
}

struct Parser<'t> {
    text: &'t str,
    options: Options,
    tokens: Vec<Token>,
    pairs: Vec<Pair>,
    runs: Vec<Run>,
    top: Option<usize>,
    brackets: Vec<Bracket>,
    /// Brackets below this index contain a link, so they cannot become one.
    inactive: usize,
    /// Starts of the backtick runs of each length, in order.
    ticks: Option<HashMap<usize, Vec<usize>>>,
    /// Start of searches for HTML terminators known to find nothing.
    unterminated: [bool; 4],
}

/// Parse `content.text[from..to]` and push its events.
pub(crate) fn parse(
    content: &Content,
    from: usize,
    to: usize,
    options: Options,
    sink: &mut impl Sink,
) {
    let mut parser = Parser {
        text: &content.text[from..to],
        options,
        tokens: Vec::new(),
        pairs: Vec::new(),
        runs: Vec::new(),
        top: None,
        brackets: Vec::new(),
        inactive: 0,
        ticks: None,
        unterminated: [false; 4],
    };
    parser.scan();
    parser.pair_runs(None);
    parser.flatten(content, from, sink);
}

fn is_special(b: u8) -> bool {
    matches!(
        b,
        b'\n'
            | b'\\'
            | b'`'
            | b'*'
            | b'_'
            | b'~'
            | b'^'
            | b'['
            | b']'
            | b'!'
            | b'<'
            | b'&'
            | b'{'
            | b'-'
            | b'.'
            | b':'
    )
}

/// Whether a run of `len` times `ch` between these characters can open and
/// close. `None` is the start or end of the text.
pub(crate) fn flanking(
    ch: u8,
    len: usize,
    before: Option<char>,
    after: Option<char>,
) -> (bool, bool) {
    let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
    // Markua only says to surround super- and subscripts, as in `10^-3^`.
    if len == 1 && matches!(ch, b'^' | b'~') {
        return (!space(after), !space(before));
    }
    let punct = |c: Option<char>| c.is_some_and(is_punctuation);
    let left = !space(after) && (!punct(after) || space(before) || punct(before));
    let right = !space(before) && (!punct(before) || space(after) || punct(after));
    if ch == b'_' {
        (
            left && (!right || punct(before)),
            right && (!left || punct(after)),
        )
    } else {
        (left, right)
    }
}

impl Parser<'_> {
    fn scan(&mut self) {
        let text = self.text;
        let b = text.as_bytes();
        let mut i = 0;
        let mut pending = 0;
        while i < b.len() {
            if !is_special(b[i]) {
                i += 1;
                continue;
            }
            let tokens = self.tokens.len();
            i = self.construct(i, pending);
            // Without a new token, the text goes on.
            if self.tokens.len() > tokens {
                pending = i;
            }
        }
        self.text_until(pending, b.len());
    }

    fn text_until(&mut self, from: usize, to: usize) {
        if from < to {
            self.tokens.push(Token::Text(from, to));
        }
    }

    fn leaf(&mut self, pending: usize, leaf: Leaf, from: usize, to: usize) {
        self.text_until(pending, from);
        self.tokens.push(Token::Leaf(leaf, from, to));
    }

    /// Parse the construct at `i`, where `pending` is the start of the text
    /// not yet in a token. Returns where to go on.
    fn construct(&mut self, i: usize, pending: usize) -> usize {
        let text = self.text;
        let b = text.as_bytes();
        let before = || text[..i].chars().next_back();
        match b[i] {
            b'\n' => {
                let mut from = i;
                while from > pending && b[from - 1] == b' ' {
                    from -= 1;
                }
                if i - from >= 2 && self.options.two_space_hack {
                    self.leaf(pending, Leaf::LineBreak { backslash: false }, from, i + 1);
                } else {
                    self.text_until(pending, from);
                    self.tokens.push(Token::Leaf(Leaf::SoftBreak, i, i + 1));
                }
                i + 1
            }
            b'\\' => match b.get(i + 1) {
                Some(b'\n') => {
                    self.leaf(pending, Leaf::LineBreak { backslash: true }, i, i + 2);
                    i + 2
                }
                Some(&c) if c.is_ascii_punctuation() => {
                    self.text_until(pending, i);
                    self.tokens.push(Token::Decoded(
                        Cow::Owned((c as char).to_string()),
                        i,
                        i + 2,
                    ));
                    i + 2
                }
                _ => i + 1,
            },
            b'&' => match scan::entity(&text[i..]) {
                Some((len, expansion)) => {
                    self.text_until(pending, i);
                    self.tokens.push(Token::Decoded(expansion, i, i + len));
                    i + len
                }
                None => i + 1,
            },
            b'`' => self.code(i, pending),
            b'<' => self.angle(i, pending),
            b':' => match scan::emoji(&text[i..]) {
                Some(len) if !before().is_some_and(char::is_alphanumeric) => {
                    let name = text[i + 1..i + len - 1].to_string();
                    self.leaf(pending, Leaf::Emoji(name), i, i + len);
                    i + len
                }
                _ => i + 1,
            },
            b'-' => {
                let len = scan::run(&b[i..], b'-');
                if len == 2 {
                    let dash = match before() {
                        Some(' ') => Substitution::EnDash,
                        _ => Substitution::EmDash,
                    };
                    self.leaf(pending, Leaf::Substitution(dash), i, i + 2);
                }
                i + len
            }
            b'.' => {
                if b[i..].starts_with(b"...") {
                    self.leaf(
                        pending,
                        Leaf::Substitution(Substitution::Ellipsis),
                        i,
                        i + 3,
                    );
                    i + 3
                } else {
                    i + 1
                }
            }
            b'{' => {
                if before().is_some_and(|c| !c.is_whitespace())
                    && let Some((attributes, len)) = scan::attribute_list(&text[i..])
                    && !attributes.is_empty()
                {
                    self.leaf(pending, Leaf::Attributes(attributes), i, i + len);
                    return i + len;
                }
                i + 1
            }
            b'[' => {
                if let Some((label, endnote, len)) = scan::footnote_ref(&text[i..]) {
                    let label = label.to_string();
                    self.leaf(pending, Leaf::FootnoteRef { label, endnote }, i, i + len);
                    return i + len;
                }
                self.open_bracket(i, false, pending)
            }
            b'!' if b.get(i + 1) == Some(&b'[') => self.open_bracket(i, true, pending),
            b'!' => i + 1,
            b']' => self.close_bracket(i, pending),
            ch => self.run(ch, i, pending),
        }
    }

    fn run(&mut self, ch: u8, i: usize, pending: usize) -> usize {
        let len = scan::run(&self.text.as_bytes()[i..], ch);
        let end = i + len;
        let before = self.text[..i].chars().next_back();
        let after = self.text[end..].chars().next();
        if ch == b'_' && len >= 4 {
            let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
            if !word(before) && !word(after) {
                self.leaf(pending, Leaf::Blank(len), i, end);
                return end;
            }
        }
        let max = match ch {
            b'^' => 1,
            b'~' => 2,
            _ => usize::MAX,
        };
        let (can_open, can_close) = flanking(ch, len, before, after);
        if len > max || !(can_open || can_close) {
            return end;
        }
        self.text_until(pending, i);
        let index = self.runs.len();
        self.tokens.push(Token::Run(index));
        self.runs.push(Run {
            ch,
            from: i,
            len,
            remaining: len,
            closed: 0,
            can_open,
            can_close,
            closes: Vec::new(),
            opens: Vec::new(),
            prev: self.top,
            next: None,
        });
        if let Some(top) = self.top {
            self.runs[top].next = Some(index);
        }
        self.top = Some(index);
        end
    }

    fn code(&mut self, i: usize, pending: usize) -> usize {
        let text = self.text;
        let b = text.as_bytes();
        let len = scan::run(&b[i..], b'`');
        let ticks = self.ticks.get_or_insert_with(|| {
            let mut ticks: HashMap<usize, Vec<usize>> = HashMap::new();
            let mut at = i;
            while at < b.len() {
                let len = scan::run(&b[at..], b'`');
                if len > 0 {
                    ticks.entry(len).or_default().push(at);
                }
                at += len.max(1);
            }
            ticks
        });
        let close = ticks
            .get(&len)
            .and_then(|starts| starts.get(starts.partition_point(|&at| at < i + len)))
            .copied();
        let Some(close) = close else {
            return i + len;
        };
        let mut content = text[i + len..close].replace('\n', " ");
        if content.starts_with(' ') && content.ends_with(' ') && content.bytes().any(|b| b != b' ')
        {
            content.pop();
            content.remove(0);
        }
        let end = close + len;
        let format = match b.get(end) {
            Some(b'$') => Some(MathFormat::Latex),
            Some(b'@') => Some(MathFormat::AsciiMath),
            _ => None,
        };
        match format {
            Some(format) => {
                self.leaf(pending, Leaf::Math(content, format), i, end + 1);
                end + 1
            }
            None => {
                self.leaf(pending, Leaf::Code(content), i, end);
                end
            }
        }
    }

    fn angle(&mut self, i: usize, pending: usize) -> usize {
        let rest = &self.text[i..];
        if let Some((len, email)) = scan::autolink(rest) {
            let url = rest[1..len - 1].to_string();
            self.leaf(pending, Leaf::Autolink { url, email }, i, i + len);
            return i + len;
        }
        if let Some(len) = self.html(rest) {
            let html = rest[..len].to_string();
            self.leaf(pending, Leaf::Html(html), i, i + len);
            return i + len;
        }
        i + 1
    }

    fn html(&mut self, s: &str) -> Option<usize> {
        const TERMINATORS: [&str; 4] = ["-->", "]]>", "?>", ">"];
        let (which, from) = if s.starts_with("<!-->") || s.starts_with("<!--->") {
            return s.find('>').map(|at| at + 1);
        } else if s.starts_with("<!--") {
            (0, 4)
        } else if s.starts_with("<![CDATA[") {
            (1, 9)
        } else if s.starts_with("<?") {
            (2, 2)
        } else if s.starts_with("<!") && s[2..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            (3, 2)
        } else {
            return scan::html_tag(s);
        };
        if self.unterminated[which] {
            return None;
        }
        let end = s[from..].find(TERMINATORS[which]);
        self.unterminated[which] = end.is_none();
        Some(from + end? + TERMINATORS[which].len())
    }

    // ── Brackets ─────────────────────────────────────────────────────────────

    fn open_bracket(&mut self, i: usize, image: bool, pending: usize) -> usize {
        let end = i + 1 + usize::from(image);
        self.text_until(pending, i);
        self.brackets.push(Bracket {
            token: self.tokens.len(),
            from: i,
            image,
            run: self.top,
        });
        self.tokens.push(Token::Bracket(i, end, None));
        end
    }

    fn close_bracket(&mut self, i: usize, pending: usize) -> usize {
        let text = self.text;
        let Some(bracket) = self.brackets.pop() else {
            return i + 1;
        };
        let active = self.brackets.len() >= self.inactive;
        self.inactive = self.inactive.min(self.brackets.len());
        let after = &text[i + 1..];
        let open = bracket.from + usize::from(bracket.image);
        let matched =
            if !bracket.image && scan::attribute_list(after).is_some_and(|a| !a.0.is_empty()) {
                Some((Inner::Span, PairKind::Other, i + 1))
            } else if !bracket.image && !active {
                None
            } else if let Some((len, url, title)) = scan::link_target(after) {
                let (inner, kind) = if bracket.image {
                    (Inner::Image { url, title }, PairKind::Other)
                } else {
                    (Inner::Link { url, title }, PairKind::Link)
                };
                Some((inner, kind, i + 1 + len))
            } else {
                let own = scan::label(&text[open..])
                    .filter(|len| open + len == i + 1)
                    .map(|_| &text[open + 1..i])
                    .filter(|label| !label.trim().is_empty() && !label.starts_with('^'));
                let second = scan::label(after).map(|len| (&after[1..len - 1], i + 1 + len));
                let found = match second {
                    Some((label, end)) if !label.trim().is_empty() && !label.starts_with('^') => {
                        let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
                        Some((label, ReferenceForm::Full, end))
                    }
                    Some(("", end)) => {
                        own.map(|label| (label.to_string(), ReferenceForm::Collapsed, end))
                    }
                    _ => own.map(|label| (label.to_string(), ReferenceForm::Shortcut, i + 1)),
                };
                found.map(|(label, form, end)| {
                    let kind = match form {
                        _ if bracket.image => PairKind::Other,
                        ReferenceForm::Shortcut => PairKind::Shortcut,
                        _ => PairKind::Link,
                    };
                    let inner = Inner::Reference {
                        label,
                        form,
                        image: bracket.image,
                    };
                    (inner, kind, end)
                })
            };
        let Some((inner, kind, end)) = matched else {
            return i + 1;
        };
        self.text_until(pending, i);
        self.pair_runs(bracket.run);
        let pair = self.pairs.len();
        self.pairs.push(Pair {
            inner,
            from: bracket.from,
            to: end,
            kind,
            literal: false,
        });
        if let Token::Bracket(_, _, opened) = &mut self.tokens[bracket.token] {
            *opened = Some(pair);
        }
        self.tokens.push(Token::Close(pair, i, end));
        if kind == PairKind::Link {
            self.inactive = self.brackets.len();
        }
        end
    }

    // ── Delimiter runs ───────────────────────────────────────────────────────

    fn unlink(&mut self, run: usize) {
        let (prev, next) = (self.runs[run].prev, self.runs[run].next);
        if let Some(prev) = prev {
            self.runs[prev].next = next;
        }
        match next {
            Some(next) => self.runs[next].prev = prev,
            None => self.top = prev,
        }
    }

    /// Match the runs above `bottom` with each other, and drop them from the
    /// stack.
    fn pair_runs(&mut self, bottom: Option<usize>) {
        let above = |run: Option<usize>, floor: Option<usize>| run.filter(|&r| Some(r) > floor);
        let mut closer = match bottom {
            Some(bottom) => self.runs[bottom].next,
            None => {
                let mut first = self.top;
                while let Some(prev) = first.and_then(|run| self.runs[run].prev) {
                    first = Some(prev);
                }
                first
            }
        };
        // Below these there is no opener for a closer of the same class.
        let mut floors: HashMap<(u8, bool, usize), Option<usize>> = HashMap::new();
        while let Some(c) = closer {
            let run = &self.runs[c];
            if !run.can_close {
                closer = run.next;
                continue;
            }
            let (ch, len, can_open) = (run.ch, run.len, run.can_open);
            let exact = matches!(ch, b'~' | b'^');
            let class = (ch, can_open, if exact { len } else { len % 3 });
            let floor = floors.get(&class).copied().flatten().max(bottom);
            let mut opener = above(run.prev, floor);
            while let Some(o) = opener {
                let run = &self.runs[o];
                let fits = if exact {
                    run.len == len
                } else {
                    !((run.can_close || can_open)
                        && (run.len + len).is_multiple_of(3)
                        && !(run.len.is_multiple_of(3) && len.is_multiple_of(3)))
                };
                if run.ch == ch && run.can_open && fits {
                    break;
                }
                opener = above(run.prev, floor);
            }
            let Some(o) = opener else {
                let next = self.runs[c].next;
                floors.insert(class, self.runs[c].prev);
                if !can_open {
                    self.unlink(c);
                }
                closer = next;
                continue;
            };
            let width = match ch {
                b'~' | b'^' => len,
                _ => 1 + usize::from(self.runs[o].remaining >= 2 && self.runs[c].remaining >= 2),
            };
            // The runs in between have no partner any more.
            self.runs[o].next = Some(c);
            self.runs[c].prev = Some(o);
            let pair = self.pairs.len();
            let opener = &mut self.runs[o];
            opener.opens.push((pair, width));
            opener.remaining -= width;
            let from = opener.from + opener.closed + opener.remaining;
            let closer_run = &mut self.runs[c];
            closer_run.closes.push((pair, width));
            closer_run.remaining -= width;
            closer_run.closed += width;
            let to = closer_run.from + closer_run.closed;
            let style = self.style(ch, width);
            self.pairs.push(Pair {
                inner: Inner::Style(style),
                from,
                to,
                kind: PairKind::Other,
                literal: false,
            });
            if self.runs[o].remaining == 0 {
                self.unlink(o);
            }
            if self.runs[c].remaining == 0 {
                closer = self.runs[c].next;
                self.unlink(c);
            }
        }
        self.top = bottom;
        if let Some(bottom) = bottom {
            self.runs[bottom].next = None;
        }
    }

    fn style(&self, ch: u8, width: usize) -> Style {
        let delimiter = match ch {
            b'_' => Delimiter::Underscore,
            _ => Delimiter::Asterisk,
        };
        match (ch, width) {
            (b'^', _) => Style::Superscript,
            (b'~', 1) => Style::Subscript,
            (b'~', _) => Style::Strikethrough,
            (b'_', 1) if !self.options.italicize_underlines => Style::Underline,
            (_, 1) => Style::Emphasis(delimiter),
            _ => Style::Strong(delimiter),
        }
    }

    // ── Output ───────────────────────────────────────────────────────────────

    fn flatten(self, content: &Content, base: usize, sink: &mut impl Sink) {
        let mut out = Output {
            text: self.text,
            content,
            base,
            sink,
            pairs: self.pairs,
            depth: 0,
            links: 0,
            pending: None,
        };
        let mut runs = self.runs;
        for token in self.tokens {
            match token {
                Token::Text(a, z) => out.verbatim(a, z),
                Token::Decoded(text, a, z) => out.decoded(&text, a, z),
                Token::Leaf(leaf, a, z) => out.leaf(leaf, a, z),
                Token::Bracket(a, z, None) => out.verbatim(a, z),
                Token::Bracket(a, z, Some(pair)) => out.open(pair, a, z),
                Token::Close(pair, a, z) => out.close(pair, a, z),
                Token::Run(index) => {
                    let run = &mut runs[index];
                    let mut at = run.from;
                    for &(pair, width) in &run.closes {
                        out.close(pair, at, at + width);
                        at += width;
                    }
                    out.verbatim(at, at + run.remaining);
                    at += run.remaining;
                    for &(pair, width) in run.opens.iter().rev() {
                        out.open(pair, at, at + width);
                        at += width;
                    }
                }
            }
        }
        out.flush();
    }
}

/// Joins adjacent text and resolves which pairs are literal.
struct Output<'t, S> {
    text: &'t str,
    content: &'t Content,
    base: usize,
    sink: &'t mut S,
    pairs: Vec<Pair>,
    depth: usize,
    links: usize,
    /// Text not yet pushed, and its source range.
    pending: Option<(Cow<'t, str>, usize, usize)>,
}

impl<'t, S: Sink> Output<'t, S> {
    fn verbatim(&mut self, a: usize, z: usize) {
        if a == z {
            return;
        }
        let text = self.text;
        match &mut self.pending {
            None => self.pending = Some((Cow::Borrowed(&text[a..z]), a, z)),
            Some((Cow::Borrowed(pending), from, to)) if *to == a => {
                *pending = &text[*from..z];
                *to = z;
            }
            Some((pending, _, to)) => {
                pending.to_mut().push_str(&text[a..z]);
                *to = z;
            }
        }
    }

    fn decoded(&mut self, text: &str, a: usize, z: usize) {
        match &mut self.pending {
            None => self.pending = Some((Cow::Owned(text.to_string()), a, z)),
            Some((pending, _, to)) => {
                pending.to_mut().push_str(text);
                *to = z;
            }
        }
    }

    fn flush(&mut self) {
        if let Some((text, a, z)) = self.pending.take() {
            let span = self.content.span(self.base + a, self.base + z);
            self.sink.text(text, span);
        }
    }

    /// Push the pending text. Returns the source span of what comes next.
    fn next(&mut self, a: usize, z: usize) -> Span {
        self.flush();
        self.content.span(self.base + a, self.base + z)
    }

    fn leaf(&mut self, leaf: Leaf, a: usize, z: usize) {
        let span = self.next(a, z);
        let sink = &mut *self.sink;
        match leaf {
            Leaf::SoftBreak => sink.soft_break(span),
            Leaf::LineBreak { backslash } => sink.line_break(backslash, span),
            Leaf::Emoji(name) => sink.emoji(name, span),
            Leaf::Substitution(substitution) => sink.substitution(substitution, span),
            Leaf::Attributes(attributes) => sink.inline_attributes(attributes, span),
            Leaf::FootnoteRef { label, endnote } => sink.footnote_ref(label, endnote, span),
            Leaf::Blank(length) => sink.blank(length, span),
            Leaf::Code(code) => sink.code(code, span),
            Leaf::Math(content, format) => sink.math(content, format, span),
            Leaf::Autolink { url, email } => sink.autolink(url, email, span),
            Leaf::Html(html) => sink.html(html, span),
        }
    }

    fn open(&mut self, index: usize, a: usize, z: usize) {
        let pair = &mut self.pairs[index];
        pair.literal =
            self.depth >= MAX_NESTING || (pair.kind == PairKind::Shortcut && self.links > 0);
        if pair.literal {
            self.verbatim(a, z);
            return;
        }
        self.depth += 1;
        self.links += usize::from(pair.kind == PairKind::Link);
        let (from, to) = (pair.from, pair.to);
        let span = self.next(from, to);
        let sink = &mut *self.sink;
        match &mut self.pairs[index].inner {
            Inner::Style(style) => sink.start_style(*style, span),
            Inner::Span => sink.start_span(span),
            Inner::Link { url, title } => sink.start_link(take(url), take(title), span),
            Inner::Image { url, title } => sink.start_image(take(url), take(title), span),
            Inner::Reference { label, form, image } => {
                sink.start_reference(take(label), *form, *image, span);
            }
        }
    }

    fn close(&mut self, index: usize, a: usize, z: usize) {
        let pair = &mut self.pairs[index];
        if pair.literal {
            self.verbatim(a, z);
            return;
        }
        self.depth -= 1;
        self.links -= usize::from(pair.kind == PairKind::Link);
        let (from, to) = (pair.from, pair.to);
        let span = self.next(from, to);
        let sink = &mut *self.sink;
        match self.pairs[index].inner {
            Inner::Style(style) => sink.end_style(style, span),
            Inner::Span => sink.end_span(span),
            Inner::Link { .. } => sink.end_link(span),
            Inner::Image { .. } => sink.end_image(span),
            Inner::Reference { .. } => sink.end_reference(span),
        }
    }
}
