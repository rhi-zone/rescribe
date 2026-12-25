//! The streaming writer, and `emit()` on top of it.
//!
//! Output reaches the sink at the end of each leaf block. What stays buffered
//! is the current leaf, a table until its column widths are known, and the
//! first line of a construct such as `:name: - item`, whose layout depends on
//! whether the item continues on another line.
//!
//! ```
//! use rst_fmt::{EventKind, Tag, TagEnd, Writer};
//!
//! let mut w = Writer::new(Vec::new());
//! w.write_event(EventKind::Start(Tag::Paragraph));
//! w.write_event(EventKind::Text("Hello".into()));
//! w.write_event(EventKind::End(TagEnd::Paragraph));
//! assert_eq!(w.finish(), b"Hello\n");
//! ```

use crate::ast::*;
use crate::block::{
    Explicit, Start, attribution_dash, classify, enumerator_text, explicit, rule,
    takes_no_argument, takes_uri,
};
use crate::events::{Event, EventKind, Tag, TagEnd, walk};
use crate::inline::{can_end_before, can_start_after, fits_raw_role, is_scheme, matching_quote};
use crate::sink::EventSink;
use crate::table::{char_width, str_width};
use std::io::Write;

/// Heading adornments by level, for headings that do not name one.
const ADORNMENTS: [char; 10] = ['=', '-', '~', '^', '"', '\'', '`', '#', '*', '+'];

/// What a sibling is preceded by, as far as it affects the sibling's layout.
#[derive(Clone, Copy, PartialEq)]
enum Last {
    None,
    Paragraph,
    /// With the ordinal of the next item, and whether the last item was empty.
    List(ListMarker, i64, bool),
    Definitions,
    Fields,
    Options,
    Quote,
    /// A quote with an attribution, and its indentation, which the next quote
    /// has to share.
    EndedQuote(usize),
    Attribution,
    /// Would take a following block quote as its own content.
    Absorbing,
    Other,
}

struct Frame {
    tag: TagEnd,
    /// Values of the parent to restore.
    indent: usize,
    same_line: usize,
    last: Last,
    count: usize,
    list: Option<(ListMarker, i64)>,
    /// List only: whether the last item was a single paragraph, or empty.
    item_simple: bool,
    item_empty: bool,
    /// Lines at the frame's indentation were written before its children.
    based: bool,
}

/// The body of a construct whose first line shares the line of its marker.
struct SameLine {
    /// Offset in `out` right after the marker and its space.
    pos: usize,
    indent: usize,
    /// The body begins with a construct of its own. A parser aligns the marker
    /// line with the lines below it, so once a deeper line follows, the body has
    /// to start on a new line to keep its structure.
    inner: bool,
    /// Whether moving the body needs a blank line.
    blank: bool,
}

#[derive(Default)]
struct Layout {
    frames: Vec<Frame>,
    indent: usize,
    /// The output ends with a marker and a space; the next block goes there.
    fresh: bool,
    /// The next block follows without a blank line.
    tight: bool,
    started: bool,
    same_line: Vec<SameLine>,
    is_cell: bool,
    /// For the outermost level, which has no frame.
    root_last: Option<Last>,
    root_count: usize,
}

struct CellBuf {
    lines: Vec<String>,
    colspan: usize,
    rowspan: usize,
}

struct TableBuf {
    out: String,
    layout: Layout,
    rows: Vec<(bool, Vec<CellBuf>)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Paragraph,
    Attribution,
    Heading(char, bool),
    /// A heading where none is allowed.
    Rubric,
    Term,
    FieldName,
    Line,
    Title,
    ParsedLiteral,
}

/// The run of inline content being written.
struct Text {
    mode: Mode,
    mark: usize,
    /// Where the current line's text begins.
    line_start: usize,
    /// Set right after an end-string, which the next character must not extend
    /// or invalidate.
    after_markup: bool,
    /// A character that would undo the start-string just written.
    guard: Option<char>,
    open: Option<Markup>,
    /// Depth inside `open`. Inner markup is dropped, since it cannot nest.
    depth: usize,
}

struct Markup {
    /// Offset before the start-string, and after it.
    start: usize,
    content: usize,
    close: String,
    /// Written instead when there is no content.
    fallback: String,
    in_link: bool,
    verbatim: bool,
}

/// Writes events as reStructuredText.
pub struct Writer<W: Write> {
    sink: W,
    out: String,
    layout: Layout,
    text: Option<Text>,
    tables: Vec<TableBuf>,
    /// Options of a directive whose marker line is not finished.
    options: Option<Vec<(String, String)>>,
    /// The definition term line is not finished.
    term_open: bool,
    /// The next directive belongs to a substitution definition.
    substitution: bool,
}

fn spaces(out: &mut String, n: usize) {
    out.extend(std::iter::repeat_n(' ', n));
}

fn odd_backslashes(s: &str) -> bool {
    s.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1
}

fn escape_name(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if "\\`|<>*".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Encode the argument of an image or figure.
fn escape_uri(s: &str) -> String {
    s.replace('\\', "\\\\").replace(' ', "\\ ")
}

/// Encode the URL of a target or embedded in a reference.
pub(crate) fn escape_url(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.char_indices() {
        if "\\`<>".contains(c) || c == ' ' || (c == '_' && i + 1 == s.len()) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Whether `s` between double backquotes reads back as itself.
fn is_plain_literal(s: &str) -> bool {
    let closes_early = (1..s.len()).any(|i| {
        s.as_bytes()[i..].starts_with(b"``")
            && !s[..i].ends_with(char::is_whitespace)
            && can_end_before(s[i + 2..].chars().next().or(Some('`')))
    });
    !s.is_empty()
        && !s.contains('\n')
        && !s.starts_with(char::is_whitespace)
        && !s.ends_with(char::is_whitespace)
        && !closes_early
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            out: String::new(),
            layout: Layout::default(),
            text: None,
            tables: Vec::new(),
            options: None,
            term_open: false,
            substitution: false,
        }
    }

    /// Write any output still held back and return the sink.
    pub fn finish(mut self) -> W {
        self.finish_head();
        self.finish_term();
        let _ = self.sink.write_all(self.out.as_bytes());
        let _ = self.sink.flush();
        self.sink
    }

    /// Write an event; its span is not used.
    pub fn write_event<'e>(&mut self, event: impl Into<Event<'e>>) {
        self.write(event.into().kind);
    }

    fn write(&mut self, event: EventKind<'_>) {
        if self.text.is_none() {
            if !matches!(event, EventKind::Start(Tag::DirectiveTitle)) {
                self.finish_head();
            }
            if !matches!(event, EventKind::Start(Tag::Classifier)) {
                self.finish_term();
            }
        }
        match event {
            EventKind::Start(tag) => self.start(tag),
            EventKind::End(tag) => self.end(tag),
            EventKind::HorizontalRule { marker } => {
                self.open_block(Last::Other, false);
                self.out.extend(std::iter::repeat_n(marker, 4));
                self.out.push('\n');
            }
            EventKind::LiteralBlock { kind, content } => self.literal_block(kind, &content),
            EventKind::LiteralDirective { head, content } => {
                self.literal_directive(&head, &content)
            }
            EventKind::Target {
                name,
                url,
                indirect,
            } => self.target(&name, &url, indirect),
            EventKind::Comment(content) => self.comment(&content),
            EventKind::Text(s) => self.write_text(&s),
            EventKind::SoftBreak => self.soft_break(),
            EventKind::Code(s) => self.code(&s),
            EventKind::RawRole { role, content } => {
                if !fits_raw_role(&content) {
                    self.code(&content);
                } else if role.is_empty() {
                    self.atom(&format!("`{content}`"), &content);
                } else {
                    self.atom(&format!(":{role}:`{content}`"), &content);
                }
            }
            EventKind::FootnoteRef { label } | EventKind::CitationRef { label } => {
                self.atom(&format!("[{label}]_"), &label);
            }
            EventKind::SubstitutionRef { name, reference } => {
                let suffix = match reference {
                    None => "",
                    Some(RefKind::Anonymous) => "__",
                    Some(_) => "_",
                };
                self.atom(&format!("|{}|{suffix}", escape_name(&name)), &name);
            }
            EventKind::InlineTarget(name) => {
                self.atom(&format!("_`{}`", escape_name(&name)), &name);
            }
        }
        let settled = self.text.is_none()
            && self.options.is_none()
            && !self.term_open
            && !self.layout.fresh
            && self.layout.same_line.is_empty()
            && self.tables.is_empty();
        if settled && !self.out.is_empty() {
            let _ = self.sink.write_all(self.out.as_bytes());
            self.out.clear();
        }
    }

    fn code(&mut self, s: &str) {
        if is_plain_literal(s) {
            self.atom(&format!("``{s}``"), s);
        } else if !s.is_empty() {
            let opened = self.ensure_text();
            self.open_markup(":literal:`", "`".into(), String::new(), false);
            self.write_text(s);
            self.close_markup();
            if opened {
                self.finish_text();
            }
        }
    }

    // ── Layout ──────────────────────────────────────────────────────────────

    fn last(&self) -> Last {
        match self.layout.frames.last() {
            Some(f) => f.last,
            None => self.layout.root_last.unwrap_or(Last::None),
        }
    }

    fn set_last(&mut self, last: Last) {
        match self.layout.frames.last_mut() {
            Some(f) => f.last = last,
            None => self.layout.root_last = Some(last),
        }
    }

    fn count(&self) -> usize {
        match self.layout.frames.last() {
            Some(f) => f.count,
            None => self.layout.root_count,
        }
    }

    fn count_child(&mut self) {
        match self.layout.frames.last_mut() {
            Some(f) => f.count += 1,
            None => self.layout.root_count += 1,
        }
    }

    fn push_frame(&mut self, tag: TagEnd, indent: usize) {
        self.layout.frames.push(Frame {
            tag,
            indent: self.layout.indent,
            same_line: self.layout.same_line.len(),
            last: Last::None,
            count: 0,
            list: None,
            item_simple: false,
            item_empty: false,
            based: false,
        });
        self.layout.indent += indent;
    }

    fn pop_frame(&mut self) -> Option<Frame> {
        let f = self.layout.frames.pop()?;
        self.layout.indent = f.indent;
        self.layout.same_line.truncate(f.same_line);
        Some(f)
    }

    /// Indent a new line. `out` must end with a line ending.
    fn indent_line(&mut self, indent: usize) {
        let entries = std::mem::take(&mut self.layout.same_line);
        let mut moved = 0;
        for e in entries.iter().rev() {
            if e.inner && indent > e.indent {
                let mut gap = String::from(if e.blank { "\n\n" } else { "\n" });
                spaces(&mut gap, e.indent);
                self.out.replace_range(e.pos - 1..e.pos, &gap);
                moved += gap.len() - 1;
            }
        }
        if let Some(text) = &mut self.text {
            text.mark += moved;
            text.line_start += moved;
            if let Some(m) = &mut text.open {
                m.start += moved;
                m.content += moved;
            }
        }
        spaces(&mut self.out, indent);
    }

    /// Move to where the next block starts.
    fn position(&mut self) {
        if std::mem::take(&mut self.layout.fresh) {
            self.layout.started = true;
            return;
        }
        let tight = std::mem::take(&mut self.layout.tight);
        if self.layout.started && !tight {
            self.out.push('\n');
        }
        self.layout.started = true;
        self.indent_line(self.layout.indent);
    }

    /// Whether a block described by `this` would merge with or be swallowed by
    /// what precedes it.
    fn needs_separator(&self, this: Last) -> bool {
        use ListMarker::{Bullet, Enumerated};
        let last = self.last();
        match (last, this) {
            (Last::List(Bullet(a), ..), Last::List(Bullet(b), ..)) => a == b,
            (
                Last::List(
                    Enumerated {
                        style: s1,
                        format: f1,
                        ..
                    },
                    next,
                    _,
                ),
                Last::List(
                    Enumerated {
                        style: s2,
                        format: f2,
                        start,
                    },
                    ..,
                ),
            ) => f1 == f2 && (s2 == EnumStyle::Auto || (start == next && s1 == s2)),
            (Last::Definitions, Last::Definitions)
            | (Last::Fields, Last::Fields)
            | (Last::Options, Last::Options) => true,
            (
                Last::Quote
                | Last::Absorbing
                | Last::Definitions
                | Last::Fields
                | Last::Options
                | Last::List(_, _, true),
                Last::Quote,
            ) => true,
            _ => false,
        }
    }

    fn mark_inner(&mut self) {
        if self.layout.fresh
            && let Some(e) = self.layout.same_line.last_mut()
            && e.pos == self.out.len()
        {
            e.inner = true;
        }
    }

    fn separate(&mut self, this: Last) {
        if self.needs_separator(this) {
            self.mark_inner();
            self.position();
            self.out.push_str("..\n");
        }
    }

    /// Start a block. `flows` tells that it can share a marker's line and
    /// continue below it at the same column.
    fn open_block(&mut self, this: Last, flows: bool) {
        self.separate(this);
        if !flows {
            self.mark_inner();
        }
        self.position();
        self.count_child();
        self.set_last(this);
    }

    /// The marker of a construct has been written; its body starts on the same
    /// line, and continues at `indent` more columns.
    fn open_body(&mut self, tag: TagEnd, indent: usize, blank: bool) {
        self.push_frame(tag, indent);
        self.expect_body(blank);
    }

    fn expect_body(&mut self, blank: bool) {
        self.layout.fresh = true;
        self.layout.same_line.push(SameLine {
            pos: self.out.len(),
            indent: self.layout.indent,
            inner: false,
            blank,
        });
    }

    /// Leave the rest of a marker's line empty.
    fn end_marker_line(&mut self) {
        if std::mem::take(&mut self.layout.fresh) {
            let pos = self.out.len();
            self.layout.same_line.retain(|e| e.pos != pos);
            self.out.truncate(self.out.trim_end_matches(' ').len());
            self.out.push('\n');
            self.layout.started = true;
        }
    }

    /// The least indented line of a body shows how far it is indented. If it has
    /// only a block quote, add an empty comment as that line.
    fn show_indent(&mut self) {
        let is_shown = match self.layout.frames.last() {
            Some(f) => f.based,
            None => !self.layout.is_cell,
        };
        if !is_shown
            && self.count() == 1
            && matches!(self.last(), Last::Quote | Last::EndedQuote(_))
        {
            self.position();
            self.out.push_str("..\n");
        }
    }

    /// End a body that may have stayed empty.
    fn close_body(&mut self) -> Option<Frame> {
        self.end_marker_line();
        self.show_indent();
        self.pop_frame()
    }

    fn lines(&mut self, content: &str, indent: usize) {
        for line in content.split('\n') {
            if !line.trim().is_empty() {
                self.indent_line(indent);
                self.out.push_str(line);
            }
            self.out.push('\n');
        }
    }

    // ── Elements ────────────────────────────────────────────────────────────

    fn start(&mut self, tag: Tag<'_>) {
        let at_top_level = self.layout.frames.is_empty() && !self.layout.is_cell;
        match tag {
            Tag::Paragraph => {
                self.open_block(Last::Paragraph, true);
                self.begin_text(Mode::Paragraph);
            }
            Tag::Attribution => {
                self.open_block(Last::Attribution, false);
                self.out.push_str("-- ");
                self.begin_text(Mode::Attribution);
            }
            Tag::Heading { level, adornment } if at_top_level => {
                self.open_block(Last::Other, false);
                let a = adornment.unwrap_or(Adornment {
                    marker: ADORNMENTS[(level.clamp(1, 10) - 1) as usize],
                    overline: false,
                });
                self.begin_text(Mode::Heading(a.marker, a.overline));
            }
            Tag::Heading { .. } => {
                self.open_block(Last::Absorbing, false);
                self.out.push_str(".. rubric:: ");
                self.begin_text(Mode::Rubric);
            }
            Tag::Blockquote => {
                self.separate(Last::Quote);
                self.end_marker_line();
                let indent = match self.last() {
                    // Less than any item's content column, so that the quote does
                    // not become part of the last item.
                    Last::List(..) => 1,
                    Last::EndedQuote(indent) => indent,
                    _ => 4,
                };
                self.count_child();
                self.set_last(Last::Quote);
                self.push_frame(TagEnd::Blockquote, indent);
            }
            Tag::List { marker } => {
                let start = match marker {
                    ListMarker::Bullet(_) => 1,
                    ListMarker::Enumerated { start, .. } => start,
                };
                self.open_block(Last::List(marker, start, false), false);
                self.push_frame(TagEnd::List, 0);
                if let Some(f) = self.layout.frames.last_mut() {
                    f.list = Some((marker, start));
                }
            }
            Tag::ListItem => {
                self.next_item();
                let list = self.layout.frames.last_mut().and_then(|f| f.list.as_mut());
                let marker = match list {
                    Some((ListMarker::Bullet(c), _)) => c.to_string(),
                    Some((ListMarker::Enumerated { style, format, .. }, n)) => {
                        let text = enumerator_text(*style, *n).unwrap_or_else(|| "#".into());
                        *n = n.saturating_add(1);
                        match format {
                            EnumFormat::Period => format!("{text}."),
                            EnumFormat::Parens => format!("({text})"),
                            EnumFormat::RightParen => format!("{text})"),
                        }
                    }
                    None => "-".into(),
                };
                self.out.push_str(&marker);
                self.out.push(' ');
                self.push_frame(TagEnd::ListItem, marker.chars().count() + 1);
                self.layout.fresh = true;
            }
            Tag::DefinitionList => {
                self.open_block(Last::Definitions, false);
                self.push_frame(TagEnd::DefinitionList, 0);
            }
            Tag::DefinitionItem => {
                self.next_item();
                self.push_frame(TagEnd::DefinitionItem, 4);
            }
            Tag::DefinitionTerm => self.begin_text(Mode::Term),
            Tag::Classifier => {
                self.term_open = false;
                self.out.push_str(" : ");
                self.begin_text(Mode::Term);
            }
            Tag::FieldList => {
                self.open_block(Last::Fields, false);
                self.push_frame(TagEnd::FieldList, 0);
            }
            Tag::Field => {
                self.next_item();
                self.push_frame(TagEnd::Field, 4);
                self.out.push(':');
            }
            Tag::FieldName => self.begin_text(Mode::FieldName),
            Tag::OptionList => {
                self.open_block(Last::Options, false);
                self.push_frame(TagEnd::OptionList, 0);
            }
            Tag::OptionItem { options } => {
                self.next_item();
                self.out.push_str(&options.join(", "));
                self.out.push_str("  ");
                self.open_body(TagEnd::OptionItem, 4, false);
            }
            Tag::LineBlock => {
                self.open_block(Last::Other, true);
                self.push_frame(TagEnd::LineBlock, 0);
            }
            Tag::Line { indent } => {
                if self.count() > 0 {
                    self.indent_line(self.layout.indent);
                }
                self.count_child();
                self.out.push_str("| ");
                spaces(&mut self.out, indent);
                self.begin_text(Mode::Line);
            }
            Tag::Table => {
                self.open_block(Last::Other, true);
                self.tables.push(TableBuf {
                    out: std::mem::take(&mut self.out),
                    layout: std::mem::take(&mut self.layout),
                    rows: Vec::new(),
                });
            }
            Tag::TableRow { is_header } => {
                if let Some(t) = self.tables.last_mut() {
                    t.rows.push((is_header, Vec::new()));
                }
            }
            Tag::TableCell { colspan, rowspan } => {
                if let Some((_, cells)) = self.tables.last_mut().and_then(|t| t.rows.last_mut()) {
                    cells.push(CellBuf {
                        lines: Vec::new(),
                        // The limit HTML sets, as the size may come from another format.
                        colspan: colspan.clamp(1, 1000),
                        rowspan: rowspan.max(1),
                    });
                }
                self.layout = Layout {
                    is_cell: true,
                    ..Layout::default()
                };
            }
            Tag::FootnoteDef { label } | Tag::CitationDef { label } => {
                self.open_block(Last::Absorbing, false);
                self.out.push_str(&format!(".. [{label}] "));
                self.open_body(TagEnd::FootnoteDef, 3, false);
            }
            Tag::SubstitutionDef { name } => {
                self.open_block(Last::Absorbing, false);
                self.out.push_str(&format!(".. |{}| ", escape_name(&name)));
                self.push_frame(TagEnd::SubstitutionDef, 0);
                self.substitution = true;
            }
            Tag::Directive { head } => self.directive(&head),
            Tag::ParsedLiteral { head } => {
                self.directive_marker(&head);
                self.out.push('\n');
                self.push_frame(TagEnd::ParsedLiteral, 3);
                for o in &head.options {
                    self.write_option(&o.name, &o.value, self.layout.indent);
                }
                self.out.push('\n');
                self.indent_line(self.layout.indent);
                self.begin_text(Mode::ParsedLiteral);
            }
            Tag::DirectiveTitle => {
                self.out.push(' ');
                self.begin_text(Mode::Title);
            }
            Tag::Emphasis => self.open_markup("*", "*".into(), String::new(), false),
            Tag::Strong => self.open_markup("**", "**".into(), String::new(), false),
            Tag::Role { role } => {
                let open = if role.is_empty() {
                    "`".into()
                } else {
                    format!(":{role}:`")
                };
                self.open_markup(&open, "`".into(), String::new(), false);
            }
            Tag::Link {
                url,
                kind: LinkKind::Standalone,
            } => {
                let nested = self.text.as_ref().is_some_and(|t| t.open.is_some());
                self.open_markup("", String::new(), url.into_owned(), true);
                if !nested && let Some(m) = self.text.as_mut().and_then(|t| t.open.as_mut()) {
                    m.verbatim = true;
                }
            }
            Tag::Link { url, kind } => {
                let end = match kind {
                    LinkKind::EmbeddedAnonymous => "`__",
                    _ => "`_",
                };
                let url = escape_url(&url);
                let fallback = format!("`<{url}>{end}");
                self.open_markup("`", format!(" <{url}>{end}"), fallback, true);
            }
            Tag::Reference { name, kind } => {
                let name = escape_name(&name);
                let (close, fallback) = match kind {
                    RefKind::Named => ("`_".into(), format!("`{name}`_")),
                    RefKind::Anonymous => ("`__".into(), format!("`{name}`__")),
                    RefKind::Alias => (format!(" <{name}_>`_"), format!("`{name}`_")),
                    RefKind::AnonymousAlias => (format!(" <{name}_>`__"), format!("`{name}`_")),
                };
                self.open_markup("`", close, fallback, true);
            }
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph
            | TagEnd::Attribution
            | TagEnd::Heading
            | TagEnd::DefinitionTerm
            | TagEnd::Classifier
            | TagEnd::FieldName
            | TagEnd::Line
            | TagEnd::DirectiveTitle => self.finish_text(),
            TagEnd::ParsedLiteral => {
                self.finish_text();
                self.pop_frame();
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Role | TagEnd::Link | TagEnd::Reference => {
                self.close_markup()
            }
            TagEnd::ListItem | TagEnd::Field | TagEnd::OptionItem => {
                let empty = self.layout.fresh;
                if let Some(item) = self.close_body()
                    && let Some(list) = self.layout.frames.last_mut()
                {
                    list.item_simple =
                        item.count <= 1 && matches!(item.last, Last::None | Last::Paragraph);
                    list.item_empty = empty;
                }
            }
            TagEnd::DefinitionItem => {
                if self.count() == 0 {
                    // A term without a definition would read as a paragraph.
                    self.position();
                    self.out.push_str("..\n");
                }
                self.show_indent();
                self.pop_frame();
            }
            TagEnd::List => {
                if let Some(f) = self.pop_frame()
                    && let Some((marker, next)) = f.list
                {
                    if f.count == 0 {
                        self.out.push('\n');
                    }
                    self.set_last(Last::List(marker, next, f.item_empty));
                }
            }
            TagEnd::DefinitionList | TagEnd::FieldList | TagEnd::OptionList | TagEnd::LineBlock => {
                if self.pop_frame().is_some_and(|f| f.count == 0) {
                    self.out.push('\n');
                }
            }
            TagEnd::Blockquote => {
                self.show_indent();
                let inner = self.layout.indent;
                if let Some(f) = self.pop_frame()
                    && f.count > 1
                    && f.last == Last::Attribution
                {
                    self.set_last(Last::EndedQuote(inner - f.indent));
                }
            }
            TagEnd::FootnoteDef | TagEnd::CitationDef | TagEnd::Directive => {
                self.close_body();
            }
            TagEnd::SubstitutionDef => {
                if std::mem::take(&mut self.substitution) {
                    self.out.push('\n');
                }
                self.pop_frame();
            }
            TagEnd::TableRow => {}
            TagEnd::TableCell => {
                self.show_indent();
                let content = std::mem::take(&mut self.out);
                let cell = self
                    .tables
                    .last_mut()
                    .and_then(|t| t.rows.last_mut())
                    .and_then(|r| r.1.last_mut());
                if let Some(cell) = cell
                    && !content.trim().is_empty()
                {
                    let content = content.trim_end_matches('\n');
                    cell.lines = content.split('\n').map(str::to_string).collect();
                }
            }
            TagEnd::Table => {
                if let Some(t) = self.tables.pop() {
                    self.out = t.out;
                    self.layout = t.layout;
                    for (i, line) in render_table(&t.rows).iter().enumerate() {
                        if i > 0 {
                            self.indent_line(self.layout.indent);
                        }
                        self.out.push_str(line);
                        self.out.push('\n');
                    }
                }
            }
        }
    }

    fn next_item(&mut self) {
        let simple = self.layout.frames.last().is_some_and(|f| f.item_simple);
        if self.count() > 0 {
            self.layout.tight = simple;
            self.position();
        }
        self.count_child();
    }

    fn finish_term(&mut self) {
        if std::mem::take(&mut self.term_open) {
            self.out.push('\n');
            self.layout.tight = true;
        }
    }

    fn directive_marker(&mut self, head: &DirectiveHead<'_>) {
        if !std::mem::take(&mut self.substitution) {
            self.open_block(Last::Absorbing, false);
            self.out.push_str(".. ");
        }
        self.out.push_str(&head.name);
        self.out.push_str("::");
        if head.argument.contains('\n') {
            // Only an unknown directive has more than one line. All of them go
            // below the marker, to keep their indentation relative to the first.
            self.out.push('\n');
            let indent = self.layout.indent + 3;
            for (i, line) in head.argument.split('\n').enumerate() {
                if i > 0 {
                    self.out.push('\n');
                }
                self.indent_line(indent);
                self.out.push_str(line);
            }
        } else if !head.argument.is_empty() {
            self.out.push(' ');
            if takes_uri(&head.name) {
                self.out.push_str(&escape_uri(&head.argument));
            } else {
                self.out.push_str(&head.argument);
            }
        }
    }

    fn directive(&mut self, head: &DirectiveHead<'_>) {
        // Directives nested at the very start of one another stay on one line;
        // indenting each would make the output grow with the square of the depth.
        let parent = self.layout.frames.last();
        let nested = parent.is_some_and(|f| f.tag == TagEnd::Directive && f.count == 0);
        self.directive_marker(head);
        if nested && head.options.is_empty() && takes_no_argument(&head.name) {
            self.out.push(' ');
            self.open_body(TagEnd::Directive, 3, true);
            return;
        }
        self.push_frame(TagEnd::Directive, 3);
        if let Some(f) = self.layout.frames.last_mut() {
            f.based = !head.options.is_empty();
        }
        self.options = Some(
            head.options
                .iter()
                .map(|o| (o.name.to_string(), o.value.to_string()))
                .collect(),
        );
    }

    fn finish_head(&mut self) {
        let Some(options) = self.options.take() else {
            return;
        };
        self.out.push('\n');
        for (name, value) in options {
            self.write_option(&name, &value, self.layout.indent);
        }
    }

    fn write_option(&mut self, name: &str, value: &str, indent: usize) {
        self.indent_line(indent);
        self.out.push_str(&format!(":{name}:"));
        for (i, line) in value.split('\n').enumerate() {
            if i > 0 {
                self.out.push('\n');
                self.indent_line(indent + 3);
            } else if !line.is_empty() {
                self.out.push(' ');
            }
            self.out.push_str(line);
        }
        self.out.push('\n');
    }

    fn literal_directive(&mut self, head: &DirectiveHead<'_>, content: &str) {
        self.directive_marker(head);
        self.out.push('\n');
        let indent = self.layout.indent + 3;
        for o in &head.options {
            self.write_option(&o.name, &o.value, indent);
        }
        if !content.is_empty() {
            self.out.push('\n');
            self.lines(content, indent);
        }
    }

    fn literal_block(&mut self, kind: LiteralKind, content: &str) {
        let first = content.chars().next();
        let mut lines = content.split('\n');
        match kind {
            LiteralKind::Doctest
                if content.starts_with(">>>") && lines.all(|l| !l.trim().is_empty()) =>
            {
                self.open_block(Last::Other, true);
                for (i, line) in content.split('\n').enumerate() {
                    if i > 0 {
                        self.indent_line(self.layout.indent);
                    }
                    self.out.push_str(line);
                    self.out.push('\n');
                }
            }
            LiteralKind::Quoted
                if first.is_some_and(|c| c.is_ascii_punctuation())
                    && lines.all(|l| l.chars().next() == first) =>
            {
                self.open_block(Last::Other, false);
                self.out.push_str("::\n\n");
                self.lines(content, self.layout.indent);
            }
            _ => {
                self.open_block(Last::Absorbing, false);
                self.out.push_str("::\n");
                if !content.is_empty() {
                    self.out.push('\n');
                    self.lines(content, self.layout.indent + 4);
                }
            }
        }
    }

    fn target(&mut self, name: &str, url: &str, indirect: bool) {
        self.open_block(Last::Other, false);
        self.out.push_str(".. _");
        if name.is_empty() {
            self.out.push('_');
        } else if !name.starts_with(' ')
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || " -.+".contains(c))
        {
            self.out.push_str(name);
        } else {
            self.out.push_str(&format!("`{}`", escape_name(name)));
        }
        self.out.push(':');
        if indirect {
            self.out.push_str(&format!(" `{}`_", escape_name(url)));
        } else if !url.is_empty() {
            self.out.push(' ');
            self.out.push_str(&escape_url(url));
        }
        self.out.push('\n');
    }

    fn comment(&mut self, content: &str) {
        let last = if content.is_empty() {
            Last::Other
        } else {
            Last::Absorbing
        };
        self.open_block(last, false);
        self.out.push_str("..");
        if content.is_empty() {
            self.out.push('\n');
        } else if !content.contains('\n') && matches!(explicit(content), Explicit::Comment) {
            self.out.push(' ');
            self.out.push_str(content);
            self.out.push('\n');
        } else {
            self.out.push('\n');
            self.lines(content, self.layout.indent + 3);
        }
    }

    // ── Inline content ──────────────────────────────────────────────────────

    fn begin_text(&mut self, mode: Mode) {
        self.text = Some(Text {
            mode,
            mark: self.out.len(),
            line_start: self.out.len(),
            after_markup: false,
            guard: None,
            open: None,
            depth: 0,
        });
    }

    /// Text outside any text block gets a paragraph of its own.
    fn ensure_text(&mut self) -> bool {
        if self.text.is_some() {
            return false;
        }
        self.start(Tag::Paragraph);
        true
    }

    fn prev_char(&self) -> Option<char> {
        let start = self.text.as_ref().map_or(0, |t| t.line_start);
        self.out[start..].chars().next_back()
    }

    fn write_text(&mut self, s: &str) {
        let opened = self.ensure_text();
        let mut rest = s.chars();
        while let Some(c) = rest.next() {
            let next = rest.clone().next();
            self.write_char(c, next);
        }
        if opened {
            self.finish_text();
        }
    }

    fn write_char(&mut self, c: char, next: Option<char>) {
        if c == '\n' {
            return self.soft_break();
        }
        let prev = self.prev_char();
        let Some(t) = &mut self.text else { return };
        let mode = t.mode;
        let (in_link, verbatim) = t
            .open
            .as_ref()
            .map_or((false, false), |m| (m.in_link, m.verbatim));
        if verbatim {
            self.out.push(c);
            return;
        }
        if std::mem::take(&mut t.after_markup) && (c == ':' || !can_end_before(Some(c))) {
            self.out.push_str("\\ ");
        }
        let at_start = self.out.len() == t.line_start
            || t.open.as_ref().is_some_and(|m| m.content == self.out.len());
        if c.is_whitespace() && at_start {
            self.out.push_str("\\ ");
        }
        let guarded = t.guard.take() == Some(c);
        let escape = guarded
            || match c {
                '\\' | '*' | '`' | '|' => true,
                '_' => next.is_none_or(|n| !n.is_alphanumeric()),
                '<' => in_link,
                '@' => prev.is_some_and(|p| p.is_alphanumeric() || "-_.+".contains(p)),
                ':' => {
                    mode == Mode::FieldName
                        || (mode == Mode::Term && prev == Some(' '))
                        || (matches!(mode, Mode::Title | Mode::Rubric) && at_start)
                        || self.after_scheme()
                }
                _ => false,
            };
        if escape {
            self.out.push('\\');
        }
        self.out.push(c);
    }

    /// Whether the output ends with the scheme of a URL.
    fn after_scheme(&self) -> bool {
        let tail = self.out.bytes().rev().take(12);
        let len = tail.take_while(u8::is_ascii_alphanumeric).count();
        let word = &self.out[self.out.len() - len..];
        // `source` ends `view-source`.
        word == "source" || is_scheme(word)
    }

    /// Drop trailing spaces, and a backslash that only protected them.
    fn trim_tail(&mut self) {
        let start = self.text.as_ref().map_or(0, |t| t.line_start);
        let kept = self.out[start..].trim_end_matches([' ', '\t', '\r']).len();
        self.out.truncate(start + kept);
        if odd_backslashes(&self.out[start..]) {
            self.out.pop();
        }
    }

    fn soft_break(&mut self) {
        let Some(t) = &self.text else { return };
        let extra = match t.mode {
            // The frame of a directive already includes its indentation.
            Mode::Paragraph | Mode::Attribution | Mode::Title | Mode::ParsedLiteral => 0,
            Mode::Line => 2,
            Mode::Rubric => 3,
            Mode::Heading(..) | Mode::Term | Mode::FieldName => {
                return self.write_char(' ', None);
            }
        };
        if t.open.as_ref().is_some_and(|m| m.content == self.out.len()) {
            return;
        }
        self.trim_tail();
        let Some(t) = &mut self.text else { return };
        let is_empty = self.out.len() == t.line_start;
        if is_empty {
            if t.mode != Mode::ParsedLiteral {
                return;
            }
            self.out.truncate(self.out.trim_end_matches(' ').len());
        }
        t.after_markup = false;
        self.out.push('\n');
        self.indent_line(self.layout.indent + extra);
        if let Some(t) = &mut self.text {
            t.line_start = self.out.len();
        }
    }

    /// Make sure a start-string before `first` is recognized here.
    fn before_markup(&mut self, first: Option<char>) {
        let prev = self.prev_char();
        let after_markup = self
            .text
            .as_mut()
            .is_some_and(|t| std::mem::take(&mut t.after_markup));
        let quoted = first.is_some() && matching_quote(prev) == first;
        // A colon before a backquote could end the name of a role.
        if after_markup || quoted || prev == Some(':') || !can_start_after(prev) {
            self.out.push_str("\\ ");
        }
    }

    /// Write an element that has no inline content; `plain` is its text for use
    /// inside other markup.
    fn atom(&mut self, markup: &str, plain: &str) {
        let opened = self.ensure_text();
        if self.text.as_ref().is_some_and(|t| t.open.is_some()) {
            self.write_text(plain);
        } else {
            self.before_markup(plain.chars().next());
            self.out.push_str(markup);
            if let Some(t) = &mut self.text {
                t.after_markup = true;
            }
        }
        if opened {
            self.finish_text();
        }
    }

    fn open_markup(&mut self, open: &str, close: String, fallback: String, in_link: bool) {
        self.ensure_text();
        if let Some(t) = &mut self.text
            && t.open.is_some()
        {
            t.depth += 1;
            return;
        }
        let start = self.out.len();
        self.before_markup(None);
        let guard = matching_quote(self.prev_char());
        self.out.push_str(open);
        let content = self.out.len();
        if let Some(t) = &mut self.text {
            t.guard = guard;
            t.open = Some(Markup {
                start,
                content,
                close,
                fallback,
                in_link,
                verbatim: false,
            });
        }
    }

    fn close_markup(&mut self) {
        let Some(t) = &mut self.text else { return };
        if t.depth > 0 {
            t.depth -= 1;
            return;
        }
        t.guard = None;
        let Some(m) = t.open.take() else { return };
        // The start-string must be on this line for `prev_char` to see it.
        let content = &self.out[m.content..];
        let kept = content.trim_end_matches(char::is_whitespace);
        let is_empty = kept.is_empty() || kept == "\\";
        let trailing = content[kept.len()..].to_string();
        self.out.truncate(m.content + kept.len());
        if is_empty {
            self.out.truncate(m.start);
            if !m.fallback.is_empty() {
                self.before_markup(None);
                self.out.push_str(&m.fallback);
            }
        } else {
            self.out.push_str(&m.close);
        }
        let wrote = self.out.len() != m.start;
        self.out.push_str(&trailing);
        if let Some(t) = &mut self.text {
            t.after_markup = trailing.is_empty() && wrote;
        }
    }

    fn finish_text(&mut self) {
        if let Some(t) = &mut self.text
            && t.open.is_some()
        {
            t.depth = 0;
            self.close_markup();
        }
        self.trim_tail();
        let Some(Text { mode, mark, .. }) = self.text.take() else {
            return;
        };
        if self.out.len() == mark
            && matches!(mode, Mode::Paragraph | Mode::Heading(..) | Mode::Term)
        {
            // An escaped line ending: a line that is not blank but has no text.
            self.out.push('\\');
        }
        match mode {
            Mode::Paragraph => {
                self.protect_paragraph(mark);
                self.out.push('\n');
            }
            Mode::Attribution | Mode::Rubric => self.out.push('\n'),
            Mode::Heading(marker, overline) => {
                self.protect_start(mark);
                let width = str_width(&self.out[mark..]).max(4);
                let adornment: String = std::iter::repeat_n(marker, width).collect();
                if overline {
                    self.out.insert_str(mark, &format!("{adornment}\n"));
                }
                self.out.push_str(&format!("\n{adornment}\n"));
            }
            Mode::Term => {
                self.protect_start(mark);
                self.term_open = true;
            }
            Mode::FieldName => {
                self.out.push_str(": ");
                self.expect_body(false);
            }
            Mode::Line => {
                if self.out.len() == mark {
                    self.out.truncate(self.out.trim_end_matches(' ').len());
                }
                self.out.push('\n');
            }
            Mode::Title => self.finish_head(),
            Mode::ParsedLiteral => {
                self.out.truncate(self.out.trim_end_matches(' ').len());
                self.out.push('\n');
            }
        }
    }

    /// Escape the character at `at`, which begins a line.
    fn escape_at(&mut self, at: usize) {
        // If it is an escape already, put an escaped space before it.
        let escape = if self.out[at..].starts_with('\\') {
            "\\ "
        } else {
            "\\"
        };
        self.out.insert_str(at, escape);
    }

    /// Escape the first character if the line would start another construct.
    fn protect_start(&mut self, mark: usize) {
        let line = self.out[mark..].split('\n').next().unwrap_or_default();
        if !matches!(classify(line), Start::Text) {
            self.escape_at(mark);
        }
    }

    fn protect_paragraph(&mut self, mark: usize) {
        let text = &self.out[mark..];
        if text.ends_with("::") && !odd_backslashes(&text[..text.len() - 2]) {
            let last = self.out.len() - 1;
            self.out.insert(last, '\\');
        }
        let text = &self.out[mark..];
        let second = text.find('\n').map(|i| {
            let line = text[i + 1..].split('\n').next().unwrap_or_default();
            let indent = line.len() - line.trim_start_matches(' ').len();
            (i + 1 + indent, line)
        });
        if let Some((at, line)) = second
            && rule(line.trim()).is_some()
        {
            self.escape_at(mark + at);
        }
        if attribution_dash(&self.out[mark..]).is_some() {
            self.escape_at(mark);
        } else {
            self.protect_start(mark);
        }
    }
}

struct Placed<'c> {
    row: usize,
    col: usize,
    rows: usize,
    cols: usize,
    cell: Option<&'c CellBuf>,
}

impl Placed<'_> {
    fn lines(&self) -> &[String] {
        self.cell.map_or(&[], |c| &c.lines)
    }
}

/// Assign cells to grid positions; returns them with the number of columns.
fn place_cells(rows: &[(bool, Vec<CellBuf>)]) -> (Vec<Placed<'_>>, usize) {
    let mut placed = Vec::new();
    // For each column, the first row that is still free.
    let mut free: Vec<usize> = Vec::new();
    for (row, (_, cells)) in rows.iter().enumerate() {
        let mut col = 0;
        for cell in cells {
            while free.get(col).is_some_and(|&f| f > row) {
                col += 1;
            }
            // Stop short of a cell that reaches down from above.
            let cols = (0..cell.colspan)
                .take_while(|&i| free.get(col + i).is_none_or(|&f| f <= row))
                .count();
            let height = cell.rowspan.min(rows.len() - row);
            if free.len() < col + cols {
                free.resize(col + cols, 0);
            }
            free[col..col + cols].fill(row + height);
            placed.push(Placed {
                row,
                col,
                rows: height,
                cols,
                cell: Some(cell),
            });
            col += cols;
        }
    }
    // Short rows are filled up, since a grid has no holes.
    let mut covered = vec![0; free.len()];
    let mut holes = Vec::new();
    for p in &placed {
        for (col, filled) in covered.iter_mut().enumerate().skip(p.col).take(p.cols) {
            holes.extend((*filled..p.row).map(|row| (row, col)));
            *filled = p.row + p.rows;
        }
    }
    for (col, &filled) in covered.iter().enumerate() {
        holes.extend((filled..rows.len()).map(|row| (row, col)));
    }
    placed.extend(holes.into_iter().map(|(row, col)| Placed {
        row,
        col,
        rows: 1,
        cols: 1,
        cell: None,
    }));
    (placed, free.len())
}

/// Render rows as a grid table, one string per line.
fn render_table(rows: &[(bool, Vec<CellBuf>)]) -> Vec<String> {
    let (placed, columns) = place_cells(rows);
    if columns == 0 {
        return vec!["..".into()];
    }
    let width = |p: &Placed<'_>| 2 + p.lines().iter().map(|l| str_width(l)).max().unwrap_or(1);
    let height = |p: &Placed<'_>| p.lines().len().max(1);
    let mut widths = vec![3; columns];
    let mut heights = vec![1; rows.len()];
    for p in &placed {
        if p.cols == 1 {
            widths[p.col] = widths[p.col].max(width(p));
        }
        if p.rows == 1 {
            heights[p.row] = heights[p.row].max(height(p));
        }
    }
    // A spanning cell also covers the borders between what it spans.
    for p in &placed {
        if p.cols > 1 {
            let have = widths[p.col..p.col + p.cols].iter().sum::<usize>() + p.cols - 1;
            widths[p.col + p.cols - 1] += width(p).saturating_sub(have);
        }
        if p.rows > 1 {
            let have = heights[p.row..p.row + p.rows].iter().sum::<usize>() + p.rows - 1;
            heights[p.row + p.rows - 1] += height(p).saturating_sub(have);
        }
    }
    let edges = |sizes: &[usize]| {
        let mut at = vec![0];
        for s in sizes {
            at.push(at[at.len() - 1] + s + 1);
        }
        at
    };
    let (xs, ys) = (edges(&widths), edges(&heights));

    // The second column of a wide character holds NUL.
    let mut canvas = vec![vec![' '; xs[columns] + 1]; ys[rows.len()] + 1];
    for p in &placed {
        let (x0, x1) = (xs[p.col], xs[p.col + p.cols]);
        let (y0, y1) = (ys[p.row], ys[p.row + p.rows]);
        for y in [y0, y1] {
            for c in &mut canvas[y][x0 + 1..x1] {
                if *c != '+' {
                    *c = '-';
                }
            }
        }
        for line in &mut canvas[y0 + 1..y1] {
            for x in [x0, x1] {
                if line[x] != '+' {
                    line[x] = '|';
                }
            }
        }
        for (y, x) in [(y0, x0), (y0, x1), (y1, x0), (y1, x1)] {
            canvas[y][x] = '+';
        }
        for (i, text) in p.lines().iter().enumerate() {
            let line = &mut canvas[y0 + 1 + i];
            let mut x = x0 + 2;
            for c in text.chars() {
                line[x] = c;
                if char_width(c) == 2 {
                    line[x + 1] = '\0';
                }
                x += char_width(c);
            }
        }
    }
    let header = rows.iter().take_while(|r| r.0).count();
    if header > 0 && header < rows.len() {
        for c in &mut canvas[ys[header]] {
            if *c == '-' {
                *c = '=';
            }
        }
    }
    canvas
        .into_iter()
        .map(|line| line.into_iter().filter(|&c| c != '\0').collect())
        .collect()
}

/// Serialize a document.
pub fn emit(doc: &RstDoc<'_>) -> Vec<u8> {
    emit_blocks(&doc.blocks)
}

pub(crate) fn emit_blocks(blocks: &[Block<'_>]) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    walk(
        blocks,
        &mut EventSink {
            emit: |event: Event<'_>| writer.write_event(event),
            diagnostics: &mut Vec::new(),
        },
    );
    writer.finish()
}
