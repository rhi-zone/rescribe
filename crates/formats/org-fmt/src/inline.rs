//! Inline object parser.
//!
//! One left-to-right pass over a paragraph, heading title, cell or tag. Nested
//! objects are byte regions on an explicit stack. Org closes a construct at the
//! *first* place that can close it, so an opener needs to know where that is;
//! [`Memo`], [`Closers`] and [`Pairs`] answer this without rescanning, which
//! keeps the pass linear.

use std::borrow::Cow;

use crate::ast::{Diagnostic, LinkForm, MathDelimiter, Severity, Span};
use crate::entities::entity_text;
use crate::sink::{Container, Sink};

/// Markup nested deeper than this is left as text, so that recursive code over
/// the tree (including its derived `Drop`) has a bounded stack.
const MAX_DEPTH: usize = 64;

/// How line starts inside the text are treated.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Lines {
    /// One line: `\\` is not a line break.
    Single,
    /// Indentation and trailing blanks are layout.
    Fill,
    /// Only this many columns of indentation are layout (verse).
    Keep(usize),
}

/// The objects a context can hold. Markup, entities, LaTeX and scripts can be
/// anywhere, and hold the standard set themselves.
#[derive(Clone, Copy, PartialEq, Default)]
pub(crate) enum Objects {
    #[default]
    Standard,
    /// `#+CAPTION:`: no footnote references.
    Keyword,
    /// Table cell: no code or statistics cookies.
    Cell,
    /// Link description: no footnotes, citations, targets, timestamps, or
    /// bracket links.
    Link,
    /// Radio target: none of the optional ones.
    Minimal,
}

/// Parse `text`, which starts at absolute offset `base`, into `sink`.
pub(crate) fn parse<'s, S: Sink<'s>>(
    text: &'s str,
    base: usize,
    lines: Lines,
    objects: Objects,
    sink: &mut S,
) {
    let mut parser = Parser {
        text,
        bytes: text.as_bytes(),
        base,
        lines,
        pos: 0,
        text_start: 0,
        limit: text.len(),
        region_start: 0,
        objects,
        regions: Vec::new(),
        closers: Default::default(),
        memos: Default::default(),
        pairs: None,
        reported_depth: false,
        sink,
    };
    parser.skip_indentation();
    parser.run();
}

struct Region {
    container: Container,
    span: Span,
    /// Position just after the construct.
    resume: usize,
    outer_limit: usize,
    outer_start: usize,
    outer_objects: Objects,
}

/// Next occurrence of a fixed string, remembered between queries.
#[derive(Default, Clone, Copy)]
struct Memo {
    from: usize,
    at: Option<usize>,
    set: bool,
}

#[derive(Clone, Copy)]
enum Needle {
    LinkEnd,
    SnippetEnd,
    MacroEnd,
    ParenEnd,
    BracketEnd,
    DoubleDollar,
    Dollar,
    Greater,
    SquareEnd,
    At,
    Newline,
}

const NEEDLES: [&str; 11] = [
    "]]", "@@", ")}}}", "\\)", "\\]", "$$", "$", ">", "]", "@", "\n",
];

/// Every position where one emphasis marker can close.
#[derive(Default)]
struct Closers {
    positions: Vec<usize>,
    next: usize,
}

/// Balanced `[]`, `{}` and `()`, sorted by opening position.
struct Pairs(Vec<(usize, usize)>);

impl Pairs {
    fn new(bytes: &[u8]) -> Self {
        let mut open: [Vec<usize>; 3] = Default::default();
        let mut pairs = Vec::new();
        for (i, b) in bytes.iter().enumerate() {
            let (kind, opens) = match b {
                b'[' => (0, true),
                b']' => (0, false),
                b'{' => (1, true),
                b'}' => (1, false),
                b'(' => (2, true),
                b')' => (2, false),
                _ => continue,
            };
            if opens {
                open[kind].push(i);
            } else if let Some(start) = open[kind].pop() {
                pairs.push((start, i));
            }
        }
        pairs.sort_unstable();
        Pairs(pairs)
    }
}

struct Parser<'s, 'k, S> {
    text: &'s str,
    bytes: &'s [u8],
    base: usize,
    lines: Lines,
    pos: usize,
    /// Start of the plain text not yet emitted.
    text_start: usize,
    /// End of the innermost open region.
    limit: usize,
    region_start: usize,
    objects: Objects,
    regions: Vec<Region>,
    closers: [Option<Closers>; 6],
    memos: [Memo; NEEDLES.len()],
    pairs: Option<Pairs>,
    /// Whether nesting beyond [`MAX_DEPTH`] has been reported.
    reported_depth: bool,
    sink: &'k mut S,
}

pub(crate) fn is_special(b: u8) -> bool {
    matches!(
        b,
        b'*' | b'/'
            | b'_'
            | b'+'
            | b'='
            | b'~'
            | b'^'
            | b'$'
            | b'\\'
            | b'['
            | b'<'
            | b'@'
            | b'{'
            | b':'
            | b'\n'
    )
}

/// Emacs counts the zero-width space as whitespace, which makes it Org's escape
/// character.
fn is_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{200b}'
}

/// Whether emphasis may open after `c` (PRE in the syntax document).
pub(crate) fn may_precede_markup(c: char) -> bool {
    is_space(c) || matches!(c, '-' | '(' | '{' | '\'' | '"')
}

/// Whether emphasis may close before `c` (POST in the syntax document).
pub(crate) fn may_follow_markup(c: char) -> bool {
    is_space(c)
        || matches!(
            c,
            '-' | '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | ')' | '}' | '[' | '\\'
        )
}

/// Punctuation, ASCII or in Unicode's general category P. Only the blocks in
/// common use are listed for the latter.
fn is_punctuation(c: char) -> bool {
    c.is_ascii_punctuation()
        || matches!(
            c,
            '¡' | '§' | '«' | '¶' | '·' | '»' | '¿'
                | '\u{37e}' | '\u{387}'
                | '\u{55a}'..='\u{55f}' | '\u{589}' | '\u{58a}'
                | '\u{5be}' | '\u{5c0}' | '\u{5c3}' | '\u{5c6}' | '\u{5f3}' | '\u{5f4}'
                | '\u{609}' | '\u{60a}' | '\u{60c}' | '\u{60d}' | '\u{61b}'
                | '\u{61d}'..='\u{61f}' | '\u{66a}'..='\u{66d}' | '\u{6d4}'
                | '\u{964}' | '\u{965}' | '\u{970}'
                | '\u{e4f}' | '\u{e5a}' | '\u{e5b}'
                | '\u{104a}'..='\u{104f}' | '\u{1361}'..='\u{1368}'
                | '\u{17d4}'..='\u{17d6}' | '\u{17d8}'..='\u{17da}'
                | '\u{2010}'..='\u{2027}' | '\u{2030}'..='\u{2043}'
                | '\u{2045}'..='\u{2051}' | '\u{2053}'..='\u{205e}'
                | '\u{207d}' | '\u{207e}' | '\u{208d}' | '\u{208e}'
                | '\u{2308}'..='\u{230b}' | '\u{2329}' | '\u{232a}'
                | '\u{2768}'..='\u{2775}' | '\u{27c5}' | '\u{27c6}'
                | '\u{27e6}'..='\u{27ef}' | '\u{2983}'..='\u{2998}'
                | '\u{29d8}'..='\u{29db}' | '\u{29fc}' | '\u{29fd}'
                | '\u{2e00}'..='\u{2e2e}' | '\u{2e30}'..='\u{2e4f}'
                | '\u{3001}'..='\u{3003}' | '\u{3008}'..='\u{3011}'
                | '\u{3014}'..='\u{301f}' | '\u{3030}' | '\u{303d}' | '\u{30a0}' | '\u{30fb}'
                | '\u{fe10}'..='\u{fe19}' | '\u{fe30}'..='\u{fe52}'
                | '\u{fe54}'..='\u{fe61}' | '\u{fe63}' | '\u{fe68}' | '\u{fe6a}' | '\u{fe6b}'
                | '\u{ff01}'..='\u{ff03}' | '\u{ff05}'..='\u{ff0a}'
                | '\u{ff0c}'..='\u{ff0f}' | '\u{ff1a}' | '\u{ff1b}' | '\u{ff1f}' | '\u{ff20}'
                | '\u{ff3b}'..='\u{ff3d}' | '\u{ff3f}' | '\u{ff5b}' | '\u{ff5d}'
                | '\u{ff5f}'..='\u{ff65}'
        )
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether a citation key can contain this.
pub(crate) fn is_citation_key_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b >= 0x80 || b"-.:?!`'/*@+|(){}<>&_^$#%~".contains(&b)
}

fn is_label_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b >= 0x80
}

/// Length of the leading `[-_\w]+` run.
pub(crate) fn label_len(bytes: &[u8]) -> usize {
    bytes.iter().take_while(|b| is_label_byte(**b)).count()
}

/// A line end inside a verbatim object, with the blanks around it, is one space.
fn unfold(s: &str) -> Cow<'_, str> {
    if !s.contains('\n') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    for (i, line) in s.split('\n').enumerate() {
        if i > 0 {
            out.truncate(out.trim_end_matches([' ', '\t', '\r']).len());
            out.push(' ');
            out.push_str(line.trim_start_matches([' ', '\t']));
        } else {
            out.push_str(line);
        }
    }
    Cow::Owned(out)
}

/// The types in `org-link-parameters` as Org ships it.
fn is_link_type(s: &str) -> bool {
    matches!(
        s,
        "attachment"
            | "bbdb"
            | "bibtex"
            | "docview"
            | "doi"
            | "elisp"
            | "eww"
            | "file"
            | "file+emacs"
            | "file+sys"
            | "ftp"
            | "gnus"
            | "help"
            | "http"
            | "https"
            | "id"
            | "info"
            | "irc"
            | "mailto"
            | "mhe"
            | "news"
            | "rmail"
            | "shell"
            | "w3m"
    )
}

/// Undo [`escape_link_path`].
fn unescape_link_path(path: &str) -> Cow<'_, str> {
    let path = unfold(path);
    if !path.contains('\\') {
        return path;
    }
    let mut out = String::with_capacity(path.len());
    let mut slashes = 0;
    for c in path.chars() {
        if c == '\\' {
            slashes += 1;
            continue;
        }
        let kept = if matches!(c, '[' | ']') {
            slashes / 2
        } else {
            slashes
        };
        out.extend(std::iter::repeat_n('\\', kept));
        slashes = 0;
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\', slashes / 2));
    Cow::Owned(out)
}

/// Escape brackets, and the backslashes before a bracket or the end, as
/// `org-link-escape` does.
pub(crate) fn escape_link_path(path: &str) -> Cow<'_, str> {
    if !path.contains(['[', ']', '\\']) {
        return Cow::Borrowed(path);
    }
    let mut out = String::with_capacity(path.len() + 8);
    let mut slashes = 0;
    for c in path.chars() {
        if c == '\\' {
            slashes += 1;
        } else {
            if matches!(c, '[' | ']') {
                out.extend(std::iter::repeat_n('\\', slashes + 1));
            }
            slashes = 0;
        }
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\', slashes));
    Cow::Owned(out)
}

impl<'s, S: Sink<'s>> Parser<'s, '_, S> {
    fn run(&mut self) {
        loop {
            if self.pos >= self.limit {
                self.flush(self.limit);
                let Some(region) = self.regions.pop() else {
                    return;
                };
                self.sink.end(region.container, region.span);
                self.pos = region.resume;
                self.text_start = region.resume;
                self.limit = region.outer_limit;
                self.region_start = region.outer_start;
                self.objects = region.outer_objects;
                continue;
            }
            let skip = self.bytes[self.pos..self.limit]
                .iter()
                .position(|b| is_special(*b));
            let Some(skip) = skip else {
                self.pos = self.limit;
                continue;
            };
            self.pos += skip;
            if self.object() {
                self.text_start = self.pos;
            } else {
                self.pos += 1;
            }
        }
    }

    /// Try to parse the object at `pos`. On success the text before it and the
    /// object are emitted and `pos` is after it (or inside it, for a region).
    fn object(&mut self) -> bool {
        match self.bytes[self.pos] {
            b'\n' => self.newline(),
            b'*' => self.emphasis(0, Container::Bold),
            b'/' => self.emphasis(1, Container::Italic),
            b'+' => self.emphasis(2, Container::Strikethrough),
            b'_' => {
                self.source_or_call()
                    || self.emphasis(3, Container::Underline)
                    || self.script(false)
            }
            b'^' => self.script(true),
            b'=' => self.code(4, true),
            b'~' => self.code(5, false),
            b'$' => self.dollar(),
            b'\\' => self.backslash(),
            b'[' => self.bracket(),
            b'<' => self.angle(),
            b'@' => self.snippet(),
            b'{' => self.macro_call(),
            b':' => self.plain_link(),
            _ => false,
        }
    }

    fn span(&self, start: usize, end: usize) -> Span {
        Span::new(self.base + start, self.base + end)
    }

    fn flush(&mut self, upto: usize) {
        if self.text_start < upto {
            let text = Cow::Borrowed(&self.text[self.text_start..upto]);
            self.sink.text(text, self.span(self.text_start, upto));
        }
        self.text_start = upto;
    }

    /// Report the object `start..end` with a method of the sink.
    fn leaf(&mut self, start: usize, end: usize, report: impl FnOnce(&mut S, Span)) -> bool {
        self.flush(start);
        report(self.sink, self.span(start, end));
        self.pos = end;
        true
    }

    /// Open the construct `start..end` whose contents are `inner`.
    fn region(
        &mut self,
        (start, end): (usize, usize),
        (inner_start, inner_end): (usize, usize),
        container: Container,
        objects: Objects,
        open: impl FnOnce(&mut S, Span),
    ) -> bool {
        let span = self.span(start, end);
        if self.regions.len() >= MAX_DEPTH {
            if !std::mem::replace(&mut self.reported_depth, true) {
                self.sink.diagnostic(
                    Diagnostic::new(
                        Severity::Warning,
                        format!("markup nested more than {MAX_DEPTH} deep; kept as text"),
                    )
                    .with_span(span)
                    .with_code("org::nested-too-deep"),
                );
            }
            return false;
        }
        self.flush(start);
        open(self.sink, span);
        self.regions.push(Region {
            container,
            span,
            resume: end,
            outer_limit: self.limit,
            outer_start: self.region_start,
            outer_objects: self.objects,
        });
        self.pos = inner_start;
        self.region_start = inner_start;
        self.limit = inner_end;
        self.objects = objects;
        true
    }

    fn find(&mut self, needle: Needle, from: usize) -> Option<usize> {
        let index = needle as usize;
        let memo = self.memos[index];
        if memo.set && memo.from <= from && memo.at.is_none_or(|at| at >= from) {
            return memo.at;
        }
        let at = self.text[from..]
            .find(NEEDLES[index])
            .map(|offset| from + offset);
        self.memos[index] = Memo {
            from,
            at,
            set: true,
        };
        at
    }

    /// `find`, requiring the match to end inside the current region.
    fn find_inside(&mut self, needle: Needle, from: usize) -> Option<usize> {
        if from > self.limit {
            return None;
        }
        let length = NEEDLES[needle as usize].len();
        self.find(needle, from)
            .filter(|at| at + length <= self.limit)
    }

    /// The bracket closing the one at `open`, inside the current region.
    fn partner(&mut self, open: usize) -> Option<usize> {
        let bytes = self.bytes;
        let pairs = &self.pairs.get_or_insert_with(|| Pairs::new(bytes)).0;
        let index = pairs.binary_search_by_key(&open, |pair| pair.0).ok()?;
        Some(pairs[index].1).filter(|close| *close < self.limit)
    }

    fn at(&self, pos: usize) -> Option<u8> {
        if pos < self.limit {
            Some(self.bytes[pos])
        } else {
            None
        }
    }

    fn char_before(&self, pos: usize) -> Option<char> {
        self.text[self.region_start..pos].chars().next_back()
    }

    fn skip_indentation(&mut self) {
        let max_columns = match self.lines {
            Lines::Keep(columns) => columns,
            _ => usize::MAX,
        };
        let mut column = 0;
        while let Some(b @ (b' ' | b'\t')) = self.at(self.pos) {
            column += if b == b'\t' { 8 - column % 8 } else { 1 };
            if column > max_columns {
                break;
            }
            self.pos += 1;
        }
        self.text_start = self.pos;
    }

    fn newline(&mut self) -> bool {
        let line = &self.text[self.text_start..self.pos];
        let kept = match self.lines {
            Lines::Keep(_) => line.trim_end_matches('\r'),
            _ => line.trim_end_matches([' ', '\t', '\r']),
        };
        self.flush(self.text_start + kept.len());
        self.sink.soft_break(self.span(self.pos, self.pos + 1));
        self.pos += 1;
        self.skip_indentation();
        true
    }

    /// Whether emphasis may open at `pos` (PRE in the syntax document).
    fn may_open(&self, pos: usize) -> bool {
        self.char_before(pos).is_none_or(may_precede_markup)
            && self.text[pos + 1..self.limit]
                .chars()
                .next()
                .is_some_and(|c| !is_space(c))
    }

    fn closer(&mut self, marker: usize) -> Option<usize> {
        let byte = self.bytes[self.pos];
        let text = self.text;
        let from = self.pos + 2;
        let blank_before = |p: usize| text[..p].chars().next_back().is_none_or(is_space);
        let closers = self.closers[marker].get_or_insert_with(|| {
            let positions = text
                .bytes()
                .enumerate()
                .filter(|(p, b)| {
                    *b == byte
                        && !blank_before(*p)
                        && text[p + 1..].chars().next().is_none_or(may_follow_markup)
                })
                .map(|(p, _)| p)
                .collect();
            Closers { positions, next: 0 }
        });
        while closers
            .positions
            .get(closers.next)
            .is_some_and(|p| *p < from)
        {
            closers.next += 1;
        }
        if let Some(p) = closers.positions.get(closers.next)
            && *p < self.limit
        {
            return Some(*p);
        }
        // The end of the enclosing object counts as a line end.
        let last = self.limit - 1;
        (last >= from && self.bytes[last] == byte && !blank_before(last)).then_some(last)
    }

    fn emphasis(&mut self, marker: usize, container: Container) -> bool {
        if !self.may_open(self.pos) {
            return false;
        }
        let start = self.pos;
        let Some(end) = self.closer(marker) else {
            return false;
        };
        self.region(
            (start, end + 1),
            (start + 1, end),
            container,
            Objects::Standard,
            |sink, span| match container {
                Container::Bold => sink.bold(span),
                Container::Italic => sink.italic(span),
                Container::Underline => sink.underline(span),
                _ => sink.strikethrough(span),
            },
        )
    }

    fn code(&mut self, marker: usize, verbatim: bool) -> bool {
        if !self.may_open(self.pos) {
            return false;
        }
        let start = self.pos;
        let Some(end) = self.closer(marker) else {
            return false;
        };
        let content = unfold(&self.text[start + 1..end]);
        self.leaf(start, end + 1, |sink, span| {
            sink.code(content, verbatim, span)
        })
    }

    fn script(&mut self, superscript: bool) -> bool {
        let start = self.pos;
        if self.char_before(start).is_none_or(is_space) {
            return false;
        }
        let inner = start + 1;
        let (contents, end, braced) = match self.at(inner) {
            Some(b'{') => match self.partner(inner) {
                Some(close) => ((inner + 1, close), close + 1, true),
                None => return false,
            },
            Some(b'(') => match self.partner(inner) {
                Some(close) => ((inner, close + 1), close + 1, false),
                None => return false,
            },
            Some(b'*') => ((inner, inner + 1), inner + 1, false),
            Some(first) => {
                let signed = usize::from(matches!(first, b'+' | b'-'));
                let run = &self.text[inner + signed..self.limit];
                let run_end = run
                    .find(|c: char| !(c.is_alphanumeric() || matches!(c, '.' | ',' | '\\')))
                    .unwrap_or(run.len());
                let kept = run[..run_end].trim_end_matches(['.', ',', '\\']).len();
                if kept == 0 {
                    return false;
                }
                let end = inner + signed + kept;
                ((inner, end), end, false)
            }
            None => return false,
        };
        let container = if superscript {
            Container::Superscript
        } else {
            Container::Subscript
        };
        self.region(
            (start, end),
            contents,
            container,
            Objects::Standard,
            |sink, span| {
                if superscript {
                    sink.superscript(braced, span);
                } else {
                    sink.subscript(braced, span);
                }
            },
        )
    }

    /// `src_lang[args]{body}` and `call_name[args](args)[args]`, found at their
    /// underscore.
    fn source_or_call(&mut self) -> bool {
        if matches!(self.objects, Objects::Cell | Objects::Minimal) {
            return false;
        }
        let before = &self.text[self.text_start..self.pos];
        let is_source = before.ends_with("src");
        let keyword_length = if is_source {
            3
        } else if before.ends_with("call") {
            4
        } else {
            return false;
        };
        let start = self.pos - keyword_length;
        if self.char_before(start).is_some_and(is_word) {
            return false;
        }
        let name_start = self.pos + 1;
        // Bounded, or a run of `src_a-src_a-…` would be rescanned from each start.
        const LONGEST_NAME: usize = 256;
        let name_length = self.text[name_start..self.limit]
            .char_indices()
            .take(LONGEST_NAME)
            .find(|(_, c)| {
                c.is_whitespace()
                    || if is_source {
                        matches!(c, '[' | '{')
                    } else {
                        matches!(c, '[' | ']' | '(' | ')')
                    }
            })
            .map_or(0, |(offset, _)| offset);
        if name_length == 0 {
            return false;
        }
        let mut end = name_start + name_length;
        let name = &self.text[name_start..end];
        let mut header = None;
        if self.at(end) == Some(b'[') {
            let Some(close) = self.partner(end) else {
                return false;
            };
            header = Some(unfold(&self.text[end + 1..close]));
            end = close + 1;
        }
        let body_open = if is_source { b'{' } else { b'(' };
        if self.at(end) != Some(body_open) {
            return false;
        }
        let Some(close) = self.partner(end) else {
            return false;
        };
        if is_source {
            let source = unfold(&self.text[end + 1..close]);
            return self.leaf(start, close + 1, |sink, span| {
                sink.source_inline(Cow::Borrowed(name), header, source, span);
            });
        }
        end = close + 1;
        if self.at(end) == Some(b'[')
            && let Some(close) = self.partner(end)
        {
            end = close + 1;
        }
        let source = unfold(&self.text[start..end]);
        self.leaf(start, end, |sink, span| sink.babel_call(source, span))
    }

    fn dollar(&mut self) -> bool {
        let start = self.pos;
        if self.at(start + 1) == Some(b'$') {
            let Some(close) = self.find_inside(Needle::DoubleDollar, start + 2) else {
                return false;
            };
            return close > start + 2
                && self.math(start, start + 2, close, 2, MathDelimiter::DoubleDollar);
        }
        if self.char_before(start) == Some('$') {
            return false;
        }
        let Some(close) = self.find_inside(Needle::Dollar, start + 1) else {
            return false;
        };
        let body = &self.text[start + 1..close];
        let (Some(first), Some(last)) = (body.chars().next(), body.chars().next_back()) else {
            return false;
        };
        let single = first.len_utf8() == body.len();
        let borders_ok = if single {
            !first.is_whitespace() && !matches!(first, '.' | ',' | '?' | ';' | '"')
        } else {
            !first.is_whitespace()
                && !matches!(first, '.' | ',' | ';')
                && !last.is_whitespace()
                && !matches!(last, '.' | ',')
        };
        let post_ok = self.text[close + 1..self.limit]
            .chars()
            .next()
            .is_none_or(|c| c.is_whitespace() || is_punctuation(c) && c != '$');
        borders_ok && post_ok && self.math(start, start + 1, close, 1, MathDelimiter::Dollar)
    }

    fn math(
        &mut self,
        start: usize,
        inner: usize,
        close: usize,
        close_length: usize,
        delimiter: MathDelimiter,
    ) -> bool {
        let source = unfold(&self.text[inner..close]);
        self.leaf(start, close + close_length, |sink, span| {
            sink.math(source, delimiter, span);
        })
    }

    fn backslash(&mut self) -> bool {
        let start = self.pos;
        match self.at(start + 1) {
            Some(b'(') => {
                let close = self.find_inside(Needle::ParenEnd, start + 2);
                close.is_some_and(|c| self.math(start, start + 2, c, 2, MathDelimiter::Paren))
            }
            Some(b'[') => {
                let close = self.find_inside(Needle::BracketEnd, start + 2);
                close.is_some_and(|c| self.math(start, start + 2, c, 2, MathDelimiter::Bracket))
            }
            Some(b'\\') => self.line_break(),
            Some(b'_') => {
                let spaces = self.bytes[start + 2..self.limit]
                    .iter()
                    .take_while(|b| **b == b' ')
                    .count();
                let end = start + 2 + spaces;
                let name = &self.text[start + 1..end];
                entity_text(name).is_some()
                    && self.leaf(start, end, |sink, span| {
                        sink.entity(Cow::Borrowed(name), false, span);
                    })
            }
            Some(b) if b.is_ascii_alphabetic() => self.entity_or_macro(),
            _ => false,
        }
    }

    fn line_break(&mut self) -> bool {
        let start = self.pos;
        if self.lines == Lines::Single
            || self.objects == Objects::Link
            || self.char_before(start) == Some('\\')
        {
            return false;
        }
        let mut end = start + 2;
        while matches!(self.at(end), Some(b' ' | b'\t' | b'\r')) {
            end += 1;
        }
        let has_newline = self.at(end) == Some(b'\n');
        if !has_newline && end != self.text.len() {
            return false;
        }
        self.leaf(start, start + 2, |sink, span| sink.line_break(span));
        self.pos = end + usize::from(has_newline);
        if has_newline {
            self.skip_indentation();
        }
        true
    }

    fn entity_or_macro(&mut self) -> bool {
        let start = self.pos;
        let name_start = start + 1;
        let rest = &self.bytes[name_start..self.limit];
        let letters = rest.iter().take_while(|b| b.is_ascii_alphabetic()).count();
        let alphanumeric = letters
            + rest[letters..]
                .iter()
                .take(2)
                .take_while(|b| b.is_ascii_digit())
                .count();
        let mut end = name_start + letters;
        // `there4`, `sup1` and `frac12` are the entities with digits.
        for length in (letters..=alphanumeric).rev() {
            let name = &self.text[name_start..name_start + length];
            let followed_by_letter = rest.get(length).is_some_and(u8::is_ascii_alphabetic);
            if !followed_by_letter && entity_text(name).is_some() {
                end = name_start + length;
                let braces = self.bytes[end..self.limit].starts_with(b"{}");
                end += if braces { 2 } else { 0 };
                return self.leaf(start, end, |sink, span| {
                    sink.entity(Cow::Borrowed(name), braces, span);
                });
            }
        }
        if self.at(end) == Some(b'*') {
            end += 1;
        }
        while let Some(open @ (b'[' | b'{')) = self.at(end) {
            let close = if open == b'[' { b']' } else { b'}' };
            let stop = self.bytes[end + 1..self.limit].iter().position(|b| {
                matches!(b, b'{' | b'}' | b'\n') || open == b'[' && matches!(b, b'[' | b']')
            });
            match stop {
                Some(length) if self.bytes[end + 1 + length] == close => end += length + 2,
                _ => break,
            }
        }
        let source = Cow::Borrowed(&self.text[start..end]);
        self.leaf(start, end, |sink, span| sink.latex_macro(source, span))
    }

    fn bracket(&mut self) -> bool {
        let start = self.pos;
        let rest = &self.bytes[start + 1..self.limit];
        match rest.first() {
            Some(b'0'..=b'9' | b'/' | b'%')
                if !matches!(self.objects, Objects::Cell | Objects::Minimal)
                    && self.statistics_cookie() =>
            {
                true
            }
            _ if matches!(self.objects, Objects::Link | Objects::Minimal) => false,
            Some(b'[') => self.bracket_link(),
            Some(b'f') if rest.starts_with(b"fn:") && self.objects != Objects::Keyword => {
                self.footnote()
            }
            Some(b'c') if rest.starts_with(b"cite") => self.citation(),
            Some(b'0'..=b'9') => self.timestamp(),
            _ => false,
        }
    }

    fn statistics_cookie(&mut self) -> bool {
        let start = self.pos;
        let digits = |from: usize| {
            self.bytes[from..self.limit]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count()
        };
        let mut end = start + 1 + digits(start + 1);
        match self.at(end) {
            Some(b'%') => end += 1,
            Some(b'/') => end += 1 + digits(end + 1),
            _ => return false,
        }
        if self.at(end) != Some(b']') {
            return false;
        }
        let value = Cow::Borrowed(&self.text[start + 1..end]);
        self.leaf(start, end + 1, |sink, span| {
            sink.statistics_cookie(value, span);
        })
    }

    fn bracket_link(&mut self) -> bool {
        let start = self.pos;
        let path_start = start + 2;
        let mut path_end = path_start;
        loop {
            match self.at(path_end) {
                None | Some(b'[') => return false,
                Some(b']') => break,
                Some(b'\\') => {
                    let slashes = self.bytes[path_end..self.limit]
                        .iter()
                        .take_while(|b| **b == b'\\')
                        .count();
                    path_end += slashes;
                    if slashes % 2 == 1 && matches!(self.at(path_end), Some(b'[' | b']')) {
                        path_end += 1;
                    }
                }
                Some(_) => path_end += 1,
            }
        }
        if path_end == path_start {
            return false;
        }
        let url = unescape_link_path(&self.text[path_start..path_end]);
        match self.at(path_end + 1) {
            Some(b']') => self.link_leaf((start, path_end + 2), url, LinkForm::Bracket),
            Some(b'[') => {
                let description = path_end + 2;
                match self.find_inside(Needle::LinkEnd, description) {
                    Some(close) if close > description => self.region(
                        (start, close + 2),
                        (description, close),
                        Container::Link,
                        Objects::Link,
                        |sink, span| sink.link(url, LinkForm::Bracket, span),
                    ),
                    _ => false,
                }
            }
            _ => false,
        }
    }

    fn footnote(&mut self) -> bool {
        let start = self.pos;
        let label_start = start + 4;
        let label_end = label_start + label_len(&self.bytes[label_start..self.limit]);
        let label = Cow::Borrowed(&self.text[label_start..label_end]);
        match self.at(label_end) {
            Some(b']') if label_end > label_start => {
                self.leaf(start, label_end + 1, |sink, span| {
                    sink.footnote_ref(label, span);
                })
            }
            Some(b':') => {
                let Some(close) = self.partner(start) else {
                    return false;
                };
                let mut inner = label_end + 1;
                while matches!(self.at(inner), Some(b' ' | b'\t')) {
                    inner += 1;
                }
                self.region(
                    (start, close + 1),
                    (inner, close),
                    Container::FootnoteDefinition,
                    Objects::Standard,
                    |sink, span| sink.footnote_definition(label, span),
                )
            }
            _ => false,
        }
    }

    fn citation(&mut self) -> bool {
        let start = self.pos;
        let mut colon = start + 5;
        let mut style = None;
        if self.at(colon) == Some(b'/') {
            let length = self.bytes[colon + 1..self.limit]
                .iter()
                .take_while(|b| is_label_byte(**b) || **b == b'/')
                .count();
            style = Some(Cow::Borrowed(&self.text[colon + 1..colon + 1 + length]));
            colon += 1 + length;
        }
        if self.at(colon) != Some(b':') || style.as_deref() == Some("") {
            return false;
        }
        let Some(close) = self.partner(start) else {
            return false;
        };
        let Some(key) = self.find_inside(Needle::At, colon + 1) else {
            return false;
        };
        if key >= close || !is_citation_key_byte(self.bytes[key + 1]) {
            return false;
        }
        let body = unfold(&self.text[colon + 1..close]);
        self.leaf(start, close + 1, |sink, span| {
            sink.citation(style, body, span)
        })
    }

    /// The timestamp at `start`: its value range and the position after it.
    fn timestamp_at(&mut self, start: usize) -> Option<(usize, usize, usize)> {
        let close = match self.at(start)? {
            b'<' => Needle::Greater,
            _ => Needle::SquareEnd,
        };
        let value = start + 1;
        let is_date = |d: &[u8]| {
            d.len() == 10
                && d.iter().enumerate().all(|(i, b)| match i {
                    4 | 7 => *b == b'-',
                    _ => b.is_ascii_digit(),
                })
        };
        let diary = self.bytes[value..self.limit].starts_with(b"%%(") && self.bytes[start] == b'<';
        if !diary && !is_date(self.bytes.get(value..value + 10)?) {
            return None;
        }
        let end = self.find_inside(close, value)?;
        if !diary && end != value + 10 && self.at(value + 10) != Some(b' ') {
            return None;
        }
        if self.find(Needle::Newline, value).is_some_and(|n| n < end) {
            return None;
        }
        Some((value, end, end + 1))
    }

    fn timestamp(&mut self) -> bool {
        let start = self.pos;
        let active = self.bytes[start] == b'<';
        let Some((value_start, value_end, mut end)) = self.timestamp_at(start) else {
            return false;
        };
        let value = Cow::Borrowed(&self.text[value_start..value_end]);
        let mut range_end = None;
        if self.bytes[end..self.limit].starts_with(b"--")
            && self.at(end + 2) == Some(self.bytes[start])
            && let Some((from, to, after)) = self.timestamp_at(end + 2)
        {
            range_end = Some(Cow::Borrowed(&self.text[from..to]));
            end = after;
        }
        self.leaf(start, end, |sink, span| {
            sink.timestamp(active, value, range_end, span);
        })
    }

    fn angle(&mut self) -> bool {
        match self.objects {
            Objects::Minimal => false,
            Objects::Link => self.angle_link(),
            _ => self.target() || self.timestamp() || self.angle_link(),
        }
    }

    fn target(&mut self) -> bool {
        let start = self.pos;
        let opening = self.bytes[start..self.limit]
            .iter()
            .take_while(|b| **b == b'<')
            .count();
        if !(2..=3).contains(&opening) {
            return false;
        }
        let inner = start + opening;
        let Some(length) = self.bytes[inner..self.limit]
            .iter()
            .position(|b| matches!(b, b'<' | b'>' | b'\n'))
        else {
            return false;
        };
        let close = inner + length;
        let value = &self.text[inner..close];
        let end = close + opening;
        if value.is_empty()
            || value.trim() != value
            || end > self.limit
            || !self.bytes[close..end].iter().all(|b| *b == b'>')
        {
            return false;
        }
        if opening == 2 {
            return self.leaf(start, end, |sink, span| {
                sink.target(Cow::Borrowed(value), span);
            });
        }
        self.region(
            (start, end),
            (inner, close),
            Container::RadioTarget,
            Objects::Minimal,
            |sink, span| sink.radio_target(span),
        )
    }

    fn link_leaf(&mut self, span: (usize, usize), url: Cow<'s, str>, form: LinkForm) -> bool {
        self.leaf(span.0, span.1, |sink, span| {
            sink.link(url, form, span);
            sink.end(Container::Link, span);
        })
    }

    fn angle_link(&mut self) -> bool {
        let start = self.pos;
        let kind_length = self.bytes[start + 1..self.limit]
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'+')
            .count();
        let colon = start + 1 + kind_length;
        if self.at(colon) != Some(b':') || !is_link_type(&self.text[start + 1..colon]) {
            return false;
        }
        let Some(close) = self.find_inside(Needle::Greater, colon + 1) else {
            return false;
        };
        if close == colon + 1 {
            return false;
        }
        let url = &self.text[start + 1..close];
        let url = if url.contains('\n') {
            // Line ends and the indentation after them are ignored.
            let lines = url
                .split('\n')
                .map(|line| line.trim_matches([' ', '\t', '\r']));
            Cow::Owned(lines.collect())
        } else {
            Cow::Borrowed(url)
        };
        self.link_leaf((start, close + 1), url, LinkForm::Angle)
    }

    /// `type:path`, found at its colon.
    fn plain_link(&mut self) -> bool {
        const LONGEST_TYPE: usize = 10;
        let colon = self.pos;
        if self.objects == Objects::Minimal {
            return false;
        }
        let kind_length = self.bytes[self.text_start..colon]
            .iter()
            .rev()
            .take(LONGEST_TYPE + 1)
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'+')
            .count();
        let start = colon - kind_length;
        if !is_link_type(&self.text[start..colon]) || self.char_before(start).is_some_and(is_word) {
            return false;
        }
        let path = colon + 1;
        let mut end = path;
        let mut depth = 0;
        for (offset, c) in self.text[path..self.limit].char_indices() {
            match c {
                '[' | ']' | '<' | '>' => break,
                c if c.is_whitespace() => break,
                // `org-link-plain-re` balances parentheses two levels deep.
                '(' if depth == 2 => break,
                '(' => depth += 1,
                ')' if depth == 0 => break,
                ')' => depth -= 1,
                _ => {}
            }
            if depth == 0 && (c == ')' || c == '/' || !is_punctuation(c)) {
                end = path + offset + c.len_utf8();
            }
        }
        end > path
            && self.link_leaf(
                (start, end),
                Cow::Borrowed(&self.text[start..end]),
                LinkForm::Plain,
            )
    }

    fn snippet(&mut self) -> bool {
        if self.objects == Objects::Minimal {
            return false;
        }
        let start = self.pos;
        if self.at(start + 1) != Some(b'@') {
            return false;
        }
        let backend = start + 2;
        let length = self.bytes[backend..self.limit]
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'-')
            .count();
        let colon = backend + length;
        if length == 0 || self.at(colon) != Some(b':') {
            return false;
        }
        let Some(close) = self.find_inside(Needle::SnippetEnd, colon + 1) else {
            return false;
        };
        let backend = Cow::Borrowed(&self.text[backend..colon]);
        let value = unfold(&self.text[colon + 1..close]);
        self.leaf(start, close + 2, |sink, span| {
            sink.export_snippet(backend, value, span);
        })
    }

    fn macro_call(&mut self) -> bool {
        if self.objects == Objects::Minimal {
            return false;
        }
        let start = self.pos;
        let rest = &self.bytes[start..self.limit];
        if !rest.starts_with(b"{{{") || !rest.get(3).is_some_and(u8::is_ascii_alphabetic) {
            return false;
        }
        let name_start = start + 3;
        let name_end = name_start
            + rest[3..]
                .iter()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                .count();
        let name = Cow::Borrowed(&self.text[name_start..name_end]);
        if self.bytes[name_end..self.limit].starts_with(b"}}}") {
            return self.leaf(start, name_end + 3, |sink, span| {
                sink.macro_call(name, None, span);
            });
        }
        if self.at(name_end) != Some(b'(') {
            return false;
        }
        let Some(close) = self.find_inside(Needle::MacroEnd, name_end + 1) else {
            return false;
        };
        let arguments = Some(unfold(&self.text[name_end + 1..close]));
        self.leaf(start, close + 4, |sink, span| {
            sink.macro_call(name, arguments, span);
        })
    }
}
