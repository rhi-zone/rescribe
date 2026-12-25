//! Reading pulldown-cmark's output: what `parse` and `events` both need to know
//! that pulldown-cmark reports only through source offsets or event order.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::iter::Peekable;
use std::ops::Range;
use std::vec::IntoIter;

use pulldown_cmark::{
    CodeBlockKind, CowStr, Event, LinkType, OffsetIter, Options, Parser, Tag, TagEnd,
};
use rescribe_format_api::Span;

use crate::options::*;

fn raw_events(text: &str, extensions: Extensions) -> OffsetIter<'_> {
    // An extension that is not compiled in has no types for its constructs.
    let compiled = Extensions::COMPILED;
    let mut options = Options::empty();
    for (option, is_on) in [
        (
            Options::ENABLE_STRIKETHROUGH,
            extensions.strikethrough && compiled.strikethrough,
        ),
        (Options::ENABLE_TABLES, extensions.tables && compiled.tables),
        (
            Options::ENABLE_TASKLISTS,
            extensions.task_lists && compiled.task_lists,
        ),
        (
            Options::ENABLE_FOOTNOTES,
            extensions.footnotes && compiled.footnotes,
        ),
        (
            Options::ENABLE_DEFINITION_LIST,
            extensions.definition_lists && compiled.definition_lists,
        ),
        (Options::ENABLE_MATH, extensions.math && compiled.math),
    ] {
        options.set(option, is_on);
    }
    Parser::new_ext(text, options).into_offset_iter()
}

// ── Front matter ─────────────────────────────────────────────────────────────

#[cfg(feature = "frontmatter")]
pub(crate) struct RawFrontMatter<'a> {
    pub kind: FrontMatterKind,
    pub content: Cow<'a, str>,
    /// End of the closing delimiter, before its line ending.
    pub end: usize,
}

/// Split front matter off the start of the input.
///
/// pulldown-cmark's own metadata option also matches in the middle of a
/// document, where `---` is a thematic break or a setext underline. The rules
/// for what counts as a metadata block are otherwise the same.
#[cfg(feature = "frontmatter")]
pub(crate) fn split_front_matter(
    input: &str,
    extensions: Extensions,
) -> Option<RawFrontMatter<'_>> {
    if !extensions.front_matter {
        return None;
    }
    let (kind, delimiter) = match input.get(..3)? {
        "---" => (FrontMatterKind::Yaml, "---"),
        "+++" => (FrontMatterKind::Toml, "+++"),
        _ => return None,
    };
    let start = input.find('\n')? + 1;
    if !input[3..start].trim().is_empty() {
        return None;
    }
    let mut pos = start;
    for line in input[start..].split_inclusive('\n') {
        let text = line.trim_end_matches(['\n', '\r']).trim_end_matches(' ');
        let closes = text == delimiter || (kind == FrontMatterKind::Yaml && text == "...");
        if pos == start && (closes || text.trim().is_empty()) {
            return None;
        }
        if closes {
            let content = &input[start..pos];
            return Some(RawFrontMatter {
                kind,
                content: if content.contains('\r') {
                    Cow::Owned(content.replace("\r\n", "\n"))
                } else {
                    Cow::Borrowed(content)
                },
                end: pos + text.len(),
            });
        }
        pos += line.len();
    }
    None
}

// ── Link definitions ─────────────────────────────────────────────────────────

fn link_def(label: &str, url: &str, title: Option<&str>, span: Range<usize>) -> LinkDef {
    LinkDef {
        label: label.to_string(),
        url: url.to_string(),
        title: title.filter(|t| !t.is_empty()).map(str::to_string),
        span: Span::new(span.start, span.end),
    }
}

/// The first definition of each label, in source order.
fn first_defs(raw: &OffsetIter<'_>) -> Vec<LinkDef> {
    let mut defs: Vec<_> = raw
        .reference_definitions()
        .iter()
        .map(|(label, def)| link_def(label, &def.dest, def.title.as_deref(), def.span.clone()))
        .collect();
    defs.sort_by_key(|def| def.span.start);
    defs
}

/// Find the definitions in `gap`, a stretch of source without leaf blocks, whose
/// label is defined before them.
///
/// pulldown-cmark drops these without an event, but nothing else, so a gap has
/// only container markers and definitions in it. `blockquotes` is the number of
/// block quotes around it.
fn repeated_defs(
    raw: &OffsetIter<'_>,
    text: &str,
    gap: Range<usize>,
    blockquotes: usize,
    found: &mut VecDeque<LinkDef>,
) {
    let bytes = &text.as_bytes()[..gap.end];
    let find_closing = |from: usize, closing: u8| {
        let mut at = from;
        while let Some(&b) = bytes.get(at) {
            match b {
                b'\\' => at += 1,
                b'[' if closing == b']' => return None,
                _ if b == closing => return Some(at),
                _ => {}
            }
            at += 1;
        }
        None
    };
    let skip = |from: usize, skipped: fn(u8) -> bool| {
        let rest = bytes.get(from..).unwrap_or_default();
        from + rest.iter().take_while(|&&b| skipped(b)).count()
    };
    let is_filler = |b: u8| b.is_ascii_whitespace() || b == b'>';

    let mut at = gap.start;
    while let Some(offset) = bytes
        .get(at..)
        .and_then(|rest| rest.iter().position(|&b| b == b'['))
    {
        let start = at + offset;
        at = start + 1;
        // A checkbox has something else after it.
        let Some(end) = find_closing(at, b']').filter(|end| bytes.get(end + 1) == Some(&b':'))
        else {
            continue;
        };
        let label = text[start + 1..end]
            .split('\n')
            .flat_map(|line| {
                line.trim_start_matches([' ', '\t', '>'])
                    .split_ascii_whitespace()
            })
            .collect::<Vec<_>>()
            .join(" ");
        // Only a footnote definition's label can be unknown.
        let Some(first) = raw.reference_definitions().get(&label) else {
            at = end + 2;
            continue;
        };

        at = skip(end + 2, is_filler);
        at = match bytes.get(at) {
            Some(b'<') => find_closing(at, b'>').map_or(at, |end| end + 1),
            _ => skip(at, |b| !b.is_ascii_whitespace()),
        };
        let title = skip(at, is_filler);
        let closing = match bytes.get(title) {
            Some(&b @ (b'"' | b'\'')) => Some(b),
            Some(b'(') => Some(b')'),
            _ => None,
        };
        if let Some(closing) = closing
            && let Some(end) = find_closing(title + 1, closing)
        {
            at = end + 1;
        }
        if first.span.start >= start {
            continue;
        }

        let source = without_prefixes(&text[start..at], blockquotes);
        let parser = Parser::new(&source);
        if let Some((label, def)) = parser.reference_definitions().iter().next() {
            found.push_back(link_def(label, &def.dest, def.title.as_deref(), start..at));
        }
    }
}

/// Remove the container markers and indentation from all lines but the first.
fn without_prefixes(source: &str, blockquotes: usize) -> Cow<'_, str> {
    if !source.contains('\n') {
        return Cow::Borrowed(source);
    }
    let mut out = String::with_capacity(source.len());
    for (i, line) in source.split('\n').enumerate() {
        if i == 0 {
            out.push_str(line);
            continue;
        }
        let mut line = line.trim_start_matches([' ', '\t']);
        for _ in 0..blockquotes {
            let Some(rest) = line.strip_prefix('>') else {
                break;
            };
            line = rest.trim_start_matches([' ', '\t']);
        }
        out.push('\n');
        out.push_str(line);
    }
    Cow::Owned(out)
}

// ── Source details ───────────────────────────────────────────────────────────

fn byte(text: &str, at: usize) -> u8 {
    text.as_bytes().get(at).copied().unwrap_or(0)
}

/// Where the marker of a list, item or definition is.
///
/// pulldown-cmark's start is the marker's, less the columns of indentation
/// before it. A tab is one byte but up to four columns, so with tabs that can be
/// on the previous line, or before a `>`.
fn marker_start(text: &str, start: usize) -> usize {
    let rest = text.as_bytes().get(start..).unwrap_or_default();
    let skipped = |b: &&u8| b.is_ascii_whitespace() || **b == b'>';
    start + rest.iter().take_while(skipped).count()
}

/// The kind of the list whose first marker is at `start`.
pub(crate) fn list_kind(text: &str, start: usize, first: Option<u64>) -> ListKind {
    match first {
        Some(first) => ListKind::Ordered {
            start: first,
            marker: match byte(text, start + digits(text, start).len()) {
                b')' => OrderedMarker::Paren,
                _ => OrderedMarker::Period,
            },
        },
        None => ListKind::Unordered {
            marker: match byte(text, start) {
                b'*' => '*',
                b'+' => '+',
                _ => '-',
            },
        },
    }
}

/// The digits of the ordered list marker at `start`.
fn digits(text: &str, start: usize) -> &str {
    let rest = text.get(start..).unwrap_or_default();
    &rest[..rest.bytes().take_while(u8::is_ascii_digit).count()]
}

/// The number of the item whose marker is at `start`.
pub(crate) fn item_number(text: &str, start: usize) -> Option<ItemNumber> {
    let digits = digits(text, start);
    Some(ItemNumber {
        value: digits.parse().ok()?,
        digits: digits.len().try_into().ok()?,
    })
}

/// A setext heading has at least two lines.
pub(crate) fn heading_style(text: &str, range: Range<usize>) -> HeadingStyle {
    let source = text.get(range).unwrap_or_default();
    if source.trim_end().contains('\n') {
        HeadingStyle::Setext
    } else {
        HeadingStyle::Atx
    }
}

/// The style of a code block, and its info string if it has one.
pub(crate) fn code_block<'a>(
    text: &str,
    start: usize,
    kind: CodeBlockKind<'a>,
) -> (CodeBlockStyle, Option<Cow<'a, str>>) {
    match kind {
        CodeBlockKind::Indented => (CodeBlockStyle::Indented, None),
        CodeBlockKind::Fenced(info) => (
            match byte(text, start) {
                b'~' => CodeBlockStyle::Tildes,
                _ => CodeBlockStyle::Backticks,
            },
            Some(info).filter(|i| !i.trim().is_empty()).map(Cow::from),
        ),
    }
}

pub(crate) fn thematic_break_marker(text: &str, start: usize) -> ThematicBreakMarker {
    match byte(text, start) {
        b'*' => ThematicBreakMarker::Asterisk,
        b'_' => ThematicBreakMarker::Underscore,
        _ => ThematicBreakMarker::Hyphen,
    }
}

pub(crate) fn emphasis_marker(text: &str, start: usize) -> EmphasisMarker {
    match byte(text, start) {
        b'_' => EmphasisMarker::Underscore,
        _ => EmphasisMarker::Asterisk,
    }
}

#[cfg(feature = "strikethrough")]
pub(crate) fn strikethrough_marker(text: &str, start: usize) -> StrikethroughMarker {
    match byte(text, start + 1) {
        b'~' => StrikethroughMarker::Double,
        _ => StrikethroughMarker::Single,
    }
}

pub(crate) fn hard_break_style(text: &str, start: usize) -> HardBreakStyle {
    match byte(text, start) {
        b'\\' => HardBreakStyle::Backslash,
        _ => HardBreakStyle::Spaces,
    }
}

#[cfg(feature = "tables")]
pub(crate) fn column_alignment(a: &pulldown_cmark::Alignment) -> ColumnAlignment {
    match a {
        pulldown_cmark::Alignment::None => ColumnAlignment::None,
        pulldown_cmark::Alignment::Left => ColumnAlignment::Left,
        pulldown_cmark::Alignment::Center => ColumnAlignment::Center,
        pulldown_cmark::Alignment::Right => ColumnAlignment::Right,
    }
}

/// The parts of a link or image tag.
pub(crate) struct Target<'a> {
    pub url: Cow<'a, str>,
    pub title: Option<Cow<'a, str>>,
    pub kind: LinkKind<Cow<'a, str>>,
}

pub(crate) fn target<'a>(
    link_type: LinkType,
    url: CowStr<'a>,
    title: CowStr<'a>,
    label: CowStr<'a>,
) -> Target<'a> {
    Target {
        // pulldown-cmark leaves it to the renderer to add the scheme.
        url: if link_type == LinkType::Email && !url.starts_with("mailto:") {
            Cow::Owned(format!("mailto:{url}"))
        } else {
            url.into()
        },
        title: Some(title).filter(|t| !t.is_empty()).map(Cow::from),
        kind: match link_type {
            LinkType::Reference | LinkType::ReferenceUnknown => LinkKind::Full {
                label: label.into(),
            },
            LinkType::Collapsed | LinkType::CollapsedUnknown => LinkKind::Collapsed {
                label: label.into(),
            },
            LinkType::Shortcut | LinkType::ShortcutUnknown => LinkKind::Shortcut {
                label: label.into(),
            },
            LinkType::Autolink | LinkType::Email => LinkKind::Autolink,
            LinkType::Inline | LinkType::WikiLink { .. } => LinkKind::Inline,
        },
    }
}

// ── Reading in order ─────────────────────────────────────────────────────────

pub(crate) enum Piece<'a> {
    Event(Event<'a>, Range<usize>),
    LinkDef(LinkDef),
}

/// pulldown-cmark's events, with the link definitions put where they were.
///
/// A definition can be all that keeps two blocks apart, or a paragraph from
/// being an HTML block, so writing it elsewhere can change the document.
/// One after the last block of a definition list's definition goes before the
/// next block instead, as the AST has no spans that would tell which definition
/// of a term it is in.
pub(crate) struct Source<'a> {
    pub text: &'a str,
    raw: OffsetIter<'a>,
    first_defs: Peekable<IntoIter<LinkDef>>,
    /// Those found up to `scanned`.
    repeated_defs: VecDeque<LinkDef>,
    /// Everything before this has been searched for repeated definitions, or is a
    /// leaf block.
    scanned: usize,
    /// The next event, if a definition was found to come before it.
    pending: Option<(Event<'a>, Range<usize>)>,
    nesting: Nesting,
}

impl<'a> Source<'a> {
    pub fn new(text: &'a str, extensions: Extensions) -> Self {
        let raw = raw_events(text, extensions);
        Source {
            text,
            first_defs: first_defs(&raw).into_iter().peekable(),
            repeated_defs: VecDeque::new(),
            scanned: 0,
            raw,
            pending: None,
            nesting: Nesting::default(),
        }
    }

    /// Search the source for repeated definitions up to `at`.
    fn scan(&mut self, at: usize) {
        let from = self.scanned.max(self.nesting.tight_paragraph_end());
        if from < at && self.raw.reference_definitions().iter().next().is_some() {
            repeated_defs(
                &self.raw,
                self.text,
                from..at,
                self.nesting.blockquotes,
                &mut self.repeated_defs,
            );
        }
        self.scanned = from.max(at);
    }

    /// The next link definition, if it is before `limit`.
    fn next_def(&mut self, limit: usize) -> Option<LinkDef> {
        let first = self.first_defs.peek().map(|def| def.span.start);
        let repeated = self.repeated_defs.front().map(|def| def.span.start);
        match (first, repeated) {
            (first, Some(repeated))
                if repeated < limit && first.is_none_or(|first| repeated < first) =>
            {
                self.repeated_defs.pop_front()
            }
            (Some(first), _) if first < limit => self.first_defs.next(),
            _ => None,
        }
    }
}

impl<'a> Iterator for Source<'a> {
    type Item = (Step, Piece<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        let next = self.pending.take().or_else(|| {
            let (event, mut range) = self.raw.next()?;
            if let Event::Start(Tag::List(_) | Tag::Item | Tag::DefinitionListDefinition) = event {
                range.start = marker_start(self.text, range.start);
            }
            Some((event, range))
        });
        let limit = match &next {
            Some((event, range)) => {
                let at = self.nesting.no_leaf_until(event, range);
                if let Some(at) = at {
                    self.scan(at);
                }
                at.filter(|_| self.nesting.takes_blocks())
            }
            None => {
                self.scan(self.text.len());
                Some(usize::MAX)
            }
        };
        if let Some(limit) = limit
            && let Some(def) = self.next_def(limit)
        {
            self.pending = next;
            let step = self.nesting.link_def(self.text, def.span);
            self.scanned = self.scanned.max(step.ends_paragraph.unwrap_or(0));
            return Some((step, Piece::LinkDef(def)));
        }
        let (event, range) = next?;
        if is_leaf_end(&event) {
            self.scanned = self.scanned.max(range.end);
        }
        let step = self.nesting.step(self.text, &event, &range);
        self.scanned = self.scanned.max(step.ends_paragraph.unwrap_or(0));
        Some((step, Piece::Event(event, range)))
    }
}

fn is_leaf_end(event: &Event<'_>) -> bool {
    matches!(
        event,
        Event::Rule
            | Event::End(
                TagEnd::Paragraph
                    | TagEnd::Heading(_)
                    | TagEnd::CodeBlock
                    | TagEnd::HtmlBlock
                    | TagEnd::Table
                    | TagEnd::DefinitionListTitle
            )
    )
}

// ── Block nesting ────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum LevelKind {
    List,
    DefinitionList,
    /// A list item or definition body.
    Item,
    Blockquote,
    /// The paragraph pulldown-cmark leaves out of tight items.
    TightParagraph,
    Other,
}

impl LevelKind {
    fn is_list(self) -> bool {
        matches!(self, LevelKind::List | LevelKind::DefinitionList)
    }
}

struct Level {
    kind: LevelKind,
    /// For lists, whether the list is tight, once known.
    tight: Option<bool>,
}

/// What an event implies beyond itself.
#[derive(Default)]
pub(crate) struct Step {
    /// A tight item's paragraph ends before this event, at this offset.
    pub ends_paragraph: Option<usize>,
    /// A tight item's paragraph starts before this event.
    pub starts_paragraph: bool,
    /// The tightness of the innermost open list became known. Reported once per
    /// list, at its end tag at the latest.
    pub tight: Option<bool>,
}

/// Tracks open blocks to restore the paragraphs pulldown-cmark omits from tight
/// items, and to find out which lists are tight, which it does not report.
///
/// Its treatment of an item's direct paragraphs settles the question. A list
/// without any (`- # a`) is loose if a blank line separates two of its parts.
#[derive(Default)]
struct Nesting {
    levels: Vec<Level>,
    blockquotes: usize,
    /// End of the last inline event; where a tight item's paragraph ends.
    inline_end: usize,
    /// End of the last leaf block or link definition, or start of the last
    /// container if later. Blank lines from here on belong to no block.
    gap_start: usize,
}

impl Nesting {
    /// If `event` starts a block or ends a container, where it does so: no leaf
    /// block is between the last one and there.
    fn no_leaf_until(&self, event: &Event<'_>, range: &Range<usize>) -> Option<usize> {
        match event {
            Event::End(TagEnd::Item | TagEnd::BlockQuote(_) | TagEnd::FootnoteDefinition) => {
                Some(range.end)
            }
            Event::TaskListMarker(_)
            | Event::Html(_)
            | Event::End(_)
            | Event::Start(Tag::TableHead | Tag::TableRow | Tag::TableCell) => None,
            _ if is_inline(event) => {
                let level = self.levels.last()?.kind;
                (level == LevelKind::Item).then_some(range.start)
            }
            _ => Some(range.start),
        }
    }

    /// Whether blocks, and so link definitions, can be directly in the innermost
    /// level.
    fn takes_blocks(&self) -> bool {
        self.levels.last().is_none_or(|l| !l.kind.is_list())
    }

    /// The end of the tight item's paragraph that the last inline event was in,
    /// or 0 if it is not open.
    fn tight_paragraph_end(&self) -> usize {
        match self.levels.last() {
            Some(l) if l.kind == LevelKind::TightParagraph => self.inline_end,
            _ => 0,
        }
    }

    fn link_def(&mut self, text: &str, span: Span) -> Step {
        let step = Step {
            ends_paragraph: self.end_tight_paragraph(),
            tight: self.start_block(text, span.start, false),
            ..Step::default()
        };
        self.gap_start = self.gap_start.max(span.end);
        step
    }

    fn step(&mut self, text: &str, event: &Event<'_>, range: &Range<usize>) -> Step {
        let mut step = Step::default();
        match event {
            Event::TaskListMarker(_) | Event::Html(_) => return step,
            _ if is_inline(event) => {
                self.inline_end = range.end;
                if self
                    .levels
                    .last()
                    .is_some_and(|l| l.kind == LevelKind::Item)
                {
                    step.tight = self.resolve(true);
                    step.starts_paragraph = true;
                    self.push(LevelKind::TightParagraph);
                }
                return step;
            }
            _ => {}
        }

        step.ends_paragraph = self.end_tight_paragraph();
        if let Event::End(_) = event {
            if let Some(level) = self.levels.pop() {
                if level.kind == LevelKind::Blockquote {
                    self.blockquotes -= 1;
                }
                if level.kind.is_list() && level.tight.is_none() {
                    step.tight = Some(true);
                }
            }
        } else {
            let is_paragraph = matches!(event, Event::Start(Tag::Paragraph));
            // Blank lines between a definition list's groups mean nothing.
            if let Event::Start(Tag::DefinitionListTitle) = event {
                self.gap_start = range.start;
            }
            step.tight = self.start_block(text, range.start, is_paragraph);
        }
        if is_leaf_end(event) {
            self.gap_start = range.end;
        }

        if let Event::Start(tag) = event {
            let kind = match tag {
                Tag::List(_) => LevelKind::List,
                Tag::DefinitionList => LevelKind::DefinitionList,
                Tag::Item | Tag::DefinitionListDefinition => LevelKind::Item,
                Tag::BlockQuote(_) => {
                    self.blockquotes += 1;
                    LevelKind::Blockquote
                }
                _ => LevelKind::Other,
            };
            self.push(kind);
        }
        step
    }

    fn end_tight_paragraph(&mut self) -> Option<usize> {
        self.levels
            .pop_if(|l| l.kind == LevelKind::TightParagraph)?;
        self.gap_start = self.inline_end;
        Some(self.inline_end)
    }

    /// The tightness of the innermost list, if this block settles it.
    fn start_block(&mut self, text: &str, at: usize, is_paragraph: bool) -> Option<bool> {
        let blank = has_blank_line(text, self.gap_start..at, self.blockquotes);
        self.gap_start = self.gap_start.max(at);
        let loose = match self.levels.last()?.kind {
            // Tight items' paragraphs have no events.
            LevelKind::Item => blank || is_paragraph,
            LevelKind::List | LevelKind::DefinitionList => blank,
            _ => false,
        };
        if loose { self.resolve(false) } else { None }
    }

    fn push(&mut self, kind: LevelKind) {
        self.levels.push(Level { kind, tight: None });
    }

    /// Settle the list that is, or directly contains, the innermost level.
    fn resolve(&mut self, tight: bool) -> Option<bool> {
        let list = self
            .levels
            .iter_mut()
            .rev()
            .take(2)
            .find(|l| l.kind.is_list())?;
        if list.tight.is_some() {
            return None;
        }
        list.tight = Some(tight);
        list.tight
    }
}

fn is_inline(event: &Event<'_>) -> bool {
    matches!(
        event,
        Event::Text(_)
            | Event::Code(_)
            | Event::InlineHtml(_)
            | Event::InlineMath(_)
            | Event::DisplayMath(_)
            | Event::FootnoteReference(_)
            | Event::SoftBreak
            | Event::HardBreak
            | Event::Start(
                Tag::Emphasis
                    | Tag::Strong
                    | Tag::Strikethrough
                    | Tag::Superscript
                    | Tag::Subscript
                    | Tag::Link { .. }
                    | Tag::Image { .. }
            )
            | Event::End(
                TagEnd::Emphasis
                    | TagEnd::Strong
                    | TagEnd::Strikethrough
                    | TagEnd::Superscript
                    | TagEnd::Subscript
                    | TagEnd::Link
                    | TagEnd::Image
            )
    )
}

/// Whether `gap` has a whole blank line, not counting those that belong to a
/// block quote deeper than the `blockquotes` that are open.
fn has_blank_line(text: &str, gap: Range<usize>, blockquotes: usize) -> bool {
    let bytes = text.as_bytes();
    let Some(source) = bytes.get(gap.clone()) else {
        return false;
    };
    // Checked first to stay linear when many containers open on one line.
    if !source.contains(&b'\n') {
        return false;
    }
    let is_filler = |b: &u8| b.is_ascii_whitespace() || *b == b'>';
    let mut blank = bytes[..gap.start]
        .iter()
        .rev()
        .take_while(|&&b| b != b'\n')
        .all(is_filler);
    let mut markers = 0;
    for b in source {
        match b {
            b'\n' => {
                if blank && markers <= blockquotes {
                    return true;
                }
                blank = true;
                markers = 0;
            }
            b'>' => markers += 1,
            _ if is_filler(b) => {}
            _ => blank = false,
        }
    }
    false
}
