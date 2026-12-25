//! Tag vocabulary and tokenizer, shared by the readers and the writer.
//!
//! The writer needs the tokenizer to decide whether a literal `[` in text
//! would be read back as markup.

use std::borrow::Cow;
use std::ops::RangeInclusive;

use crate::ast::{AlignKind, Attribute, Quotes, Tag, Value};

/// Formatting plus capped containers that may be open at once. Table rows,
/// cells and list items don't count, so the real tree depth is at most three
/// times this.
pub(crate) const MAX_DEPTH: usize = 100;

/// Longest start tag in bytes. Bounds what the chunked parser has to hold
/// while waiting for a closing quote, and what the tokenizer reads again when
/// tags are nested in quoted values.
pub(crate) const MAX_TAG_LEN: usize = 8192;

/// Longest known tag name (`attachment`, `inlinecode`).
const MAX_NAME_LEN: usize = 10;

/// The part of the input currently in memory. All offsets are absolute.
#[derive(Clone, Copy)]
pub(crate) struct Window<'s> {
    pub bytes: &'s [u8],
    /// Offset of `bytes[0]` in the whole input.
    pub base: usize,
    /// No input follows `bytes`.
    pub eof: bool,
}

impl<'s> Window<'s> {
    pub fn whole(bytes: &'s [u8]) -> Self {
        Window {
            bytes,
            base: 0,
            eof: true,
        }
    }

    /// Input that may go on after `bytes`.
    pub fn prefix(bytes: &'s [u8]) -> Self {
        Window {
            eof: false,
            ..Window::whole(bytes)
        }
    }

    pub fn end(&self) -> usize {
        self.base + self.bytes.len()
    }

    pub fn get(&self, at: usize) -> Option<u8> {
        self.bytes.get(at - self.base).copied()
    }

    pub fn slice(&self, start: usize, end: usize) -> &'s [u8] {
        &self.bytes[start - self.base..end - self.base]
    }

    /// Slices always end next to ASCII bytes, so decoding them one by one
    /// replaces invalid UTF-8 exactly as decoding the whole input would.
    pub fn text(&self, start: usize, end: usize) -> Cow<'s, str> {
        String::from_utf8_lossy(self.slice(start, end))
    }

    /// Whether the end tag `[/name]` is at `at`, ignoring case. `None`: the
    /// window ends too early to tell.
    pub fn has_closer(&self, at: usize, name: &str) -> Option<bool> {
        let expected = b"[/".iter().chain(name.as_bytes()).chain(b"]");
        for (i, expected) in expected.enumerate() {
            match self.get(at + i) {
                Some(b) if b.to_ascii_lowercase() == *expected => {}
                None if !self.eof => return None,
                _ => return Some(false),
            }
        }
        Some(true)
    }

    fn skip_space(&self, mut at: usize) -> usize {
        while self.get(at).is_some_and(is_space) {
            at += 1;
        }
        at
    }
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
}

fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
}

// ── Vocabulary ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FormatKind {
    Bold,
    Italic,
    Underline,
    Strikethrough,
    Subscript,
    Superscript,
    Link,
    Email,
    Color,
    Size,
    Font,
    /// A dialect tag represented as [`crate::Inline::Span`].
    Other(&'static str),
}

impl FormatKind {
    /// The usual tag name.
    pub fn name(self) -> &'static str {
        match self {
            FormatKind::Bold => "b",
            FormatKind::Italic => "i",
            FormatKind::Underline => "u",
            FormatKind::Strikethrough => "s",
            FormatKind::Subscript => "sub",
            FormatKind::Superscript => "sup",
            FormatKind::Link => "url",
            FormatKind::Email => "email",
            FormatKind::Color => "color",
            FormatKind::Size => "size",
            FormatKind::Font => "font",
            FormatKind::Other(name) => name,
        }
    }

    pub fn is_link(self) -> bool {
        matches!(self, FormatKind::Link | FormatKind::Email)
    }

    /// Whether the tag means nothing without the argument of the same name.
    pub fn needs_argument(self) -> bool {
        matches!(
            self,
            FormatKind::Link
                | FormatKind::Email
                | FormatKind::Color
                | FormatKind::Size
                | FormatKind::Font
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VerbatimKind {
    Code,
    Pre,
    InlineCode,
    Noparse,
}

impl VerbatimKind {
    /// All names, the usual one first.
    pub fn names(self) -> &'static [&'static str] {
        match self {
            VerbatimKind::Code => &["code", "php", "html"],
            VerbatimKind::Pre => &["pre"],
            VerbatimKind::InlineCode => &["icode", "inlinecode"],
            VerbatimKind::Noparse => &["noparse", "nobbc", "plain"],
        }
    }
}

/// A tag whose content is a URL or the like, and not parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UriKind {
    Url,
    Email,
    Image,
    Media(&'static str),
}

impl UriKind {
    pub fn name(self) -> &'static str {
        match self {
            UriKind::Url => "url",
            UriKind::Email => "email",
            UriKind::Image => "img",
            UriKind::Media(name) => name,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlockKind {
    Quote,
    List,
    Item,
    Table,
    Row,
    Cell,
    Heading,
    Align(AlignKind),
    Spoiler,
    Indent,
}

impl BlockKind {
    /// Items, rows and cells need a list or table around them, which is
    /// capped already.
    pub fn counts_toward_depth(self) -> bool {
        !matches!(self, BlockKind::Item | BlockKind::Row | BlockKind::Cell)
    }

    /// Whether other blocks can be direct children.
    pub fn holds_blocks(self) -> bool {
        !matches!(
            self,
            BlockKind::List | BlockKind::Table | BlockKind::Row | BlockKind::Heading
        )
    }
}

/// A tag's identity: an end tag closes the nearest open tag equal to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TagKind {
    Format(FormatKind),
    /// With the name, since only the same name closes it.
    Verbatim(VerbatimKind, &'static str),
    Uri(UriKind),
    Block(BlockKind),
    HorizontalRule,
}

/// A known tag name.
#[derive(Clone, Copy)]
pub(crate) struct Known {
    pub kind: TagKind,
    /// See [`Tag::alias`].
    pub alias: Option<&'static str>,
    /// The heading level (0 = given as value), or 1 for a header cell.
    pub detail: u8,
}

fn lookup(name: &[u8]) -> Option<Known> {
    use BlockKind::*;
    use TagKind::*;
    let (kind, alias, detail) = match name {
        b"b" => (Format(FormatKind::Bold), None, 0),
        b"i" => (Format(FormatKind::Italic), None, 0),
        b"u" => (Format(FormatKind::Underline), None, 0),
        b"s" => (Format(FormatKind::Strikethrough), None, 0),
        b"strike" => (Format(FormatKind::Strikethrough), Some("strike"), 0),
        b"sub" => (Format(FormatKind::Subscript), None, 0),
        b"sup" => (Format(FormatKind::Superscript), None, 0),
        b"url" => (Format(FormatKind::Link), None, 0),
        b"email" => (Format(FormatKind::Email), None, 0),
        b"color" => (Format(FormatKind::Color), None, 0),
        b"size" => (Format(FormatKind::Size), None, 0),
        b"font" => (Format(FormatKind::Font), None, 0),
        b"highlight" => (Format(FormatKind::Other("highlight")), None, 0),
        b"thread" => (Format(FormatKind::Other("thread")), None, 0),
        b"post" => (Format(FormatKind::Other("post")), None, 0),
        b"attach" => (Format(FormatKind::Other("attach")), None, 0),
        b"attachment" => (Format(FormatKind::Other("attachment")), None, 0),
        b"flash" => (Format(FormatKind::Other("flash")), None, 0),
        b"code" => (Verbatim(VerbatimKind::Code, "code"), None, 0),
        b"php" => (Verbatim(VerbatimKind::Code, "php"), Some("php"), 0),
        b"html" => (Verbatim(VerbatimKind::Code, "html"), Some("html"), 0),
        b"pre" => (Verbatim(VerbatimKind::Pre, "pre"), None, 0),
        b"icode" => (Verbatim(VerbatimKind::InlineCode, "icode"), None, 0),
        b"inlinecode" => (
            Verbatim(VerbatimKind::InlineCode, "inlinecode"),
            Some("inlinecode"),
            0,
        ),
        b"noparse" => (Verbatim(VerbatimKind::Noparse, "noparse"), None, 0),
        b"nobbc" => (Verbatim(VerbatimKind::Noparse, "nobbc"), Some("nobbc"), 0),
        b"plain" => (Verbatim(VerbatimKind::Noparse, "plain"), Some("plain"), 0),
        b"img" => (Uri(UriKind::Image), None, 0),
        b"youtube" => (Uri(UriKind::Media("youtube")), None, 0),
        b"video" => (Uri(UriKind::Media("video")), None, 0),
        b"media" => (Uri(UriKind::Media("media")), None, 0),
        b"quote" => (Block(Quote), None, 0),
        b"list" => (Block(List), None, 0),
        b"*" => (Block(Item), None, 0),
        b"table" => (Block(Table), None, 0),
        b"tr" => (Block(Row), None, 0),
        b"td" => (Block(Cell), None, 0),
        b"th" => (Block(Cell), None, 1),
        b"h" => (Block(Heading), Some("h"), 0),
        [b'h', level @ b'1'..=b'6'] => (Block(Heading), None, level - b'0'),
        b"center" => (Block(Align(AlignKind::Center)), None, 0),
        b"left" => (Block(Align(AlignKind::Left)), None, 0),
        b"right" => (Block(Align(AlignKind::Right)), None, 0),
        b"spoiler" => (Block(Spoiler), None, 0),
        b"indent" => (Block(Indent), None, 0),
        b"hr" => (HorizontalRule, None, 0),
        _ => return None,
    };
    Some(Known {
        kind,
        alias,
        detail,
    })
}

/// The formatting that a [`crate::Inline::Span`] of this name is read back as.
pub(crate) fn span_kind(name: &str) -> Option<FormatKind> {
    match lookup(name.to_ascii_lowercase().as_bytes())?.kind {
        TagKind::Format(kind) => Some(kind),
        _ => None,
    }
}

/// The [`UriKind::Media`] name equal to `name`.
pub(crate) fn media_name(name: &str) -> Option<&'static str> {
    match lookup(name.to_ascii_lowercase().as_bytes())?.kind {
        TagKind::Uri(UriKind::Media(name)) => Some(name),
        _ => None,
    }
}

// ── Problems ──────────────────────────────────────────────────────────────────

/// Why something that looks like markup isn't treated as well-formed markup.
pub(crate) struct Problem {
    pub code: &'static str,
    pub message: &'static str,
    pub is_info: bool,
}

const fn problem(code: &'static str, message: &'static str) -> Problem {
    Problem {
        code,
        message,
        is_info: false,
    }
}

const fn info(code: &'static str, message: &'static str) -> Problem {
    Problem {
        code,
        message,
        is_info: true,
    }
}

pub(crate) static UNKNOWN_TAG: Problem = info("bbcode::unknown-tag", "unknown tag kept as text");
pub(crate) static MALFORMED_TAG: Problem = problem(
    "bbcode::malformed-tag",
    "start tag with a missing or malformed argument kept as text",
);
pub(crate) static MISPLACED_TAG: Problem = problem(
    "bbcode::misplaced-tag",
    "tag not allowed here, kept as text",
);
pub(crate) static TOO_DEEP: Problem = problem(
    "bbcode::nesting-too-deep",
    "nesting limit reached, tag kept as text",
);
pub(crate) static STRAY_END_TAG: Problem = problem(
    "bbcode::stray-end-tag",
    "end tag without a start tag kept as text",
);
pub(crate) static MISNESTED: Problem =
    problem("bbcode::misnested", "end tag closes other open tags too");
pub(crate) static UNCLOSED: Problem = problem(
    "bbcode::unclosed-tag",
    "tag without an end tag closed implicitly",
);
pub(crate) static BAD_CONTENT: Problem = problem(
    "bbcode::invalid-content",
    "tag needs its end tag on the same line; kept as text",
);
pub(crate) static IMPLIED_PARENT: Problem = problem(
    "bbcode::implied-tag",
    "content outside a list item or table cell; one was added",
);
pub(crate) static FORMAT_NOT_CARRIED: Problem = problem(
    "bbcode::format-ended",
    "formatting that is very long or deeply nested ends with its paragraph",
);
pub(crate) static FORMAT_WITHOUT_TEXT: Problem = problem(
    "bbcode::format-without-text",
    "formatting without text dropped",
);
pub(crate) static SPACE_DROPPED: Problem = info(
    "bbcode::space-dropped",
    "spaces next to a block tag or on a blank line dropped",
);
pub(crate) static BLANK_LINES_DROPPED: Problem = info(
    "bbcode::blank-lines-dropped",
    "blank lines at the edge of a heading, or directly in a list or table, dropped",
);

/// The surroundings of a tag, as far as they decide whether it is markup.
#[derive(Clone, Copy)]
pub(crate) struct Context {
    /// The innermost open block tag.
    pub top: Option<BlockKind>,
    /// See [`MAX_DEPTH`].
    pub depth: usize,
    pub in_link: bool,
}

/// Why a start tag is text and not markup at this place, if it is.
pub(crate) fn misplaced(kind: TagKind, context: &Context) -> Option<&'static Problem> {
    let in_heading = context.top == Some(BlockKind::Heading);
    let (allowed, counts) = match kind {
        TagKind::Verbatim(..) | TagKind::Uri(UriKind::Image | UriKind::Media(_)) => (true, false),
        TagKind::Uri(UriKind::Url | UriKind::Email) => (!context.in_link, true),
        TagKind::Format(kind) => (!(kind.is_link() && context.in_link), true),
        TagKind::HorizontalRule => (!in_heading, false),
        TagKind::Block(BlockKind::Item) => (
            matches!(context.top, Some(BlockKind::List | BlockKind::Item)),
            false,
        ),
        TagKind::Block(BlockKind::Row | BlockKind::Cell) => (
            matches!(
                context.top,
                Some(BlockKind::Table | BlockKind::Row | BlockKind::Cell)
            ),
            false,
        ),
        TagKind::Block(_) => (!in_heading, true),
    };
    if !allowed {
        Some(&MISPLACED_TAG)
    } else if counts && context.depth >= MAX_DEPTH {
        Some(&TOO_DEEP)
    } else {
        None
    }
}

// ── Tag names ─────────────────────────────────────────────────────────────────

pub(crate) enum Name {
    /// The window ends before the name does.
    Incomplete,
    /// The `[` is text.
    Text(Option<&'static Problem>),
    Open(Known, usize),
    Close {
        kind: TagKind,
        end: usize,
    },
}

/// Read the tag name at `at`, which must hold a `[`. For [`Name::Open`], also
/// returns the end of the name.
pub(crate) fn scan_name(win: &Window<'_>, at: usize) -> Name {
    let mut from = at + 1;
    let closing = win.get(from) == Some(b'/');
    if closing {
        from += 1;
    }
    let mut name = [0u8; MAX_NAME_LEN];
    let mut len = 0;
    let next = loop {
        match win.get(from + len) {
            None if win.eof => return Name::Text(None),
            None => return Name::Incomplete,
            Some(b) if b.is_ascii_alphanumeric() || b == b'*' => {
                if len == MAX_NAME_LEN {
                    return Name::Text(None);
                }
                name[len] = b.to_ascii_lowercase();
                len += 1;
            }
            Some(b) => break b,
        }
    };
    let end = from + len;
    let Some(known) = lookup(&name[..len]) else {
        let looks_like_tag = len > 0 && matches!(next, b']' | b'=');
        return Name::Text(looks_like_tag.then_some(&UNKNOWN_TAG));
    };
    match next {
        b']' if closing => Name::Close {
            kind: known.kind,
            end: end + 1,
        },
        b']' | b'=' | b'/' if !closing => Name::Open(known, end),
        b if !closing && is_space(b) => Name::Open(known, end),
        _ => Name::Text(None),
    }
}

// ── Arguments ─────────────────────────────────────────────────────────────────

pub(crate) struct Opener {
    pub kind: TagKind,
    /// See [`Known::detail`]; the level of `[h=N]` is resolved.
    pub detail: u8,
    pub tag: Tag,
    /// `[tag /]`
    pub self_closing: bool,
    pub end: usize,
}

pub(crate) enum Stop {
    /// The window ends before the tag does.
    Incomplete,
    Malformed,
}

/// Read the rest of a start tag from the end of its name on.
pub(crate) fn scan_opener(win: &Window<'_>, known: Known, from: usize) -> Result<Opener, Stop> {
    let (mut tag, self_closing, end) = scan_arguments(win, from)?;
    let Known {
        mut kind,
        mut detail,
        alias,
    } = known;
    match kind {
        TagKind::Block(BlockKind::Heading) if detail == 0 => {
            detail = match tag.value.take().as_ref().map(|value| value.text.as_bytes()) {
                Some([level @ b'1'..=b'6']) => level - b'0',
                _ => return Err(Stop::Malformed),
            };
        }
        TagKind::Format(format)
            if format.needs_argument() && tag.argument(format.name()).is_none() =>
        {
            kind = TagKind::Uri(match format {
                FormatKind::Link => UriKind::Url,
                FormatKind::Email => UriKind::Email,
                _ => return Err(Stop::Malformed),
            });
        }
        _ => {}
    }
    if self_closing
        && let TagKind::Uri(uri) = kind
        && !(uri == UriKind::Image && tag.image_source().is_some())
    {
        return Err(Stop::Malformed);
    }
    tag.alias = alias.map(Cow::Borrowed);
    Ok(Opener {
        kind,
        detail,
        tag,
        self_closing,
        end,
    })
}

/// Read `=value name=value name … ]`. Returns the tag, whether it ends in
/// `/]`, and its end.
fn scan_arguments(win: &Window<'_>, from: usize) -> Result<(Tag, bool, usize), Stop> {
    let limit = from + MAX_TAG_LEN;
    let mut tag = Tag::default();
    let mut at = from;
    while at < limit {
        match win.get(at) {
            None => return Err(ran_out(win)),
            Some(b']') => return Ok((tag, false, at + 1)),
            Some(b'/') => {
                return match win.get(at + 1) {
                    Some(b']') => Ok((tag, true, at + 2)),
                    None => Err(ran_out(win)),
                    Some(_) => Err(Stop::Malformed),
                };
            }
            Some(b'=') if at == from => {
                let (value, end) = scan_value(win, at + 1, limit)?;
                tag.value = Some(value);
                at = end;
            }
            Some(b) if is_space(b) => at += 1,
            Some(b) if is_name_byte(b) => {
                let start = at;
                while at < limit && win.get(at).is_some_and(is_name_byte) {
                    at += 1;
                }
                let name = win.text(start, at).to_ascii_lowercase();
                let value = match win.get(at) {
                    None => return Err(ran_out(win)),
                    Some(b'=') => {
                        let (value, end) = scan_value(win, at + 1, limit)?;
                        at = end;
                        Some(value)
                    }
                    Some(_) => {
                        // The value before it needs its quotes, or this would
                        // be part of it.
                        let previous = match tag.attributes.last_mut() {
                            Some(attribute) => attribute.value.as_mut(),
                            None => tag.value.as_mut(),
                        };
                        if let Some(value) = previous.filter(|v| v.quotes == Quotes::Double) {
                            value.quotes = Quotes::Auto;
                        }
                        None
                    }
                };
                tag.attributes.push(Attribute { name, value });
            }
            Some(_) => return Err(Stop::Malformed),
        }
    }
    Err(Stop::Malformed)
}

fn ran_out(win: &Window<'_>) -> Stop {
    if win.eof {
        Stop::Malformed
    } else {
        Stop::Incomplete
    }
}

/// Read a value and return it with its end.
fn scan_value(win: &Window<'_>, from: usize, limit: usize) -> Result<(Value, usize), Stop> {
    if let Some(quote @ (b'"' | b'\'')) = win.get(from) {
        let end = find_quote(win, from + 1, quote, limit)?;
        let text = unescape(&win.text(from + 1, end));
        let quotes = match quote {
            b'\'' => Quotes::Single,
            _ if needs_quotes(&text) => Quotes::Auto,
            _ => Quotes::Double,
        };
        return Ok((Value { text, quotes }, end + 1));
    }
    let end = scan_unquoted(win, from, limit)?;
    Ok((win.text(from, end).into_owned().into(), end))
}

/// Find the end of an unquoted value: a `]`, a line end, or spaces before
/// another `name=` or the end of the tag. It can't contain `[`, so that an
/// unfinished tag doesn't swallow the tag after it.
fn scan_unquoted(win: &Window<'_>, from: usize, limit: usize) -> Result<usize, Stop> {
    let mut at = from;
    while at < limit {
        match win.get(at) {
            None => return Err(ran_out(win)),
            Some(b'[') => return Err(Stop::Malformed),
            Some(b']' | b'\n' | b'\r') => return Ok(at),
            Some(b' ' | b'\t') => {
                let after = win.skip_space(at);
                let mut next = after;
                while next < limit && win.get(next).is_some_and(is_name_byte) {
                    next += 1;
                }
                let ends = match win.get(next) {
                    None => return Err(ran_out(win)),
                    Some(b'=') => next > after,
                    Some(b']') => next == after,
                    Some(b'/') if next == after => match win.get(next + 1) {
                        None => return Err(ran_out(win)),
                        Some(b) => b == b']',
                    },
                    Some(_) => false,
                };
                if ends {
                    return Ok(at);
                }
                while matches!(win.get(at), Some(b' ' | b'\t')) {
                    at += 1;
                }
            }
            Some(_) => at += 1,
        }
    }
    Err(Stop::Malformed)
}

fn find_quote(win: &Window<'_>, from: usize, quote: u8, limit: usize) -> Result<usize, Stop> {
    let mut at = from;
    while at < limit {
        match win.get(at) {
            None => return Err(ran_out(win)),
            Some(b'\\') => at += 2,
            Some(b) if b == quote => return Ok(at),
            Some(_) => at += 1,
        }
    }
    Err(Stop::Malformed)
}

fn unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(escaped @ ('\\' | '"' | '\'')) => out.push(escaped),
            Some(other) => out.extend(['\\', other]),
            None => out.push('\\'),
        }
    }
    out
}

impl Tag {
    /// The value and the attributes as they follow the name in the start tag:
    /// `=Bob time="1 2"`.
    pub fn arguments(&self) -> String {
        let mut out = String::new();
        push_arguments(&mut out, self);
        out
    }

    /// The opposite of [`Tag::arguments`]. `None` if a start tag can't contain
    /// this.
    pub fn from_arguments(arguments: &str) -> Option<Self> {
        let closed = format!("{arguments}]");
        match scan_arguments(&Window::whole(closed.as_bytes()), 0) {
            Ok((tag, false, end)) if end == closed.len() => Some(tag),
            _ => None,
        }
    }
}

// ── Content that isn't parsed ─────────────────────────────────────────────────

pub(crate) enum Content {
    Incomplete,
    Missing,
    /// `start..stop` is the content without surrounding whitespace.
    Found {
        start: usize,
        stop: usize,
        end: usize,
    },
}

/// Finds the content of [`UriKind`] tags. It remembers how far it has searched
/// for each end tag, so that repeated unclosed tags don't search the same
/// input again.
#[derive(Default)]
pub(crate) struct ContentScanner {
    searches: Vec<Search>,
}

struct Search {
    name: &'static str,
    /// Searches starting anywhere in here end alike.
    range: RangeInclusive<usize>,
    /// `Some(None)`: there is no end tag. Otherwise the end of the content and
    /// of the end tag.
    result: Option<Option<(usize, usize)>>,
}

impl ContentScanner {
    /// Find the content that starts at `from`. It ends at the first
    /// `[/name]`, which must be on the same line, apart from whitespace around
    /// the content.
    pub fn scan(&mut self, win: &Window<'_>, from: usize, name: &'static str) -> Content {
        let start = win.skip_space(from);
        if win.get(start).is_none() && !win.eof {
            return Content::Incomplete;
        }
        let index = match self.searches.iter().position(|s| s.name == name) {
            Some(index) => index,
            None => {
                self.searches.push(Search {
                    name,
                    range: start..=start,
                    result: None,
                });
                self.searches.len() - 1
            }
        };
        let search = &mut self.searches[index];
        if !search.range.contains(&start) {
            search.range = start..=start;
            search.result = None;
        }
        if search.result.is_none() {
            let (first, mut at) = (*search.range.start(), *search.range.end());
            search.result = loop {
                let candidate = match win.get(at) {
                    None if win.eof => break Some(None),
                    None => break None,
                    Some(b'[') => at,
                    Some(b'\n' | b'\r') => win.skip_space(at),
                    Some(_) => {
                        at += 1;
                        continue;
                    }
                };
                match win.has_closer(candidate, name) {
                    None => break None,
                    Some(true) => {
                        let content = win.slice(start, at);
                        let trailing = content.iter().rev().take_while(|b| is_space(**b));
                        let stop = at - trailing.count();
                        break Some(Some((stop, candidate + name.len() + 3)));
                    }
                    Some(false) if candidate == at => at += 1,
                    Some(false) => break Some(None),
                }
            };
            search.range = first..=at;
        }
        match search.result {
            None => Content::Incomplete,
            Some(None) => Content::Missing,
            Some(Some((stop, end))) => Content::Found {
                start,
                stop: stop.max(start),
                end,
            },
        }
    }
}

/// Whether [`ContentScanner::scan`] would return `content` unchanged.
pub(crate) fn fits_as_content(content: &str, name: &str) -> bool {
    !content.contains(['\n', '\r'])
        && !content.starts_with([' ', '\t'])
        && !content.ends_with([' ', '\t'])
        && !contains_closer(content, name)
}

/// Position of the first `[/name]` at or after `from`, ignoring case.
pub(crate) fn find_closer(win: &Window<'_>, from: usize, name: &str) -> Option<usize> {
    let bytes = win.slice(from, win.end());
    let len = name.len() + 3;
    let mut at = 0;
    while let Some(offset) = bytes[at..].iter().position(|b| *b == b'[') {
        at += offset;
        let candidate = bytes.get(at..at + len)?;
        if candidate[1] == b'/'
            && candidate[len - 1] == b']'
            && candidate[2..len - 1].eq_ignore_ascii_case(name.as_bytes())
        {
            return Some(from + at);
        }
        at += 1;
    }
    None
}

pub(crate) fn contains_closer(content: &str, name: &str) -> bool {
    find_closer(&Window::whole(content.as_bytes()), 0, name).is_some()
}

// ── Writing arguments ─────────────────────────────────────────────────────────

/// Append the value and the attributes of `tag`.
pub(crate) fn push_arguments(out: &mut String, tag: &Tag) {
    // Without quotes, a name without a value would be part of the value before it.
    let is_bare = |index: usize| tag.attributes.get(index).is_some_and(|a| a.value.is_none());
    if let Some(value) = &tag.value {
        push_value(out, value, is_bare(0));
    }
    for (i, attribute) in tag.attributes.iter().enumerate() {
        let start = out.len();
        out.push(' ');
        let name = attribute.name.chars();
        out.extend(name.filter(|c| c.is_ascii() && is_name_byte(*c as u8)));
        if out.len() == start + 1 {
            out.truncate(start);
        } else if let Some(value) = &attribute.value {
            push_value(out, value, is_bare(i + 1));
        }
    }
}

/// Append `=value`. `quote`: [`Quotes::Auto`] means quotes here.
fn push_value(out: &mut String, value: &Value, quote: bool) {
    out.push('=');
    let quote = match value.quotes {
        Quotes::Single => '\'',
        Quotes::Double => '"',
        Quotes::Auto if quote || needs_quotes(&value.text) => '"',
        Quotes::Auto => return out.push_str(&value.text),
    };
    out.push(quote);
    for c in value.text.chars() {
        if c == quote || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push(quote);
}

/// Whether [`scan_value`] would read something else without quotes.
fn needs_quotes(value: &str) -> bool {
    value.starts_with(['"', '\''])
        || value.ends_with([' ', '\t'])
        || value.contains(['[', ']', '\n', '\r'])
        // Only with a space in it can it end early.
        || value.contains([' ', '\t']) && {
            let closed = format!("{value}]");
            let win = Window::whole(closed.as_bytes());
            !matches!(scan_unquoted(&win, 0, closed.len()), Ok(end) if end == value.len())
        }
}
