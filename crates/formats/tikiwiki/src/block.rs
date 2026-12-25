//! The block parser: a state machine that takes the input line by line.
//!
//! [`Driver`] feeds it lines and is what `parse`, `events` and
//! `StreamingParser` have in common; they differ in where the input is and
//! what they do with what is found.
//!
//! The machine keeps the construct being read as positions, not text. Some
//! constructs are only what they look like if a closer follows (`~np~`,
//! plugins, tables). When it does not, the machine asks the driver to go back
//! to the opener, and reads it as text the second time.
//!
//! Containers (`{QUOTE()}`, `{DIV()}` and the like) are reported before their
//! closer is seen, so they can't become text: they run to the end of the
//! input instead.

use rescribe_format_api::Span;

use crate::ast::{ContainerKind, Fold, HeadingNumbering, MAX_DEPTH, Params, RowDelimiter};
use crate::inline::Inlines;
use crate::scan::{
    Atom, AtomKind, Lexer, Links, Stop, Tag, TagEnds, TagState, Until, Window, atoms_in, is_blank,
};
use crate::sink::{End, Sink};
use crate::syntax::{self, VERBATIM};

const PP: usize = 1;
const PRE: usize = 2;
const PAGE_BREAK: &str = "...page...";

/// Where to read on from.
#[derive(Clone, Copy)]
struct Position {
    at: usize,
    /// Whether `at` is at the start of a line. Only plugins and verbatim
    /// sections can start a block elsewhere.
    line_start: bool,
}

impl Position {
    fn within_line(at: usize) -> Self {
        Position {
            at,
            line_start: false,
        }
    }
}

/// Splits the input into lines and feeds them to the machine.
pub(crate) struct Driver {
    next: Position,
    /// The input is known to have no line break between `next.at` and here.
    searched: usize,
    machine: Machine,
    done: bool,
}

impl Driver {
    pub(crate) fn new() -> Self {
        Driver {
            next: Position {
                at: 0,
                line_start: true,
            },
            searched: 0,
            machine: Machine::default(),
            done: false,
        }
    }

    /// Process one line. `complete` says that the window reaches the end of
    /// the input. Returns `false` when there is nothing more to do, or when
    /// more input is needed.
    pub(crate) fn step<'a>(
        &mut self,
        w: Window<'a>,
        complete: bool,
        out: &mut impl Sink<'a>,
    ) -> bool {
        if self.done {
            return false;
        }
        let eof = w.base + w.text.len();
        let from = self.next;
        let newline = w.find("\n", self.searched.max(from.at), eof);
        self.searched = eof;
        let rewind = match newline {
            Some(newline) => {
                self.next = Position {
                    at: newline + 1,
                    line_start: true,
                };
                self.searched = newline + 1;
                self.machine.line(w, from, newline, out)
            }
            None if !complete => return false,
            None if from.at < eof => {
                self.next.at = eof;
                self.machine.line(w, from, eof, out)
            }
            None => {
                let rewind = self.machine.finish(w, eof, out);
                self.done = rewind.is_none();
                rewind
            }
        };
        if let Some(position) = rewind {
            self.next = position;
            // Within the line just read, its end is known.
            self.searched = if position.at >= from.at {
                newline.unwrap_or(eof)
            } else {
                position.at
            };
        }
        true
    }

    /// Input before this position will not be looked at again.
    pub(crate) fn needed_from(&self) -> usize {
        self.machine.construct_start().unwrap_or(self.next.at)
    }
}

#[derive(Default)]
struct Machine {
    mode: Mode,
    lexer: Lexer,
    /// Plugin names of the open containers, outermost first.
    containers: Vec<&'static str>,
    lists: Vec<OpenList>,
    in_definition_list: bool,
    /// `||` before this position does not start a table.
    no_table_before: usize,
    /// End of the last construct, where implicitly ended ones end too.
    last_end: usize,
}

struct OpenList {
    ordered: bool,
    /// Always set except while the list is being opened.
    item_open: bool,
}

#[derive(Default)]
enum Mode {
    #[default]
    Between,
    Text(TextUnit),
    Raw(RawUnit),
}

/// A block made of inlines. Except for paragraphs it ends with its line, or
/// with the line on which the last construct that began on its line ends.
///
/// Tables are found in paragraphs, as they can start anywhere in one: the
/// paragraph ends where the table starts, once the table is closed.
struct TextUnit {
    kind: TextKind,
    start: Position,
    content: usize,
    end: usize,
    atoms: Vec<Atom>,
    /// A line that starts with what may become the tag of a container or
    /// code block, but goes on on the next line.
    tag_line: Option<Position>,
    table: Option<OpenTable>,
}

#[derive(Clone, Copy)]
enum TextKind {
    Paragraph,
    Heading {
        level: u8,
        fold: Option<Fold>,
        numbering: HeadingNumbering,
    },
    TitleBar,
    Item {
        ordered: bool,
        depth: usize,
        fold: Option<Fold>,
    },
    Continuation {
        depth: usize,
    },
    Definition {
        colon: usize,
    },
}

/// The `||` of a table that is not closed yet.
struct OpenTable {
    at: usize,
    /// Nothing but blanks come before it on its line.
    line_start: bool,
    /// End of its line.
    line_end: usize,
    /// Rows are separated by `||`.
    pipe_rows: bool,
    /// To go back.
    tag_ends: TagEnds,
}

/// `{CODE()}`, `~pp~` or `~pre~`, until it is closed.
struct RawUnit {
    start: Position,
    atoms: Vec<Atom>,
}

struct Row {
    delimiter: RowDelimiter,
    cells: Vec<(usize, usize)>,
}

/// What a line, or the rest of one, starts with.
enum Start {
    Blank,
    Text,
    /// The tag that may start a block continues on the next line.
    UnfinishedTag,
    ContainerEnd {
        end: usize,
    },
    Quote(Tag),
    Container(ContainerKind, Tag),
    Raw,
    Rule {
        end: usize,
    },
    PageBreak,
    Line {
        kind: TextKind,
        content: usize,
    },
}

/// What to do after a step within a line.
enum Next {
    /// Read on in the same line.
    At(Position),
    /// The line is used up.
    Line,
    /// Read again from here.
    Back(Position),
}

impl Machine {
    fn construct_start(&self) -> Option<usize> {
        match &self.mode {
            Mode::Between => None,
            Mode::Text(u) => Some(u.start.at),
            Mode::Raw(u) => Some(u.start.at),
        }
    }

    /// Take in `from.at..end`, which reaches to the end of its line. Returns
    /// a position when input has to be read again from there.
    fn line<'a>(
        &mut self,
        w: Window<'a>,
        from: Position,
        end: usize,
        out: &mut impl Sink<'a>,
    ) -> Option<Position> {
        // Trailing blanks have no meaning in any block except verbatim ones,
        // which are read by position.
        let end = from.at + w.slice(from.at, end).trim_end_matches(is_blank).len();
        self.lexer.see(end);
        let mut pos = from;
        // Reading goes on in the middle of a line only when going back.
        let mut new_line = from.line_start;
        loop {
            let next = match std::mem::take(&mut self.mode) {
                Mode::Between => self.start_block(w, pos, end, out),
                Mode::Text(unit) => self.text_line(w, unit, pos, end, new_line, out),
                Mode::Raw(unit) => self.raw_line(w, unit, end, out),
            };
            new_line = false;
            match next {
                Next::At(position) => pos = position,
                Next::Line => return None,
                Next::Back(position) => return Some(position),
            }
        }
    }

    /// The input is over. Returns a position when input has to be read again
    /// from there.
    fn finish<'a>(
        &mut self,
        w: Window<'a>,
        eof: usize,
        out: &mut impl Sink<'a>,
    ) -> Option<Position> {
        let mode = std::mem::take(&mut self.mode);
        if let Mode::Text(TextUnit { start, .. }) | Mode::Raw(RawUnit { start, .. }) = &mode
            && self.lexer.is_open(eof)
            && !self.lexer.is_resolved()
        {
            self.lexer.resolve(w, start.at, eof);
            return Some(*start);
        }
        if let Mode::Text(mut unit) = mode {
            if let Some(table) = unit.table.take() {
                return Some(self.table_not_closed(unit, table, eof, out));
            }
            self.finish_text(w, unit, out);
        }
        if let Some(name) = self.containers.last() {
            out.diagnostic(
                "tikiwiki::unclosed-plugin",
                &format!(
                    "{{{name}()}} is not closed; it was read up to the end of the input, \
                     where Tiki shows the tag as text"
                ),
                Span::new(self.last_end, eof),
            );
        }
        while !self.containers.is_empty() {
            self.close_container(eof, eof, out);
        }
        self.close_lists(0, out);
        self.close_definition_list(out);
        None
    }

    fn report_unclosed<'a>(&mut self, w: Window<'a>, out: &mut impl Sink<'a>) {
        for start in self.lexer.take_unclosed() {
            out.diagnostic(
                "tikiwiki::missing-closer",
                "what starts here is never closed; the opener was read as text",
                Span::new(start, (start + 1).min(w.base + w.text.len())),
            );
        }
    }

    // ── Recognizing blocks ──────────────────────────────────────────────

    fn classify(&mut self, w: Window<'_>, pos: Position, end: usize) -> Start {
        let (at, trimmed_end) = w.trim(pos.at, end);
        if at >= trimmed_end {
            return Start::Blank;
        }
        let s = w.slice(at, trimmed_end);
        match s.as_bytes()[0] {
            b'{' => {
                if let Some(end) = self.lexer.container_end(w, at, end) {
                    return Start::ContainerEnd { end };
                }
                return self.classify_plugin(w, at, end);
            }
            b'~' => {
                let raw = [PP, PRE].iter().any(|&i| s.starts_with(VERBATIM[i].0));
                return if raw && !self.lexer.is_dead(w, at) {
                    Start::Raw
                } else {
                    Start::Text
                };
            }
            _ => {}
        }
        if !pos.line_start {
            return Start::Text;
        }
        if s.len() > 4 && s.starts_with("-=") && s.ends_with("=-") {
            return Start::Line {
                kind: TextKind::TitleBar,
                content: at + 2,
            };
        }
        if at != pos.at {
            return Start::Text;
        }
        self.classify_line(at, s)
    }

    fn classify_plugin(&mut self, w: Window<'_>, at: usize, end: usize) -> Start {
        let name = syntax::plugin_name(w.slice(at + 1, end)).unwrap_or_default();
        let kind = ContainerKind::from_plugin_name(name);
        if kind.is_none() && !matches!(name, "CODE" | "QUOTE") {
            return Start::Text;
        }
        let tag = match self.lexer.tag(w, at, end) {
            TagState::Tag(tag) if tag.has_body => tag,
            TagState::Unfinished if !self.lexer.is_resolved() => return Start::UnfinishedTag,
            _ => return Start::Text,
        };
        if name == "CODE" {
            return if self.lexer.is_dead(w, at) {
                Start::Text
            } else {
                Start::Raw
            };
        }
        if self.containers.len() >= MAX_DEPTH {
            return Start::Text;
        }
        match kind {
            Some(kind) => Start::Container(kind, tag),
            None => Start::Quote(tag),
        }
    }

    /// Markup that has to be at the very start of the line. `s` is the line
    /// without trailing blanks.
    fn classify_line(&self, at: usize, s: &str) -> Start {
        let first = s.as_bytes()[0];
        let run = s.bytes().take_while(|&b| b == first).count();
        let marker = |len: usize| s.as_bytes().get(len).copied();
        let fold = match marker(run) {
            Some(b'+') => Some(Fold::Open),
            Some(b'-') => Some(Fold::Closed),
            _ => None,
        };
        let mut content = run + fold.is_some() as usize;
        let kind = match first {
            b'-' if run >= 3 => return Start::Rule { end: at + run },
            b'.' if s == PAGE_BREAK => return Start::PageBreak,
            b'!' if run <= 6 => {
                let mut numbering = HeadingNumbering::None;
                if marker(content) == Some(b'#') {
                    content += 1;
                    numbering = HeadingNumbering::Numbered;
                    if marker(content) == Some(b')') {
                        content += 1;
                        numbering = HeadingNumbering::Restart;
                    }
                }
                TextKind::Heading {
                    level: run as u8,
                    fold,
                    numbering,
                }
            }
            // A line of nothing but asterisks is decoration, unless it is
            // short enough to be an empty item.
            b'*' if run == s.len() && run > self.lists.len() + 4 => return Start::Text,
            b'*' | b'#' if run <= MAX_DEPTH => TextKind::Item {
                ordered: first == b'#',
                depth: run,
                fold,
            },
            b'+' if !self.lists.is_empty() => {
                content = run;
                TextKind::Continuation {
                    depth: run.min(self.lists.len()),
                }
            }
            b';' => {
                let Some(colon) = definition_colon(s) else {
                    return Start::Text;
                };
                content = 1;
                TextKind::Definition { colon: at + colon }
            }
            _ => return Start::Text,
        };
        Start::Line {
            kind,
            content: at + content,
        }
    }

    // ── Starting blocks ─────────────────────────────────────────────────

    /// Start the block at `pos`.
    fn start_block<'a>(
        &mut self,
        w: Window<'a>,
        pos: Position,
        end: usize,
        out: &mut impl Sink<'a>,
    ) -> Next {
        let start = self.classify(w, pos, end);
        // Like Tiki since version 27, a blank line does not end a list.
        let keeps_list = matches!(
            &start,
            Start::Blank
                | Start::Line {
                    kind: TextKind::Item { .. } | TextKind::Continuation { .. },
                    ..
                }
        );
        if !keeps_list {
            self.close_lists(0, out);
        }
        if !matches!(
            &start,
            Start::Line {
                kind: TextKind::Definition { .. },
                ..
            }
        ) {
            self.close_definition_list(out);
        }
        let (at, trimmed_end) = w.trim(pos.at, end);
        match start {
            Start::Blank => Next::Line,
            Start::ContainerEnd { end } => {
                self.close_container(at, end, out);
                self.lexer.close_container();
                Next::At(Position::within_line(end))
            }
            Start::Quote(tag) => {
                out.start_blockquote(params(w, tag.args), Span::new(at, tag.end));
                self.open_container("QUOTE", tag.end)
            }
            Start::Container(kind, tag) => {
                out.start_container(kind, params(w, tag.args), Span::new(at, tag.end));
                self.open_container(kind.plugin_name(), tag.end)
            }
            Start::Raw => {
                self.lexer.start(at);
                self.mode = Mode::Raw(RawUnit {
                    start: Position { at, ..pos },
                    atoms: Vec::new(),
                });
                Next::At(pos)
            }
            Start::Rule { end } => {
                out.horizontal_rule(end - at, Span::new(at, end));
                self.last_end = end;
                Next::At(Position::within_line(end))
            }
            Start::PageBreak => {
                out.page_break(Span::new(at, trimmed_end));
                self.last_end = trimmed_end;
                Next::Line
            }
            Start::Text => {
                self.warn_too_deep(w, pos, trimmed_end, out);
                self.start_text(TextKind::Paragraph, pos, at, at)
            }
            Start::UnfinishedTag => {
                self.start_text(TextKind::Paragraph, pos, at, at);
                self.wait_for_tag(pos, at);
                Next::Line
            }
            Start::Line { kind, content } => self.start_text(kind, pos, at, content),
        }
    }

    fn open_container(&mut self, name: &'static str, tag_end: usize) -> Next {
        self.containers.push(name);
        self.lexer.open_container(name);
        self.lexer.start(tag_end);
        self.last_end = tag_end;
        Next::At(Position::within_line(tag_end))
    }

    /// The line at `line` may start a block with the tag at `at`.
    fn wait_for_tag(&mut self, line: Position, at: usize) {
        self.lexer.wait_for_tag(at);
        if let Mode::Text(unit) = &mut self.mode {
            unit.tag_line = Some(line);
        }
    }

    /// The line would have been a list item or a container if it weren't for
    /// [`MAX_DEPTH`].
    fn warn_too_deep<'a>(&self, w: Window<'a>, pos: Position, end: usize, out: &mut impl Sink<'a>) {
        let line = w.slice(pos.at, end);
        let marker = if line.starts_with('#') { '#' } else { '*' };
        let item = pos.line_start
            && line.len() - line.trim_start_matches(marker).len() > MAX_DEPTH
            && line.trim_start_matches(marker) != "";
        let container = self.containers.len() >= MAX_DEPTH
            && ["{QUOTE(", "{DIV(", "{CENTER(", "{BOX("]
                .iter()
                .any(|tag| line.trim_start().starts_with(tag));
        if item || container {
            out.diagnostic(
                "tikiwiki::too-deep",
                "nested too deeply; not read as a block",
                Span::new(pos.at, end),
            );
        }
    }

    fn start_text(&mut self, kind: TextKind, pos: Position, start: usize, content: usize) -> Next {
        self.lexer.start(content);
        self.mode = Mode::Text(TextUnit {
            kind,
            // Where the line starts matters if it is read again: ` * x` is
            // not a list item.
            start: if matches!(kind, TextKind::Paragraph) {
                pos
            } else {
                Position { at: start, ..pos }
            },
            content,
            end: content,
            atoms: Vec::new(),
            tag_line: None,
            table: None,
        });
        Next::At(Position::within_line(content))
    }

    // ── Reading on in blocks ────────────────────────────────────────────

    fn text_line<'a>(
        &mut self,
        w: Window<'a>,
        mut unit: TextUnit,
        pos: Position,
        end: usize,
        new_line: bool,
        out: &mut impl Sink<'a>,
    ) -> Next {
        if new_line {
            let inside = unit.table.is_some() || self.lexer.is_open(pos.at);
            let line = unit.tag_line.take().or((!inside).then_some(pos));
            if let Some(line) = line {
                match self.classify(w, line, end) {
                    Start::Text => {}
                    Start::UnfinishedTag => {
                        let at = w.trim(line.at, end).0;
                        self.mode = Mode::Text(unit);
                        self.wait_for_tag(line, at);
                        return Next::Line;
                    }
                    _ => {
                        self.finish_text(w, unit, out);
                        return Next::At(line);
                    }
                }
            }
        }
        let paragraph = matches!(unit.kind, TextKind::Paragraph);
        let until = if paragraph {
            Until::Pipes(self.no_table_before)
        } else {
            Until::End
        };
        loop {
            let stop = self.lexer.scan(w, end, until, &mut unit.atoms);
            self.report_unclosed(w, out);
            match stop {
                Stop::End | Stop::Atom => {
                    unit.end = end;
                    if paragraph || self.lexer.is_open(end) {
                        self.mode = Mode::Text(unit);
                    } else {
                        self.finish_text(w, unit, out);
                    }
                    return Next::Line;
                }
                Stop::ContainerEnd { start, .. } => {
                    unit.end = start;
                    if let Some(table) = unit.table.take() {
                        return Next::Back(self.table_not_closed(unit, table, start, out));
                    }
                    self.finish_text(w, unit, out);
                    return Next::At(Position::within_line(start));
                }
                Stop::Back(at) => {
                    self.mode = Mode::Text(unit);
                    return Next::Back(Position::within_line(at));
                }
                Stop::Pipes(at) => match &mut unit.table {
                    None => {
                        let before = w.slice(unit.start.at, at);
                        let before = before.trim_end_matches([' ', '\t']);
                        unit.table = Some(OpenTable {
                            at,
                            line_start: before.ends_with('\n')
                                || (before.is_empty() && unit.start.line_start),
                            line_end: end,
                            pipe_rows: false,
                            tag_ends: self.lexer.tag_ends(),
                        });
                    }
                    Some(table)
                        if table.line_start
                            && table.line_end == end
                            && at + 4 <= end
                            && w.slice(at, end).ends_with("||") =>
                    {
                        table.pipe_rows = true;
                    }
                    // Without content they are text.
                    Some(table)
                        if w.slice(table.at + 2, at)
                            .split("||")
                            .all(|row| row.chars().all(is_blank)) =>
                    {
                        unit.table = None;
                    }
                    Some(_) => {
                        self.finish_table(w, unit, at, out);
                        return Next::At(Position::within_line(at + 2));
                    }
                },
            }
        }
    }

    fn raw_line<'a>(
        &mut self,
        w: Window<'a>,
        mut unit: RawUnit,
        end: usize,
        out: &mut impl Sink<'a>,
    ) -> Next {
        let stop = self.lexer.scan(w, end, Until::Atom, &mut unit.atoms);
        self.report_unclosed(w, out);
        match (stop, unit.atoms.first()) {
            (Stop::Atom, Some(atom)) => {
                self.finish_raw(w, atom, out);
                Next::At(Position::within_line(atom.end))
            }
            _ => {
                self.mode = Mode::Raw(unit);
                Next::Line
            }
        }
    }

    // ── Finishing blocks ────────────────────────────────────────────────

    fn finish_text<'a>(&mut self, w: Window<'a>, mut unit: TextUnit, out: &mut impl Sink<'a>) {
        // Not possible once the input has been resolved, as everything that
        // is still open is.
        unit.atoms.retain(|a| a.end != 0);
        let covers = |at: usize| unit.atoms.iter().any(|a| a.start < at && at < a.end);
        let (start, end) = w.trim(unit.content, unit.end);
        let broken = match unit.kind {
            // Something that began in the term, or the end of a container,
            // took away the colon.
            TextKind::Definition { colon } => colon + 1 >= unit.end || covers(colon),
            // Likewise for the `=-`.
            TextKind::TitleBar => {
                end < unit.content + 2 || !w.slice(start, end).ends_with("=-") || covers(end - 2)
            }
            _ => false,
        };
        if broken {
            unit.kind = TextKind::Paragraph;
            unit.content = unit.start.at;
            self.close_definition_list(out);
        }
        let atoms = &unit.atoms;
        let (start, end) = w.trim(unit.content, unit.end);
        let markup = unit.start.at;
        let line = Span::new(markup, end.max(unit.content));
        let open_span = Span::new(line.start, unit.content);
        let close_span = Span::new(line.end, line.end);
        if !matches!(unit.kind, TextKind::Paragraph) && has_table(w.slice(start, end)) {
            out.diagnostic(
                "tikiwiki::table-in-line",
                "tables are only read in paragraphs; this one was read as text",
                line,
            );
        }
        match unit.kind {
            TextKind::Paragraph => {
                let inlines = Inlines::parse(w, start, end, atoms);
                if inlines.is_empty() {
                    return;
                }
                out.start_paragraph(Span::new(start, start));
                inlines.emit(w, out);
                out.end(End::Paragraph, Span::new(end, end));
            }
            TextKind::Heading {
                level,
                fold,
                numbering,
            } => {
                out.start_heading(level, fold, numbering, open_span);
                Inlines::parse(w, start, end, atoms).emit(w, out);
                out.end(End::Heading, close_span);
            }
            TextKind::TitleBar => {
                let (from, to) = w.trim(unit.content, end - 2);
                out.start_title_bar(open_span);
                Inlines::parse(w, from, to, atoms).emit(w, out);
                out.end(End::TitleBar, close_span);
            }
            TextKind::Item {
                ordered,
                depth,
                fold,
            } => {
                self.start_item(ordered, depth, fold, line, out);
                Inlines::parse(w, start, end, atoms).emit(w, out);
            }
            TextKind::Continuation { depth } => {
                self.close_lists(depth, out);
                out.start_paragraph(open_span);
                Inlines::parse(w, start, end, atoms).emit(w, out);
                out.end(End::Paragraph, close_span);
            }
            TextKind::Definition { colon } => {
                if !self.in_definition_list {
                    self.in_definition_list = true;
                    out.start_definition_list(line);
                }
                out.start_definition_item(line);
                out.start_definition_term(Span::new(unit.content, unit.content));
                let (start, end) = w.trim(unit.content, colon);
                Inlines::parse(w, start, end, atoms).emit(w, out);
                out.end(End::DefinitionTerm, Span::new(colon, colon));
                out.start_definition_desc(Span::new(colon + 1, colon + 1));
                let (start, end) = w.trim(colon + 1, line.end);
                Inlines::parse(w, start, end, atoms).emit(w, out);
                out.end(End::DefinitionDesc, close_span);
                out.end(End::DefinitionItem, close_span);
            }
        }
        self.last_end = line.end;
    }

    fn start_item<'a>(
        &mut self,
        ordered: bool,
        depth: usize,
        fold: Option<Fold>,
        line: Span,
        out: &mut impl Sink<'a>,
    ) {
        self.close_lists(depth, out);
        if self.lists.len() == depth {
            if self.lists[depth - 1].ordered == ordered {
                self.close_item(out);
            } else {
                self.close_lists(depth - 1, out);
            }
        }
        loop {
            let opening = self.lists.last().is_none_or(|l| l.item_open);
            if opening && self.lists.len() < depth {
                self.lists.push(OpenList {
                    ordered,
                    item_open: false,
                });
                out.start_list(ordered, line);
            }
            let implicit = self.lists.len() < depth;
            if let Some(list) = self.lists.last_mut() {
                list.item_open = true;
            }
            out.start_list_item(implicit, fold.filter(|_| !implicit), line);
            if !implicit {
                break;
            }
        }
    }

    fn close_item<'a>(&mut self, out: &mut impl Sink<'a>) {
        if let Some(list) = self.lists.last_mut().filter(|l| l.item_open) {
            list.item_open = false;
            out.end(End::ListItem, Span::new(self.last_end, self.last_end));
        }
    }

    /// Close lists until `depth` are left.
    fn close_lists<'a>(&mut self, depth: usize, out: &mut impl Sink<'a>) {
        while self.lists.len() > depth {
            self.close_item(out);
            self.lists.pop();
            out.end(End::List, Span::new(self.last_end, self.last_end));
        }
    }

    fn close_definition_list<'a>(&mut self, out: &mut impl Sink<'a>) {
        if std::mem::take(&mut self.in_definition_list) {
            let end = Span::new(self.last_end, self.last_end);
            out.end(End::DefinitionList, end);
        }
    }

    /// Close the innermost container; the end tag, if there is one, is at
    /// `start..end`.
    fn close_container<'a>(&mut self, start: usize, end: usize, out: &mut impl Sink<'a>) {
        self.close_lists(0, out);
        self.close_definition_list(out);
        let construct = match self.containers.pop() {
            Some("QUOTE") => End::Blockquote,
            Some(_) => End::Container,
            None => return,
        };
        out.end(construct, Span::new(start, end));
        self.last_end = end;
    }

    fn finish_raw<'a>(&mut self, w: Window<'a>, atom: &Atom, out: &mut impl Sink<'a>) {
        let span = Span::new(atom.start, atom.end);
        let body = w.slice(atom.body.0, atom.body.1);
        match atom.kind {
            AtomKind::Verbatim(index) => out.preformatted(index == PRE, body, span),
            AtomKind::Plugin { .. } => {
                let start = body
                    .strip_prefix("\r\n")
                    .or_else(|| body.strip_prefix('\n'));
                let body = start.unwrap_or(body);
                let end = body
                    .strip_suffix("\r\n")
                    .or_else(|| body.strip_suffix('\n'));
                out.code_block(params(w, atom.args), end.unwrap_or(body), span);
            }
        }
        self.last_end = atom.end;
    }

    // ── Tables ──────────────────────────────────────────────────────────

    /// The table did not end before `limit`, so its `||` is text. Returns
    /// where to read on.
    fn table_not_closed<'a>(
        &mut self,
        mut unit: TextUnit,
        table: OpenTable,
        limit: usize,
        out: &mut impl Sink<'a>,
    ) -> Position {
        out.diagnostic(
            "tikiwiki::unclosed-table",
            "no || ends the table; it was read as text",
            Span::new(table.at, limit),
        );
        let at = table.at + 2;
        self.no_table_before = limit;
        unit.atoms
            .truncate(unit.atoms.partition_point(|a| a.start < at));
        self.lexer.rewind(at, table.tag_ends);
        self.mode = Mode::Text(unit);
        Position::within_line(at)
    }

    /// Finish the paragraph, and the table in it that ends with the `||` at
    /// `close`.
    fn finish_table<'a>(
        &mut self,
        w: Window<'a>,
        mut unit: TextUnit,
        close: usize,
        out: &mut impl Sink<'a>,
    ) {
        let Some(table) = unit.table.take() else {
            return;
        };
        let atoms = unit
            .atoms
            .split_off(unit.atoms.partition_point(|a| a.start < table.at));
        unit.end = table.at;
        self.finish_text(w, unit, out);

        out.start_table(Span::new(table.at, table.at + 2));
        for row in table_rows(w, table.at + 2, close, table.pipe_rows, &atoms) {
            let (Some(first), Some(last)) = (row.cells.first(), row.cells.last()) else {
                continue;
            };
            let row_span = Span::new(first.0, last.1);
            out.start_table_row(row.delimiter, row_span);
            for (i, &(from, to)) in row.cells.iter().enumerate() {
                // A cell includes the `|` before it.
                let span = Span::new(if i > 0 { from - 1 } else { from }, to);
                out.start_table_cell(span);
                let (content, content_end) = w.trim(from, to);
                Inlines::parse_cell(w, content, content_end, &atoms).emit(w, out);
                // The first cell of a row can be empty; the `|` after it is
                // then all there is to point at.
                let span_end = if span.start == to { to + 1 } else { to };
                out.end(End::TableCell, Span::new(to, span_end));
            }
            out.end(End::TableRow, Span::new(row_span.end, row_span.end));
        }
        let end = close + 2;
        out.end(End::Table, Span::new(end, end));
        self.last_end = end;
    }
}

/// Split what is between the `||` of a table into rows and cells. Blank lines
/// are not rows.
fn table_rows(
    w: Window<'_>,
    start: usize,
    end: usize,
    pipe_rows: bool,
    atoms: &[Atom],
) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut cells = Vec::new();
    let mut cell_start = start;
    let mut end_row = |cells: &mut Vec<(usize, usize)>, last: (usize, usize)| {
        cells.push(last);
        let cells = std::mem::take(cells);
        if cells.len() > 1 || !w.is_blank(last.0, last.1) {
            let delimiter = if rows.is_empty() || pipe_rows {
                RowDelimiter::Pipes
            } else {
                RowDelimiter::Newline
            };
            rows.push(Row { delimiter, cells });
        }
    };
    let mut atoms = atoms;
    let mut links = Links::new();
    let mut line_end = start;
    let mut at = start;
    while let Some(p) = w.slice(at, end).find(['|', '\n', '\\', '[', '(', '~', '{']) {
        at += p;
        if at >= line_end {
            line_end = w.find("\n", at + 1, end).unwrap_or(end);
        }
        let rest = w.slice(at, end);
        match rest.as_bytes()[0] {
            b'|' => {
                let row_ends = pipe_rows && rest.starts_with("||");
                if row_ends {
                    end_row(&mut cells, (cell_start, at));
                } else {
                    cells.push((cell_start, at));
                }
                at += 1 + row_ends as usize;
                cell_start = at;
            }
            b'\n' => {
                end_row(&mut cells, (cell_start, at));
                at += 1;
                cell_start = at;
            }
            b'\\' => {
                let run = rest.len() - rest.trim_start_matches('\\').len();
                let escapes = run % 2 == 1 && rest[run..].starts_with('|');
                at += run + escapes as usize;
            }
            b'[' | b'(' => {
                let (next, link_end) = links.skip(w, at, line_end);
                at = link_end.unwrap_or(next);
            }
            _ => {
                let passed = atoms.iter().take_while(|a| a.start < at).count();
                atoms = &atoms[passed..];
                at = match atoms.first() {
                    Some(atom) if atom.start == at => atom.end,
                    _ => at + 1,
                };
            }
        }
    }
    end_row(&mut cells, (cell_start, end));
    rows
}

/// Whether there are two `||`.
fn has_table(line: &str) -> bool {
    line.split_once("||")
        .is_some_and(|(_, after)| after.contains("||"))
}

fn params(w: Window<'_>, args: (usize, usize)) -> Params {
    syntax::parse_params(w.slice(args.0, args.1))
}

/// The colon between term and description in `;term:description`: the first
/// one that is not part of a link, colored text, or a verbatim section. Tiki
/// requires a description that does not start with `/`, so that `;http://x`
/// is not a definition.
fn definition_colon(line: &str) -> Option<usize> {
    let w = Window {
        text: line,
        base: 0,
    };
    let atoms = atoms_in(w, 1, line.len());
    let mut atoms = atoms.iter().peekable();
    let mut links = Links::new();
    let mut at = 1;
    loop {
        at += line[at..].find([':', '[', '(', '~', '{'])?;
        let rest = &line[at..];
        while atoms.next_if(|a| a.start < at).is_some() {}
        at = match rest.as_bytes()[0] {
            b':' => {
                let desc = &rest[1..];
                return (!desc.is_empty() && !desc.starts_with('/')).then_some(at);
            }
            b'[' | b'(' => {
                let (next, link_end) = links.skip(w, at, line.len());
                link_end.unwrap_or(next)
            }
            _ => match atoms.next_if(|a| a.start == at) {
                Some(atom) => atom.end,
                None => rest
                    .strip_prefix("~~")
                    .and_then(syntax::color_header)
                    .map_or(at + 1, |(len, ..)| at + 2 + len),
            },
        };
    }
}
