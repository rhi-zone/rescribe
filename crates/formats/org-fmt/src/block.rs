//! Block-level state machine, shared by all three reader APIs.
//!
//! [`Machine`] consumes a document line by line through a [`Window`] onto its
//! text and reports to a [`Sink`]. It keeps offsets, never text, so the
//! caller decides what is in memory: the whole input, or for chunked parsing
//! everything from [`Machine::keep_from`] on.
//!
//! `#+begin_x`, `:drawer:` and `\begin{x}` only mean something if their closing
//! line exists before the next heading; otherwise Org reads them as paragraph
//! text. [`Ends`] answers that by scanning ahead for closing lines, at most once
//! over any line. This is the only lookahead, and it makes chunked parsing hold
//! an open block until its closing line arrives.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};

use crate::ast::{CheckboxState, Diagnostic, ListKind, Severity, Span};
use crate::inline::{self, Lines, Objects, label_len};
use crate::sink::{Container, Pairs, Sink};

/// Containers nested deeper than this are left as text, for the same reason as
/// in [`inline`].
pub(crate) const MAX_DEPTH: usize = 128;

/// The part of the document in memory.
pub(crate) struct Window<'s> {
    pub text: &'s str,
    /// Document offset of `text`.
    pub base: usize,
    /// Whether the document ends where `text` does.
    pub complete: bool,
}

#[derive(Clone, Copy)]
struct Line {
    start: usize,
    /// First character after the indentation.
    text: usize,
    /// End without trailing blanks. Equal to `text` on a blank line.
    end: usize,
    /// End without the line terminator.
    raw_end: usize,
    next: usize,
    /// Indentation in columns; a tab advances to the next multiple of 8.
    indent: usize,
}

impl<'s> Window<'s> {
    pub fn whole(text: &'s str) -> Self {
        Window {
            text,
            base: 0,
            complete: true,
        }
    }

    fn slice(&self, start: usize, end: usize) -> &'s str {
        &self.text[start - self.base..end - self.base]
    }

    fn end(&self) -> usize {
        self.base + self.text.len()
    }

    /// Document offset of `part`, which must be a slice of `text`.
    fn offset(&self, part: &str) -> usize {
        self.base + (part.as_ptr() as usize - self.text.as_ptr() as usize)
    }

    /// The line starting at `start`, if all of it is in the window.
    fn line(&self, start: usize) -> Option<Line> {
        let rest = &self.text[start - self.base..];
        let (raw, next) = match rest.find('\n') {
            Some(length) => (&rest[..length], start + length + 1),
            None if self.complete && !rest.is_empty() => (rest, start + rest.len()),
            None => return None,
        };
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let trimmed = raw.trim_end_matches([' ', '\t', '\r']);
        let text = trimmed.trim_start_matches([' ', '\t']);
        let indentation = trimmed.len() - text.len();
        let indent = trimmed[..indentation].bytes().fold(0, |column, b| {
            column + if b == b'\t' { 8 - column % 8 } else { 1 }
        });
        Some(Line {
            start,
            text: start + indentation,
            end: start + trimmed.len(),
            raw_end: start + raw.len(),
            next,
            indent,
        })
    }
}

/// Closing lines found by looking ahead, by lowercased text (`#+end_src`,
/// `:end:`, `#+end:`), or `\end{name}` verbatim.
#[derive(Default)]
struct Ends {
    /// Everything before this offset has been scanned.
    scanned: usize,
    /// A heading or the end of the document: nothing before it closes after it.
    barrier: Option<usize>,
    found: HashMap<String, VecDeque<usize>>,
}

enum Lookup {
    /// Offset of the closing line.
    Found(usize),
    Missing,
    /// The window ends before the answer does.
    NeedMore,
}

impl Ends {
    /// The first closing line `key` at or after `from`, before `limit`.
    fn query(&mut self, w: &Window<'_>, key: &str, from: usize, limit: usize) -> Lookup {
        if self.scanned < from {
            self.scanned = from;
            self.found.clear();
        }
        if self.barrier.is_some_and(|barrier| barrier < from) {
            self.barrier = None;
        }
        loop {
            if let Some(positions) = self.found.get_mut(key) {
                while positions.front().is_some_and(|p| *p < from) {
                    positions.pop_front();
                }
                if let Some(p) = positions.front() {
                    return if *p < limit {
                        Lookup::Found(*p)
                    } else {
                        Lookup::Missing
                    };
                }
            }
            if self.barrier.is_some() || self.scanned >= limit {
                return Lookup::Missing;
            }
            let Some(line) = w.line(self.scanned) else {
                if !w.complete {
                    return Lookup::NeedMore;
                }
                self.barrier = Some(w.end());
                continue;
            };
            if heading_level(w.slice(line.start, line.raw_end)).is_some() {
                self.barrier = Some(line.start);
                continue;
            }
            if let Some(key) = closing_key(w.slice(line.text, line.end)) {
                self.found.entry(key).or_default().push_back(line.start);
            }
            self.scanned = line.next;
        }
    }
}

fn strip_prefix_ignore_case<'t>(text: &'t str, prefix: &str) -> Option<&'t str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

fn closing_key(text: &str) -> Option<String> {
    if let Some(rest) = strip_prefix_ignore_case(text, "#+end") {
        return match rest {
            "" | ":" => Some("#+end:".to_string()),
            _ if rest.starts_with('_') && !rest.contains([' ', '\t']) => Some(text.to_lowercase()),
            _ => None,
        };
    }
    if text.eq_ignore_ascii_case(":end:") {
        return Some(":end:".to_string());
    }
    if text.ends_with('}') {
        let start = text.rfind("\\end{")?;
        let name = &text[start + 5..text.len() - 1];
        return is_environment_name(name).then(|| text[start..].to_string());
    }
    None
}

fn is_environment_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'*')
}

fn heading_level(raw: &str) -> Option<usize> {
    let level = raw.bytes().take_while(|b| *b == b'*').count();
    (level > 0 && raw.as_bytes().get(level) == Some(&b' ')).then_some(level)
}

/// `#+KEY:` or `#+KEY[OPTION]:` for the keys Org attaches to the next element.
struct Affiliated<'t> {
    key: &'t str,
    option: Option<&'t str>,
    value: &'t str,
}

fn parse_affiliated(text: &str) -> Option<Affiliated<'_>> {
    let rest = text.strip_prefix("#+")?;
    let key_length = rest
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        .count();
    let (key, rest) = rest.split_at(key_length);
    let is_one_of = |keys: &[&str]| keys.iter().any(|k| key.eq_ignore_ascii_case(k));
    let dual = is_one_of(&["CAPTION", "RESULTS"]);
    let attribute = strip_prefix_ignore_case(key, "ATTR_").is_some_and(|b| !b.is_empty());
    if !dual
        && !attribute
        && !is_one_of(&[
            "DATA", "HEADER", "HEADERS", "LABEL", "NAME", "PLOT", "RESNAME", "RESULT", "SOURCE",
            "SRCNAME", "TBLNAME",
        ])
    {
        return None;
    }
    let (option, rest) = match rest.strip_prefix('[').filter(|_| dual) {
        Some(inner) => {
            let close = inner.find("]:")?;
            (Some(&inner[..close]), &inner[close + 1..])
        }
        None => (None, rest),
    };
    Some(Affiliated {
        key,
        option,
        value: rest.strip_prefix(':')?.trim_start_matches([' ', '\t']),
    })
}

/// `#+KEY: value`. The key runs to the last colon before the first blank.
fn parse_keyword(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix("#+")?;
    let word = &rest[..rest.find([' ', '\t']).unwrap_or(rest.len())];
    let colon = word.rfind(':').filter(|colon| *colon > 0)?;
    Some((
        &rest[..colon],
        rest[colon + 1..].trim_start_matches([' ', '\t']),
    ))
}

fn is_rule(text: &str) -> bool {
    text.len() >= 5 && text.bytes().all(|b| b == b'-')
}

fn is_table_el_border(text: &str) -> bool {
    text.starts_with("+-") && text.ends_with('+') && {
        let inner = &text[1..text.len() - 1];
        !inner.is_empty()
            && inner
                .split('+')
                .all(|run| !run.is_empty() && run.bytes().all(|b| b == b'-'))
    }
}

fn is_fixed_width(text: &str) -> bool {
    text == ":" || text.starts_with(": ")
}

fn is_comment(text: &str) -> bool {
    text == "#" || text.starts_with("# ") || text.starts_with("#\t")
}

fn parse_clock(text: &str) -> Option<&str> {
    let value = strip_prefix_ignore_case(text, "CLOCK:")?.trim_start_matches([' ', '\t']);
    let is_timestamp = value.strip_prefix('[').is_some_and(|date| {
        let date = date.as_bytes();
        date.len() > 10 && date[..4].iter().all(u8::is_ascii_digit) && date[4] == b'-'
    });
    (is_timestamp || value.starts_with("=>")).then_some(value)
}

fn footnote_label(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("[fn:")?;
    let length = label_len(rest.as_bytes());
    (length > 0 && rest[length..].starts_with(']')).then(|| &rest[..length])
}

fn drawer_name(text: &str) -> Option<&str> {
    let name = text.strip_prefix(':')?.strip_suffix(':')?;
    (!name.is_empty()
        && label_len(name.as_bytes()) == name.len()
        && !name.eq_ignore_ascii_case("end"))
    .then_some(name)
}

fn node_property(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix(':')?;
    let word = &rest[..rest.find([' ', '\t']).unwrap_or(rest.len())];
    let name = word.strip_suffix(':').filter(|name| !name.is_empty())?;
    Some((name, rest[word.len()..].trim_start_matches([' ', '\t'])))
}

const PLANNING_KEYWORDS: [&str; 3] = ["SCHEDULED:", "DEADLINE:", "CLOSED:"];

fn starts_planning(text: &str) -> bool {
    PLANNING_KEYWORDS.iter().any(|k| text.starts_with(k))
}

struct Bullet<'t> {
    bullet: &'t str,
    rest: &'t str,
}

/// Single-letter counters are not bullets: Org's
/// `org-list-allow-alphabetical` is off by default.
fn parse_bullet(text: &str, indent: usize) -> Option<Bullet<'_>> {
    let bytes = text.as_bytes();
    let length = match bytes.first()? {
        b'-' | b'+' => 1,
        b'*' if indent > 0 => 1,
        b'0'..=b'9' => {
            let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
            matches!(bytes.get(digits), Some(b'.' | b')')).then_some(digits + 1)?
        }
        _ => return None,
    };
    let (bullet, rest) = text.split_at(length);
    (rest.is_empty() || rest.starts_with([' ', '\t'])).then(|| Bullet {
        bullet,
        rest: rest.trim_start_matches([' ', '\t']),
    })
}

/// Whether `#+KEY: value` attaches to the element below it.
pub(crate) fn is_affiliated(line: &str) -> bool {
    parse_affiliated(line).is_some()
}

/// Whether a line with this text begins an element, but only at the margin.
pub(crate) fn starts_margin_element(text: &str) -> bool {
    text.starts_with("%%(") || footnote_label(text).is_some()
}

/// Whether a line with this text begins something other than a paragraph
/// whatever follows it, where `depth` containers are open. The writer uses it to
/// keep literal text literal.
pub(crate) fn starts_element(text: &str, indent: usize, depth: usize) -> bool {
    if text.is_empty() {
        return false;
    }
    is_comment(text)
        || is_fixed_width(text)
        || text.starts_with('|')
        || is_rule(text)
        || is_table_el_border(text)
        || parse_keyword(text).is_some() && dynamic_block(text).is_none()
        || parse_affiliated(text).is_some()
        || parse_clock(text).is_some()
        || indent == 0 && is_heading(text)
        || depth + 2 <= MAX_DEPTH && parse_bullet(text, indent).is_some()
}

/// Whether a line is a heading. `raw` includes its indentation.
pub(crate) fn is_heading(raw: &str) -> bool {
    heading_level(raw).is_some()
}

/// What the line `text` closes, if it could close anything.
pub(crate) fn closes(text: &str) -> Option<String> {
    closing_key(text.trim_matches([' ', '\t']))
}

/// The [`closes`] key that would make `text` the first line of a block.
pub(crate) fn closed_by(text: &str) -> Option<String> {
    if let Some(rest) = strip_prefix_ignore_case(text, "#+begin_") {
        let name = rest.split([' ', '\t']).next().unwrap_or(rest);
        return (!name.is_empty()).then(|| format!("#+end_{}", name.to_lowercase()));
    }
    if dynamic_block(text).is_some() {
        return Some("#+end:".to_string());
    }
    if drawer_name(text).is_some() {
        return Some(":end:".to_string());
    }
    environment_name(text).map(|name| format!("\\end{{{name}}}"))
}

/// The arguments of `#+begin: arguments`.
fn dynamic_block(text: &str) -> Option<&str> {
    let arguments = strip_prefix_ignore_case(text, "#+begin:")?;
    (arguments.is_empty() || arguments.starts_with(BLANKS))
        .then(|| arguments.trim_start_matches(BLANKS))
}

fn environment_name(text: &str) -> Option<&str> {
    let (name, _) = text.strip_prefix("\\begin{")?.split_once('}')?;
    is_environment_name(name).then_some(name)
}

/// The keywords that `#+TODO:` lines define, or Org's default ones.
#[derive(Clone)]
pub(crate) struct TodoKeywords {
    words: Vec<String>,
    is_default: bool,
}

impl Default for TodoKeywords {
    fn default() -> Self {
        TodoKeywords {
            words: vec!["TODO".to_string(), "DONE".to_string()],
            is_default: true,
        }
    }
}

impl TodoKeywords {
    pub fn none() -> Self {
        TodoKeywords {
            words: Vec::new(),
            is_default: false,
        }
    }

    /// `#+TODO: A B | C` replaces the default keywords, and further lines add
    /// to them. Returns whether this keyword is such a line.
    pub fn note(&mut self, key: &str, value: &str) -> bool {
        let defines = ["TODO", "SEQ_TODO", "TYP_TODO"]
            .iter()
            .any(|k| key.eq_ignore_ascii_case(k));
        if defines {
            if std::mem::take(&mut self.is_default) {
                self.words.clear();
            }
            let words = value.split_whitespace().filter(|word| *word != "|");
            self.words.extend(words.map(|word| {
                word.split_once('(')
                    .map_or(word, |(name, _)| name)
                    .to_string()
            }));
        }
        defines
    }

    pub fn contains(&self, word: &str) -> bool {
        self.words.iter().any(|w| w == word)
    }
}

pub(crate) const BLANKS: [char; 2] = [' ', '\t'];

/// What a heading has before its title.
#[derive(Default)]
pub(crate) struct TitleStart<'t> {
    pub todo: Option<&'t str>,
    pub priority: Option<&'t str>,
    pub commented: bool,
    pub rest: &'t str,
}

/// Split the text of a heading, which must not start with a blank.
pub(crate) fn split_title<'t>(text: &'t str, todo: &TodoKeywords) -> TitleStart<'t> {
    let mut start = TitleStart {
        rest: text,
        ..TitleStart::default()
    };
    let word = &text[..text.find(BLANKS).unwrap_or(text.len())];
    if todo.contains(word) {
        start.todo = Some(word);
        start.rest = text[word.len()..].trim_start_matches(BLANKS);
    }
    if let Some((value, after)) = start
        .rest
        .strip_prefix("[#")
        .and_then(|r| r.split_once(']'))
    {
        let numeric = value.len() <= 2 && value.parse::<u8>().is_ok_and(|n| n < 65);
        if numeric || value.len() == 1 && value.as_bytes()[0].is_ascii_uppercase() {
            start.priority = Some(value);
            start.rest = after.trim_start_matches(BLANKS);
        }
    }
    if let Some(after) = start.rest.strip_prefix("COMMENT")
        && (after.is_empty() || after.starts_with(BLANKS))
    {
        start.commented = true;
        start.rest = after.trim_start_matches(BLANKS);
    }
    start
}

/// Split `title  :tag:tag:`. No tags is `None`.
pub(crate) fn split_tags(text: &str) -> (&str, Option<&str>) {
    let last_word = text.rfind(BLANKS).map_or(0, |blank| blank + 1);
    let is_tag = |t: &str| {
        !t.is_empty()
            && t.chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '@' | '#' | '%'))
    };
    let tags = text[last_word..]
        .strip_prefix(':')
        .and_then(|r| r.strip_suffix(':'))
        .filter(|inner| inner.split(':').all(is_tag));
    match tags {
        Some(tags) => (text[..last_word].trim_end_matches(BLANKS), Some(tags)),
        None => (text, None),
    }
}

/// What a list item has between its bullet and its contents.
#[derive(Default)]
pub(crate) struct ItemStart<'t> {
    pub counter: Option<&'t str>,
    pub checkbox: Option<CheckboxState>,
    pub tag: Option<&'t str>,
    pub rest: &'t str,
}

/// Split what follows a bullet, which must not start with a blank.
pub(crate) fn split_item(text: &str, ordered: bool) -> ItemStart<'_> {
    let mut start = ItemStart {
        rest: text,
        ..ItemStart::default()
    };
    if let Some(cookie) = text.strip_prefix("[@")
        && let Some((value, after)) = cookie.split_once(']')
    {
        let value = value.strip_prefix("start:").unwrap_or(value);
        let digits = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
        if digits || value.len() == 1 && value.as_bytes()[0].is_ascii_alphabetic() {
            start.counter = Some(value);
            start.rest = after.trim_start_matches(BLANKS);
        }
    }
    for (mark, state) in [
        ("[ ]", CheckboxState::Unchecked),
        ("[X]", CheckboxState::Checked),
        ("[-]", CheckboxState::Partial),
    ] {
        if let Some(after) = start.rest.strip_prefix(mark)
            && (after.is_empty() || after.starts_with(BLANKS))
        {
            start.checkbox = Some(state);
            start.rest = after.trim_start_matches(BLANKS);
            break;
        }
    }
    if !ordered && let Some((tag, after)) = split_tag(start.rest) {
        start.tag = Some(tag);
        start.rest = after;
    }
    start
}

enum Kind<'s> {
    Heading(usize),
    Planning,
    /// All of these carry the offset of their closing line.
    PropertyDrawer(usize),
    Drawer(&'s str, usize),
    GreaterBlock(&'s str, &'s str, usize),
    DynamicBlock(&'s str, usize),
    LesserBlock(Lesser, &'s str, usize),
    LatexEnvironment(usize),
    FootnoteDef(&'s str),
    Item(Bullet<'s>),
    Comment,
    FixedWidth,
    Rule,
    TableRow,
    TableEl,
    TableFormula(&'s str),
    Affiliated,
    Keyword(&'s str, &'s str),
    CallLine(&'s str),
    Clock(&'s str),
    DiarySexp,
    Text,
    /// Looks like the opening line of a block that is never closed.
    Unclosed,
    /// Would open a container, but there are [`MAX_DEPTH`] already.
    TooDeep,
}

#[derive(Clone, Copy, PartialEq)]
enum Lesser {
    Source,
    Example,
    Export,
    Comment,
    Verse,
}

impl Lesser {
    fn from_name(name: &str) -> Option<Self> {
        [
            ("src", Lesser::Source),
            ("example", Lesser::Example),
            ("export", Lesser::Export),
            ("comment", Lesser::Comment),
            ("verse", Lesser::Verse),
        ]
        .into_iter()
        .find(|(n, _)| name.eq_ignore_ascii_case(n))
        .map(|(_, kind)| kind)
    }
}

struct Frame {
    kind: FrameKind,
    start: usize,
    /// Start of the affiliated keywords, if the element has any.
    affiliated: Option<usize>,
}

enum FrameKind {
    /// Closed by the line at `end` and nothing else.
    Delimited {
        end: usize,
        indent: usize,
        container: Container,
    },
    List {
        indent: usize,
    },
    Item {
        indent: usize,
    },
    FootnoteDef,
}

/// An element that following lines may extend.
struct Leaf {
    kind: LeafKind,
    start: usize,
    end: usize,
    raw_end: usize,
    indent: usize,
    affiliated: Option<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum LeafKind {
    Paragraph,
    Comment,
    FixedWidth,
    /// Rows are reported as they come; only the end is pending.
    Table,
    TableEl,
}

/// Affiliated keyword lines waiting for the element they belong to.
struct Pending {
    start: usize,
    end: usize,
    /// [`Machine::content_end`] before them, where the element above ends.
    content_end: usize,
}

/// What the previous lines allow next.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// Only blank lines and comments so far: a property drawer may follow.
    DocumentStart,
    AfterHeading,
    AfterPlanning,
    Body,
}

pub(crate) struct Machine {
    pos: usize,
    frames: Vec<Frame>,
    leaf: Option<Leaf>,
    pending: Option<Pending>,
    blank_lines: usize,
    place: Place,
    /// End of the last line with content; containers end there.
    content_end: usize,
    ends: Ends,
    /// The lookup that stopped the last [`advance`](Self::advance).
    waiting: Option<(String, usize)>,
    todo_keywords: TodoKeywords,
    seen_heading: bool,
}

impl Machine {
    pub fn new() -> Self {
        Machine {
            pos: 0,
            frames: Vec::new(),
            leaf: None,
            pending: None,
            blank_lines: 0,
            place: Place::DocumentStart,
            content_end: 0,
            ends: Ends::default(),
            waiting: None,
            todo_keywords: TodoKeywords::default(),
            seen_heading: false,
        }
    }

    #[cfg(test)]
    pub fn position(&self) -> usize {
        self.pos
    }

    /// Text before this offset will not be asked for again.
    pub fn keep_from(&self) -> usize {
        let leaf = self
            .leaf
            .as_ref()
            .filter(|leaf| leaf.kind != LeafKind::Table)
            .map_or(self.pos, |leaf| leaf.start);
        let pending = self.pending.as_ref().map_or(self.pos, |p| p.start);
        leaf.min(pending)
    }

    /// Consume one line, or one verbatim block. Returns false when the window
    /// has nothing more to give; if it is complete, everything has been closed.
    pub fn advance<'s>(&mut self, w: &Window<'s>, sink: &mut impl Sink<'s>) -> bool {
        if let Some((key, from)) = &self.waiting
            && matches!(self.ends.query(w, key, *from, usize::MAX), Lookup::NeedMore)
        {
            return false;
        }
        self.waiting = None;
        let Some(line) = w.line(self.pos) else {
            if w.complete {
                self.close_to(0, w, sink);
            }
            return false;
        };

        let innermost = self.innermost_delimited();
        let limit = match innermost.map(|i| &self.frames[i].kind) {
            Some(FrameKind::Delimited { end, .. }) => *end,
            _ => usize::MAX,
        };
        if limit == line.start {
            self.close_to(innermost.unwrap_or(0) + 1, w, sink);
            self.content_end = line.end;
            self.close_frame(w, sink);
            self.blank_lines = 0;
            self.pos = line.next;
            return true;
        }
        if line.text == line.end {
            self.flush(w, sink);
            self.blank_lines += 1;
            if self.blank_lines == 2 {
                self.close_to(innermost.map_or(0, |i| i + 1), w, sink);
            }
            if self.place != Place::DocumentStart {
                self.place = Place::Body;
            }
            self.pos = line.next;
            return true;
        }
        let Some(kind) = self.classify(w, &line, limit) else {
            return false;
        };
        self.blank_lines = 0;
        self.apply(kind, &line, innermost.map_or(0, |i| i + 1), w, sink);
        true
    }

    fn innermost_delimited(&self) -> Option<usize> {
        self.frames
            .iter()
            .rposition(|f| matches!(f.kind, FrameKind::Delimited { .. }))
    }

    /// Look up a closing line. `None` means more input is needed.
    fn closing(
        &mut self,
        w: &Window<'_>,
        key: String,
        from: usize,
        limit: usize,
    ) -> Option<Option<usize>> {
        match self.ends.query(w, &key, from, limit) {
            Lookup::Found(end) => Some(Some(end)),
            Lookup::Missing => Some(None),
            Lookup::NeedMore => {
                self.waiting = Some((key, from));
                None
            }
        }
    }

    /// `None` means more input is needed. Must not change what the machine has
    /// reported, since it runs again on the same line then.
    fn classify<'s>(&mut self, w: &Window<'s>, line: &Line, limit: usize) -> Option<Kind<'s>> {
        let text = w.slice(line.text, line.end);
        let at_margin = line.text == line.start;
        if let Some(level) = heading_level(w.slice(line.start, line.raw_end)) {
            return Some(Kind::Heading(level));
        }
        if self.place == Place::AfterHeading && starts_planning(text) {
            return Some(Kind::Planning);
        }
        if self.place != Place::Body && text.eq_ignore_ascii_case(":properties:") {
            let end = self.closing(w, ":end:".to_string(), line.next, limit)?;
            if let Some(end) = end {
                let mut at = line.next;
                let mut valid = true;
                while valid && at < end {
                    let property = w.line(at)?;
                    valid = node_property(w.slice(property.text, property.end)).is_some();
                    at = property.next;
                }
                if valid {
                    return Some(Kind::PropertyDrawer(end));
                }
            }
        }
        let kind = match text.as_bytes()[0] {
            b'#' if is_comment(text) => Kind::Comment,
            b'#' if text.starts_with("#+") => return self.classify_hash_plus(w, line, text, limit),
            b':' if is_fixed_width(text) => Kind::FixedWidth,
            b':' => match drawer_name(text) {
                Some(name) => match self.closing(w, ":end:".to_string(), line.next, limit)? {
                    Some(_) if self.frames.len() >= MAX_DEPTH => Kind::TooDeep,
                    Some(end) => Kind::Drawer(name, end),
                    None => Kind::Unclosed,
                },
                None => Kind::Text,
            },
            b'|' => Kind::TableRow,
            b'+' if is_table_el_border(text) => Kind::TableEl,
            b'+' if self
                .leaf
                .as_ref()
                .is_some_and(|l| l.kind == LeafKind::TableEl) =>
            {
                Kind::TableEl
            }
            b'-' if is_rule(text) => Kind::Rule,
            b'[' if at_margin => match footnote_label(text) {
                Some(_)
                    if self
                        .innermost_delimited()
                        .is_some_and(|i| i + 1 >= MAX_DEPTH) =>
                {
                    Kind::TooDeep
                }
                Some(label) => Kind::FootnoteDef(label),
                None => Kind::Text,
            },
            b'%' if at_margin && text.starts_with("%%(") => Kind::DiarySexp,
            b'c' | b'C' => parse_clock(text).map_or(Kind::Text, Kind::Clock),
            b'\\' => {
                match environment_name(text) {
                    Some(name) => {
                        // The closing command may be on the opening line.
                        let key = format!("\\end{{{name}}}");
                        self.closing(w, key, line.start, limit)?
                            .map_or(Kind::Unclosed, Kind::LatexEnvironment)
                    }
                    None => Kind::Text,
                }
            }
            _ => match parse_bullet(text, line.indent) {
                Some(bullet) if self.may_open_item(line.indent) => Kind::Item(bullet),
                Some(_) => Kind::TooDeep,
                None => Kind::Text,
            },
        };
        Some(kind)
    }

    fn classify_hash_plus<'s>(
        &mut self,
        w: &Window<'s>,
        line: &Line,
        text: &'s str,
        limit: usize,
    ) -> Option<Kind<'s>> {
        if let Some(rest) = strip_prefix_ignore_case(text, "#+begin_") {
            let name = &rest[..rest.find([' ', '\t']).unwrap_or(rest.len())];
            if name.is_empty() {
                return Some(Kind::Text);
            }
            let parameters = rest[name.len()..].trim_start_matches([' ', '\t']);
            let key = format!("#+end_{}", name.to_lowercase());
            let end = self.closing(w, key, line.next, limit)?;
            return Some(match (end, Lesser::from_name(name)) {
                (Some(end), Some(kind)) => Kind::LesserBlock(kind, parameters, end),
                (Some(_), None) if self.frames.len() >= MAX_DEPTH => Kind::TooDeep,
                (Some(end), None) => Kind::GreaterBlock(name, parameters, end),
                (None, _) => Kind::Unclosed,
            });
        }
        if let Some(arguments) = dynamic_block(text) {
            return Some(
                match self.closing(w, "#+end:".to_string(), line.next, limit)? {
                    Some(_) if self.frames.len() >= MAX_DEPTH => Kind::TooDeep,
                    Some(end) => Kind::DynamicBlock(arguments, end),
                    None => Kind::Unclosed,
                },
            );
        }
        if self
            .leaf
            .as_ref()
            .is_some_and(|l| l.kind == LeafKind::Table)
            && let Some(value) = strip_prefix_ignore_case(text, "#+tblfm:")
        {
            return Some(Kind::TableFormula(value.trim_start_matches([' ', '\t'])));
        }
        if parse_affiliated(text).is_some() {
            return Some(Kind::Affiliated);
        }
        Some(match parse_keyword(text) {
            Some((key, value)) if key.eq_ignore_ascii_case("call") => Kind::CallLine(value),
            Some((key, value)) => Kind::Keyword(key, value),
            None => Kind::Text,
        })
    }

    /// Whether an item at `indent` fits under [`MAX_DEPTH`].
    fn may_open_item(&self, indent: usize) -> bool {
        self.frames.len() + 2 <= MAX_DEPTH
            || self.frames.iter().any(|f| {
                matches!(f.kind, FrameKind::List { indent: i } | FrameKind::Item { indent: i } if i >= indent)
            })
    }

    fn apply<'s>(
        &mut self,
        kind: Kind<'s>,
        line: &Line,
        floor: usize,
        w: &Window<'s>,
        sink: &mut impl Sink<'s>,
    ) {
        if !(self.place == Place::DocumentStart && matches!(kind, Kind::Comment)) {
            self.place = Place::Body;
        }
        if let Kind::Heading(level) = kind {
            self.close_to(0, w, sink);
            self.heading(level, line, w, sink);
            self.place = Place::AfterHeading;
            return self.finish_line(line);
        }
        if let Kind::FootnoteDef(label) = kind {
            // Keywords directly above belong to this definition, so they are
            // kept from what it ends.
            let pending = self.pending.take();
            if let Some(pending) = &pending {
                self.content_end = pending.content_end;
            }
            self.close_to(floor, w, sink);
            self.pending = pending;
            let affiliated = self.take_affiliated(w, sink);
            let label_end = w.offset(label) + label.len() + 1;
            sink.footnote_def(Cow::Borrowed(label), Span::new(line.text, line.text));
            self.push(FrameKind::FootnoteDef, line.text, affiliated);
            let body = w.slice(label_end, line.end);
            self.first_paragraph(body.trim_start_matches([' ', '\t']), line, w);
            return self.finish_line(line);
        }
        self.dedent(line.indent, matches!(kind, Kind::Item(_)), w, sink);
        if self.extend_leaf(&kind, line, w, sink) {
            return self.finish_line(line);
        }
        self.flush_leaf(w, sink);

        match kind {
            Kind::Affiliated => {
                let content_end = self.content_end;
                self.pending
                    .get_or_insert(Pending {
                        start: line.text,
                        end: line.next,
                        content_end,
                    })
                    .end = line.next;
                return self.finish_line(line);
            }
            Kind::Comment | Kind::Clock(_) | Kind::Planning | Kind::PropertyDrawer(_) => {
                self.flush_pending(w, sink)
            }
            _ => {}
        }
        if let Kind::Item(bullet) = kind {
            self.item(&bullet, line, w, sink);
            return self.finish_line(line);
        }
        let affiliated = self.take_affiliated(w, sink);
        let text = w.slice(line.text, line.end);
        let mut last = *line;
        let leaf = match kind {
            Kind::Text | Kind::Unclosed | Kind::TooDeep => Some(LeafKind::Paragraph),
            Kind::Comment => Some(LeafKind::Comment),
            Kind::FixedWidth => Some(LeafKind::FixedWidth),
            Kind::TableRow => Some(LeafKind::Table),
            Kind::TableEl => Some(LeafKind::TableEl),
            _ => None,
        };
        if let Some(leaf_kind) = leaf {
            self.leaf = Some(Leaf {
                kind: leaf_kind,
                start: line.text,
                end: line.end,
                raw_end: line.raw_end,
                indent: line.indent,
                affiliated,
            });
            match kind {
                Kind::Unclosed => unclosed(text, line, sink),
                Kind::TooDeep => too_deep(line, sink),
                Kind::TableRow => {
                    sink.table(Span::new(line.text, line.end));
                    table_row(line, w, sink);
                }
                _ => {}
            }
            return self.finish_line(line);
        }
        let start = Span::new(line.text, line.text);
        match kind {
            Kind::GreaterBlock(name, parameters, end) => {
                sink.greater_block(Cow::Borrowed(name), non_empty(parameters), start);
                self.push_delimited(Container::GreaterBlock, end, line, affiliated);
                return self.finish_line(line);
            }
            Kind::DynamicBlock(arguments, end) => {
                sink.dynamic_block(Cow::Borrowed(arguments), start);
                self.push_delimited(Container::DynamicBlock, end, line, affiliated);
                return self.finish_line(line);
            }
            Kind::Drawer(name, end) => {
                sink.drawer(Cow::Borrowed(name), start);
                self.push_delimited(Container::Drawer, end, line, affiliated);
                return self.finish_line(line);
            }
            Kind::PropertyDrawer(end)
            | Kind::LesserBlock(_, _, end)
            | Kind::LatexEnvironment(end) => last = w.line(end).unwrap_or(last),
            _ => {}
        }
        let span = Span::new(line.text, last.end);
        match kind {
            Kind::Planning => {
                self.place = Place::AfterPlanning;
                sink.planning(planning_entries(text), span);
            }
            Kind::PropertyDrawer(end) => {
                let mut properties = Vec::new();
                let mut at = line.next;
                while at < end
                    && let Some(property) = w.line(at)
                {
                    if let Some((name, value)) = node_property(w.slice(property.text, property.end))
                    {
                        properties.push((Cow::Borrowed(name), Cow::Borrowed(value)));
                    }
                    at = property.next;
                }
                sink.property_drawer(properties, span);
            }
            Kind::LesserBlock(Lesser::Verse, parameters, end) => {
                sink.verse(non_empty(parameters), span);
                if line.next < end {
                    let body = w.slice(line.next, end);
                    let body = body.strip_suffix('\n').unwrap_or(body);
                    let body = body.strip_suffix('\r').unwrap_or(body);
                    inline::parse(
                        body,
                        line.next,
                        Lines::Keep(line.indent),
                        Objects::Standard,
                        sink,
                    );
                }
                sink.end(Container::Verse, span);
            }
            Kind::LesserBlock(kind, parameters, end) => {
                let unescape = matches!(kind, Lesser::Source | Lesser::Example | Lesser::Export);
                let content = verbatim(w.slice(line.next, end), line.indent, unescape);
                lesser_block(kind, parameters, content, span, sink);
            }
            Kind::LatexEnvironment(_) => {
                let source = w.slice(line.start, last.raw_end);
                sink.latex_environment(verbatim(source, line.indent, false), span);
            }
            Kind::Rule => sink.horizontal_rule(span),
            Kind::Keyword(key, value) => {
                if self.todo_keywords.note(key, value) && self.seen_heading {
                    late_todo_keywords(span, sink);
                }
                sink.keyword(Cow::Borrowed(key), Cow::Borrowed(value), span);
            }
            Kind::CallLine(value) => sink.call_line(Cow::Borrowed(value), span),
            // Only reached when no table is open, which `classify` rules out.
            Kind::TableFormula(value) => {
                sink.keyword(Cow::Borrowed("TBLFM"), Cow::Borrowed(value), span);
            }
            Kind::Clock(value) => sink.clock(Cow::Borrowed(value), span),
            Kind::DiarySexp => sink.diary_sexp(Cow::Borrowed(text), span),
            Kind::Text
            | Kind::Unclosed
            | Kind::TooDeep
            | Kind::Comment
            | Kind::FixedWidth
            | Kind::TableRow
            | Kind::TableEl
            | Kind::Heading(_)
            | Kind::FootnoteDef(_)
            | Kind::Item(_)
            | Kind::Affiliated
            | Kind::Drawer(..)
            | Kind::GreaterBlock(..)
            | Kind::DynamicBlock(..) => unreachable!("handled above"),
        }
        self.finish_line(&last);
        self.end_affiliated(affiliated, sink);
    }

    fn finish_line(&mut self, line: &Line) {
        self.pos = line.next;
        self.content_end = line.end;
    }

    /// Continue the open leaf with this line, if they belong together.
    fn extend_leaf<'s>(
        &mut self,
        kind: &Kind<'s>,
        line: &Line,
        w: &Window<'s>,
        sink: &mut impl Sink<'s>,
    ) -> bool {
        let Some(leaf) = &mut self.leaf else {
            return false;
        };
        match (leaf.kind, kind) {
            (LeafKind::Paragraph, Kind::Text)
            | (LeafKind::Comment, Kind::Comment)
            | (LeafKind::FixedWidth, Kind::FixedWidth)
            | (LeafKind::TableEl, Kind::TableEl | Kind::TableRow) => {}
            (LeafKind::Paragraph, Kind::Unclosed) => {
                unclosed(w.slice(line.text, line.end), line, sink);
            }
            (LeafKind::Paragraph, Kind::TooDeep) => too_deep(line, sink),
            (LeafKind::Table, Kind::TableRow) => table_row(line, w, sink),
            (LeafKind::Table, Kind::TableFormula(value)) => {
                sink.table_formula(Cow::Borrowed(value), Span::new(line.text, line.end));
            }
            _ => return false,
        }
        leaf.end = line.end;
        leaf.raw_end = line.raw_end;
        true
    }

    fn push(&mut self, kind: FrameKind, start: usize, affiliated: Option<usize>) {
        self.frames.push(Frame {
            kind,
            start,
            affiliated,
        });
    }

    fn push_delimited(
        &mut self,
        container: Container,
        end: usize,
        line: &Line,
        affiliated: Option<usize>,
    ) {
        let kind = FrameKind::Delimited {
            end,
            indent: line.indent,
            container,
        };
        self.push(kind, line.text, affiliated);
    }

    /// Text on the line that opens an item or footnote starts a paragraph,
    /// whatever it looks like: Org matches elements at line starts only.
    fn first_paragraph(&mut self, text: &str, line: &Line, w: &Window<'_>) {
        if !text.is_empty() {
            self.leaf = Some(Leaf {
                kind: LeafKind::Paragraph,
                start: w.offset(text),
                end: line.end,
                raw_end: line.raw_end,
                indent: line.indent,
                affiliated: None,
            });
        }
    }

    fn item<'s>(
        &mut self,
        bullet: &Bullet<'s>,
        line: &Line,
        w: &Window<'s>,
        sink: &mut impl Sink<'s>,
    ) {
        let ordered = bullet.bullet.len() > 1;
        let start = split_item(bullet.rest, ordered);
        let indent = line.indent;
        let at = Span::new(line.text, line.text);
        let in_list = matches!(
            self.frames.last(),
            Some(Frame { kind: FrameKind::List { indent: i }, .. }) if *i == indent
        );
        if !in_list {
            let affiliated = self.take_affiliated(w, sink);
            let outer = match self.frames.last().map(|frame| &frame.kind) {
                Some(FrameKind::Delimited { indent, .. } | FrameKind::Item { indent }) => *indent,
                Some(FrameKind::FootnoteDef | FrameKind::List { .. }) | None => 0,
            };
            let kind = match start.tag {
                _ if ordered => ListKind::Ordered,
                Some(_) => ListKind::Descriptive,
                None => ListKind::Unordered,
            };
            sink.list(kind, indent.saturating_sub(outer), at);
            self.push(FrameKind::List { indent }, line.text, affiliated);
        }
        let counter = start.counter.map(Cow::Borrowed);
        sink.list_item(Cow::Borrowed(bullet.bullet), counter, start.checkbox, at);
        self.push(FrameKind::Item { indent }, line.text, None);
        if let Some(tag) = start.tag {
            let at = w.offset(tag);
            let span = Span::new(at, at + tag.len());
            sink.item_tag(span);
            inline::parse(tag, at, Lines::Single, Objects::Standard, sink);
            sink.end(Container::ItemTag, span);
        }
        self.first_paragraph(start.rest, line, w);
    }

    /// Close the items that a line at `indent` is not inside of.
    fn dedent<'s>(
        &mut self,
        indent: usize,
        is_item: bool,
        w: &Window<'s>,
        sink: &mut impl Sink<'s>,
    ) {
        while let Some(frame) = self.frames.last() {
            match frame.kind {
                FrameKind::Item { indent: i } if indent <= i => self.close_frame(w, sink),
                FrameKind::List { indent: i } if is_item && indent == i => break,
                FrameKind::List { .. } => self.close_frame(w, sink),
                _ => break,
            }
        }
    }

    fn close_to<'s>(&mut self, depth: usize, w: &Window<'s>, sink: &mut impl Sink<'s>) {
        self.flush(w, sink);
        while self.frames.len() > depth {
            self.close_frame(w, sink);
        }
    }

    fn close_frame<'s>(&mut self, w: &Window<'s>, sink: &mut impl Sink<'s>) {
        self.flush(w, sink);
        let Some(frame) = self.frames.pop() else {
            return;
        };
        let container = match frame.kind {
            FrameKind::Delimited { container, .. } => container,
            FrameKind::List { .. } => Container::List,
            FrameKind::Item { .. } => Container::ListItem,
            FrameKind::FootnoteDef => Container::FootnoteDef,
        };
        sink.end(container, Span::new(frame.start, self.content_end));
        self.end_affiliated(frame.affiliated, sink);
    }

    fn end_affiliated<'s>(&self, start: Option<usize>, sink: &mut impl Sink<'s>) {
        if let Some(start) = start {
            sink.end(Container::Affiliated, Span::new(start, self.content_end));
        }
    }

    fn flush<'s>(&mut self, w: &Window<'s>, sink: &mut impl Sink<'s>) {
        self.flush_leaf(w, sink);
        self.flush_pending(w, sink);
    }

    fn flush_leaf<'s>(&mut self, w: &Window<'s>, sink: &mut impl Sink<'s>) {
        let Some(leaf) = self.leaf.take() else {
            return;
        };
        let span = Span::new(leaf.start, leaf.end);
        match leaf.kind {
            LeafKind::Paragraph => {
                sink.paragraph(span);
                let text = w.slice(leaf.start, leaf.end);
                inline::parse(text, leaf.start, Lines::Fill, Objects::Standard, sink);
                sink.end(Container::Paragraph, span);
            }
            LeafKind::Comment => {
                let content = marked_lines(w.slice(leaf.start, leaf.raw_end));
                sink.comment(content, span);
            }
            LeafKind::FixedWidth => {
                let content = marked_lines(w.slice(leaf.start, leaf.raw_end));
                sink.fixed_width(content, span);
            }
            LeafKind::TableEl => {
                let source = verbatim(w.slice(leaf.start, leaf.end), leaf.indent, false);
                sink.table_el(source, span);
            }
            LeafKind::Table => sink.end(Container::Table, span),
        }
        self.end_affiliated(leaf.affiliated, sink);
    }

    /// Affiliated keywords with no element after them are plain keywords.
    fn flush_pending<'s>(&mut self, w: &Window<'s>, sink: &mut impl Sink<'s>) {
        let Some(Pending { mut start, end, .. }) = self.pending.take() else {
            return;
        };
        while start < end
            && let Some(line) = w.line(start)
        {
            let text = w.slice(line.text, line.end);
            let span = Span::new(line.text, line.end);
            let split = parse_affiliated(text).map(|a| {
                // `CAPTION[short]` stays part of the key.
                let key_end = match a.option {
                    Some(option) => w.offset(option) + option.len() + 1,
                    None => w.offset(a.key) + a.key.len(),
                };
                (w.slice(line.text + 2, key_end), a.value)
            });
            if let Some((key, value)) = split {
                sink.keyword(Cow::Borrowed(key), Cow::Borrowed(value), span);
            }
            start = line.next;
        }
    }

    /// Report the pending affiliated keywords as the start of an element.
    fn take_affiliated<'s>(&mut self, w: &Window<'s>, sink: &mut impl Sink<'s>) -> Option<usize> {
        let Pending { start, end, .. } = self.pending.take()?;
        sink.affiliated(Span::new(start, start));
        let mut at = start;
        while at < end
            && let Some(line) = w.line(at)
        {
            let text = w.slice(line.text, line.end);
            let span = Span::new(line.text, line.end);
            if let Some(keyword) = parse_affiliated(text) {
                if keyword.key.eq_ignore_ascii_case("CAPTION") {
                    let short = keyword.option.map(Cow::Borrowed);
                    sink.caption(short, span);
                    let base = w.offset(keyword.value);
                    inline::parse(keyword.value, base, Lines::Single, Objects::Keyword, sink);
                    sink.end(Container::Caption, span);
                } else {
                    let option = keyword.option.map(Cow::Borrowed);
                    let value = Cow::Borrowed(keyword.value);
                    sink.affiliated_keyword(Cow::Borrowed(keyword.key), option, value, span);
                }
            }
            at = line.next;
        }
        Some(start)
    }

    /// Uses the `#+TODO:` lines so far, so that headings can be reported as they
    /// are read; [`OrgDoc::resolve_todo_keywords`](crate::OrgDoc) applies the
    /// rest.
    fn heading<'s>(&mut self, level: usize, line: &Line, w: &Window<'s>, sink: &mut impl Sink<'s>) {
        self.seen_heading = true;
        let title_start = (line.start + level).min(line.end);
        let text = w.slice(title_start, line.end).trim_start_matches(BLANKS);
        let start = split_title(text, &self.todo_keywords);
        let (title, tags) = split_tags(start.rest);
        let tags = tags.map_or(Vec::new(), |tags| {
            tags.split(':').map(Cow::Borrowed).collect()
        });
        let span = Span::new(line.start, line.end.max(line.start + level));
        sink.heading(
            level,
            start.todo.map(Cow::Borrowed),
            start.priority.map(Cow::Borrowed),
            start.commented,
            tags,
            span,
        );
        if !title.is_empty() {
            let base = w.offset(title);
            inline::parse(title, base, Lines::Single, Objects::Standard, sink);
        }
        sink.end(Container::Heading, span);
    }
}

fn late_todo_keywords<'s>(span: Span, sink: &mut impl Sink<'s>) {
    sink.diagnostic(
        Diagnostic::new(
            Severity::Warning,
            "these TODO keywords also apply to the headings above, which were read without them",
        )
        .with_span(span)
        .with_code(LATE_TODO),
    );
}

/// Code of the diagnostic for a `#+TODO:` line below a heading.
pub(crate) const LATE_TODO: &str = "org::late-todo-keywords";

fn too_deep<'s>(line: &Line, sink: &mut impl Sink<'s>) {
    sink.diagnostic(
        Diagnostic::new(
            Severity::Warning,
            format!("elements nested more than {MAX_DEPTH} deep; kept as text"),
        )
        .with_span(Span::new(line.text, line.end))
        .with_code("org::nested-too-deep"),
    );
}

fn unclosed<'s>(text: &str, line: &Line, sink: &mut impl Sink<'s>) {
    let opener = text.split_whitespace().next().unwrap_or(text);
    sink.diagnostic(
        Diagnostic::new(
            Severity::Warning,
            format!("`{opener}` is never closed; kept as text"),
        )
        .with_span(Span::new(line.text, line.end))
        .with_code("org::unclosed-block"),
    );
}

fn non_empty(text: &str) -> Option<Cow<'_, str>> {
    (!text.is_empty()).then_some(Cow::Borrowed(text))
}

/// Where the `::` is that makes `tag :: rest` a description: the last one that
/// stands alone.
pub(crate) fn tag_separator(text: &str) -> Option<usize> {
    let (at, _) = text.rmatch_indices("::").find(|(at, _)| {
        let after = &text[at + 2..];
        text[..*at].ends_with(BLANKS) && (after.is_empty() || after.starts_with(BLANKS))
    })?;
    (!text[..at].trim_matches(BLANKS).is_empty()).then_some(at)
}

fn split_tag(text: &str) -> Option<(&str, &str)> {
    let at = tag_separator(text)?;
    let tag = text[..at].trim_end_matches(BLANKS);
    Some((tag, text[at + 2..].trim_start_matches(BLANKS)))
}

fn planning_entries(text: &str) -> Pairs<'_> {
    let mut entries = Vec::new();
    let mut open: Option<(&str, usize)> = None;
    for (colon, _) in text.match_indices(':') {
        let keyword = PLANNING_KEYWORDS
            .iter()
            .find(|k| text[..=colon].ends_with(**k));
        if let Some(keyword) = keyword {
            let start = colon + 1 - keyword.len();
            if let Some((name, value)) = open {
                entries.push((name, &text[value..start]));
            }
            open = Some((&text[start..colon], colon + 1));
        }
    }
    entries.extend(open.map(|(name, value)| (name, &text[value..])));
    entries
        .into_iter()
        .map(|(name, value)| {
            (
                Cow::Borrowed(name),
                Cow::Borrowed(value.trim_matches([' ', '\t'])),
            )
        })
        .collect()
}

fn lesser_block<'s>(
    kind: Lesser,
    parameters: &'s str,
    content: Cow<'s, str>,
    span: Span,
    sink: &mut impl Sink<'s>,
) {
    let split = parameters.find([' ', '\t']).unwrap_or(parameters.len());
    let (word, rest) = parameters.split_at(split);
    let rest = non_empty(rest.trim_start_matches([' ', '\t']));
    match kind {
        Lesser::Source => sink.code_block(non_empty(word), rest, content, span),
        Lesser::Export => sink.raw_block(Cow::Borrowed(word), rest, content, span),
        Lesser::Example | Lesser::Verse => sink.example(non_empty(parameters), content, span),
        Lesser::Comment => sink.comment_block(non_empty(parameters), content, span),
    }
}

fn table_row<'s>(line: &Line, w: &Window<'s>, sink: &mut impl Sink<'s>) {
    let row = w.slice(line.text, line.end);
    let span = Span::new(line.text, line.end);
    if row.starts_with("|-") {
        let plain = row.bytes().all(|b| matches!(b, b'|' | b'-' | b'+'));
        let text = (!plain).then_some(Cow::Borrowed(row));
        return sink.table_rule(text, span);
    }
    sink.table_row(span);
    let mut rest = &row[1..];
    while !rest.is_empty() {
        let bar = rest.find('|');
        let cell = &rest[..bar.unwrap_or(rest.len())];
        let content = cell.trim_matches([' ', '\t']);
        let start = w.offset(cell);
        // The bar before the cell is part of it, so that no cell is empty.
        let span = Span::new(start - 1, start + cell.len());
        sink.table_cell(span);
        if !content.is_empty() {
            inline::parse(
                content,
                w.offset(content),
                Lines::Single,
                Objects::Cell,
                sink,
            );
        }
        sink.end(Container::TableCell, span);
        rest = bar.map_or("", |bar| &rest[bar + 1..]);
    }
    sink.end(Container::TableRow, span);
}

/// The content of `# ` or `: ` lines.
fn marked_lines(text: &str) -> Cow<'_, str> {
    let content = |line: &'_ str| -> usize {
        let line_text = line.trim_start_matches([' ', '\t']);
        let marker = line.len() - line_text.len() + 1;
        marker + usize::from(line.as_bytes().get(marker) == Some(&b' '))
    };
    if !text.contains('\n') {
        return Cow::Borrowed(&text[content(text)..]);
    }
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        out.push_str(&line[content(line)..]);
    }
    Cow::Owned(out)
}

/// Lines `text`, minus up to `indent` columns of indentation each, carriage
/// returns, the last line end, and Org's protective commas.
fn verbatim(text: &str, indent: usize, unescape: bool) -> Cow<'_, str> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let escaped = unescape && (text.contains(",*") || text.contains(",#+"));
    if indent == 0 && !escaped && !text.contains('\r') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        let mut column = 0;
        let mut start = 0;
        for b in line.bytes() {
            column += match b {
                b' ' => 1,
                b'\t' => 8 - column % 8,
                _ => break,
            };
            if column > indent {
                break;
            }
            start += 1;
        }
        let line = &line[start..];
        if let Some(comma) = needs_comma(line).filter(|c| unescape && line.as_bytes()[*c] == b',') {
            out.push_str(&line[..comma]);
            out.push_str(&line[comma + 1..]);
        } else {
            out.push_str(line);
        }
    }
    Cow::Owned(out)
}

/// Where a line of block content needs a protective comma (`*` or `#+` after
/// any indentation and commas), or already has one.
pub(crate) fn needs_comma(line: &str) -> Option<usize> {
    let text = line.trim_start_matches([' ', '\t']);
    let guarded = text.trim_start_matches(',');
    (guarded.starts_with('*') || guarded.starts_with("#+")).then(|| line.len() - text.len())
}
