//! Streaming writer: events in, Djot text out.
//!
//! ```no_run
//! use djot_fmt::{Attr, Event, Writer};
//!
//! let mut writer = Writer::new(Vec::new());
//! writer.write_event(Event::StartHeading { level: 1, attr: Attr::default() });
//! writer.write_event(Event::Text("Hello".into()));
//! writer.write_event(Event::EndHeading);
//! assert_eq!(writer.finish(), b"# Hello\n");
//! ```

use crate::ast::*;
use crate::attr::write_specifier;
use crate::block::{parse_marker, roman};
use crate::events::Event;
use std::io::Write;

/// What the previous sibling of a block was, as far as it affects what must
/// stand between them.
#[derive(Clone, Debug)]
enum Sibling {
    Paragraph,
    Heading(usize),
    Quote,
    Table,
    /// `None` for a definition list.
    List(Option<ListKind>),
    Other,
}

impl Sibling {
    /// Whether `next` directly after `self` would be read as its continuation.
    fn absorbs(&self, next: &Sibling) -> bool {
        match (self, next) {
            (Sibling::Quote, Sibling::Quote) | (Sibling::Table, Sibling::Table) => true,
            (Sibling::List(None), Sibling::List(None)) => true,
            (Sibling::List(Some(a)), Sibling::List(Some(b))) => match (a, b) {
                // Whether the styles agree can be ambiguous.
                (
                    ListKind::Ordered { delimiter: a, .. },
                    ListKind::Ordered { delimiter: b, .. },
                ) => a == b,
                _ => a == b,
            },
            _ => false,
        }
    }
}

#[derive(Debug)]
enum FrameKind {
    Root,
    Quote,
    List { kind: Option<ListKind>, items: u32 },
    Item,
    DefItem,
    Definition { has_term: bool },
    Div { colons: usize },
    Footnote,
    Table,
}

#[derive(Debug)]
struct Frame {
    kind: FrameKind,
    /// Length of the line prefix outside this container.
    outer_prefix: usize,
    children: usize,
    previous: Option<Sibling>,
    blank: bool,
    /// A line of this many colons or more would close an enclosing div.
    colon_limit: usize,
}

/// The end of a block that the next line could still be taken into.
#[derive(Debug)]
struct Tail {
    /// Number of open frames where the block is.
    depth: usize,
    kind: TailKind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TailKind {
    Text,
    /// Text of a heading of this level.
    Heading(usize),
    /// Attributes, which would attach to what follows.
    Attributes,
}

impl Tail {
    /// Whether a block that starts on the next line, in the container
    /// `depth` frames deep, needs a blank line before it.
    fn takes_in(&self, depth: usize, next: &Sibling, attr: &Attr) -> bool {
        if self.depth > depth {
            // Outside the container, only plain text continues it.
            return self.kind != TailKind::Attributes
                && matches!(next, Sibling::Paragraph)
                && attr.is_empty();
        }
        !matches!((self.kind, next), (TailKind::Heading(a), Sibling::Heading(b))
            if a != *b && attr.is_empty())
    }
}

/// An inline container that nothing has been written for yet. Djot cannot
/// express an empty one.
#[derive(Debug)]
struct Unopened {
    delimiter: char,
    braced: bool,
    attr: Attr,
}

/// An open inline container.
#[derive(Debug)]
struct OpenInline {
    /// The delimiter, if it is one that pairs without braces.
    delimiter: Option<char>,
    /// `written` just after the opening delimiter.
    start: usize,
    close: String,
}

/// What is on the current line so far.
#[derive(Debug, Default)]
struct Line {
    started: bool,
    width: usize,
    /// A space is due before anything that follows.
    pad: bool,
    /// Everything after the prefix could be part of a thematic break.
    rule: bool,
    marks: usize,
}

const FLUSH_SIZE: usize = 8 * 1024;

/// Writes events as Djot. Output is passed on as each block ends.
///
/// What Djot cannot express is written as the nearest thing it can: a
/// non-breaking space at the end of a line as U+00A0, a line break in a table
/// cell as a space. Emphasis and the like without content, and empty verbatim
/// anywhere but at the end of a block, are left out, or become an empty span
/// if they have attributes.
///
/// Errors of the underlying sink are ignored; use a sink that records them if
/// they matter.
pub struct Writer<W: Write> {
    sink: W,
    out: String,
    /// Bytes written so far.
    written: usize,
    /// Indentation and quote marks that start each line.
    prefix: String,
    line: Line,
    frames: Vec<Frame>,
    tail: Option<Tail>,

    inlines: Vec<OpenInline>,
    /// Containers inside those of `inlines`.
    unopened: Vec<Unopened>,
    /// Sigil of an empty verbatim. It can only be written unclosed, at the
    /// end of a block.
    unclosed: Option<&'static str>,
    /// Text not yet written, as escaping depends on what follows it.
    text: String,
    /// Last character of the inline content on this line.
    last: Option<char>,
    /// At the start of a paragraph, where text could open another block.
    at_block_start: bool,
    /// On the first line of a paragraph.
    first_line: bool,
    /// Marks that repeat on each line of a heading.
    heading: String,
    in_cell: bool,
    /// Only colons in the cell so far, so that dashes could make a separator.
    cell_blank: bool,
    line_break: bool,
    nbsp: bool,
    after_verbatim: bool,
    /// Attributes that start a paragraph. On a line of their own they would
    /// be block attributes.
    leading_attr: Option<Attr>,
    row_separator: Option<Vec<Alignment>>,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Self::with_capacity(sink, 0)
    }

    /// Reserve `capacity` bytes for the output buffer.
    pub fn with_capacity(sink: W, capacity: usize) -> Self {
        Writer {
            sink,
            out: String::with_capacity(capacity),
            written: 0,
            prefix: String::new(),
            line: Line::default(),
            frames: vec![Frame {
                kind: FrameKind::Root,
                outer_prefix: 0,
                children: 0,
                previous: None,
                blank: false,
                colon_limit: usize::MAX,
            }],
            tail: None,
            inlines: Vec::new(),
            unopened: Vec::new(),
            unclosed: None,
            text: String::new(),
            last: None,
            at_block_start: false,
            first_line: false,
            heading: String::new(),
            in_cell: false,
            cell_blank: false,
            line_break: false,
            nbsp: false,
            after_verbatim: false,
            leading_attr: None,
            row_separator: None,
        }
    }

    /// Finish the last line and return the sink.
    pub fn finish(mut self) -> W {
        self.newline();
        self.flush();
        self.sink
    }

    fn flush(&mut self) {
        let _ = self.sink.write_all(self.out.as_bytes());
        self.out.clear();
    }

    pub fn write_event(&mut self, event: Event<'_>) {
        if let Some(sigil) = self.unclosed.take()
            && ends_text(&event)
            && self.inlines.is_empty()
            && self.unopened.is_empty()
        {
            self.put_unclosed(sigil);
        }
        let empty_verbatim = match &event {
            Event::Verbatim { content, attr } => content.is_empty().then_some((Some("`"), attr)),
            Event::MathInline { content, attr } => content.is_empty().then_some((Some("$`"), attr)),
            Event::MathDisplay { content, attr } => {
                content.is_empty().then_some((Some("$$`"), attr))
            }
            Event::RawInline { content, attr, .. } => content.is_empty().then_some((None, attr)),
            _ => None,
        };
        if let Some((sigil, attr)) = empty_verbatim {
            if attr.is_empty() {
                self.unclosed = sigil;
            } else {
                self.put_empty_span(attr.clone());
            }
            return;
        }
        match &event {
            // What precedes these is settled once they turn out to have content.
            Event::StartEmphasis { .. }
            | Event::StartStrong { .. }
            | Event::StartDelete { .. }
            | Event::StartInsert { .. }
            | Event::StartHighlight { .. }
            | Event::StartSubscript { .. }
            | Event::StartSuperscript { .. }
            | Event::StartQuoted { .. } => {}
            Event::EndEmphasis
            | Event::EndStrong
            | Event::EndDelete
            | Event::EndInsert
            | Event::EndHighlight
            | Event::EndSubscript
            | Event::EndSuperscript
            | Event::EndQuoted
                if !self.unopened.is_empty() => {}
            Event::Text(text) if text.is_empty() => return,
            Event::Text(_)
            | Event::SoftBreak
            | Event::HardBreak
            | Event::NonBreakingSpace
            | Event::SmartPunct { .. }
            | Event::Verbatim { .. }
            | Event::MathInline { .. }
            | Event::MathDisplay { .. }
            | Event::RawInline { .. }
            | Event::StartLink { .. }
            | Event::StartImage { .. }
            | Event::StartSpan { .. }
            | Event::FootnoteRef { .. }
            | Event::Symbol { .. }
            | Event::Autolink { .. }
            | Event::InlineAttributes { .. } => {
                self.open_held();
                self.settle(&event);
            }
            _ => self.settle(&event),
        }
        match event {
            Event::StartParagraph { attr } => {
                self.begin_block(Sibling::Paragraph, false, &attr);
                self.start_inlines(true);
            }
            Event::StartHeading { level, attr } => {
                let level = level.max(1) as usize;
                self.begin_block(Sibling::Heading(level), false, &attr);
                self.heading = "#".repeat(level);
                self.put_heading_marks();
                self.start_inlines(false);
            }
            Event::EndParagraph | Event::EndHeading | Event::EndDefinitionTerm => {
                self.end_inlines();
            }

            Event::StartBlockquote { attr } => {
                self.begin_block(Sibling::Quote, true, &attr);
                self.put(">");
                self.line.pad = true;
                self.push_frame(FrameKind::Quote, "> ");
            }
            Event::StartFootnoteDef { label, attr } => {
                self.begin_block(Sibling::Other, true, &attr);
                self.put("[^");
                self.put(&label);
                self.put("]:");
                self.line.pad = true;
                self.push_frame(FrameKind::Footnote, "  ");
            }
            Event::StartDiv {
                class,
                colons,
                mut attr,
            } => {
                let (on_fence, other): (Vec<_>, Vec<_>) = class
                    .into_iter()
                    .filter(|class| !class.is_empty())
                    .partition(|class| is_fence_class(class));
                attr.classes.splice(0..0, other);
                self.begin_block(Sibling::Other, false, &attr);
                let colons = colons.max(3);
                self.put(&":".repeat(colons));
                for class in on_fence {
                    self.put(" ");
                    self.put(&class);
                }
                self.newline();
                self.push_frame(FrameKind::Div { colons }, "");
            }
            Event::EndDiv => {
                if let Some(FrameKind::Div { colons }) = self.pop_frame()
                    // Otherwise the div ends where the enclosing one does.
                    && self.frame().colon_limit > colons
                {
                    self.newline();
                    self.put(&":".repeat(colons));
                    self.tail = None;
                }
                self.end_block();
            }

            Event::StartList { kind, attr } => {
                self.begin_block(Sibling::List(Some(kind.clone())), true, &attr);
                self.push_frame(
                    FrameKind::List {
                        kind: Some(kind),
                        items: 0,
                    },
                    "",
                );
            }
            Event::ListKind(new) => {
                if let FrameKind::List { kind, .. } = &mut self.frame().kind {
                    *kind = Some(new);
                }
            }
            Event::BlankLine => self.frame().blank = true,
            Event::StartListItem { checked, number } => self.start_item(checked, number),
            Event::EndListItem => {
                self.pop_frame();
            }
            Event::EndBlockquote
            | Event::EndFootnoteDef
            | Event::EndList { .. }
            | Event::EndDefinitionList => {
                self.pop_frame();
                self.end_block();
            }

            Event::StartDefinitionList { attr } => {
                self.begin_block(Sibling::List(None), true, &attr);
                self.push_frame(
                    FrameKind::List {
                        kind: None,
                        items: 0,
                    },
                    "",
                );
            }
            Event::StartDefinitionTerm { attr } => {
                self.tail = None;
                let frame = self.frame();
                frame.children += 1;
                if frame.children > 1 {
                    self.newline();
                    self.blank_line();
                }
                self.put(":");
                self.line.pad = true;
                self.push_frame(FrameKind::DefItem, "  ");
                if !attr.is_empty() {
                    self.put_attr(&attr);
                    self.newline();
                }
                self.start_inlines(true);
            }
            Event::StartDefinitionDesc => {
                let has_term = self.frame().children > 0;
                self.push_frame(FrameKind::Definition { has_term }, "");
            }
            Event::EndDefinitionDesc => {
                self.pop_frame();
                self.pop_frame();
            }

            Event::StartCodeBlock {
                language,
                fence,
                attr,
            } => {
                self.begin_block(Sibling::Other, true, &attr);
                let info = language.map(|l| block_info(&l)).unwrap_or_default();
                self.start_code(fence, &info);
            }
            Event::StartRawBlock {
                format,
                fence,
                attr,
            } => {
                self.begin_block(Sibling::Other, true, &attr);
                self.start_code(fence, &format!(" ={}", info_word(&format)));
            }
            Event::CodeBlockContent(content) | Event::RawBlockContent(content) => {
                self.code_content(&content);
            }
            Event::EndCodeBlock | Event::EndRawBlock => {
                self.newline();
                let fence = std::mem::take(&mut self.heading);
                self.put(&fence);
                self.end_block();
            }

            Event::StartTable { alignments, attr } => {
                self.begin_block(Sibling::Table, false, &attr);
                self.push_frame(FrameKind::Table, "");
                if !alignments.is_empty() {
                    self.table_line();
                    self.put_separator(&alignments);
                }
            }
            Event::EndTable => {
                self.pop_frame();
                self.end_block();
            }
            Event::StartTableRow { separator } => {
                self.row_separator = separator;
                self.in_cell = false;
            }
            Event::StartTableCell { .. } => {
                if !std::mem::replace(&mut self.in_cell, true) {
                    self.table_line();
                }
                self.put("|");
                self.line.pad = true;
                self.start_inlines(false);
                self.cell_blank = true;
            }
            Event::EndTableCell => self.line.pad = true,
            Event::EndTableRow => {
                let separator = self.row_separator.take();
                if std::mem::take(&mut self.in_cell) {
                    self.put("|");
                } else if separator.is_none() {
                    self.table_line();
                    self.put("||");
                }
                if let Some(separator) = separator {
                    self.table_line();
                    self.put_separator(&separator);
                }
                self.end_block();
            }
            Event::StartTableCaption => {
                self.table_line();
                self.put("^");
                self.line.pad = true;
                self.push_frame(FrameKind::Table, "  ");
                self.start_inlines(false);
            }
            Event::EndTableCaption => {
                self.end_inlines();
                self.pop_frame();
                // A line without indentation ends a caption.
                self.tail = None;
            }

            Event::ThematicBreak { marker, attr } => {
                let after_list = matches!(self.frame().previous, Some(Sibling::List(_)));
                self.begin_block(Sibling::Other, false, &attr);
                if self.line.started && self.line.rule {
                    self.newline();
                }
                self.put(match marker {
                    ThematicMarker::Dash => "---",
                    // After a list, `* ` could be another item.
                    ThematicMarker::Star if after_list => "***",
                    ThematicMarker::Star => "* * *",
                });
                self.end_block();
            }
            Event::LinkDef { label, url, attr } => {
                self.begin_block(Sibling::Other, false, &attr);
                self.put("[");
                self.put(&label);
                self.put("]:");
                if !url.is_empty() {
                    self.put(" ");
                    self.put(&url.replace([' ', '\t', '\n', '\r'], "%20"));
                }
                self.end_block();
            }
            Event::BlockAttributes { attr } => {
                self.begin_block(Sibling::Other, false, &Attr::default());
                self.put_attr(&attr);
                self.tail = Some(Tail {
                    depth: self.frames.len(),
                    kind: TailKind::Attributes,
                });
                self.end_block();
            }

            Event::Text(text) => self.text.push_str(&text),
            Event::SoftBreak | Event::HardBreak if self.in_cell => self.put_inline(" "),
            Event::SoftBreak => self.line_break = true,
            Event::HardBreak => {
                self.put_inline("\\");
                self.line_break = true;
            }
            Event::NonBreakingSpace => self.nbsp = true,
            Event::SmartPunct { kind, braced } => {
                let dashes = matches!(kind, SmartPunct::EnDash | SmartPunct::EmDash);
                if dashes && self.at_block_start && self.line.rule && self.line.marks > 0 {
                    self.newline();
                }
                self.put_inline(kind.source(braced));
            }

            Event::StartEmphasis { braced, attr } => self.hold('_', braced, attr),
            Event::StartStrong { braced, attr } => self.hold('*', braced, attr),
            Event::StartSubscript { braced, attr } => self.hold('~', braced, attr),
            Event::StartSuperscript { braced, attr } => self.hold('^', braced, attr),
            Event::StartDelete { attr } => self.hold('-', true, attr),
            Event::StartInsert { attr } => self.hold('+', true, attr),
            Event::StartHighlight { attr } => self.hold('=', true, attr),
            Event::StartQuoted { kind, braced, attr } => {
                let delimiter = match kind {
                    QuoteKind::Single => '\'',
                    QuoteKind::Double => '"',
                };
                self.hold(delimiter, braced, attr);
            }
            Event::StartLink { target, attr } => self.open_link("[", &target, &attr),
            Event::StartImage { target, attr } => self.open_link("![", &target, &attr),
            Event::StartSpan { bare, attr } => {
                let mut close = String::new();
                if !bare {
                    self.put_inline("[");
                    close.push(']');
                }
                write_specifier(&attr, self.in_cell, &mut close);
                self.push_inline(None, close);
            }
            Event::EndEmphasis
            | Event::EndStrong
            | Event::EndDelete
            | Event::EndInsert
            | Event::EndHighlight
            | Event::EndSubscript
            | Event::EndSuperscript
            | Event::EndQuoted => match self.unopened.pop() {
                Some(empty) => self.put_empty(empty),
                None => self.close_inline(),
            },
            Event::EndLink | Event::EndImage | Event::EndSpan => self.close_inline(),

            Event::Verbatim { content, attr } => self.put_verbatim("", &content, None, &attr),
            Event::MathInline { content, attr } => self.put_verbatim("$", &content, None, &attr),
            Event::MathDisplay { content, attr } => self.put_verbatim("$$", &content, None, &attr),
            Event::RawInline {
                format,
                content,
                attr,
            } => self.put_verbatim("", &content, Some(&format), &attr),
            Event::FootnoteRef { label, attr } => self.put_leaf("[^", &label, "]", &attr),
            Event::Symbol { name, attr } => self.put_leaf(":", &name, ":", &attr),
            Event::Autolink { url, attr, .. } => self.put_leaf("<", &url, ">", &attr),
            Event::InlineAttributes { attr } => {
                if self.at_block_start {
                    self.leading_attr = Some(attr);
                } else {
                    let mut spec = String::new();
                    write_specifier(&attr, self.in_cell, &mut spec);
                    self.put_inline(&spec);
                }
            }
        }
    }

    /// Write what was held back until the event after it was known.
    fn settle(&mut self, event: &Event<'_>) {
        let ends_line = matches!(event, Event::SoftBreak) || ends_text(event);
        if let Some(attr) = self.leading_attr.take() {
            let mut spec = String::new();
            write_specifier(&attr, false, &mut spec);
            if ends_line {
                // An unindented second line is not part of a block attribute.
                self.put_inline(&spec[..spec.len() - 1]);
                self.newline();
                self.put_inline("}");
            } else {
                self.put_inline(&spec);
            }
        }
        if std::mem::take(&mut self.nbsp) {
            self.put_inline(if ends_line { "\u{a0}" } else { "\\ " });
        }
        if self.text.is_empty() || matches!(event, Event::Text(_)) {
            return;
        }
        let next = match event {
            Event::Verbatim { .. } | Event::RawInline { .. } => b'`',
            Event::MathInline { .. } | Event::MathDisplay { .. } => b'$',
            Event::StartLink { .. }
            | Event::StartSpan { bare: false, .. }
            | Event::FootnoteRef { .. } => b'[',
            Event::StartImage { .. } => b'!',
            Event::Symbol { .. } => b':',
            Event::Autolink { .. } => b'<',
            Event::SmartPunct { kind, braced } => kind.source(*braced).as_bytes()[0],
            Event::HardBreak if !self.in_cell => b'\\',
            Event::EndEmphasis
            | Event::EndStrong
            | Event::EndDelete
            | Event::EndInsert
            | Event::EndHighlight
            | Event::EndSubscript
            | Event::EndSuperscript
            | Event::EndQuoted
            | Event::EndLink
            | Event::EndImage
            | Event::EndSpan => self
                .inlines
                .last()
                .and_then(|open| open.close.bytes().next())
                .unwrap_or(b' '),
            Event::SoftBreak
            | Event::HardBreak
            | Event::EndParagraph
            | Event::EndHeading
            | Event::EndDefinitionTerm
            | Event::EndTableCaption
            | Event::EndTableCell => b' ',
            // Another delimiter, none of which combines with text before it.
            _ => b'{',
        };
        self.put_text(next);
    }

    // Lines

    fn put(&mut self, s: &str) {
        let before = self.out.len();
        if !self.line.started {
            self.out.push_str(&self.prefix);
            self.line = Line {
                started: true,
                rule: true,
                ..Line::default()
            };
        }
        if std::mem::take(&mut self.line.pad) {
            self.out.push(' ');
        }
        self.out.push_str(s);
        if self.line.rule {
            for b in s.bytes() {
                match b {
                    b'-' | b'*' => self.line.marks += 1,
                    b' ' => {}
                    _ => self.line.rule = false,
                }
            }
        }
        self.line.width += self.out.len() - before;
        self.written += self.out.len() - before;
    }

    fn newline(&mut self) {
        if self.line.started {
            self.out.push('\n');
            self.line = Line::default();
            if self.out.len() >= FLUSH_SIZE {
                self.flush();
            }
        }
        self.last = None;
    }

    fn blank_line(&mut self) {
        self.out.push_str(self.prefix.trim_end());
        self.out.push('\n');
    }

    fn put_attr(&mut self, attr: &Attr) {
        let mut spec = String::new();
        write_specifier(attr, false, &mut spec);
        self.put(&spec);
    }

    // Blocks

    fn frame(&mut self) -> &mut Frame {
        self.frames
            .last_mut()
            .expect("the root frame is not popped")
    }

    fn push_frame(&mut self, kind: FrameKind, prefix: &str) {
        let colon_limit = match kind {
            FrameKind::Quote => usize::MAX,
            FrameKind::Div { colons } => self.frame().colon_limit.min(colons),
            _ => self.frame().colon_limit,
        };
        self.frames.push(Frame {
            kind,
            outer_prefix: self.prefix.len(),
            children: 0,
            previous: None,
            blank: false,
            colon_limit,
        });
        self.prefix.push_str(prefix);
    }

    fn pop_frame(&mut self) -> Option<FrameKind> {
        if self.frames.len() == 1 {
            return None;
        }
        let frame = self.frames.pop()?;
        self.prefix.truncate(frame.outer_prefix);
        Some(frame.kind)
    }

    /// Separate a block from what precedes it and write its attributes.
    ///
    /// `aligned`: the block's continuation lines are matched against the
    /// column it starts in, so it can only share a line with an item marker if
    /// that is the column those lines get.
    fn begin_block(&mut self, kind: Sibling, aligned: bool, attr: &Attr) {
        let depth = self.frames.len();
        let taken_in = self
            .tail
            .take()
            .is_some_and(|tail| tail.takes_in(depth, &kind, attr));
        let frame = self.frame();
        let first = frame.children == 0;
        frame.children += 1;
        let separate =
            !matches!(frame.kind, FrameKind::Item) || std::mem::take(&mut frame.blank) || taken_in;
        let absorbed = frame.previous.as_ref().is_some_and(|p| p.absorbs(&kind));
        let is_list = matches!(kind, Sibling::List(_));
        let is_paragraph = matches!(kind, Sibling::Paragraph);
        frame.previous = Some(kind);
        if !first {
            self.newline();
            if separate {
                self.blank_line();
            }
            if absorbed && attr.is_empty() && (is_list || !separate) {
                self.put("{}");
                self.newline();
            }
        } else if let FrameKind::Definition { has_term } = frame.kind
            && (has_term || is_paragraph)
        {
            // The first paragraph of an item would be the term.
            if !has_term {
                self.put("{}");
            }
            self.newline();
            self.blank_line();
        }
        if !attr.is_empty() {
            self.put_attr(attr);
            self.newline();
        } else if aligned
            && self.line.started
            && self.line.width + self.line.pad as usize != self.prefix.len()
        {
            self.newline();
        }
    }

    fn end_block(&mut self) {
        self.flush();
    }

    fn start_item(&mut self, checked: Option<bool>, number: Option<u32>) {
        self.tail = None;
        let frame = self.frame();
        let blank = std::mem::take(&mut frame.blank);
        let first = frame.children == 0;
        frame.children += 1;
        let FrameKind::List {
            kind: Some(kind),
            items,
        } = &mut frame.kind
        else {
            return;
        };
        let index = *items;
        *items = index.saturating_add(1);
        let (marker, width) = match kind {
            ListKind::Bullet(style) | ListKind::Task(style) => {
                let bullet = match style {
                    BulletStyle::Dash => "-",
                    BulletStyle::Star => "*",
                    BulletStyle::Plus => "+",
                };
                let is_task = matches!(kind, ListKind::Task(_)) || checked.is_some();
                let marker = match (is_task, checked) {
                    (false, _) => bullet.to_string(),
                    (true, Some(true)) => format!("{bullet} [x]"),
                    (true, _) => format!("{bullet} [ ]"),
                };
                (marker, 2)
            }
            ListKind::Ordered {
                style,
                delimiter,
                start,
            } => {
                let label = ordered_label(*style, *start, index, number);
                let marker = match delimiter {
                    OrderedDelimiter::Period => format!("{label}."),
                    OrderedDelimiter::Paren => format!("{label})"),
                    OrderedDelimiter::Enclosed => format!("({label})"),
                };
                let width = marker.len() + 1;
                (marker, width)
            }
        };
        if !first {
            self.newline();
            if blank {
                self.blank_line();
            }
        } else if self.line.started && self.line.rule && self.line.marks >= 2 {
            // Three bullets in a row can be a thematic break.
            self.newline();
        }
        self.put(&marker);
        self.line.pad = true;
        self.push_frame(FrameKind::Item, &" ".repeat(width));
    }

    fn start_code(&mut self, fence: Fence, info: &str) {
        let marker = match fence.marker {
            FenceMarker::Backtick => "`",
            FenceMarker::Tilde => "~",
        };
        // The slot for a heading's repeated marks holds the closing fence;
        // the two are never open at once.
        self.heading = marker.repeat(fence.len.max(3));
        let open = format!("{}{info}", self.heading);
        self.put(&open);
        self.newline();
    }

    fn code_content(&mut self, content: &str) {
        for piece in content.split_inclusive('\n') {
            let line = piece.strip_suffix('\n');
            let text = line.unwrap_or(piece);
            if !text.is_empty() {
                self.put(text);
            }
            if line.is_some() {
                if self.line.started {
                    self.newline();
                } else {
                    self.blank_line();
                }
            }
        }
    }

    /// Go to the next line of a table.
    fn table_line(&mut self) {
        let frame = self.frame();
        frame.children += 1;
        if frame.children > 1 {
            self.newline();
        }
    }

    fn put_separator(&mut self, alignments: &[Alignment]) {
        let mut line = String::from("|");
        for alignment in alignments {
            line.push_str(match alignment {
                Alignment::Left => ":--|",
                Alignment::Right => "--:|",
                Alignment::Center => ":-:|",
                Alignment::Default => "---|",
            });
        }
        if alignments.is_empty() {
            line.push_str("---|");
        }
        self.put(&line);
    }

    // Inlines

    fn start_inlines(&mut self, is_paragraph: bool) {
        self.last = None;
        self.at_block_start = is_paragraph;
        self.first_line = is_paragraph;
        self.line_break = false;
        self.after_verbatim = false;
        self.cell_blank = false;
        if is_paragraph {
            self.heading.clear();
        }
    }

    fn end_inlines(&mut self) {
        if matches!(self.frame().kind, FrameKind::DefItem) {
            // Marks whether the item has a term.
            self.frame().children = !self.at_block_start as usize;
        }
        self.inlines.clear();
        self.unopened.clear();
        self.tail = Some(Tail {
            depth: self.frames.len(),
            kind: match self.heading.len() {
                0 => TailKind::Text,
                level => TailKind::Heading(level),
            },
        });
        self.heading.clear();
        self.line_break = false;
        self.at_block_start = false;
        self.first_line = false;
        self.end_block();
    }

    fn put_heading_marks(&mut self) {
        let marks = std::mem::take(&mut self.heading);
        self.put(&marks);
        self.line.pad = true;
        self.heading = marks;
    }

    fn next_line(&mut self) {
        self.newline();
        self.first_line = false;
        if !self.heading.is_empty() {
            self.put_heading_marks();
        }
    }

    fn put_inline(&mut self, s: &str) {
        if std::mem::take(&mut self.line_break) {
            self.next_line();
        }
        self.put(s);
        if let Some(last) = s.chars().next_back() {
            self.last = Some(last);
            self.at_block_start = false;
        }
        self.cell_blank &= s.bytes().all(|b| b == b':');
        self.after_verbatim = false;
    }

    fn push_inline(&mut self, delimiter: Option<char>, close: String) {
        self.inlines.push(OpenInline {
            delimiter,
            start: self.written,
            close,
        });
    }

    fn close_inline(&mut self) {
        if let Some(open) = self.inlines.pop() {
            self.put_inline(&open.close);
        }
    }

    fn hold(&mut self, delimiter: char, braced: bool, attr: Attr) {
        self.unopened.push(Unopened {
            delimiter,
            braced,
            attr,
        });
    }

    /// Open the containers held back until something is in them.
    fn open_held(&mut self) {
        if self.unopened.is_empty() {
            return;
        }
        self.settle(&Event::StartStrong {
            braced: true,
            attr: Attr::default(),
        });
        let mut held = std::mem::take(&mut self.unopened);
        for container in held.drain(..) {
            self.open_delimited(container.delimiter, container.braced, &container.attr);
        }
        self.unopened = held;
    }

    /// Write what comes closest to a container without content.
    fn put_empty(&mut self, mut container: Unopened) {
        if matches!(container.delimiter, '\'' | '"') {
            // Reads as two quotation marks without a container.
            container.braced = true;
            self.unopened.push(container);
            self.open_held();
            self.close_inline();
        } else if !container.attr.is_empty() {
            self.put_empty_span(container.attr);
        }
    }

    fn put_empty_span(&mut self, attr: Attr) {
        self.write_event(Event::StartSpan { bare: false, attr });
        self.write_event(Event::EndSpan);
    }

    fn put_unclosed(&mut self, opener: &str) {
        let (content, attr) = ("".into(), Attr::default());
        self.settle(&if opener.starts_with('$') {
            Event::MathInline { content, attr }
        } else {
            Event::Verbatim { content, attr }
        });
        if self.after_verbatim && opener == "`" {
            self.put_inline("{}");
        }
        self.put_inline(opener);
    }

    fn open_delimited(&mut self, delimiter: char, braced: bool, attr: &Attr) {
        // Unbraced, the mark would close an open one of its kind, unless it
        // follows directly.
        let closes = self
            .inlines
            .iter()
            .rev()
            .find(|open| open.delimiter == Some(delimiter))
            .is_some_and(|open| open.start != self.written);
        let apostrophe = delimiter == '\''
            && !self.line_break
            && self
                .last
                .is_some_and(|c| !matches!(c, ' ' | '\t' | '"' | '\'' | '-' | '(' | '['));
        let braced = braced || closes || apostrophe;
        let mut close = String::from(delimiter);
        if braced {
            self.put_inline(&format!("{{{delimiter}"));
            close.push('}');
        } else {
            self.put_inline(delimiter.encode_utf8(&mut [0; 4]));
        }
        if !attr.is_empty() {
            write_specifier(attr, self.in_cell, &mut close);
        }
        self.push_inline((!braced).then_some(delimiter), close);
    }

    fn open_link(&mut self, open: &str, target: &LinkTarget, attr: &Attr) {
        self.put_inline(open);
        let mut close = String::from("]");
        match target {
            LinkTarget::Url(url) => {
                close.push('(');
                escape_url(url, self.in_cell, &mut close);
                close.push(')');
            }
            LinkTarget::Reference(label) => {
                close.push('[');
                for c in label.chars() {
                    if "\\[]`{}<".contains(c) || c == '|' && self.in_cell {
                        close.push('\\');
                    }
                    close.push(c);
                }
                close.push(']');
            }
            LinkTarget::Collapsed(_) => close.push_str("[]"),
        }
        if !attr.is_empty() {
            write_specifier(attr, self.in_cell, &mut close);
        }
        self.push_inline(None, close);
    }

    fn put_leaf(&mut self, open: &str, content: &str, close: &str, attr: &Attr) {
        let mut out = format!("{open}{content}{close}");
        if !attr.is_empty() {
            write_specifier(attr, self.in_cell, &mut out);
        }
        self.put_inline(&out);
    }

    fn put_verbatim(&mut self, sigil: &str, content: &str, format: Option<&str>, attr: &Attr) {
        if self.after_verbatim && sigil.is_empty() {
            self.put_inline("{}");
        }
        let mut runs = Vec::new();
        let mut run = 0;
        for b in content.bytes().chain([0]) {
            if b == b'`' {
                run += 1;
            } else if run > 0 {
                runs.push(run);
                run = 0;
            }
        }
        runs.sort_unstable();
        let mut len = 1;
        for run in runs {
            if run == len {
                len += 1;
            }
        }
        let ticks = "`".repeat(len);
        let first_line = content.split(['\n', '\r']).next().unwrap_or("");
        if self.at_block_start
            && sigil.is_empty()
            && len >= 3
            && !first_line.contains([' ', '\t', '`'])
        {
            // This would be the fence of a code block.
            self.put_inline("{}");
        }
        self.put_inline(sigil);
        self.put_inline(&ticks);
        if content.starts_with('`') {
            self.put_inline(" ");
        }
        for (index, line) in content.split(['\n', '\r']).enumerate() {
            if index > 0 && !line.is_empty() {
                if self.in_cell {
                    self.put_inline(" ");
                } else {
                    self.line_break = true;
                }
            }
            self.put_inline(line);
        }
        if content.ends_with('\n') && !self.in_cell {
            self.next_line();
        }
        if content.ends_with('`') {
            self.put_inline(" ");
        }
        self.put_inline(&ticks);
        let format = format.filter(|format| !format.is_empty());
        if let Some(format) = format {
            self.put_inline(&format!("{{={}}}", inline_format(format)));
        }
        if attr.is_empty() {
            self.after_verbatim = format.is_none();
        } else {
            let mut spec = String::new();
            write_specifier(attr, self.in_cell, &mut spec);
            self.put_inline(&spec);
        }
    }

    /// Write the pending text; `next` is the first byte of what follows.
    fn put_text(&mut self, next: u8) {
        let mut text = std::mem::take(&mut self.text);
        if self.line_break {
            self.put_inline("");
        }
        if self.last.is_none() {
            // Blanks here would not be read as text, but would hide a marker
            // that has to be escaped.
            text = text.trim_start_matches([' ', '\t']).to_string();
            if text.is_empty() {
                return;
            }
        }
        let line_start = self.last.is_none() && self.heading.is_empty() && !self.in_cell;
        let block_start = self.at_block_start;
        let marker = if block_start {
            parse_marker(&text).map(|marker| match text.as_bytes()[0] {
                b if b.is_ascii_alphanumeric() => marker.len - 1,
                _ => 0,
            })
        } else {
            None
        };
        let could_be_rule = self.first_line && self.line.rule;
        let mut out = String::with_capacity(text.len());
        let mut prev = self.last;
        // Whether the text so far could belong to a rule or table separator.
        let mut only_rule = true;
        let mut only_colons = self.in_cell && self.cell_blank;
        let mut dots_end = 0;
        for (i, c) in text.char_indices() {
            let rest = &text[i + c.len_utf8()..];
            let follow = rest.bytes().next().unwrap_or(next);
            let first = i == 0;
            let escape = match c {
                '\\' | '*' | '_' | '^' | '~' | '`' | '[' | ']' | '{' | '}' | '"' | '\'' => true,
                '<' => follow != b' ',
                '|' => self.in_cell || block_start && first,
                '#' | '>' => block_start && first,
                '-' => {
                    follow == b'-'
                        || prev == Some('-')
                        || block_start && first
                        || could_be_rule && only_rule
                        || only_colons
                }
                '$' => matches!(next, b'`' | b'$') && rest.bytes().all(|b| b == b'$'),
                '!' => rest.is_empty() && next == b'[',
                '.' => {
                    if i >= dots_end {
                        let run = 1 + rest.bytes().take_while(|&b| b == b'.').count();
                        let joined = run > rest.len() && next == b'.';
                        dots_end = if run >= 3 || joined { i + run } else { i };
                    }
                    i < dots_end || marker == Some(i)
                }
                ':' => {
                    let name = rest
                        .bytes()
                        .take_while(|&b| {
                            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-')
                        })
                        .count();
                    let symbol = if name == rest.len() {
                        matches!(next, b':' | b'-')
                    } else {
                        name > 0 && rest.as_bytes()[name] == b':'
                    };
                    let fence = first && line_start && rest.starts_with("::");
                    symbol || fence || marker == Some(i) || first && prev == Some(']')
                }
                _ => marker == Some(i),
            };
            if escape {
                out.push('\\');
            }
            // A line break here would not be text.
            out.push(if matches!(c, '\n' | '\r') { ' ' } else { c });
            only_rule &= matches!(c, '-' | '*' | ' ' | '\t');
            only_colons &= c == ':';
            prev = Some(c);
        }
        self.put_inline(&out);
    }
}

fn escape_url(url: &str, in_cell: bool, out: &mut String) {
    let mut depth = 0i32;
    let balanced = url.bytes().all(|b| {
        depth += (b == b'(') as i32 - (b == b')') as i32;
        depth >= 0
    }) && depth == 0;
    for c in url.chars() {
        match c {
            '\n' | '\r' => continue,
            '\\' | '`' | '[' | ']' | '{' | '<' => out.push('\\'),
            '(' | ')' if !balanced => out.push('\\'),
            '|' if in_cell => out.push('\\'),
            _ => {}
        }
        out.push(c);
    }
}

/// Whether `event` ends a block of inline content, other than a table cell.
fn ends_text(event: &Event<'_>) -> bool {
    matches!(
        event,
        Event::EndParagraph | Event::EndHeading | Event::EndDefinitionTerm | Event::EndTableCaption
    )
}

fn is_fence_class(class: &str) -> bool {
    class
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// `s` with characters replaced that cannot stand after a code fence.
pub(crate) fn info_word(s: &str) -> String {
    s.replace([' ', '\t', '\n', '\r', '`'], "-")
}

/// The language as it is written after a code fence, where a `=` would start
/// the format of a raw block.
pub(crate) fn block_info(language: &str) -> String {
    let mut info = info_word(language);
    if info.starts_with('=') {
        info.replace_range(..1, "-");
    }
    info
}

/// The format as it is written after raw inline content.
pub(crate) fn inline_format(format: &str) -> String {
    format.replace(|c: char| c.is_whitespace() || "`{}".contains(c), "-")
}

/// Label of the item at `index` in a list that starts at `start`.
fn ordered_label(style: OrderedStyle, start: u32, index: u32, number: Option<u32>) -> String {
    let number = number
        .filter(|_| index > 0)
        .unwrap_or(start.saturating_add(index));
    let label = match style {
        OrderedStyle::Decimal => return number.to_string(),
        OrderedStyle::LowerRoman | OrderedStyle::UpperRoman => roman(number),
        OrderedStyle::LowerAlpha | OrderedStyle::UpperAlpha => {
            ((b'a' + (number.clamp(1, 26) - 1) as u8) as char).to_string()
        }
    };
    match style {
        OrderedStyle::UpperRoman | OrderedStyle::UpperAlpha => label.to_ascii_uppercase(),
        _ => label,
    }
}
