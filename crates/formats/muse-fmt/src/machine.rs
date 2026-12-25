//! The block parser: a state machine fed one line at a time.
//!
//! It keeps a stack of open containers and at most one open leaf (a paragraph,
//! a table, an `<example>`, ...). An open leaf is only remembered as byte
//! ranges, and its events are sent when it ends. A paragraph needs that since
//! whether `*` opens emphasis depends on a later `*`, and a table since whether
//! a leading `|` starts an empty column depends on every other row.
//!
//! `parse`, `events` and `StreamingParser` each give the machine their own
//! [`Sink`].

use std::borrow::Cow;

use crate::ast::*;
use crate::inline::{self, Anchors, Source};
use crate::scan::*;
use crate::sink::Sink;

/// Limit on open containers, and separately on nested inline markup, so that
/// code recursing over the AST is safe on hostile input. Beyond it, list items
/// join the innermost list and other markup stays text.
pub(crate) const MAX_NESTING: usize = 100;

/// The part of the input held in memory. All positions in the parser are
/// offsets into the whole input.
#[derive(Clone, Copy)]
pub(crate) struct Window<'a> {
    pub bytes: &'a [u8],
    pub base: usize,
}

impl<'a> Window<'a> {
    pub fn get(&self, start: usize, end: usize) -> &'a [u8] {
        &self.bytes[start - self.base..end - self.base]
    }

    pub fn str(&self, start: usize, end: usize) -> Cow<'a, str> {
        String::from_utf8_lossy(self.get(start, end))
    }
}

pub(crate) fn evaluated(span: Span) -> Diagnostic {
    warn(
        "muse::evaluated-tag",
        span,
        "tag that Emacs Muse runs while publishing; kept as source",
    )
}

pub(crate) fn warn(code: &'static str, span: Span, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(Severity::Warning, message)
        .with_span(span)
        .with_code(code)
}

/// Byte ranges of consecutive lines, merged where nothing was cut between them.
#[derive(Default)]
pub(crate) struct Lines(pub Vec<(usize, usize)>);

impl Lines {
    fn push(&mut self, w: Window<'_>, start: usize, end: usize) {
        if let Some(last) = self.0.last_mut()
            && last.1 + 1 == start
            && w.get(last.1, start) == b"\n"
        {
            last.1 = end;
        } else {
            self.0.push((start, end));
        }
    }

    fn text<'a>(&self, w: Window<'a>) -> Cow<'a, str> {
        match self.0[..] {
            [] => Cow::Borrowed(""),
            [(start, end)] => w.str(start, end),
            _ => {
                let parts: Vec<_> = self.0.iter().map(|&(s, e)| w.str(s, e)).collect();
                Cow::Owned(parts.join("\n"))
            }
        }
    }

    /// If the last of several lines is just an anchor, remove and return it.
    fn take_last_anchor(&mut self, w: Window<'_>) -> Option<HeadingAnchor> {
        let &(start, end) = self.0.last()?;
        let text = w.get(start, end);
        let line = text.iter().rposition(|&b| b == b'\n').map_or(0, |p| p + 1);
        if line == 0 && self.0.len() == 1
            || text.get(line) != Some(&b'#')
            || anchor_name(text, line + 1) != Some(text.len())
        {
            return None;
        }
        let name = w.str(start + line + 1, end).into_owned();
        self.0.pop();
        if line > 0 {
            self.0.push((start, start + line - 1));
        }
        Some(HeadingAnchor { name, below: true })
    }

    fn end(&self) -> usize {
        self.0.last().map_or(0, |l| l.1)
    }
}

enum TagKind {
    Quote,
    Center,
    Right,
    Region(RegionKind),
}

impl TagKind {
    fn from_tag(tag: &Tag<'_>) -> Option<TagKind> {
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        if tag.is_language {
            return Some(TagKind::Region(RegionKind::Language(text(tag.name))));
        }
        if tag.name == b"div" {
            let attrs = tag.attrs.iter().map(|&(k, v)| (text(k), text(v)));
            return Some(TagKind::Region(RegionKind::Div(attrs.collect())));
        }
        if !tag.attrs.is_empty() {
            return None;
        }
        Some(match tag.name {
            b"quote" => TagKind::Quote,
            b"center" => TagKind::Center,
            b"right" => TagKind::Right,
            b"biblio" => TagKind::Region(RegionKind::Biblio),
            b"play" => TagKind::Region(RegionKind::Play),
            _ => return None,
        })
    }

    fn closed_by(&self, tag: &TagKind) -> bool {
        match (self, tag) {
            (TagKind::Region(RegionKind::Div(_)), TagKind::Region(RegionKind::Div(_))) => true,
            (TagKind::Region(a), TagKind::Region(b)) => a == b,
            _ => std::mem::discriminant(self) == std::mem::discriminant(tag),
        }
    }

    fn start<'a>(&self, sink: &mut impl Sink<'a>) {
        let syntax = BlockSyntax::Tag;
        match self {
            TagKind::Quote => sink.start_quote(syntax),
            TagKind::Center => sink.start_center(syntax),
            TagKind::Right => sink.start_right(syntax),
            TagKind::Region(kind) => sink.start_region(kind),
        }
    }

    fn end<'a>(self, span: Span, sink: &mut impl Sink<'a>) {
        let syntax = BlockSyntax::Tag;
        match self {
            TagKind::Quote => sink.end_quote(syntax, span),
            TagKind::Center => sink.end_center(syntax, span),
            TagKind::Right => sink.end_right(syntax, span),
            TagKind::Region(kind) => sink.end_region(kind, span),
        }
    }
}

/// An open container. `indent` is the column of a list marker and `content`
/// the first column that belongs to the item. A `List` is always followed by
/// an `Item`, and a `Definitions` by a `Desc`.
enum Container {
    Tag {
        kind: TagKind,
        base: usize,
    },
    List {
        kind: ListKind,
        /// The number of the last item.
        last: u32,
        indent: usize,
    },
    Item {
        content: usize,
    },
    Definitions {
        indent: usize,
    },
    Desc {
        content: usize,
    },
    Note {
        content: usize,
        label: String,
        secondary: bool,
    },
}

struct Open {
    container: Container,
    start: usize,
}

enum TextKind {
    Paragraph,
    Quote,
    Center,
    Right,
    Heading { level: u8, anchor: Option<String> },
}

enum Leaf {
    None,
    Text {
        kind: TextKind,
        start: usize,
        lines: Lines,
    },
    Table(Vec<(usize, usize)>),
    Grid(Lines),
    Verse {
        start: usize,
        end: usize,
    },
}

#[derive(Clone, PartialEq)]
enum VerbatimKind {
    Example,
    Braces,
    Comment,
    Src(Option<String>),
    Literal(Option<String>, bool),
    /// A tag Emacs Muse runs, with its closer.
    Evaluated(&'static str),
}

struct Verbatim {
    kind: VerbatimKind,
    start: usize,
    /// Columns of indentation to remove from each line.
    base: usize,
    lines: Lines,
}

struct PendingDirective {
    start: usize,
    name: (usize, usize),
    value: Vec<(usize, usize)>,
}

#[derive(PartialEq)]
enum Phase {
    Start,
    Directives,
    Body,
}

pub(crate) struct Machine {
    phase: Phase,
    directive: Option<PendingDirective>,
    stack: Vec<Open>,
    leaf: Leaf,
    verbatim: Option<Verbatim>,
    /// Start and indentation of an open `<verse>`.
    verse: Option<(usize, usize)>,
    last_end: usize,
}

impl Default for Machine {
    fn default() -> Self {
        Machine {
            phase: Phase::Start,
            directive: None,
            stack: Vec::new(),
            leaf: Leaf::None,
            verbatim: None,
            verse: None,
            last_end: 0,
        }
    }
}

#[derive(Clone, Copy)]
enum Marker {
    Bullet,
    Number,
}

/// What a line starts.
enum Start {
    Text,
    CloseTag(usize),
    OpenTag(TagKind),
    Verbatim(VerbatimKind, usize),
    VerseTag,
    VerseLine,
    Comment,
    Heading(usize),
    PageBreak,
    Note(usize),
    Grid,
    Item(Marker, usize),
    Definition(usize),
    Row,
}

/// The column after `text` if it starts at column `col`. Tab stops are every
/// four columns.
fn advance(col: usize, text: &[u8]) -> usize {
    text.iter().fold(col, |col, b| match b {
        b'\t' => col + 4 - col % 4,
        // UTF-8 continuation bytes, and the carriage return of a line break
        0x80..=0xbf | b'\r' => col,
        _ => col + 1,
    })
}

fn is_verse_line(l: &[u8]) -> bool {
    l[0] == b'>' && is_gap(l.get(1))
}

fn is_grid_border(l: &[u8]) -> bool {
    l.len() >= 2
        && l[0] == b'+'
        && l[l.len() - 1] == b'+'
        && l.iter().all(|b| matches!(b, b'+' | b'-'))
        && l.contains(&b'-')
}

fn definition_or_row(l: &[u8]) -> Start {
    match definition_separator(l) {
        Some(sep) => Start::Definition(sep),
        None if is_row(l) => Start::Row,
        None => Start::Text,
    }
}

fn is_row(l: &[u8]) -> bool {
    if is_table_rule(l) || is_table_caption(l) {
        return true;
    }
    match column_separators(l)[..] {
        [] => false,
        [(0, end)] => end < l.len(),
        _ => true,
    }
}

impl Machine {
    /// Send the start of the document. False if that was already done.
    pub fn start<'a>(&mut self, sink: &mut impl Sink<'a>) -> bool {
        if self.phase != Phase::Start {
            return false;
        }
        self.phase = Phase::Directives;
        sink.start_document();
        true
    }

    /// The earliest input position still needed.
    pub fn needs(&self) -> Option<usize> {
        let leaf = match &self.leaf {
            Leaf::None | Leaf::Verse { .. } => None,
            Leaf::Text { lines, .. } | Leaf::Grid(lines) => lines.0.first().map(|l| l.0),
            Leaf::Table(rows) => rows.first().map(|l| l.0),
        };
        let verbatim = self.verbatim.as_ref();
        let verbatim = verbatim.and_then(|v| v.lines.0.first()).map(|l| l.0);
        let directive = self.directive.as_ref().map(|d| d.start);
        leaf.or(verbatim).or(directive)
    }

    /// Process the line at `start..end`, which excludes its `\n`.
    pub fn line<'a>(&mut self, w: Window<'a>, start: usize, end: usize, sink: &mut impl Sink<'a>) {
        let raw = w.get(start, end);
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        let trimmed = raw.len() - raw.iter().rev().take_while(|&&b| is_space(b)).count();
        let end = start + trimmed;

        if self.phase == Phase::Directives && self.directive_line(w, start, end, sink) {
            return;
        }
        let mut from = start;
        let mut col = 0;
        if self.verbatim.is_some() {
            match self.verbatim_line(w, start, start + raw.len(), sink) {
                Some((rest, rest_col)) => (from, col) = (rest, rest_col),
                None => return,
            }
        }
        let text = w.get(from, end.max(from));
        let i = skip_space(text, 0);
        col = advance(col, &text[..i]);
        if self.verse.is_some() {
            self.verse_tag_line(w, from + i, end, col, sink);
        } else if i == text.len() {
            if from == start {
                self.close_leaf(w, sink);
            }
        } else {
            self.content(w, from + i, end, col, sink);
            self.last_end = end;
        }
    }

    /// End the document at `end`, the length of the input.
    pub fn finish<'a>(&mut self, w: Window<'a>, end: usize, sink: &mut impl Sink<'a>) {
        self.start(sink);
        self.flush_directive(w, sink);
        if let Some(v) = self.verbatim.take() {
            sink.diagnostic(warn(
                "muse::unclosed-tag",
                Span::new(v.start, end),
                "block is never closed; it runs to the end of the document",
            ));
            Self::send_verbatim(w, v, end, sink);
        }
        if let Some((start, _)) = self.verse.take() {
            sink.diagnostic(warn(
                "muse::unclosed-tag",
                Span::new(start, end),
                "<verse> is never closed; it runs to the end of the document",
            ));
            sink.end_verse(VerseSyntax::Tag, Span::new(start, end));
        }
        self.close_leaf(w, sink);
        self.close_to(0, true, sink);
        sink.end_document(Span::new(0, end));
    }

    /// Handle a line before the body. False if it starts the body.
    fn directive_line<'a>(
        &mut self,
        w: Window<'a>,
        start: usize,
        end: usize,
        sink: &mut impl Sink<'a>,
    ) -> bool {
        let line = w.get(start, end);
        if line.iter().all(|&b| is_space(b)) {
            self.flush_directive(w, sink);
            return true;
        }
        if line[0] == b'#' {
            let name = line[1..]
                .iter()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                .count();
            if name > 0 && is_gap(line.get(1 + name)) {
                self.flush_directive(w, sink);
                let value = start + skip_space(line, 1 + name);
                self.directive = Some(PendingDirective {
                    start,
                    name: (start + 1, start + 1 + name),
                    value: vec![(value, end)],
                });
                return true;
            }
        }
        if let Some(d) = &mut self.directive {
            d.value.push((start + skip_space(line, 0), end));
            return true;
        }
        self.phase = Phase::Body;
        false
    }

    fn flush_directive<'a>(&mut self, w: Window<'a>, sink: &mut impl Sink<'a>) {
        let Some(d) = self.directive.take() else {
            return;
        };
        let value = match d.value[..] {
            [(start, end)] => w.str(start, end),
            _ => {
                let parts: Vec<_> = d.value.iter().map(|&(s, e)| w.str(s, e)).collect();
                Cow::Owned(parts.join(" ").trim_start().to_owned())
            }
        };
        let end = d.value.last().map_or(d.name.1, |v| v.1);
        let name = w.str(d.name.0, d.name.1);
        sink.directive(name, value, Span::new(d.start, end));
    }

    /// Handle a line inside an uninterpreted block. If the block ends on this
    /// line, returns the position and column after it.
    fn verbatim_line<'a>(
        &mut self,
        w: Window<'a>,
        start: usize,
        end: usize,
        sink: &mut impl Sink<'a>,
    ) -> Option<(usize, usize)> {
        let v = self.verbatim.as_mut()?;
        let line = w.get(start, end);
        let mut cut = 0;
        let mut col = 0;
        while cut < line.len() && col < v.base && is_space(line[cut]) {
            col = advance(col, &line[cut..=cut]);
            cut += 1;
        }
        let from = start + cut;
        let closer: &[u8] = match v.kind {
            VerbatimKind::Braces => {
                if line.trim_ascii() != b"}}}" {
                    v.lines.push(w, from, end);
                    return None;
                }
                b"}}}"
            }
            VerbatimKind::Example => b"</example>",
            VerbatimKind::Comment => b"</comment>",
            VerbatimKind::Src(_) => b"</src>",
            VerbatimKind::Literal(..) => b"</literal>",
            VerbatimKind::Evaluated(closer) => closer.as_bytes(),
        };
        let Some(found) = line.windows(closer.len()).position(|c| c == closer) else {
            v.lines.push(w, from, end);
            return None;
        };
        let after = found + closer.len();
        if matches!(v.kind, VerbatimKind::Evaluated(_)) {
            v.lines.push(w, from, start + after);
        } else if !line[..found].iter().all(|&b| is_space(b)) {
            v.lines.push(w, from, start + found);
        }
        let rest = start + after;
        let base = v.base;
        if let Some(v) = self.verbatim.take() {
            Self::send_verbatim(w, v, rest, sink);
        }
        self.last_end = rest;
        Some((rest, base))
    }

    /// From the second line on, content loses the indentation of its tag.
    fn set_verbatim_base(&mut self, base: usize) {
        if let Some(v) = &mut self.verbatim {
            v.base = base;
        }
    }

    fn send_verbatim<'a>(w: Window<'a>, v: Verbatim, end: usize, sink: &mut impl Sink<'a>) {
        let content = v.lines.text(w);
        let span = Span::new(v.start, end);
        match v.kind {
            VerbatimKind::Example => sink.code_block(content, CodeBlockSyntax::Tag, span),
            VerbatimKind::Braces => sink.code_block(content, CodeBlockSyntax::Braces, span),
            VerbatimKind::Comment => sink.comment(content, CommentSyntax::Tag, span),
            VerbatimKind::Src(lang) => sink.src_block(lang, content, span),
            VerbatimKind::Literal(style, exact) => {
                sink.literal_block(style, exact, content, span);
            }
            VerbatimKind::Evaluated(_) => {
                sink.diagnostic(evaluated(span));
                sink.evaluated_block(content, span);
            }
        }
    }

    fn verse_tag_line<'a>(
        &mut self,
        w: Window<'a>,
        start: usize,
        end: usize,
        col: usize,
        sink: &mut impl Sink<'a>,
    ) {
        let Some((verse_start, base)) = self.verse else {
            return;
        };
        let end = end.max(start);
        self.last_end = end;
        if w.get(start, end) == b"</verse>" {
            self.verse = None;
            sink.end_verse(VerseSyntax::Tag, Span::new(verse_start, end));
            return;
        }
        let indent = if start == end {
            0
        } else {
            col.saturating_sub(base)
        };
        Self::send_verse_line(w, start, end, indent, sink);
    }

    fn send_verse_line<'a>(
        w: Window<'a>,
        start: usize,
        end: usize,
        indent: usize,
        sink: &mut impl Sink<'a>,
    ) {
        sink.start_verse_line(indent);
        inline::parse(&Source::line(w, start, end), Anchors::Nowhere, sink);
        sink.end_verse_line(indent, Span::new(start, end));
    }

    /// The indentation lines are measured from: that of the innermost tag.
    fn base(&self) -> usize {
        self.stack
            .iter()
            .rev()
            .find_map(|o| match o.container {
                Container::Tag { base, .. } => Some(base),
                _ => None,
            })
            .unwrap_or(0)
    }

    /// How many containers stay open for a line indented to `col`. A list
    /// marker belongs to an item if it is indented by at least two columns
    /// more than the item's marker; Text::Amuse calls less than that "kinda
    /// equal".
    fn depth_at(&self, col: usize, is_marker: bool) -> usize {
        let tag = self
            .stack
            .iter()
            .rposition(|o| matches!(o.container, Container::Tag { .. }));
        let mut depth = tag.map_or(0, |t| t + 1);
        while let Some(open) = self.stack.get(depth) {
            let inside = match open.container {
                Container::List { indent, .. } | Container::Definitions { indent } if is_marker => {
                    col > indent + 1
                }
                Container::List { .. } | Container::Definitions { .. } => {
                    match self.stack.get(depth + 1).map(|o| &o.container) {
                        Some(Container::Item { content } | Container::Desc { content }) => {
                            col >= *content
                        }
                        _ => false,
                    }
                }
                Container::Note { content, .. } => col >= content,
                _ => false,
            };
            if !inside {
                break;
            }
            depth += match open.container {
                Container::Note { .. } => 1,
                _ => 2,
            };
        }
        depth.min(self.stack.len())
    }

    /// Where a line starting with `::` belongs: it describes the last term again,
    /// even if indented further than the term.
    fn description_depth(&self, col: usize) -> usize {
        let depth = self.depth_at(col, true);
        self.stack
            .iter()
            .enumerate()
            .take(depth + 1)
            .rev()
            .take_while(|(_, o)| !matches!(o.container, Container::Tag { .. }))
            .find(|(_, o)| matches!(o.container, Container::Definitions { .. }))
            .map_or(depth, |(at, _)| at)
    }

    fn in_item(&self, depth: usize) -> bool {
        matches!(
            depth.checked_sub(1).map(|d| &self.stack[d].container),
            Some(Container::Item { .. } | Container::Desc { .. } | Container::Note { .. })
        )
    }

    fn classify(&self, l: &[u8], col: usize) -> Start {
        let base = self.base();
        let in_item = self.in_item(self.depth_at(col, false));
        let at_margin = !in_item && col <= base;
        let full = self.stack.len() >= MAX_NESTING;
        match l[0] {
            b'<' => {
                if l == b"<<<" {
                    return self.direction(RegionKind::LeftToRight, RegionKind::RightToLeft);
                }
                let Some(tag) = tag_at(l, 0) else {
                    return definition_or_row(l);
                };
                let alone = tag.end == l.len();
                if tag.close {
                    let open = TagKind::from_tag(&tag).filter(|_| alone).and_then(|kind| {
                        self.stack.iter().rposition(|o| match &o.container {
                            Container::Tag { kind: open, .. } => open.closed_by(&kind),
                            _ => false,
                        })
                    });
                    return open.map_or_else(|| definition_or_row(l), Start::CloseTag);
                }
                let text = |v: &[u8]| String::from_utf8_lossy(v).into_owned();
                if !tag.is_language {
                    match tag.name {
                        b"example" if tag.plain() => {
                            return Start::Verbatim(VerbatimKind::Example, tag.end);
                        }
                        b"comment" if tag.plain() => {
                            return Start::Verbatim(VerbatimKind::Comment, tag.end);
                        }
                        b"src" => {
                            if let Ok(lang) = tag.only_attr("lang") {
                                return Start::Verbatim(VerbatimKind::Src(lang.map(text)), tag.end);
                            }
                        }
                        b"literal" if alone => {
                            if let Some((style, exact)) = tag.literal_attrs() {
                                return Start::Verbatim(
                                    VerbatimKind::Literal(style.map(text), exact),
                                    tag.end,
                                );
                            }
                        }
                        b"verse" if alone && tag.plain() => return Start::VerseTag,
                        name => {
                            // Words such as `<command>` are also used as
                            // placeholders, so they need their own line.
                            let sure = alone || !matches!(name, b"command" | b"markup" | b"ruby");
                            if let Some(closer) = evaluated_closer(name)
                                && sure
                                && !contains(&l[tag.end..], closer)
                            {
                                return Start::Verbatim(VerbatimKind::Evaluated(closer), tag.end);
                            }
                        }
                    }
                }
                match TagKind::from_tag(&tag) {
                    Some(kind) if alone && !full => Start::OpenTag(kind),
                    _ => definition_or_row(l),
                }
            }
            b'>' if l == b">>>" => self.direction(RegionKind::RightToLeft, RegionKind::LeftToRight),
            b'>' if is_verse_line(l) => Start::VerseLine,
            b'{' if l == b"{{{" => Start::Verbatim(VerbatimKind::Braces, 3),
            b';' if at_margin && is_gap(l.get(1)) => Start::Comment,
            b'*' if at_margin && l.get(run(l, 0, b'*')).is_some_and(|&b| is_space(b)) => {
                match run(l, 0, b'*') {
                    level @ 1..=255 => Start::Heading(level),
                    _ => Start::Text,
                }
            }
            b'*' if col >= base + 6 && matches!(l, b"* * * * *" | b"*****") => Start::PageBreak,
            b'+' if is_grid_border(l) => Start::Grid,
            b'|' if is_row(l) => Start::Row,
            _ => {
                if at_margin
                    && !full
                    && let Some(end) = note_marker(l, 0)
                    && is_gap(l.get(end))
                {
                    return Start::Note(end);
                }
                if col > base && self.may_start_item(col) {
                    if l[0] == b'-' && is_gap(l.get(1)) {
                        return Start::Item(Marker::Bullet, 1);
                    }
                    let len = l
                        .iter()
                        .take_while(|b| b.is_ascii_alphanumeric())
                        .take(20)
                        .count();
                    if len > 0
                        && l.get(len) == Some(&b'.')
                        && is_gap(l.get(len + 1))
                        && number(&l[..len]).is_some()
                    {
                        return Start::Item(Marker::Number, len + 1);
                    }
                }
                definition_or_row(l)
            }
        }
    }

    /// Text::Amuse takes a marker in column 9 or later for text, unless it is
    /// in a list.
    fn may_start_item(&self, col: usize) -> bool {
        let depth = self.depth_at(col, true);
        col <= self.base() + 8
            || self.in_item(depth)
            || matches!(
                self.stack.get(depth).map(|o| &o.container),
                Some(Container::List { .. } | Container::Definitions { .. })
            )
    }

    /// `<<<` and `>>>` each close the other's direction, or else open their own.
    fn direction(&self, closes: RegionKind, opens: RegionKind) -> Start {
        let open = self.stack.iter().rposition(
            |o| matches!(&o.container, Container::Tag { kind: TagKind::Region(k), .. } if *k == closes),
        );
        match open {
            Some(open) => Start::CloseTag(open),
            None if self.stack.len() >= MAX_NESTING => Start::Text,
            None => Start::OpenTag(TagKind::Region(opens)),
        }
    }

    /// Process a line, or the rest of one after a list marker. `i` is at the
    /// first byte that isn't whitespace, in column `col`.
    fn content<'a>(
        &mut self,
        w: Window<'a>,
        mut i: usize,
        end: usize,
        mut col: usize,
        sink: &mut impl Sink<'a>,
    ) {
        loop {
            let l = w.get(i, end);
            if let Leaf::Verse { end: verse_end, .. } = &mut self.leaf
                && is_verse_line(l)
            {
                *verse_end = end;
                return Self::marked_verse_line(w, i, end, sink);
            }
            if let Leaf::Grid(lines) = &mut self.leaf
                && matches!(l[0], b'+' | b'|')
            {
                return lines.push(w, i, end);
            }
            let start = self.classify(l, col);
            match start {
                Start::Text => {
                    if let Leaf::Text { lines, .. } = &mut self.leaf {
                        return lines.push(w, i, end);
                    }
                    self.close_leaf(w, sink);
                    let depth = self.depth_at(col, false);
                    self.close_to(depth, false, sink);
                    if l.starts_with(b"</") && tag_at(l, 0).is_some_and(|t| t.end == l.len()) {
                        sink.diagnostic(warn(
                            "muse::unmatched-tag",
                            Span::new(i, end),
                            "closing tag doesn't match an open one; kept as text",
                        ));
                    }
                    let kind = match col.saturating_sub(self.base()) {
                        _ if self.in_item(self.stack.len()) => TextKind::Paragraph,
                        0..=1 => TextKind::Paragraph,
                        2..=5 => TextKind::Quote,
                        6..=19 => TextKind::Center,
                        _ => TextKind::Right,
                    };
                    self.leaf = Leaf::Text {
                        kind,
                        start: i,
                        lines: Lines(vec![(i, end)]),
                    };
                    return;
                }
                Start::Row => {
                    if let Leaf::Table(rows) = &mut self.leaf {
                        return rows.push((i, end));
                    }
                    self.close_leaf(w, sink);
                    let depth = self.depth_at(col, false);
                    self.close_to(depth, false, sink);
                    self.leaf = Leaf::Table(vec![(i, end)]);
                    return;
                }
                Start::Heading(level) => {
                    let anchor = self.take_anchor(w);
                    self.close_leaf(w, sink);
                    let depth = self.depth_at(col, false);
                    self.close_to(depth, false, sink);
                    let text = i + skip_space(l, level);
                    let (start, anchor) = match anchor {
                        Some((start, name)) => (start, Some(name)),
                        None => (i, None),
                    };
                    self.leaf = Leaf::Text {
                        kind: TextKind::Heading {
                            level: level as u8,
                            anchor,
                        },
                        start,
                        lines: Lines(vec![(text, end)]),
                    };
                    return;
                }
                Start::CloseTag(depth) => {
                    self.close_leaf(w, sink);
                    self.close_to(depth + 1, false, sink);
                    self.last_end = end;
                    return self.close_to(depth, false, sink);
                }
                _ => self.close_leaf(w, sink),
            }

            let is_marker = matches!(start, Start::Item(..) | Start::Definition(_));
            let depth = match start {
                Start::PageBreak => self
                    .stack
                    .iter()
                    .rposition(|o| matches!(o.container, Container::Tag { .. }))
                    .map_or(0, |t| t + 1),
                Start::Definition(0) => self.description_depth(col),
                _ => self.depth_at(col, is_marker),
            };
            let content = match start {
                Start::Item(marker, len) => {
                    if !self.open_item(marker, w.get(i, i + len - 1), depth, col, i, sink) {
                        return self.open_plain_paragraph(i, end);
                    }
                    len
                }
                Start::Definition(sep) => {
                    if !self.open_definition(w, i, sep, depth, col, sink) {
                        return self.open_plain_paragraph(i, end);
                    }
                    sep + 2
                }
                _ => {
                    self.close_to(depth, false, sink);
                    match start {
                        Start::OpenTag(kind) => {
                            kind.start(sink);
                            self.push(Container::Tag { kind, base: col }, i);
                            return;
                        }
                        Start::Verbatim(kind, len) => {
                            self.verbatim = Some(Verbatim {
                                kind,
                                start: i,
                                base: 0,
                                lines: Lines::default(),
                            });
                            let rest = i + len;
                            if let Some(v) = &mut self.verbatim
                                && matches!(v.kind, VerbatimKind::Evaluated(_))
                            {
                                v.lines.push(w, i, end);
                                v.base = col;
                                return;
                            }
                            if skip_space(l, len) == l.len() {
                                self.set_verbatim_base(col);
                                return;
                            }
                            // The block's content starts on its first line, and
                            // may end there too.
                            let Some((after, _)) = self.verbatim_line(w, rest, end, sink) else {
                                self.set_verbatim_base(col);
                                return;
                            };
                            let next = after + skip_space(w.get(after, end), 0);
                            if next == end {
                                return;
                            }
                            col = advance(col, w.get(i, next));
                            i = next;
                            continue;
                        }
                        Start::VerseTag => {
                            sink.start_verse(VerseSyntax::Tag);
                            self.verse = Some((i, col));
                            return;
                        }
                        Start::VerseLine => {
                            sink.start_verse(VerseSyntax::Marker);
                            self.leaf = Leaf::Verse { start: i, end };
                            return Self::marked_verse_line(w, i, end, sink);
                        }
                        Start::Comment => {
                            let content = w.str(i + skip_space(l, 1), end);
                            let syntax = CommentSyntax::Line;
                            return sink.comment(content, syntax, Span::new(i, end));
                        }
                        Start::PageBreak => {
                            return sink.page_break(Span::new(i, end));
                        }
                        Start::Grid => {
                            self.leaf = Leaf::Grid(Lines(vec![(i, end)]));
                            return;
                        }
                        Start::Note(len) => {
                            let label = w.str(i + 1, i + len - 1);
                            let secondary = l[0] == b'{';
                            sink.start_note(&label, secondary);
                            self.push(
                                Container::Note {
                                    content: col + len + 1,
                                    label: label.into_owned(),
                                    secondary,
                                },
                                i,
                            );
                            len
                        }
                        _ => return,
                    }
                }
            };
            self.last_end = i + content;
            let next = skip_space(l, content);
            if next == l.len() {
                return;
            }
            col = advance(col, &l[..next]);
            i += next;
        }
    }

    /// For a line that would open a list, but is nested too deeply.
    fn open_plain_paragraph(&mut self, start: usize, end: usize) {
        self.leaf = Leaf::Text {
            kind: TextKind::Paragraph,
            start,
            lines: Lines(vec![(start, end)]),
        };
    }

    fn marked_verse_line<'a>(w: Window<'a>, i: usize, end: usize, sink: &mut impl Sink<'a>) {
        let l = w.get(i, end);
        let text = skip_space(l, 1);
        let indent = advance(0, l.get(2..text).unwrap_or_default());
        Self::send_verse_line(w, i + text, end, indent, sink);
    }

    fn push(&mut self, container: Container, start: usize) {
        self.stack.push(Open { container, start });
    }

    /// Whether a marker at `col` is close enough to those of the list at `depth`
    /// in the stack to continue it.
    fn is_level(&self, depth: usize, col: usize) -> bool {
        match self.stack.get(depth).map(|o| &o.container) {
            Some(Container::List { indent, .. } | Container::Definitions { indent }) => {
                self.markers_from(depth, col) + 1 >= self.markers_from(depth, *indent)
            }
            _ => false,
        }
    }

    /// The column of a list marker at `col`, treating an unindented term, which
    /// only Emacs Muse has, like one indented by one column.
    fn markers_from(&self, depth: usize, col: usize) -> usize {
        col.max(self.min_marker(depth))
    }

    /// The first column where a list at `depth` in the stack could have its
    /// markers.
    fn min_marker(&self, depth: usize) -> usize {
        match depth.checked_sub(1).map(|d| &self.stack[d].container) {
            Some(
                Container::Item { content }
                | Container::Desc { content }
                | Container::Note { content, .. },
            ) => *content,
            _ => self.base() + 1,
        }
    }

    /// False if the list would be nested too deeply.
    fn open_item<'a>(
        &mut self,
        marker: Marker,
        label: &[u8],
        depth: usize,
        col: usize,
        start: usize,
        sink: &mut impl Sink<'a>,
    ) -> bool {
        let label = match marker {
            Marker::Bullet => None,
            Marker::Number => Some(label),
        };
        let level = self.is_level(depth, col);
        let too_deep = depth + 2 > MAX_NESTING;
        let list = match self.stack.get_mut(depth).map(|o| &mut o.container) {
            Some(Container::List { kind, last, .. }) if level && follows(*kind, *last, label) => {
                Some(last)
            }
            _ => None,
        };
        if let Some(last) = list {
            *last = last.saturating_add(1);
            self.close_to(depth + 1, false, sink);
        } else if too_deep {
            self.close_to(depth, false, sink);
            if !matches!(self.stack[depth - 1].container, Container::Item { .. }) {
                return false;
            }
            self.close_to(depth - 1, false, sink);
            if let Some(Container::List { last, .. }) =
                self.stack.last_mut().map(|o| &mut o.container)
            {
                *last = last.saturating_add(1);
            }
        } else {
            self.close_to(depth, false, sink);
            let (kind, last) = match label.and_then(number) {
                Some((style, start)) => (ListKind::Ordered { style, start }, start),
                None => (ListKind::Bullet, 1),
            };
            sink.start_list(kind, col.saturating_sub(self.min_marker(depth)));
            self.push(
                Container::List {
                    kind,
                    last,
                    indent: col,
                },
                start,
            );
        }
        sink.start_item();
        self.push(Container::Item { content: col + 2 }, start);
        true
    }

    /// False if the list would be nested too deeply.
    fn open_definition<'a>(
        &mut self,
        w: Window<'a>,
        start: usize,
        sep: usize,
        depth: usize,
        col: usize,
        sink: &mut impl Sink<'a>,
    ) -> bool {
        let mut has_item = false;
        let is_definitions = matches!(
            self.stack.get(depth).map(|o| &o.container),
            Some(Container::Definitions { .. })
        );
        if is_definitions && self.is_level(depth, col) {
            self.close_to(depth + 1, false, sink);
            has_item = true;
        } else {
            self.close_to(depth, false, sink);
            if depth + 2 > MAX_NESTING {
                return false;
            }
            sink.start_definitions(col.saturating_sub(self.min_marker(depth)));
            self.push(Container::Definitions { indent: col }, start);
        }
        if sep > 0 || !has_item {
            let term = w.get(start, start + sep);
            let end = start + sep - term.iter().rev().take_while(|&&b| is_space(b)).count();
            sink.start_term();
            inline::parse(&Source::line(w, start, end), Anchors::Nowhere, sink);
            sink.end_term(Span::new(start, end));
        }
        sink.start_description();
        self.push(Container::Desc { content: col + 2 }, start + sep);
        true
    }

    /// Close containers until `depth` are left.
    fn close_to<'a>(&mut self, depth: usize, at_end: bool, sink: &mut impl Sink<'a>) {
        while self.stack.len() > depth {
            let Some(open) = self.stack.pop() else {
                return;
            };
            let span = Span::new(open.start, self.last_end.max(open.start));
            match open.container {
                Container::Tag { kind, .. } => {
                    if at_end || self.stack.len() > depth {
                        sink.diagnostic(warn(
                            "muse::unclosed-tag",
                            span,
                            "block tag is never closed",
                        ));
                    }
                    kind.end(span, sink);
                }
                Container::List { kind, indent, .. } => {
                    let indent = indent.saturating_sub(self.min_marker(self.stack.len()));
                    sink.end_list(kind, indent, span);
                }
                Container::Item { .. } => sink.end_item(span),
                Container::Definitions { indent } => {
                    let indent = indent.saturating_sub(self.min_marker(self.stack.len()));
                    sink.end_definitions(indent, span);
                }
                Container::Desc { .. } => sink.end_description(span),
                Container::Note {
                    label, secondary, ..
                } => sink.end_note(label, secondary, span),
            }
        }
    }

    /// If the open leaf is a line with just an anchor, take it for the heading
    /// that follows.
    fn take_anchor(&mut self, w: Window<'_>) -> Option<(usize, String)> {
        let Leaf::Text {
            kind: TextKind::Paragraph,
            lines,
            ..
        } = &self.leaf
        else {
            return None;
        };
        let [(start, end)] = lines.0[..] else {
            return None;
        };
        let l = w.get(start, end);
        if self.in_item(self.stack.len()) || l[0] != b'#' || anchor_name(l, 1) != Some(l.len()) {
            return None;
        }
        self.leaf = Leaf::None;
        Some((start, w.str(start + 1, end).into_owned()))
    }

    fn close_leaf<'a>(&mut self, w: Window<'a>, sink: &mut impl Sink<'a>) {
        let start = match &self.leaf {
            Leaf::Verse { .. } => 0,
            _ => self.needs().unwrap_or(0),
        };
        match std::mem::replace(&mut self.leaf, Leaf::None) {
            Leaf::None => {}
            Leaf::Text { kind, start, lines } => Self::send_text(w, kind, start, lines, sink),
            Leaf::Table(rows) => send_table(w, &rows, sink),
            Leaf::Grid(lines) => {
                let span = Span::new(start, lines.end());
                sink.diagnostic(warn(
                    "muse::grid-table",
                    span,
                    "table.el grid is kept as source text",
                ));
                let content = lines.text(w);
                sink.grid_table(content, span);
            }
            Leaf::Verse { start, end } => {
                sink.end_verse(VerseSyntax::Marker, Span::new(start, end));
            }
        }
    }

    fn send_text<'a>(
        w: Window<'a>,
        kind: TextKind,
        start: usize,
        lines: Lines,
        sink: &mut impl Sink<'a>,
    ) {
        let span = Span::new(start, lines.end());
        if let (TextKind::Paragraph, &[(s, e)]) = (&kind, &lines.0[..])
            && e - s >= 4
            && w.get(s, e).iter().all(|&b| b == b'-')
        {
            // Only a rule if nothing else is in the paragraph, per both
            // manuals: "Be sure to put blank lines around it, or it will be
            // considered part of the preceding or following paragraph".
            return sink.horizontal_rule(span);
        }
        let syntax = BlockSyntax::Indent;
        match kind {
            TextKind::Heading { level, anchor } => {
                let mut lines = lines;
                let anchor = match anchor {
                    Some(name) => Some(HeadingAnchor { name, below: false }),
                    None => lines.take_last_anchor(w),
                };
                sink.start_heading(level, anchor.as_ref());
                inline::parse(&Source::lines(w, lines), Anchors::AfterFirstLine, sink);
                return sink.end_heading(level, anchor, span);
            }
            TextKind::Paragraph => {}
            TextKind::Quote => sink.start_quote(syntax),
            TextKind::Center => sink.start_center(syntax),
            TextKind::Right => sink.start_right(syntax),
        }
        sink.start_paragraph();
        inline::parse(&Source::lines(w, lines), Anchors::EachLine, sink);
        sink.end_paragraph(span);
        match kind {
            TextKind::Quote => sink.end_quote(syntax, span),
            TextKind::Center => sink.end_center(syntax, span),
            TextKind::Right => sink.end_right(syntax, span),
            TextKind::Paragraph | TextKind::Heading { .. } => {}
        }
    }
}

struct Row {
    range: (usize, usize),
    kind: RowKind,
    cells: Vec<(usize, usize)>,
}

fn send_table<'a>(w: Window<'a>, lines: &[(usize, usize)], sink: &mut impl Sink<'a>) {
    let trim = |start: usize, end: usize| {
        let cell = w.get(start, end);
        let from = start + skip_space(cell, 0);
        let to = end - cell.iter().rev().take_while(|&&b| is_space(b)).count();
        (from.min(to.max(start)), to.max(start))
    };
    // A leading `|` is the table's edge if every row has one. Otherwise it
    // comes after an empty first cell.
    let edge = lines.iter().all(|&(s, _)| w.get(s, s + 1) == b"|");
    let mut rows: Vec<Row> = Vec::with_capacity(lines.len());
    let mut position = 0;
    let mut aligned = false;
    for &(start, end) in lines {
        let l = w.get(start, end);
        let mut row = Row {
            range: (start, end),
            kind: RowKind::Body,
            cells: Vec::new(),
        };
        if is_table_caption(l) {
            row.kind = RowKind::Caption;
            row.cells.push(trim(start + 2, end - 2));
            rows.push(row);
            continue;
        }
        if is_table_rule(l) {
            row.kind = RowKind::Rule;
            rows.push(row);
            continue;
        }
        let mut from = start;
        let mut width = 1;
        for (s, e) in column_separators(l) {
            width = width.max(e - s);
            if s > 0 || !edge {
                row.cells.push(trim(from, start + s));
            }
            from = start + e;
        }
        if from < end || row.cells.is_empty() {
            row.cells.push(trim(from, end));
        }
        row.kind = match width {
            1 => RowKind::Body,
            2 => RowKind::Header,
            _ => RowKind::Footer,
        };
        if width == 1
            && !aligned
            && let Some(columns) = row
                .cells
                .iter()
                .map(|&(s, e)| column_align(w.get(s, e)))
                .collect()
        {
            aligned = true;
            row.kind = RowKind::Alignment(columns);
            row.cells.clear();
            if position == 1
                && let Some(above) = rows
                    .iter_mut()
                    .rev()
                    .find(|r| !matches!(r.kind, RowKind::Caption | RowKind::Rule))
                && above.kind == RowKind::Body
            {
                above.kind = RowKind::Header;
            }
        }
        position += 1;
        rows.push(row);
    }

    let (Some(&(start, _)), Some(&(_, end))) = (lines.first(), lines.last()) else {
        return;
    };
    sink.start_table();
    for row in rows {
        sink.start_row(&row.kind);
        for (s, e) in row.cells {
            sink.start_cell();
            inline::parse(&Source::line(w, s, e), Anchors::Nowhere, sink);
            sink.end_cell(Span::new(s, e));
        }
        sink.end_row(row.kind, Span::new(row.range.0, row.range.1));
    }
    sink.end_table(Span::new(start, end));
}

/// The style and value of the first number of a list. A letter that is also a
/// Roman numeral is taken as one, as Text::Amuse does for `i`, `v`, `x`, `l`.
fn number(label: &[u8]) -> Option<(NumberStyle, u32)> {
    use NumberStyle::*;
    let only = |set: &[u8]| label.iter().all(|b| set.contains(b));
    let roman = if only(b"ivxl") {
        Some(LowerRoman)
    } else if only(b"IVXL") {
        Some(UpperRoman)
    } else {
        None
    };
    [Some(Decimal), roman, Some(LowerAlpha), Some(UpperAlpha)]
        .into_iter()
        .flatten()
        .find_map(|style| Some((style, value(style, label)?)))
}

/// Whether an item with this number, if any, continues a list whose last item
/// has the number `last`.
pub(crate) fn follows(kind: ListKind, last: u32, label: Option<&[u8]>) -> bool {
    match (kind, label) {
        (ListKind::Bullet, None) => true,
        (ListKind::Ordered { style, .. }, Some(label)) => {
            value(style, label).is_some_and(|n| n == 1 || n == last.saturating_add(1))
        }
        _ => false,
    }
}

/// Whether `label` as the first number of a list reads as this style and value.
#[cfg(all(feature = "rescribe", feature = "writer-builder"))]
pub(crate) fn starts(style: NumberStyle, value: u32, label: &str) -> bool {
    label.len() <= 20 && number(label.as_bytes()) == Some((style, value))
}

/// The value of `label` read as a number of the given style.
fn value(style: NumberStyle, label: &[u8]) -> Option<u32> {
    match style {
        NumberStyle::Decimal => {
            if !label.iter().all(u8::is_ascii_digit) {
                return None;
            }
            std::str::from_utf8(label).ok()?.parse().ok()
        }
        NumberStyle::LowerAlpha => match label {
            [b @ b'a'..=b'z'] => Some(u32::from(b - b'a') + 1),
            _ => None,
        },
        NumberStyle::UpperAlpha => match label {
            [b @ b'A'..=b'Z'] => Some(u32::from(b - b'A') + 1),
            _ => None,
        },
        NumberStyle::LowerRoman => roman_value(label),
        NumberStyle::UpperRoman => {
            if !label.iter().all(u8::is_ascii_uppercase) {
                return None;
            }
            roman_value(&label.to_ascii_lowercase())
        }
    }
}

fn roman_value(label: &[u8]) -> Option<u32> {
    let digits: Option<Vec<u32>> = label
        .iter()
        .map(|b| {
            Some(match b {
                b'i' => 1,
                b'v' => 5,
                b'x' => 10,
                b'l' => 50,
                b'c' => 100,
                b'd' => 500,
                b'm' => 1000,
                _ => return None,
            })
        })
        .collect();
    let digits = digits?;
    let mut total = 0;
    for (i, &d) in digits.iter().enumerate() {
        if digits.get(i + 1).is_some_and(|&next| next > d) {
            total -= d as i32;
        } else {
            total += d as i32;
        }
    }
    let total = u32::try_from(total).ok()?;
    // Rejects words that happen to use only these letters.
    (roman(total)?.as_bytes() == label).then_some(total)
}

/// Lowercase Roman numeral, for 1 to 3999.
pub(crate) fn roman(mut n: u32) -> Option<String> {
    const DIGITS: [(u32, &str); 13] = [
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
    if !(1..=3999).contains(&n) {
        return None;
    }
    let mut out = String::new();
    for (value, digit) in DIGITS {
        while n >= value {
            out.push_str(digit);
            n -= value;
        }
    }
    Some(out)
}
