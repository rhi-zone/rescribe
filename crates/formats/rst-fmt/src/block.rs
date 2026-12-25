//! The block parser: a state machine that takes one line at a time.
//!
//! [`Machine`] keeps a stack of open containers and at most one unfinished leaf
//! construct ([`Pending`]). It stores byte offsets rather than text, so the
//! caller decides how much of the source stays in memory: everything from
//! [`Machine::retained_from`] on. `parse()`, `events()` and `StreamingParser`
//! drive the same machine and differ only in their [`Sink`].
//!
//! The least indented line of a block sets its reference indentation, so where
//! a more deeply indented first line belongs is known only at the end of the
//! block. The machine then holds lines ([`Machine::held`]) until it is.

use crate::ast::*;
use crate::inline::{self, Joined, Roles, simple_name, unescape, unescape_url};
use crate::sink::{Sink, TagEnd};
use crate::table;
use rescribe_format_api::{Diagnostic, Severity, Span};
use std::borrow::Cow;

/// The source text in memory, which starts at absolute offset `base`.
pub(crate) struct Cx<'s, 'k, S> {
    pub src: &'s str,
    pub base: usize,
    pub sink: &'k mut S,
}

impl<'s, S: Sink<'s>> Cx<'s, '_, S> {
    fn slice(&self, start: usize, end: usize) -> &'s str {
        &self.src[start - self.base..end - self.base]
    }

    fn text(&self, line: &Line) -> &'s str {
        line.text(self.src, self.base)
    }

    fn end(&mut self, tag: TagEnd, start: usize, end: usize) {
        self.sink.end(tag, Span::new(start, end));
    }

    fn warn(&mut self, start: usize, end: usize, code: &'static str, message: &str) {
        self.sink.diagnostic(
            Diagnostic::new(Severity::Warning, message)
                .with_span(Span::new(start, end))
                .with_code(code),
        );
    }
}

/// Length of a leading byte order mark.
pub(crate) fn bom_len(input: &str) -> usize {
    if input.starts_with('\u{feff}') { 3 } else { 0 }
}

// ── Lines ───────────────────────────────────────────────────────────────────

/// A line, or what remains of one after a list marker or inside a table cell.
/// Offsets are absolute; `start..end` excludes surrounding whitespace.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Line {
    raw: usize,
    pub start: usize,
    pub end: usize,
    /// Column of `start`, with tab stops every 8 columns.
    pub col: usize,
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\x0b' | b'\x0c')
}

impl Line {
    fn scan(src: &str, base: usize, raw: usize, end: usize, mut col: usize) -> Line {
        let bytes = &src.as_bytes()[raw - base..end - base];
        let kept = bytes
            .iter()
            .rposition(|&b| !is_space(b))
            .map_or(0, |i| i + 1);
        let mut start = 0;
        while start < kept && is_space(bytes[start]) {
            col = if bytes[start] == b'\t' {
                (col / 8 + 1) * 8
            } else {
                col + 1
            };
            start += 1;
        }
        Line {
            raw,
            start: raw + start,
            end: raw + kept,
            col,
        }
    }

    pub fn is_blank(&self) -> bool {
        self.start == self.end
    }

    pub fn text<'s>(&self, src: &'s str, base: usize) -> &'s str {
        &src[self.start - base..self.end - base]
    }

    /// What follows the first `len` bytes.
    fn after<'s, S: Sink<'s>>(&self, cx: &Cx<'s, '_, S>, len: usize) -> Line {
        let marker = &cx.text(self)[..len];
        let raw = self.start + len;
        let col = self.col + marker.chars().count();
        if raw >= self.end {
            return Line {
                raw: self.end,
                start: self.end,
                end: self.end,
                col,
            };
        }
        Line::scan(cx.src, cx.base, raw, self.end, col)
    }
}

// ── Recognizing constructs, shared with the writer ──────────────────────────

/// If `text` is one punctuation character repeated, that character.
pub(crate) fn rule(text: &str) -> Option<char> {
    let first = *text.as_bytes().first()?;
    (first.is_ascii_punctuation() && text.bytes().all(|b| b == first)).then_some(first as char)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Enumerator<'t> {
    text: &'t str,
    format: EnumFormat,
    len: usize,
}

const NUMERALS: [(i64, &str); 13] = [
    (1000, "m"),
    (900, "cm"),
    (500, "d"),
    (400, "cd"),
    (100, "c"),
    (90, "xc"),
    (50, "l"),
    (40, "xl"),
    (10, "x"),
    (9, "ix"),
    (5, "v"),
    (4, "iv"),
    (1, "i"),
];

fn to_roman(mut n: i64) -> Option<String> {
    if !(1..=4999).contains(&n) {
        return None;
    }
    let mut out = String::new();
    for (value, numeral) in NUMERALS {
        while n >= value {
            out.push_str(numeral);
            n -= value;
        }
    }
    Some(out)
}

fn from_roman(s: &str) -> Option<i64> {
    let (mut rest, mut n) = (s, 0);
    for (value, numeral) in NUMERALS {
        while let Some(r) = rest.strip_prefix(numeral) {
            rest = r;
            n += value;
        }
    }
    // Only the canonical spelling encodes back to itself.
    (rest.is_empty() && to_roman(n).as_deref() == Some(s)).then_some(n)
}

/// The enumerator text for `n`, if `style` can express it.
pub(crate) fn enumerator_text(style: EnumStyle, n: i64) -> Option<String> {
    let letter = |first: u8| {
        let offset = u8::try_from(n.checked_sub(1)?).ok().filter(|&o| o < 26)?;
        Some(char::from(first + offset).to_string())
    };
    match style {
        EnumStyle::Auto => Some("#".into()),
        EnumStyle::Arabic => (n >= 0).then(|| n.to_string()),
        EnumStyle::LowerAlpha => letter(b'a'),
        EnumStyle::UpperAlpha => letter(b'A'),
        EnumStyle::LowerRoman => to_roman(n),
        EnumStyle::UpperRoman => to_roman(n).map(|s| s.to_ascii_uppercase()),
    }
}

impl<'t> Enumerator<'t> {
    pub fn parse(text: &'t str) -> Option<Self> {
        let parens = text.starts_with('(');
        let body = &text[usize::from(parens)..];
        // Arabic numerals that fit an i64, and roman numerals up to 4999.
        let len = body
            .bytes()
            .take(19)
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'#')
            .count();
        let format = match (parens, body.as_bytes().get(len)?) {
            (true, b')') => EnumFormat::Parens,
            (false, b')') => EnumFormat::RightParen,
            (false, b'.') => EnumFormat::Period,
            _ => return None,
        };
        let end = usize::from(parens) + len + 1;
        if text.as_bytes().get(end).is_some_and(|&b| !is_space(b)) {
            return None;
        }
        let e = Enumerator {
            text: &body[..len],
            format,
            len: end,
        };
        e.style().map(|_| e)
    }

    /// The style of a list that begins with this enumerator.
    fn style(&self) -> Option<EnumStyle> {
        let bytes = self.text.as_bytes();
        let style = match self.text {
            "#" => EnumStyle::Auto,
            "i" => EnumStyle::LowerRoman,
            "I" => EnumStyle::UpperRoman,
            _ if bytes.first()?.is_ascii_digit() => EnumStyle::Arabic,
            _ if bytes.len() == 1 && bytes[0].is_ascii_lowercase() => EnumStyle::LowerAlpha,
            _ if bytes.len() == 1 && bytes[0].is_ascii_uppercase() => EnumStyle::UpperAlpha,
            _ if bytes[0].is_ascii_lowercase() => EnumStyle::LowerRoman,
            _ => EnumStyle::UpperRoman,
        };
        self.value(style).map(|_| style)
    }

    fn value(&self, style: EnumStyle) -> Option<i64> {
        let letter = |first: u8| match self.text.as_bytes() {
            &[b] if (first..first + 26).contains(&b) => Some(i64::from(b - first) + 1),
            _ => None,
        };
        match style {
            EnumStyle::Auto => (self.text == "#").then_some(1),
            EnumStyle::Arabic => self
                .text
                .bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| self.text.parse().ok())?,
            EnumStyle::LowerAlpha => letter(b'a'),
            EnumStyle::UpperAlpha => letter(b'A'),
            EnumStyle::LowerRoman => from_roman(self.text),
            EnumStyle::UpperRoman if self.text.bytes().all(|b| b.is_ascii_uppercase()) => {
                from_roman(&self.text.to_ascii_lowercase())
            }
            EnumStyle::UpperRoman => None,
        }
    }

    /// Whether this enumerator continues a list whose last ordinal is `last`.
    fn continues(&self, style: EnumStyle, format: EnumFormat, last: i64) -> bool {
        let style = match style {
            EnumStyle::Auto => EnumStyle::Arabic,
            s => s,
        };
        self.format == format
            && (self.text == "#"
                || last
                    .checked_add(1)
                    .is_some_and(|n| self.value(style) == Some(n)))
    }
}

pub(crate) enum Start {
    Bullet(char),
    Enumerated,
    /// Length of the field name; the marker is two colons longer.
    Field(usize),
    Options(OptionGroup),
    Doctest,
    LineBlock,
    GridTable,
    SimpleTable,
    Explicit,
    Anonymous,
    Rule,
    Text,
}

fn marker_ends(text: &str, len: usize) -> bool {
    text.as_bytes().get(len).is_none_or(|&b| is_space(b))
}

/// Length of the name in a `:name: ` field marker.
pub(crate) fn field_marker(text: &str) -> Option<usize> {
    let body = text.strip_prefix(':')?;
    if body.starts_with([':', ' ']) {
        return None;
    }
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b':' if marker_ends(body, i + 1) => return (bytes[i - 1] != b' ').then_some(i),
            // This colon belongs to a role, which a name cannot contain.
            b':' if bytes[i + 1] == b'`' => return None,
            _ => {}
        }
        i += 1;
    }
    None
}

pub(crate) struct OptionGroup {
    /// Byte range of each option with its argument.
    options: Vec<(usize, usize)>,
    len: usize,
}

fn option_group(text: &str) -> Option<OptionGroup> {
    let bytes = text.as_bytes();
    let word = |mut i: usize| {
        while bytes
            .get(i)
            .is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            i += 1;
        }
        i
    };
    let argument = |i: usize| match bytes.get(i) {
        Some(b'<') => {
            let len = text[i + 1..].find(['<', '>'])?;
            (len > 0 && bytes[i + 1 + len] == b'>').then_some(i + len + 2)
        }
        Some(b) if b.is_ascii_alphabetic() => Some(word(i)),
        _ => None,
    };
    let mut options = Vec::new();
    let mut i = 0;
    loop {
        let start = i;
        let long = match (bytes.get(i)?, bytes.get(i + 1)?) {
            (b'-', b'-') => 2,
            (b'/', _) => 1,
            (b'-' | b'+', _) => 0,
            _ => return None,
        };
        let first = i + long.max(1);
        if !bytes.get(first)?.is_ascii_alphanumeric() {
            return None;
        }
        i = if long > 0 { word(first) } else { first + 1 };
        i = match bytes.get(i) {
            Some(b'=') if long > 0 => argument(i + 1)?,
            Some(b' ') => argument(i + 1).unwrap_or(i),
            Some(_) if long == 0 => argument(i).unwrap_or(i),
            _ => i,
        };
        options.push((start, i));
        if text[i..].starts_with(", ") {
            i += 2;
        } else if text[i..].is_empty() || text[i..].starts_with("  ") {
            return Some(OptionGroup { options, len: i });
        } else {
            return None;
        }
    }
}

pub(crate) fn classify(text: &str) -> Start {
    let Some(first) = text.chars().next() else {
        return Start::Text;
    };
    match first {
        '-' | '+' | '*' | '\u{2022}' | '\u{2023}' | '\u{2043}'
            if marker_ends(text, first.len_utf8()) =>
        {
            return Start::Bullet(first);
        }
        ':' => {
            if let Some(len) = field_marker(text) {
                return Start::Field(len);
            }
        }
        '>' if text.starts_with(">>>") && marker_ends(text, 3) => return Start::Doctest,
        '|' if marker_ends(text, 1) => return Start::LineBlock,
        '+' if text.starts_with("+-")
            && text.ends_with("-+")
            && text.bytes().all(|b| b == b'-' || b == b'+') =>
        {
            return Start::GridTable;
        }
        '-' | '+' | '/' => {
            if let Some(group) = option_group(text) {
                return Start::Options(group);
            }
        }
        '=' if table::is_simple_border(text) => return Start::SimpleTable,
        '.' if text.starts_with("..") && marker_ends(text, 2) => return Start::Explicit,
        '_' if text.starts_with("__") && marker_ends(text, 2) => return Start::Anonymous,
        _ => {}
    }
    if rule(text).is_some() {
        return Start::Rule;
    }
    match Enumerator::parse(text) {
        Some(_) => Start::Enumerated,
        None => Start::Text,
    }
}

/// An explicit markup construct, from the text after `.. `. Positions are
/// relative to that text.
pub(crate) enum Explicit {
    Note {
        label: (usize, usize),
        len: usize,
    },
    Target {
        name: (usize, usize),
        len: usize,
    },
    Substitution {
        name: (usize, usize),
        directive: usize,
    },
    Directive {
        name: (usize, usize),
        len: usize,
    },
    Comment,
}

fn directive_marker(text: &str) -> Option<(usize, usize)> {
    let name = simple_name(text);
    let colons = name + usize::from(text[name..].starts_with(' '));
    (name > 0 && text[colons..].starts_with("::") && marker_ends(text, colons + 2))
        .then_some((name, colons + 2))
}

pub(crate) fn explicit(text: &str) -> Explicit {
    let bytes = text.as_bytes();
    match bytes.first() {
        Some(b'[') => {
            let end = match bytes.get(1) {
                Some(b'*') => 2,
                Some(b'#') => 2 + simple_name(&text[2..]),
                _ => 1 + simple_name(&text[1..]),
            };
            if end > 1 && bytes.get(end) == Some(&b']') && marker_ends(text, end + 1) {
                return Explicit::Note {
                    label: (1, end),
                    len: end + 1,
                };
            }
        }
        Some(b'_') => {
            let quoted = bytes.get(1) == Some(&b'`');
            let start = if quoted { 2 } else { 1 };
            let mut i = start;
            while i < bytes.len() {
                match bytes[i] {
                    b'\\' => i += 1,
                    b'`' if quoted => {
                        if bytes.get(i + 1) == Some(&b':') && marker_ends(text, i + 2) && i > start
                        {
                            return Explicit::Target {
                                name: (start, i),
                                len: i + 2,
                            };
                        }
                        break;
                    }
                    b':' if !quoted && marker_ends(text, i + 1) => {
                        if i == start {
                            break;
                        }
                        let anonymous = &text[start..i] == "_";
                        return Explicit::Target {
                            name: if anonymous { (i, i) } else { (start, i) },
                            len: i + 1,
                        };
                    }
                    _ => {}
                }
                i += 1;
            }
        }
        Some(b'|') => {
            let mut end = 1;
            while end < bytes.len() && bytes[end] != b'|' {
                end += 1 + usize::from(bytes[end] == b'\\');
            }
            if end < bytes.len()
                && end > 1
                && bytes[1] != b' '
                && bytes[end - 1] != b' '
                && bytes.get(end + 1) == Some(&b' ')
            {
                let rest = &text[end + 1..];
                let directive = end + 1 + (rest.len() - rest.trim_start_matches(' ').len());
                if directive_marker(&text[directive..]).is_some() {
                    return Explicit::Substitution {
                        name: (1, end),
                        directive,
                    };
                }
            }
        }
        _ => {
            if let Some((name, len)) = directive_marker(text) {
                return Explicit::Directive {
                    name: (0, name),
                    len,
                };
            }
        }
    }
    Explicit::Comment
}

/// How the content of a directive is read.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Content {
    Elements,
    Verbatim,
    /// Inline markup with significant whitespace.
    Parsed,
    /// Kept verbatim, because the directive is not known.
    Unknown,
}

/// Directives without an argument: text on the marker line is content.
/// Directive names are not case-sensitive.
pub(crate) fn takes_no_argument(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "attention"
            | "caution"
            | "danger"
            | "error"
            | "hint"
            | "important"
            | "note"
            | "seealso"
            | "tip"
            | "warning"
            | "epigraph"
            | "highlights"
            | "pull-quote"
            | "compound"
            | "header"
            | "footer"
            | "math"
            | "parsed-literal"
    )
}

/// Directives whose argument is inline text.
pub(crate) fn takes_title(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "admonition" | "topic" | "sidebar" | "rubric" | "table" | "list-table" | "replace"
    )
}

/// Directives whose argument is a URI, in which only escaped spaces count.
pub(crate) fn takes_uri(name: &str) -> bool {
    name.eq_ignore_ascii_case("image") || name.eq_ignore_ascii_case("figure")
}

/// The directives of docutils and Sphinx. Those of Sphinx's domains, such as
/// `py:function`, have a colon in their name.
pub(crate) fn content_model(name: &str) -> Content {
    let name = name.to_ascii_lowercase();
    match name.as_str() {
        "code" | "code-block" | "sourcecode" | "math" | "raw" | "csv-table" | "graphviz"
        | "digraph" | "graph" | "productionlist" => Content::Verbatim,
        "parsed-literal" => Content::Parsed,
        "image" | "figure" | "container" | "class" | "rst-class" | "role" | "default-role"
        | "include" | "literalinclude" | "contents" | "sectnum" | "section-numbering"
        | "target-notes" | "meta" | "title" | "unicode" | "date" | "only" | "versionadded"
        | "versionchanged" | "versionremoved" | "deprecated" | "centered" | "hlist"
        | "glossary" | "index" | "tabularcolumns" | "highlight" | "currentmodule" => {
            Content::Elements
        }
        n if takes_no_argument(n) || takes_title(n) => Content::Elements,
        n => match n.split_once(':') {
            Some(("py" | "c" | "cpp" | "js" | "rst" | "std" | "math", _)) => Content::Elements,
            _ => Content::Unknown,
        },
    }
}

/// Whether a paragraph opening is the start of a block quote attribution;
/// returns the length of the dash.
pub(crate) fn attribution_dash(text: &str) -> Option<usize> {
    let rest = text
        .strip_prefix("---")
        .or_else(|| text.strip_prefix("--"))
        .or_else(|| text.strip_prefix('\u{2014}'))?;
    let word = rest.trim_start_matches(' ');
    (!word.is_empty() && !word.starts_with('-')).then(|| text.len() - word.len())
}

// ── Machine ─────────────────────────────────────────────────────────────────

struct Frame {
    tag: TagEnd,
    start: usize,
    /// Column of the frame's content, or of the item markers for a list.
    indent: usize,
    /// For content whose indentation the following lines decide: the column of
    /// the marker, which those lines must exceed.
    marker: Option<usize>,
    /// Whether `indent` has been decided. Until then it is the column of text
    /// on the marker line.
    settled: bool,
    list: Option<(ListMarker, i64)>,
    has_children: bool,
    /// A block quote is over once it has an attribution.
    ended: bool,
    /// A directive whose content is a block quote, with attributions.
    quotes: bool,
}

fn is_list(tag: TagEnd) -> bool {
    matches!(
        tag,
        TagEnd::List | TagEnd::DefinitionList | TagEnd::FieldList | TagEnd::OptionList
    )
}

enum Verbatim {
    Literal,
    Comment,
    /// With the column of its least indented line so far.
    Directive(DirectiveHead<'static>, Option<usize>),
    Parsed(DirectiveHead<'static>, Option<usize>),
}

struct Head {
    /// Offset of the explicit markup start.
    start: usize,
    substitution: Option<(usize, usize)>,
    name: (usize, usize),
    /// The marker line's remainder, then the lines up to a blank one.
    lines: Vec<Line>,
}

/// The unfinished leaf construct. It belongs to the innermost frame.
enum Pending {
    None,
    /// One line of text, which the next line may turn into a section title or
    /// a definition list term.
    Text(Line),
    Paragraph(Vec<Line>),
    /// An enumerator, which counts only if the next line agrees.
    Enumerated(Line),
    /// A possible overline or transition.
    Rule(Line),
    Overlined(Line, Line),
    Head(Head),
    Target {
        start: usize,
        name: (usize, usize),
        lines: Vec<Line>,
    },
    /// Lines indented beyond the frame.
    Verbatim {
        start: usize,
        /// Whether the first line is what followed the marker.
        inline: bool,
        lines: Vec<Line>,
        what: Verbatim,
    },
    /// Unindented literal lines: quoted with the given mark, or a doctest.
    Unindented(Option<char>, Vec<Line>),
    LineBlock(Vec<Line>),
    GridTable(Vec<Line>),
    SimpleTable(Vec<Line>, SimpleEnd),
}

/// Progress towards the border that ends a simple table.
#[derive(Clone, Copy, PartialEq)]
enum SimpleEnd {
    Top,
    /// The last line was the first border after the top: a blank line now ends
    /// the table, anything else makes the rows above it the header.
    MaybeBottom,
    Body,
}

pub(crate) struct Machine {
    frames: Vec<Frame>,
    pending: Pending,
    /// A paragraph ending in `::` announced a literal block.
    expect_literal: bool,
    /// End of the last line that was not blank.
    last_end: usize,
    /// Section title styles in order of appearance.
    styles: Vec<Adornment>,
    /// Level of the last section title.
    level: usize,
    /// Section titles and transitions occur only at the top level.
    allows_titles: bool,
    roles: Roles,
    /// While set, lines are held until one is at most a column to the right of
    /// this one, which settles the indentation of the block they are in.
    hold: Option<usize>,
    held: Vec<Line>,
    /// (start, column) of the nonblank lines that were held and are now being
    /// processed.
    ahead: Vec<(usize, usize)>,
    /// Indentation of the block quote that an attribution has just ended; what
    /// follows it in the same indented block is indented relative to this.
    split_quote: Option<usize>,
}

impl Machine {
    pub fn new() -> Self {
        Machine::nested(0, 0, true)
    }

    pub fn with_roles(roles: Roles) -> Self {
        Machine {
            roles,
            ..Machine::new()
        }
    }

    fn nested(indent: usize, start: usize, allows_titles: bool) -> Self {
        Machine {
            // The document itself; its tag is never reported.
            frames: vec![Frame {
                tag: TagEnd::Paragraph,
                start,
                indent,
                marker: None,
                settled: true,
                list: None,
                has_children: false,
                ended: false,
                quotes: false,
            }],
            pending: Pending::None,
            expect_literal: false,
            last_end: start,
            styles: Vec::new(),
            level: 0,
            allows_titles,
            roles: Roles::default(),
            hold: None,
            held: Vec::new(),
            ahead: Vec::new(),
            split_quote: None,
        }
    }

    /// Take the line at absolute offset `pos`; returns the start of the next.
    pub fn feed_line<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, pos: usize) -> usize {
        let rest = &cx.src.as_bytes()[pos - cx.base..];
        let (end, next) = match rest.iter().position(|&b| b == b'\n') {
            Some(i) => (pos + i, pos + i + 1),
            None => (pos + rest.len(), pos + rest.len()),
        };
        let line = Line::scan(cx.src, cx.base, pos, end, 0);
        self.line(cx, line);
        next
    }

    pub fn finish<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>) {
        self.release(cx);
        self.flush(cx);
        self.close_to(cx, 1);
    }

    /// Lowest offset whose text is still needed, or `pos` if none before it.
    pub fn retained_from(&self, pos: usize) -> usize {
        let first = |lines: &[Line]| lines.first().map(|l| l.raw);
        match &self.pending {
            Pending::None => None,
            Pending::Text(l)
            | Pending::Enumerated(l)
            | Pending::Rule(l)
            | Pending::Overlined(l, _) => Some(l.raw),
            Pending::Paragraph(v)
            | Pending::Unindented(_, v)
            | Pending::LineBlock(v)
            | Pending::GridTable(v)
            | Pending::SimpleTable(v, _)
            | Pending::Verbatim { lines: v, .. } => first(v),
            Pending::Head(h) => Some(h.substitution.unwrap_or(h.name).0),
            Pending::Target { name, .. } => Some(name.0),
        }
        .into_iter()
        .chain(first(&self.held))
        .fold(pos, usize::min)
    }

    /// Lowest offset that a later span can begin at, or `pos` if none before it.
    pub fn earliest_start(&self, pos: usize) -> usize {
        self.frames.get(1).map_or(pos, |f| f.start.min(pos))
    }

    fn top(&self) -> &Frame {
        &self.frames[self.frames.len() - 1]
    }

    fn top_mut(&mut self) -> &mut Frame {
        let last = self.frames.len() - 1;
        &mut self.frames[last]
    }

    fn at_top_level(&self) -> bool {
        self.allows_titles
            && (self.frames.len() == 1 || (self.frames.len() == 2 && is_list(self.top().tag)))
    }

    /// Push a frame; the caller reports the start of the element.
    fn open(&mut self, tag: TagEnd, start: usize, indent: usize, marker: Option<usize>) {
        self.top_mut().has_children = true;
        self.frames.push(Frame {
            tag,
            start,
            indent,
            marker,
            settled: marker.is_none(),
            list: None,
            has_children: false,
            ended: false,
            quotes: false,
        });
    }

    fn close_to<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, len: usize) {
        while self.frames.len() > len {
            let Some(f) = self.frames.pop() else { return };
            cx.end(f.tag, f.start, self.last_end.max(f.start));
            self.expect_literal = false;
        }
    }

    /// Close the list whose items have just ended, before a block that is not
    /// one of its items.
    fn leave_list<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>) {
        if is_list(self.top().tag) {
            self.close_to(cx, self.frames.len() - 1);
        }
    }

    fn inlines<'s, S: Sink<'s>>(&self, cx: &mut Cx<'s, '_, S>, lines: &[Line]) {
        let ranges: Vec<_> = lines.iter().map(|l| (l.start, l.end)).collect();
        let joined = Joined::new(cx.src, cx.base, &ranges);
        inline::parse(&joined, &self.roles, cx.sink);
    }

    /// The indentation of the block that begins with `line` and consists of
    /// lines to the right of column `marker`.
    fn block_indent(&self, line: &Line, marker: usize) -> usize {
        let from = self.ahead.partition_point(|&(start, _)| start < line.start);
        let mut indent = line.col;
        for &(_, col) in &self.ahead[from..] {
            if col <= marker || indent <= marker + 1 {
                break;
            }
            indent = indent.min(col);
        }
        indent
    }

    /// If `line` may begin a block whose indentation depends on later lines, the
    /// column that the block's lines are to the right of.
    fn needs_lines_after<'s, S: Sink<'s>>(&self, cx: &Cx<'s, '_, S>, line: &Line) -> Option<usize> {
        let mut inside = 1;
        for f in &self.frames[1..] {
            match f.marker {
                _ if f.ended => break,
                Some(marker) if line.col <= marker => break,
                Some(marker) if !f.settled => return (line.col > marker + 1).then_some(marker),
                None if line.col < f.indent => break,
                _ => inside += 1,
            }
        }
        let indent = self.frames[inside - 1].indent;
        if line.col <= indent + 1 {
            return None;
        }
        // If a frame ends here, so does the construct in it.
        if inside == self.frames.len() {
            match &self.pending {
                Pending::None if self.expect_literal => return None,
                Pending::Verbatim { .. }
                | Pending::LineBlock(_)
                | Pending::Target { .. }
                | Pending::Unindented(None, _)
                | Pending::SimpleTable(..) => return None,
                Pending::Enumerated(first) => {
                    let len = Enumerator::parse(cx.text(first)).map_or(0, |e| e.len);
                    let text = first.after(cx, len);
                    if !text.is_blank() && line.col <= text.col + 1 {
                        return None;
                    }
                }
                _ => {}
            }
        }
        Some(indent)
    }

    /// Close the frames from `from` on that `line` does not belong to, and
    /// settle the indentation of the others.
    fn fit<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, line: &Line, from: usize) {
        for i in from..self.frames.len() {
            let f = &self.frames[i];
            let inside = !f.ended
                && match f.marker {
                    Some(marker) => line.col > marker,
                    None => line.col >= f.indent,
                };
            if !inside {
                let resumed =
                    (f.ended && f.marker.is_some_and(|m| line.col > m)).then_some(f.indent);
                self.flush(cx);
                self.close_to(cx, i);
                self.split_quote = resumed;
                return;
            }
            if f.marker.is_none() {
                continue;
            }
            if !f.settled {
                let old = f.indent;
                let new = self.block_indent(line, f.marker.unwrap_or(0));
                self.frames[i].settled = true;
                self.frames[i].indent = new;
                self.shift_inner(i + 1, old, new);
            } else if line.col < f.indent {
                // Only lines that are read again as text, after what looked like
                // a table or title was not one, get here without lookahead.
                self.flush(cx);
                self.close_to(cx, i + 1);
                self.frames[i].indent = line.col;
                self.expect_literal = false;
                cx.warn(
                    line.start,
                    line.end,
                    "rst::inconsistent-indent",
                    "indented less than the start of the enclosing block",
                );
                return;
            }
        }
    }

    /// Text on a marker line is parsed at its own column. Once the following
    /// lines have shown the real indentation, move what was opened there.
    fn shift_inner(&mut self, from: usize, old: usize, new: usize) {
        let shift = |col: &mut usize| *col = (*col + new).saturating_sub(old);
        for f in &mut self.frames[from..] {
            shift(&mut f.indent);
            f.marker.as_mut().map(shift);
        }
        let first = match &mut self.pending {
            Pending::Text(l) | Pending::Enumerated(l) | Pending::Rule(l) => Some(l),
            Pending::Paragraph(v)
            | Pending::Unindented(_, v)
            | Pending::LineBlock(v)
            | Pending::GridTable(v)
            | Pending::SimpleTable(v, _) => v.first_mut(),
            _ => None,
        };
        if let Some(line) = first {
            shift(&mut line.col);
        }
    }

    pub fn line<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, line: Line) {
        if let Some(marker) = self.hold {
            let inside = line.is_blank() || line.col > marker;
            if inside {
                self.held.push(line);
                if line.is_blank() || line.col > marker + 1 {
                    return;
                }
            }
            self.release(cx);
            if inside {
                return;
            }
        }
        if !line.is_blank()
            && let Some(marker) = self.needs_lines_after(cx, &line)
        {
            self.hold = Some(marker);
            self.held.push(line);
            return;
        }
        self.process(cx, line);
    }

    /// Process the lines held.
    fn release<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>) {
        self.hold = None;
        let lines = std::mem::take(&mut self.held);
        let nonblank = lines.iter().filter(|l| !l.is_blank());
        self.ahead = nonblank.map(|l| (l.start, l.col)).collect();
        for line in lines {
            self.process(cx, line);
        }
        self.ahead.clear();
    }

    fn process<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, line: Line) {
        if line.is_blank() {
            self.blank(cx, line);
            return;
        }
        let mut from = 1;
        loop {
            self.fit(cx, &line, from);
            from = self.frames.len();
            if self.take_line(cx, line) {
                break;
            }
        }
        self.last_end = line.end;
    }

    /// Offer a nonblank line to the pending construct, or start a new one.
    /// Returns `false` if finishing the pending construct opened frames that the
    /// line must be fitted to first.
    fn take_line<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, line: Line) -> bool {
        let indent = self.top().indent;
        let deeper = line.col > indent;
        match std::mem::replace(&mut self.pending, Pending::None) {
            Pending::None => self.start(cx, line),
            Pending::Text(text) => {
                if deeper {
                    self.begin_definition(cx, text, line);
                    self.start(cx, line);
                } else if rule(cx.text(&line)).is_some() {
                    self.underline(cx, text, line);
                } else {
                    self.pending = Pending::Paragraph(vec![text, line]);
                }
            }
            Pending::Paragraph(mut lines) => {
                if deeper {
                    self.paragraph(cx, lines);
                    if !self.expect_literal {
                        cx.warn(
                            line.start,
                            line.end,
                            "rst::unexpected-indent",
                            "unexpected indentation after a paragraph",
                        );
                    }
                    self.start(cx, line);
                } else {
                    lines.push(line);
                    self.pending = Pending::Paragraph(lines);
                }
            }
            Pending::Enumerated(first) => {
                let e = Enumerator::parse(cx.text(&first));
                let agrees = deeper
                    || e.is_some_and(|e| {
                        let (style, format, value) = self.enumeration(&e);
                        Enumerator::parse(cx.text(&line))
                            .is_some_and(|next| next.continues(style, format, value))
                    });
                if agrees {
                    self.enumerated_item(cx, first);
                } else {
                    self.text(cx, first);
                }
                return false;
            }
            Pending::Rule(first) => {
                if first.end - first.start < 4 && !self.title_fits(cx, &first, &line) {
                    self.pending = Pending::Text(first);
                    return false;
                }
                if rule(cx.text(&line)).is_some() {
                    self.pending = Pending::Paragraph(vec![first, line]);
                } else {
                    self.pending = Pending::Overlined(first, line);
                }
            }
            Pending::Overlined(over, title) => {
                if cx.text(&over) == cx.text(&line) {
                    self.heading(cx, title, over, line, true);
                } else {
                    cx.warn(
                        over.start,
                        title.end,
                        "rst::title-mismatch",
                        "section title overline without matching underline",
                    );
                    self.pending = Pending::Paragraph(vec![over]);
                    self.process(cx, title);
                    self.process(cx, line);
                }
            }
            Pending::Head(mut head) => {
                if deeper {
                    head.lines.push(line);
                    self.pending = Pending::Head(head);
                } else {
                    self.finish_head(cx, head);
                    return false;
                }
            }
            Pending::Target {
                start,
                name,
                mut lines,
            } => {
                if deeper {
                    lines.push(line);
                    self.pending = Pending::Target { start, name, lines };
                } else {
                    self.target(cx, start, name, &lines);
                    self.start(cx, line);
                }
            }
            Pending::Verbatim {
                start,
                inline,
                mut lines,
                what,
            } => {
                if deeper {
                    lines.push(line);
                    self.pending = Pending::Verbatim {
                        start,
                        inline,
                        lines,
                        what,
                    };
                } else {
                    self.verbatim(cx, start, inline, &lines, what);
                    self.start(cx, line);
                }
            }
            Pending::Unindented(mark, mut lines) => {
                if mark.is_none() || cx.text(&line).chars().next() == mark {
                    lines.push(line);
                    self.pending = Pending::Unindented(mark, lines);
                } else {
                    self.unindented(cx, mark, &lines);
                    self.start(cx, line);
                }
            }
            Pending::LineBlock(mut lines) => {
                if deeper || matches!(classify(cx.text(&line)), Start::LineBlock) {
                    lines.push(line);
                    self.pending = Pending::LineBlock(lines);
                } else {
                    self.line_block(cx, &lines);
                    self.start(cx, line);
                }
            }
            Pending::GridTable(mut lines) => {
                if cx.text(&line).starts_with(['+', '|']) {
                    lines.push(line);
                    self.pending = Pending::GridTable(lines);
                } else {
                    self.grid_table(cx, lines);
                    return false;
                }
            }
            Pending::SimpleTable(mut lines, mut end) => {
                lines.push(line);
                if !table::is_simple_border(cx.text(&line)) {
                    if end == SimpleEnd::MaybeBottom {
                        end = SimpleEnd::Body;
                    }
                } else if end == SimpleEnd::Top {
                    end = SimpleEnd::MaybeBottom;
                } else {
                    self.simple_table(cx, lines);
                    return true;
                }
                self.pending = Pending::SimpleTable(lines, end);
            }
        }
        true
    }

    fn blank<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, line: Line) {
        // Finishing one construct can leave another pending: the text of a list
        // item, or a directive inside a directive.
        loop {
            match &mut self.pending {
                Pending::None => return,
                Pending::Verbatim { lines, what, .. }
                    if !(lines.is_empty() && matches!(what, Verbatim::Comment)) =>
                {
                    lines.push(line);
                    return;
                }
                Pending::SimpleTable(lines, end) if *end != SimpleEnd::MaybeBottom => {
                    lines.push(line);
                    return;
                }
                _ => self.finish_pending(cx),
            }
        }
    }

    fn flush<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>) {
        while !matches!(self.pending, Pending::None) {
            self.finish_pending(cx);
        }
    }

    /// Finish the pending construct at a blank line or the end of its frame.
    fn finish_pending<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>) {
        match std::mem::replace(&mut self.pending, Pending::None) {
            Pending::None => {}
            Pending::Text(line) => self.paragraph(cx, vec![line]),
            Pending::Paragraph(lines) => self.paragraph(cx, lines),
            Pending::Enumerated(line) => self.enumerated_item(cx, line),
            Pending::Rule(line) => match rule(cx.text(&line)) {
                Some(marker) if line.end - line.start >= 4 => {
                    self.leave_list(cx);
                    self.top_mut().has_children = true;
                    cx.sink
                        .horizontal_rule(marker, Span::new(line.start, line.end));
                }
                _ => self.pending = Pending::Text(line),
            },
            Pending::Overlined(over, title) => {
                cx.warn(
                    over.start,
                    title.end,
                    "rst::title-mismatch",
                    "section title overline without underline",
                );
                self.pending = Pending::Paragraph(vec![over]);
                self.process(cx, title);
            }
            Pending::Head(head) => self.finish_head(cx, head),
            Pending::Target { start, name, lines } => self.target(cx, start, name, &lines),
            Pending::Verbatim {
                start,
                inline,
                lines,
                what,
            } => self.verbatim(cx, start, inline, &lines, what),
            Pending::Unindented(mark, lines) => self.unindented(cx, mark, &lines),
            Pending::LineBlock(lines) => self.line_block(cx, &lines),
            Pending::GridTable(lines) => self.grid_table(cx, lines),
            Pending::SimpleTable(lines, _) => self.simple_table(cx, lines),
        }
    }

    // ── Starting constructs ─────────────────────────────────────────────────

    fn start<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, mut line: Line) {
        if std::mem::take(&mut self.expect_literal) {
            if line.col > self.top().indent {
                self.pending = Pending::Verbatim {
                    start: line.start,
                    inline: false,
                    lines: vec![line],
                    what: Verbatim::Literal,
                };
                return;
            }
            let mark = cx.text(&line).chars().next();
            if mark.is_some_and(|c| c.is_ascii_punctuation()) {
                self.pending = Pending::Unindented(mark, vec![line]);
                return;
            }
            cx.warn(
                line.start,
                line.end,
                "rst::missing-literal-block",
                "expected a literal block after `::`",
            );
        }
        // Each turn opens one list item, whose text goes round again.
        loop {
            while line.col > self.top().indent {
                self.leave_list(cx);
                let marker = self.top().indent;
                if line.col > marker {
                    let indent = match self.split_quote.take() {
                        Some(indent) if indent <= line.col => indent,
                        _ => self.block_indent(&line, marker),
                    };
                    self.open(TagEnd::Blockquote, line.start, indent, Some(marker));
                    self.top_mut().settled = true;
                    cx.sink.start_blockquote(line.start);
                }
            }
            let text = cx.text(&line);
            let start = line.start;
            match classify(text) {
                Start::Bullet(marker) => {
                    let marker = ListMarker::Bullet(marker);
                    if self.top().list.is_none_or(|(m, _)| m != marker) {
                        self.open_list(cx, TagEnd::List, start, line.col);
                        self.top_mut().list = Some((marker, 0));
                        cx.sink.start_list(marker, start);
                    }
                    let len = text.chars().next().map_or(0, char::len_utf8);
                    line = self.open_item(cx, TagEnd::ListItem, line, len, false);
                    cx.sink.start_list_item(start);
                }
                Start::Enumerated => {
                    self.pending = Pending::Enumerated(line);
                    return;
                }
                Start::Field(name_len) => {
                    if self.top().tag != TagEnd::FieldList {
                        self.open_list(cx, TagEnd::FieldList, start, line.col);
                        cx.sink.start_field_list(start);
                    }
                    let name = (start + 1, start + 1 + name_len);
                    line = self.open_item(cx, TagEnd::Field, line, name_len + 2, true);
                    cx.sink.start_field(start);
                    cx.sink.start_field_name(name.0);
                    let joined = Joined::new(cx.src, cx.base, &[name]);
                    inline::parse(&joined, &self.roles, cx.sink);
                    cx.end(TagEnd::FieldName, name.0, name.1);
                }
                // An option without a description on its line is one only if an
                // indented line follows, like a definition list term.
                Start::Options(group) if group.len < text.len() => {
                    line = self.option_item(cx, line, group);
                }
                Start::Options(_) | Start::Text => {
                    self.text(cx, line);
                    return;
                }
                Start::Rule if self.at_top_level() => {
                    self.pending = Pending::Rule(line);
                    return;
                }
                Start::Rule => {
                    self.text(cx, line);
                    return;
                }
                Start::Doctest => {
                    self.leave_list(cx);
                    self.pending = Pending::Unindented(None, vec![line]);
                    return;
                }
                Start::LineBlock => {
                    self.leave_list(cx);
                    self.pending = Pending::LineBlock(vec![line]);
                    return;
                }
                Start::GridTable => {
                    self.leave_list(cx);
                    self.pending = Pending::GridTable(vec![line]);
                    return;
                }
                Start::SimpleTable => {
                    self.leave_list(cx);
                    self.pending = Pending::SimpleTable(vec![line], SimpleEnd::Top);
                    return;
                }
                Start::Anonymous => {
                    self.leave_list(cx);
                    self.pending = Pending::Target {
                        start,
                        name: (start + 2, start + 2),
                        lines: vec![line.after(cx, 2)],
                    };
                    return;
                }
                Start::Explicit => {
                    self.leave_list(cx);
                    match self.explicit(cx, line) {
                        Some(rest) => line = rest,
                        None => return,
                    }
                }
            }
            if line.is_blank() {
                return;
            }
        }
    }

    fn text<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, line: Line) {
        // A definition or option list may turn out to continue.
        if !matches!(self.top().tag, TagEnd::DefinitionList | TagEnd::OptionList) {
            self.leave_list(cx);
        }
        self.pending = Pending::Text(line);
    }

    fn open_list<'s, S: Sink<'s>>(
        &mut self,
        cx: &mut Cx<'s, '_, S>,
        tag: TagEnd,
        start: usize,
        col: usize,
    ) {
        self.leave_list(cx);
        self.open(tag, start, col, None);
    }

    /// Open an item whose marker is the first `len` bytes of `line`; returns the
    /// rest of the line, at the item's content column.
    fn open_item<'s, S: Sink<'s>>(
        &mut self,
        cx: &Cx<'s, '_, S>,
        tag: TagEnd,
        line: Line,
        len: usize,
        flexible: bool,
    ) -> Line {
        let rest = line.after(cx, len);
        let marker = (flexible || rest.is_blank()).then_some(line.col);
        self.open(tag, line.start, rest.col.max(line.col + 1), marker);
        // An empty item still spans its marker.
        self.last_end = self.last_end.max(line.start + len);
        rest
    }

    fn enumeration(&self, e: &Enumerator<'_>) -> (EnumStyle, EnumFormat, i64) {
        if let Some((ListMarker::Enumerated { style, format, .. }, last)) = self.top().list
            && e.continues(style, format, last)
        {
            return (style, format, last + 1);
        }
        let style = e.style().unwrap_or(EnumStyle::Auto);
        (style, e.format, e.value(style).unwrap_or(1))
    }

    fn enumerated_item<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, line: Line) {
        let Some(e) = Enumerator::parse(cx.text(&line)) else {
            return self.text(cx, line);
        };
        let (style, format, value) = self.enumeration(&e);
        match &mut self.top_mut().list {
            Some((ListMarker::Enumerated { .. }, last)) if e.continues(style, format, *last) => {
                *last = value;
            }
            _ => {
                let marker = ListMarker::Enumerated {
                    style,
                    format,
                    start: value,
                };
                self.open_list(cx, TagEnd::List, line.start, line.col);
                self.top_mut().list = Some((marker, value));
                cx.sink.start_list(marker, line.start);
            }
        }
        let rest = self.open_item(cx, TagEnd::ListItem, line, e.len, false);
        cx.sink.start_list_item(line.start);
        if !rest.is_blank() {
            self.start(cx, rest);
        }
    }

    fn option_item<'s, S: Sink<'s>>(
        &mut self,
        cx: &mut Cx<'s, '_, S>,
        line: Line,
        group: OptionGroup,
    ) -> Line {
        if self.top().tag != TagEnd::OptionList {
            self.open_list(cx, TagEnd::OptionList, line.start, line.col);
            cx.sink.start_option_list(line.start);
        }
        let text = cx.text(&line);
        let options = group
            .options
            .iter()
            .map(|&(a, b)| Cow::Borrowed(&text[a..b]))
            .collect();
        let rest = self.open_item(cx, TagEnd::OptionItem, line, group.len, true);
        cx.sink.start_option_item(options, line.start);
        rest
    }

    /// `term` turned out to have an indented line after it.
    fn begin_definition<'s, S: Sink<'s>>(
        &mut self,
        cx: &mut Cx<'s, '_, S>,
        term: Line,
        body: Line,
    ) {
        let col = self.top().indent;
        let indent = self.block_indent(&body, col);
        if let Start::Options(group) = classify(cx.text(&term)) {
            self.option_item(cx, term, group);
            let top = self.top_mut();
            top.settled = true;
            top.indent = indent;
            top.marker = Some(col);
            return;
        }
        if self.top().tag != TagEnd::DefinitionList {
            self.open_list(cx, TagEnd::DefinitionList, term.start, col);
            cx.sink.start_definition_list(term.start);
        }
        self.open(TagEnd::DefinitionItem, term.start, indent, Some(col));
        self.top_mut().settled = true;
        cx.sink.start_definition_item(term.start);
        let joined = Joined::new(cx.src, cx.base, &[(term.start, term.end)]);
        inline::parse_term(&joined, &self.roles, cx.sink);
    }

    /// Explicit markup. Returns the rest of the line if it is the body of a
    /// frame that was opened.
    fn explicit<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, line: Line) -> Option<Line> {
        let rest = line.after(cx, 2);
        let text = cx.text(&rest);
        let at = |(a, b): (usize, usize)| (rest.start + a, rest.start + b);
        let start = line.start;
        match explicit(text) {
            Explicit::Note { label, len } => {
                let label = &text[label.0..label.1];
                let body = rest.after(cx, len);
                let tag = if inline::is_footnote_label(label) {
                    cx.sink.start_footnote_def(label.into(), start);
                    TagEnd::FootnoteDef
                } else {
                    cx.sink.start_citation_def(label.into(), start);
                    TagEnd::CitationDef
                };
                self.open(tag, start, body.col, Some(line.col));
                self.last_end = self.last_end.max(rest.start + len);
                return Some(body);
            }
            Explicit::Target { name, len } => {
                self.pending = Pending::Target {
                    start,
                    name: at(name),
                    lines: vec![rest.after(cx, len)],
                };
            }
            Explicit::Substitution { name, directive } => {
                let directive = rest.after(cx, directive);
                if let Some((len, marker)) = directive_marker(cx.text(&directive)) {
                    self.pending = Pending::Head(Head {
                        start,
                        substitution: Some(at(name)),
                        name: (directive.start, directive.start + len),
                        lines: vec![directive.after(cx, marker)],
                    });
                }
            }
            Explicit::Directive { name, len } => {
                self.pending = Pending::Head(Head {
                    start,
                    substitution: None,
                    name: at(name),
                    lines: vec![rest.after(cx, len)],
                });
            }
            Explicit::Comment => {
                self.pending = Pending::Verbatim {
                    start,
                    inline: !rest.is_blank(),
                    lines: if rest.is_blank() { vec![] } else { vec![rest] },
                    what: Verbatim::Comment,
                };
            }
        }
        None
    }

    // ── Finishing constructs ────────────────────────────────────────────────

    fn title_fits<'s, S: Sink<'s>>(&self, cx: &Cx<'s, '_, S>, over: &Line, title: &Line) -> bool {
        let inset = title.col - self.top().indent.min(title.col);
        over.end - over.start >= inset + table::str_width(cx.text(title))
    }

    fn underline<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, title: Line, under: Line) {
        let len = under.end - under.start;
        // A shorter rule under a longer line is text, unless it is clearly
        // meant as an underline.
        let is_title = len >= 4 || len >= table::str_width(cx.text(&title));
        if is_title && self.at_top_level() && rule(cx.text(&title)).is_none() {
            self.heading(cx, title, title, under, false);
            return;
        }
        if is_title {
            cx.warn(
                title.start,
                under.end,
                "rst::unexpected-title",
                "section title in a place that does not allow one",
            );
        }
        self.pending = Pending::Paragraph(vec![title, under]);
    }

    fn heading<'s, S: Sink<'s>>(
        &mut self,
        cx: &mut Cx<'s, '_, S>,
        title: Line,
        first: Line,
        under: Line,
        overline: bool,
    ) {
        self.leave_list(cx);
        let style = Adornment {
            marker: rule(cx.text(&under)).unwrap_or('='),
            overline,
        };
        let level = match self.styles.iter().position(|s| *s == style) {
            Some(i) => i,
            None => {
                self.styles.push(style);
                self.styles.len() - 1
            }
        } + 1;
        if level > self.level + 1 {
            cx.warn(
                first.start,
                under.end,
                "rst::skipped-title-level",
                "section title more than one level below the one before it",
            );
        }
        self.level = level;
        if !self.title_fits(cx, &under, &title) {
            cx.warn(
                first.start,
                under.end,
                "rst::short-underline",
                "section title adornment is shorter than the title",
            );
        }
        self.top_mut().has_children = true;
        cx.sink
            .start_heading(level as i64, Some(style), first.start);
        self.inlines(cx, &[title]);
        cx.end(TagEnd::Heading, first.start, under.end);
    }

    fn paragraph<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, mut lines: Vec<Line>) {
        self.leave_list(cx);
        let (Some(first), Some(last)) = (lines.first().copied(), lines.last_mut()) else {
            return;
        };
        let (start, end) = (first.start, last.end);
        let text = cx.text(last);
        if let Some(rest) = text.strip_suffix("::") {
            let escaped = rest.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1;
            if !escaped {
                self.expect_literal = true;
                // `text::` keeps one colon, `text ::` and `::` none.
                if rest.is_empty() || rest.ends_with(|c: char| c.is_ascii_whitespace()) {
                    last.end = last.start + rest.trim_end().len();
                    if last.is_blank() {
                        lines.pop();
                    }
                } else {
                    last.end -= 1;
                }
                if lines.is_empty() {
                    return;
                }
            }
        }
        let top = self.top();
        let in_quote = top.tag == TagEnd::Blockquote || top.quotes;
        let dash = attribution_dash(cx.text(&first))
            .filter(|_| in_quote && top.has_children && !self.expect_literal);
        self.top_mut().has_children = true;
        if let Some(dash) = dash {
            lines[0].start += dash;
            cx.sink.start_attribution(start);
            self.inlines(cx, &lines);
            cx.end(TagEnd::Attribution, start, end);
            let top = self.top_mut();
            top.ended = top.tag == TagEnd::Blockquote;
        } else {
            cx.sink.start_paragraph(start);
            self.inlines(cx, &lines);
            cx.end(TagEnd::Paragraph, start, end);
        }
    }

    /// Text of literal lines with their common indentation removed. An `inline`
    /// first line does not take part in the indentation.
    fn literal<'s, S: Sink<'s>>(
        cx: &Cx<'s, '_, S>,
        lines: &[Line],
        inline: bool,
        left: Option<usize>,
    ) -> Cow<'s, str> {
        let nonblank = |l: &Line| !l.is_blank();
        let (Some(first), Some(last)) = (
            lines.iter().position(nonblank),
            lines.iter().rposition(nonblank),
        ) else {
            return Cow::Borrowed("");
        };
        let lines = &lines[first..=last];
        let left = lines
            .iter()
            .skip(usize::from(inline))
            .filter(|l| nonblank(l))
            .map(|l| l.col)
            .chain(left)
            .min()
            .unwrap_or(0);
        if let [line] = lines
            && (inline || line.col == left)
        {
            return Cow::Borrowed(cx.text(line));
        }
        let mut out = String::new();
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            if nonblank(line) {
                if i > 0 || !inline {
                    out.extend(std::iter::repeat_n(' ', line.col - left));
                }
                out.push_str(cx.text(line));
            }
        }
        Cow::Owned(out)
    }

    fn verbatim<'s, S: Sink<'s>>(
        &mut self,
        cx: &mut Cx<'s, '_, S>,
        start: usize,
        inline: bool,
        lines: &[Line],
        what: Verbatim,
    ) {
        let last = lines.iter().rev().find(|l| !l.is_blank());
        let end = last.map_or(self.last_end, |l| l.end).max(start);
        let span = Span::new(start, end);
        self.top_mut().has_children = true;
        match what {
            Verbatim::Literal => {
                let content = Self::literal(cx, lines, inline, None);
                cx.sink.literal_block(LiteralKind::Indented, content, span);
            }
            Verbatim::Comment => {
                let content = Self::literal(cx, lines, inline, None);
                let span = Span::new(start, end.max(start + 2));
                cx.sink.comment(content, span);
            }
            Verbatim::Directive(head, left) => {
                let content = Self::literal(cx, lines, inline, left);
                cx.sink.literal_directive(head, content, span);
            }
            Verbatim::Parsed(head, left) => {
                self.parsed_literal(cx, span, inline, lines, head, left)
            }
        }
    }

    fn parsed_literal<'s, S: Sink<'s>>(
        &mut self,
        cx: &mut Cx<'s, '_, S>,
        span: Span,
        inline: bool,
        lines: &[Line],
        head: DirectiveHead<'static>,
        left: Option<usize>,
    ) {
        cx.sink.start_parsed_literal(head, span.start);
        let nonblank = |l: &Line| !l.is_blank();
        if let Some(first) = lines.iter().position(nonblank)
            && let Some(last) = lines.iter().rposition(nonblank)
        {
            let mut lines = lines[first..=last].to_vec();
            let below = lines.iter().skip(usize::from(inline));
            let cols = below.filter(|l| nonblank(l)).map(|l| l.col);
            let left = cols.chain(left).min().unwrap_or(0);
            for line in lines.iter_mut().skip(usize::from(inline)) {
                if !line.is_blank() {
                    // A tab counts as one here, but is itself kept.
                    let extra = line.col.saturating_sub(left);
                    line.start = line.raw.max(line.start.saturating_sub(extra));
                }
            }
            self.inlines(cx, &lines);
        }
        cx.sink.end(TagEnd::ParsedLiteral, span);
    }

    fn unindented<'s, S: Sink<'s>>(
        &mut self,
        cx: &mut Cx<'s, '_, S>,
        mark: Option<char>,
        lines: &[Line],
    ) {
        let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
            return;
        };
        let kind = match mark {
            Some(_) => LiteralKind::Quoted,
            None => LiteralKind::Doctest,
        };
        let content = Self::literal(cx, lines, false, None);
        self.top_mut().has_children = true;
        let span = Span::new(first.start, last.end);
        cx.sink.literal_block(kind, content, span);
    }

    fn target<'s, S: Sink<'s>>(
        &mut self,
        cx: &mut Cx<'s, '_, S>,
        start: usize,
        name: (usize, usize),
        lines: &[Line],
    ) {
        let end = lines.last().map_or(name.1, |l| l.end).max(name.1);
        let raw = Self::joined(cx, lines);
        let referred = match &raw {
            Cow::Borrowed(s) => inline::reference_name(s).map(Cow::Borrowed),
            Cow::Owned(s) => inline::reference_name(s).map(|s| Cow::Owned(s.to_string())),
        };
        let indirect = referred.is_some();
        let url = match referred {
            Some(name) => unescape(name),
            None => unescape_url(raw),
        };
        let name = unescape(Cow::Borrowed(cx.slice(name.0, name.1)));
        self.top_mut().has_children = true;
        cx.sink.target(name, url, indirect, Span::new(start, end));
    }

    /// The text of the nonblank lines, separated by spaces.
    fn joined<'s, S: Sink<'s>>(cx: &Cx<'s, '_, S>, lines: &[Line]) -> Cow<'s, str> {
        let mut parts = lines.iter().filter(|l| !l.is_blank()).map(|l| cx.text(l));
        let Some(first) = parts.next() else {
            return Cow::Borrowed("");
        };
        let mut out = Cow::Borrowed(first);
        for part in parts {
            let out = out.to_mut();
            out.push(' ');
            out.push_str(part);
        }
        out
    }

    fn line_block<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, lines: &[Line]) {
        let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
            return;
        };
        self.top_mut().has_children = true;
        cx.sink.start_line_block(first.start);
        let is_continuation = |l: &Line| l.col > first.col;
        let mut i = 0;
        while i < lines.len() {
            let (start, mut end) = (lines[i].start, lines[i].end);
            let mut parts = vec![lines[i].after(cx, 1)];
            i += 1;
            while i < lines.len() && is_continuation(&lines[i]) {
                end = lines[i].end;
                parts.push(lines[i]);
                i += 1;
            }
            // One space separates the bar from the text.
            let indent = if parts[0].is_blank() {
                0
            } else {
                parts[0].col.saturating_sub(first.col + 2)
            };
            if parts[0].is_blank() && parts.len() > 1 {
                parts.remove(0);
            }
            cx.sink.start_line(indent, start);
            self.inlines(cx, &parts);
            cx.end(TagEnd::Line, start, end);
        }
        cx.end(TagEnd::LineBlock, first.start, last.end);
    }

    // ── Directives ──────────────────────────────────────────────────────────

    fn finish_head<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, head: Head) {
        let Head {
            start,
            substitution,
            name: name_range,
            lines,
        } = head;
        let name = cx.slice(name_range.0, name_range.1);
        let marker = self.top().indent;
        let content = content_model(name);
        let below = lines
            .get(1)
            .map(|l| self.block_indent(l, marker))
            .into_iter()
            .chain(lines[1..].iter().map(|l| l.col))
            .min();
        let end = lines
            .iter()
            .rev()
            .find(|l| !l.is_blank())
            .map_or(name_range.1 + 2, |l| l.end);
        self.last_end = self.last_end.max(end);
        let first_line_end = lines[0].end + 1;

        let lines: Vec<Line> = lines.into_iter().filter(|l| !l.is_blank()).collect();
        let first_option = lines
            .iter()
            .position(|l| field_marker(cx.text(l)).is_some())
            .unwrap_or(lines.len());
        let (argument, options) = lines.split_at(first_option);
        let options = Self::options(cx, options);

        if let Some((a, b)) = substitution {
            let name = unescape(Cow::Borrowed(cx.slice(a, b)));
            self.open(TagEnd::SubstitutionDef, start, marker + 1, Some(marker));
            self.top_mut().settled = true;
            cx.sink.start_substitution_def(name, start);
        }
        let no_argument = takes_no_argument(name);
        let titled = !no_argument && takes_title(name);
        let mut head = DirectiveHead {
            name: Cow::Borrowed(name),
            argument: Cow::Borrowed(""),
            options,
        };
        let on_marker_line = argument.first().is_some_and(|l| l.start < first_line_end);
        if content == Content::Unknown {
            cx.warn(
                start,
                end,
                "rst::unknown-directive",
                "unknown directive; its content is kept as it is",
            );
            head.argument = Self::literal(cx, argument, on_marker_line, below);
        } else if !no_argument && !titled {
            head.argument = Self::joined(cx, argument);
            if takes_uri(name) {
                head.argument = unescape_url(head.argument);
            }
            self.roles.declare(&head);
        }
        if content != Content::Elements {
            let head = head.into_owned();
            self.pending = Pending::Verbatim {
                start,
                inline: no_argument && on_marker_line,
                lines: if no_argument {
                    argument.to_vec()
                } else {
                    Vec::new()
                },
                what: if content == Content::Parsed {
                    Verbatim::Parsed(head, below)
                } else {
                    Verbatim::Directive(head, below)
                },
            };
            return;
        }
        let quotes = matches!(
            name.to_ascii_lowercase().as_str(),
            "epigraph" | "highlights" | "pull-quote"
        );
        let content = if no_argument { argument } else { &[] };
        let indent = below
            .or(content.first().map(|l| l.col))
            .unwrap_or(marker + 1);
        self.open(TagEnd::Directive, start, indent, Some(marker));
        self.top_mut().settled = below.is_some();
        self.top_mut().quotes = quotes;
        cx.sink.start_directive(head, start);
        if titled && let (Some(first), Some(last)) = (argument.first(), argument.last()) {
            cx.sink.start_directive_title(first.start);
            self.inlines(cx, argument);
            cx.end(TagEnd::DirectiveTitle, first.start, last.end);
        }
        if let Some((first, rest)) = content.split_first() {
            let mut first = *first;
            first.col = indent;
            self.start(cx, first);
            for line in rest {
                self.process(cx, *line);
            }
        }
    }

    fn options<'s, S: Sink<'s>>(cx: &Cx<'s, '_, S>, lines: &[Line]) -> Vec<DirectiveOption<'s>> {
        let mut out: Vec<DirectiveOption<'s>> = Vec::new();
        for line in lines {
            let text = cx.text(line);
            match (field_marker(text), out.last_mut()) {
                (Some(len), _) => out.push(DirectiveOption {
                    name: Cow::Borrowed(&text[1..1 + len]),
                    value: Cow::Borrowed(text[len + 2..].trim_start()),
                }),
                (None, Some(option)) => {
                    let value = option.value.to_mut();
                    if !value.is_empty() {
                        value.push('\n');
                    }
                    value.push_str(text);
                }
                (None, None) => {}
            }
        }
        out
    }

    // ── Tables ──────────────────────────────────────────────────────────────

    fn grid_table<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, lines: Vec<Line>) {
        match table::grid(cx.src, cx.base, &lines) {
            Some(rows) => self.table(cx, &lines, rows),
            None => {
                self.malformed_table(cx, &lines);
                self.paragraph(cx, lines);
            }
        }
    }

    fn simple_table<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, mut lines: Vec<Line>) {
        while lines.last().is_some_and(Line::is_blank) {
            lines.pop();
        }
        if let Some(rows) = table::simple(cx.src, cx.base, &lines) {
            return self.table(cx, &lines, rows);
        }
        self.malformed_table(cx, &lines);
        let Some((first, rest)) = lines.split_first() else {
            return;
        };
        // Start over with the border as text. At most the next border can open
        // another table that also fails, so lines are not reread repeatedly.
        self.pending = Pending::Paragraph(vec![*first]);
        for line in rest {
            self.process(cx, *line);
        }
    }

    fn malformed_table<'s, S: Sink<'s>>(&mut self, cx: &mut Cx<'s, '_, S>, lines: &[Line]) {
        if let (Some(first), Some(last)) = (lines.first(), lines.last()) {
            cx.warn(
                first.start,
                last.end,
                "rst::malformed-table",
                "malformed table kept as text",
            );
        }
    }

    fn table<'s, S: Sink<'s>>(
        &mut self,
        cx: &mut Cx<'s, '_, S>,
        lines: &[Line],
        rows: Vec<table::Row>,
    ) {
        let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
            return;
        };
        let (start, end) = (first.start, last.end);
        self.top_mut().has_children = true;
        cx.sink.start_table(start);
        for row in rows {
            let bounds = |lines: &[(usize, usize)]| {
                let from = lines.first().map_or(start, |l| l.0);
                (from, lines.last().map_or(from, |l| l.1).max(from))
            };
            let row_bounds = row
                .cells
                .iter()
                .map(|c| bounds(&c.lines))
                .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
                .unwrap_or((start, end));
            cx.sink.start_table_row(row.is_header, row_bounds.0);
            for cell in row.cells {
                let (from, to) = bounds(&cell.lines);
                cx.sink.start_table_cell(cell.colspan, cell.rowspan, from);
                let lines: Vec<Line> = cell
                    .lines
                    .iter()
                    .map(|&(a, b)| Line::scan(cx.src, cx.base, a, b, 0))
                    .collect();
                let indent = lines.iter().filter(|l| !l.is_blank()).map(|l| l.col).min();
                let mut inner = Machine::nested(indent.unwrap_or(0), from, false);
                inner.roles = std::mem::take(&mut self.roles);
                for line in lines {
                    inner.line(cx, line);
                }
                inner.finish(cx);
                self.roles = inner.roles;
                cx.end(TagEnd::TableCell, from, to);
            }
            cx.end(TagEnd::TableRow, row_bounds.0, row_bounds.1);
        }
        cx.end(TagEnd::Table, start, end);
    }
}
