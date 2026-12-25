//! The parser: a block-level state machine with an inline format stack,
//! advanced one token at a time over a window of the input.
//!
//! [`crate::parse()`], [`crate::events()`] and [`crate::StreamingParser`] all
//! drive [`Machine::step`]; they differ in the [`Sink`] that receives the
//! constructs and in where the window comes from. The machine owns no input and
//! keeps only the open constructs, so its state is proportional to nesting.

use std::borrow::Cow;

use crate::ast::{Diagnostic, Params, Severity, Span};
use crate::lexer::{
    Content, Freestanding, Lex, MacroStart, Scanner, Src, Unescaped, is_word, parse_params,
    split_reference, trim_macro_content, unescape_verbatim,
};

/// Receives constructs in document order. The span given at the start of one
/// begins where the construct does; `end` gets the offset where it ends.
#[rustfmt::skip]
pub(crate) trait Sink<'a> {
    fn start_paragraph(&mut self, params: Params, span: Span);
    fn start_heading(&mut self, level: u8, params: Params, span: Span);
    fn start_blockquote(&mut self, params: Params, span: Span);
    fn start_list(&mut self, ordered: bool, params: Params, span: Span);
    fn start_list_item(&mut self, params: Params, span: Span);
    fn start_definition_list(&mut self, params: Params, span: Span);
    fn start_definition_item(&mut self, is_term: bool, params: Params, span: Span);
    fn start_table(&mut self, params: Params, span: Span);
    fn start_table_row(&mut self, params: Params, span: Span);
    fn start_table_cell(&mut self, is_header: bool, bang: bool, params: Params, span: Span);
    fn start_group(&mut self, params: Params, span: Span);
    fn start_style(&mut self, style: Style, span: Span);
    fn start_format(&mut self, params: Params, span: Span);
    fn start_link(&mut self, url: Cow<'a, str>, params: Params, freestanding: bool, span: Span);
    fn start_captioned_image(&mut self, image: Image<'a>, span: Span);
    fn end(&mut self, what: End, at: usize);

    fn code_block(&mut self, language: Option<String>, params: Params, content: Cow<'a, str>, closed: bool, span: Span);
    fn verbatim_block(&mut self, params: Params, content: Cow<'a, str>, closed: bool, span: Span);
    fn horizontal_rule(&mut self, params: Params, span: Span);
    fn macro_block(&mut self, call: MacroCall<'a>, span: Span);
    fn empty_lines(&mut self, count: usize, span: Span);

    fn text(&mut self, text: Cow<'a, str>, span: Span);
    fn soft_break(&mut self, span: Span);
    fn line_break(&mut self, span: Span);
    fn verbatim(&mut self, content: Cow<'a, str>, closed: bool, span: Span);
    fn macro_inline(&mut self, call: MacroCall<'a>, span: Span);
    fn image(&mut self, image: Image<'a>, freestanding: bool, span: Span);
}

/// Which kind of construct ends.
#[derive(Clone, Copy)]
pub(crate) enum End {
    Paragraph,
    Heading,
    Blockquote,
    List,
    ListItem,
    DefinitionList,
    DefinitionItem,
    Table,
    TableRow,
    TableCell,
    Group,
    Style(Style),
    Format,
    Link,
    CaptionedImage,
}

pub(crate) struct Image<'a> {
    pub url: Cow<'a, str>,
    pub alt: Option<String>,
    pub params: Params,
}

pub(crate) struct MacroCall<'a> {
    pub name: Cow<'a, str>,
    pub params: Cow<'a, str>,
    pub content: Option<Cow<'a, str>>,
    pub closed: bool,
}

pub(crate) enum Step {
    Continue,
    /// The next token depends on input past the end of the window.
    NeedMore,
    Done,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Mode {
    Document,
    /// A link label: inline markup only, line breaks included.
    Inline,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Style {
    Bold,
    Italic,
    Underline,
    Strikeout,
    Superscript,
    Subscript,
    Monospace,
}

impl Style {
    fn of(b: u8) -> Option<Style> {
        Some(match b {
            b'*' => Style::Bold,
            b'/' => Style::Italic,
            b'_' => Style::Underline,
            b'-' => Style::Strikeout,
            b'^' => Style::Superscript,
            b',' => Style::Subscript,
            b'#' => Style::Monospace,
            _ => return None,
        })
    }

    pub fn source(self) -> &'static str {
        match self {
            Style::Bold => "**",
            Style::Italic => "//",
            Style::Underline => "__",
            Style::Strikeout => "--",
            Style::Superscript => "^^",
            Style::Subscript => ",,",
            Style::Monospace => "##",
        }
    }

    pub fn marker(self) -> &'static [u8] {
        self.source().as_bytes()
    }
}

/// Formats are independent switches in XWiki: `**a//b**c//` is valid. The tree
/// is made by closing the formats above the one that ends and reopening them.
#[derive(Clone, PartialEq)]
enum Format {
    Style(Style),
    Params(Params),
}

impl Format {
    fn is_same_switch(&self, other: &Format) -> bool {
        match (self, other) {
            (Format::Style(a), Format::Style(b)) => a == b,
            (Format::Params(_), Format::Params(_)) => true,
            _ => false,
        }
    }
}

/// A format that is on and has content.
struct Open {
    format: Format,
    start: usize,
}

/// A format that is on but has no content yet.
struct Suspended {
    format: Format,
    start: usize,
    /// Range of its marker; `None` if it had content earlier.
    marker: Option<Span>,
}

/// A run of text. Escapes leave gaps in the source, which end a segment.
struct TextRun {
    start: usize,
    /// Text before the current segment; empty if there was no gap.
    done: Vec<u8>,
    segment: (usize, usize),
}

/// A macro or verbatim construct whose role (block or inline) is not known
/// until the token after it is seen.
#[derive(Clone, Copy)]
enum Standalone {
    Macro(MacroStart, Option<Content>),
    Verbatim(Content),
}

struct Pending {
    what: Standalone,
    start: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum ListKind {
    Bulleted,
    Numbered,
    Definition,
}

enum Context {
    /// Between blocks.
    Blocks,
    /// `open` is false until there is content.
    Paragraph {
        start: usize,
        open: bool,
    },
    Pending(Pending),
    Heading,
    /// In the innermost item; `run_open` tells whether a run of inline content
    /// is open in it.
    List {
        levels: Vec<Level>,
        run_open: bool,
    },
    /// In a cell.
    Table,
    Quote {
        depth: usize,
        line_open: bool,
    },
}

struct Level {
    kind: ListKind,
}

/// State of the document or of one group.
struct Frame {
    context: Context,
    /// From `(% ... %)` on lines of their own, for the next block.
    params: Option<(usize, Params)>,
    /// Line terminators since the last block, and the ends of the first, the
    /// second and the last of them.
    newlines: usize,
    newline_ends: [usize; 3],
    formats: Vec<Open>,
    suspended: Vec<Suspended>,
    /// A line break that counts only if inline content follows.
    line_break: Option<Span>,
    /// Nothing followed the group that was last in this cell, item or heading.
    after_group: bool,
}

impl Frame {
    fn new(pos: usize) -> Self {
        Frame {
            context: Context::Blocks,
            params: None,
            newlines: 0,
            newline_ends: [pos; 3],
            formats: Vec::new(),
            suspended: Vec::new(),
            line_break: None,
            after_group: false,
        }
    }
}

pub(crate) struct Machine {
    mode: Mode,
    pos: usize,
    /// `pos` is at the beginning of a line.
    line_start: bool,
    /// Never empty until the end of the input.
    frames: Vec<Frame>,
    text: Option<TextRun>,
    /// End of the last construct, for closing the ones that contain it.
    last_end: usize,
    scanner: Scanner,
    pub diagnostics: Vec<Diagnostic>,
}

/// Remove the parameter that has a field of its own in the AST.
fn take_param(params: &mut Params, key: &str) -> Option<String> {
    let i = params.iter().position(|(k, _)| k == key)?;
    Some(params.remove(i).1)
}

impl Machine {
    pub fn new(mode: Mode) -> Self {
        Self::at(mode, 0)
    }

    fn at(mode: Mode, pos: usize) -> Self {
        let mut frame = Frame::new(pos);
        if mode == Mode::Inline {
            frame.context = Context::Paragraph {
                start: pos,
                open: true,
            };
        }
        Machine {
            mode,
            pos,
            line_start: mode == Mode::Document,
            frames: vec![frame],
            text: None,
            last_end: pos,
            scanner: Scanner::default(),
            diagnostics: Vec::new(),
        }
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    /// Input before this offset is no longer needed.
    pub fn needed_from(&self) -> usize {
        let mut from = self.pos;
        if let Some(run) = &self.text {
            from = from.min(run.segment.0);
        }
        if let Some(Frame {
            context: Context::Pending(pending),
            ..
        }) = self.frames.last()
        {
            from = from.min(pending.start);
        }
        from
    }

    fn frame(&mut self) -> &mut Frame {
        self.frames.last_mut().expect("the document frame")
    }

    fn warn(&mut self, start: usize, end: usize, code: &'static str, message: &str) {
        self.diagnostics.push(
            Diagnostic::new(Severity::Warning, message)
                .with_span(Span::new(start, end))
                .with_code(code),
        );
    }

    /// Consume one token. State is unchanged if more input is needed.
    pub fn step<'a>(&mut self, s: Src<'a>, sink: &mut impl Sink<'a>) -> Step {
        match self.token(s, sink) {
            Err(_) => Step::NeedMore,
            Ok(true) => Step::Continue,
            Ok(false) => Step::Done,
        }
    }

    fn token<'a>(&mut self, s: Src<'a>, sink: &mut impl Sink<'a>) -> Lex<bool> {
        let Some(b) = s.at(self.pos)? else {
            self.finish(s, sink);
            return Ok(false);
        };
        if self.line_start {
            if self.line_token(b, s, sink)? {
                return Ok(true);
            }
            let ends_block = match &self.frame().context {
                Context::Quote { .. } => true,
                Context::List { .. } => self.frame().params.is_some(),
                _ => false,
            };
            // The token itself may still need more input; ending the block now
            // is right whatever it turns out to be, unless it is a newline.
            if ends_block && !matches!(b, b'\n' | b'\r') {
                self.end_block(s, sink);
            }
            self.line_start = false;
        }
        self.inline_token(b, s, sink)?;
        Ok(true)
    }

    // ── Line starts ─────────────────────────────────────────────────────────

    /// Tokens of `BEGINNING_OF_LINE`. False if there is none here.
    fn line_token<'a>(&mut self, b: u8, s: Src<'a>, sink: &mut impl Sink<'a>) -> Lex<bool> {
        let p = self.pos;
        match b {
            b'(' => return self.line_params(s, sink),
            b'|' | b'!' => return self.table_row(p, None, s, sink),
            b'>' => {
                let end = s.skip_run(p, b'>')?;
                self.quote_line(end - p, end, s, sink);
                return Ok(true);
            }
            b'-' => {
                let end = s.skip_run(p, b'-')?;
                if end - p < 4 {
                    return Ok(false);
                }
                self.end_block(s, sink);
                self.begin_block(sink);
                let (start, params) = self.take_params(p);
                sink.horizontal_rule(params, Span::new(start, end));
                self.advance(end);
                self.line_start = false;
                return Ok(true);
            }
            _ => {}
        }
        let q = s.skip_spaces(p)?;
        match s.at(q)? {
            Some(b'=') => {
                let run = s.skip_run(q, b'=')?;
                let end = s.skip_spaces(run)?;
                if run - q > 6 {
                    let message = "heading levels end at 6";
                    self.warn(q, run, "xwiki::heading-level", message);
                }
                self.end_block(s, sink);
                self.begin_block(sink);
                let (start, params) = self.take_params(p);
                sink.start_heading((run - q).min(6) as u8, params, Span::new(start, run));
                self.frame().context = Context::Heading;
                self.advance(end);
                self.last_end = run;
                self.line_start = false;
                Ok(true)
            }
            Some(b'*' | b'1' | b':' | b';') => match list_marker(s, q)? {
                Some(marker_end) => {
                    self.list_item(q, marker_end, s, sink);
                    Ok(true)
                }
                None => Ok(false),
            },
            _ => Ok(false),
        }
    }

    /// `(% ... %)` at the start of a line: `BLOCK_PARAMETERS` if it is alone,
    /// or the parameters of a table row.
    fn line_params<'a>(&mut self, s: Src<'a>, sink: &mut impl Sink<'a>) -> Lex<bool> {
        let p = self.pos;
        let Some(end) = self.scanner.params(s, p)? else {
            return Ok(false);
        };
        if group_after_params(s, end)?.is_some() {
            return Ok(false);
        }
        if let Some(line_end) = s.newline(end)? {
            let params = decode_params(s, p, end);
            if !matches!(self.frame().context, Context::List { .. }) {
                self.end_block(s, sink);
                self.begin_block(sink);
            } else {
                self.flush_text(s, sink);
                self.frame().line_break = None;
            }
            self.add_params(p, params);
            self.pos = line_end;
            return Ok(true);
        }
        let cell = s.skip_spaces(end)?;
        if matches!(s.at(cell)?, Some(b'|' | b'!')) {
            return self.table_row(cell, Some((p, end)), s, sink);
        }
        Ok(false)
    }

    fn table_row<'a>(
        &mut self,
        cell: usize,
        params: Option<(usize, usize)>,
        s: Src<'a>,
        sink: &mut impl Sink<'a>,
    ) -> Lex<bool> {
        let Some(marker) = cell_marker(s, cell)? else {
            return Ok(false);
        };
        let cell_params = self.cell_params(marker.end, s)?;
        let start = params.map_or(cell, |r| r.0);
        if matches!(self.frame().context, Context::Table) {
            self.end_inline(s, sink);
            let end = self.last_end;
            sink.end(End::TableCell, end);
            sink.end(End::TableRow, end);
        } else {
            self.end_block(s, sink);
            self.begin_block(sink);
            let (table_start, table_params) = self.take_params(start);
            sink.start_table(table_params, Span::new(table_start, marker.end));
            self.frame().context = Context::Table;
        }
        let row_params = params.map_or_else(Params::new, |(a, b)| decode_params(s, a, b));
        sink.start_table_row(row_params, Span::new(start, marker.end));
        self.start_cell(cell, marker, cell_params, s, sink);
        Ok(true)
    }

    /// `(% ... %)` right after a cell marker: its range, and where the content
    /// begins.
    fn cell_params(&mut self, pos: usize, s: Src<'_>) -> Lex<Option<(usize, usize)>> {
        Ok(match self.scanner.params(s, pos)? {
            Some(end) => Some((end, group_after_params(s, end)?.unwrap_or(end))),
            None => None,
        })
    }

    fn start_cell<'a>(
        &mut self,
        start: usize,
        marker: CellMarker,
        params: Option<(usize, usize)>,
        s: Src<'a>,
        sink: &mut impl Sink<'a>,
    ) {
        let decoded = params.map_or_else(Params::new, |(end, _)| decode_params(s, marker.end, end));
        let end = params.map_or(marker.end, |(end, _)| end);
        sink.start_table_cell(
            marker.is_header,
            marker.bang,
            decoded,
            Span::new(start, end),
        );
        self.advance(params.map_or(end, |(_, content)| content));
        self.last_end = end;
        self.line_start = false;
    }

    fn quote_line<'a>(
        &mut self,
        new_depth: usize,
        end: usize,
        s: Src<'a>,
        sink: &mut impl Sink<'a>,
    ) {
        let p = self.pos;
        let mut old_depth = 0;
        if let Context::Quote { depth, .. } = self.frame().context {
            old_depth = depth;
        } else {
            self.end_block(s, sink);
            self.begin_block(sink);
        }
        self.end_inline(s, sink);
        let last_end = self.last_end;
        for _ in new_depth..old_depth {
            sink.end(End::Blockquote, last_end);
        }
        for level in old_depth..new_depth {
            let (start, params) = if level == 0 {
                self.take_params(p)
            } else {
                (p, Params::new())
            };
            sink.start_blockquote(params, Span::new(start, end));
        }
        sink.start_paragraph(Params::new(), Span::new(p, end));
        self.frame().context = Context::Quote {
            depth: new_depth,
            line_open: true,
        };
        self.advance(end);
        self.line_start = false;
    }

    /// `LIST_ITEM`, the marker being at `start..end` and followed by a space.
    fn list_item<'a>(&mut self, start: usize, end: usize, s: Src<'a>, sink: &mut impl Sink<'a>) {
        let rows = list_rows(s.bytes(start, end));
        if !matches!(self.frame().context, Context::List { .. }) {
            self.end_block(s, sink);
            self.begin_block(sink);
            self.frame().context = Context::List {
                levels: Vec::new(),
                run_open: false,
            };
        }
        self.end_inline(s, sink);
        let mut params = self.frame().params.take();
        let last_end = self.last_end;
        let Context::List { levels, .. } = &mut self.frame().context else {
            unreachable!("set above");
        };
        let shared = levels
            .iter()
            .zip(&rows)
            .take_while(|(level, row)| level.kind == row.kind)
            .count();
        let sibling = shared == rows.len();
        let keep = if sibling { shared - 1 } else { shared };
        for (i, level) in levels.drain(keep..).enumerate().rev() {
            end_item(level.kind, last_end, sink);
            if i > 0 || !sibling {
                end_list(level.kind, last_end, sink);
            }
        }
        for (i, &row) in rows.iter().enumerate().skip(keep) {
            levels.push(Level { kind: row.kind });
            let span = |p: &Option<(usize, Params)>| {
                Span::new(p.as_ref().map_or(start, |(at, _)| *at), end)
            };
            let new_list = i > keep || !sibling;
            if new_list {
                let span = span(&params);
                let list_params = params.take().map_or_else(Params::new, |p| p.1);
                match row.kind {
                    ListKind::Definition => sink.start_definition_list(list_params, span),
                    kind => sink.start_list(kind == ListKind::Numbered, list_params, span),
                }
            }
            let span = span(&params);
            let item_params = params.take().map_or_else(Params::new, |p| p.1);
            match row.kind {
                ListKind::Definition => {
                    sink.start_definition_item(row.is_term, item_params, span);
                }
                _ => sink.start_list_item(item_params, span),
            }
        }
        // The marker includes one space; the rest belongs to the content.
        self.advance(end + 1);
        self.last_end = end;
        self.line_start = false;
    }

    // ── Within a line ───────────────────────────────────────────────────────

    fn inline_token<'a>(&mut self, b: u8, s: Src<'a>, sink: &mut impl Sink<'a>) -> Lex<()> {
        let p = self.pos;
        let document = self.mode == Mode::Document;
        match b {
            b'\n' | b'\r' => return self.newline(s, sink),
            b' ' | b'\t' => {
                let q = s.skip_spaces(p)?;
                if document && self.after_spaces(q, s, sink)? {
                    return Ok(());
                }
                self.push_text(p, p, q, s, sink);
            }
            b'~' => match s.at(p + 1)? {
                None | Some(b'\n' | b'\r') => {
                    self.warn(p, p + 1, "xwiki::dangling-escape", "nothing to escape");
                    self.push_text(p, p, p + 1, s, sink);
                }
                Some(c) => {
                    let end = if is_word(c) {
                        s.skip_word(p + 1)?
                    } else {
                        p + 2
                    };
                    self.push_text(p, p + 1, end, s, sink);
                }
            },
            b'(' => {
                if document && s.starts_with(p, b"(((")? {
                    return self.start_group(p, None, p, s, sink);
                }
                match self.scanner.params(s, p)? {
                    Some(end) => {
                        if document && let Some(group) = group_after_params(s, end)? {
                            return self.start_group(p, Some(end), group, s, sink);
                        }
                        self.format(Format::Params(decode_params(s, p, end)), p, end, s, sink);
                    }
                    None => self.push_text(p, p, p + 1, s, sink),
                }
            }
            b')' if document && self.after_spaces(p, s, sink)? => {}
            b'=' if document && self.after_spaces(p, s, sink)? => {}
            b'|' | b'!' if matches!(self.frame().context, Context::Table) => {
                let Some(marker) = cell_marker(s, p)? else {
                    self.push_text(p, p, p + 1, s, sink);
                    return Ok(());
                };
                let params = self.cell_params(marker.end, s)?;
                self.end_inline(s, sink);
                let end = self.last_end;
                sink.end(End::TableCell, end);
                self.start_cell(p, marker, params, s, sink);
            }
            b'[' => match self.scanner.reference(s, p)? {
                Some(end) => self.reference(p, end, s, sink),
                None => self.push_text(p, p, p + 1, s, sink),
            },
            b'{' => {
                if s.starts_with(p, b"{{{")? {
                    let content = self.scanner.verbatim_content(s, p + 3)?;
                    if !content.closed {
                        self.warn(p, content.end, "xwiki::unclosed-verbatim", "missing `}}}`");
                    }
                    self.standalone(Standalone::Verbatim(content), p, content.end, s, sink);
                } else if let Some(start) = self.scanner.macro_start(s, p)? {
                    let content = if start.self_closing {
                        None
                    } else {
                        let name = s.bytes(start.name.0, start.name.1);
                        Some(self.scanner.macro_content(s, name, start.end)?)
                    };
                    let end = content.map_or(start.end, |c| c.end);
                    if content.is_some_and(|c| !c.closed) {
                        self.warn(p, end, "xwiki::unclosed-macro", "missing macro end tag");
                    }
                    self.standalone(Standalone::Macro(start, content), p, end, s, sink);
                } else {
                    self.push_text(p, p, p + 1, s, sink);
                }
            }
            b'\\' if s.at(p + 1)? == Some(b'\\') => {
                self.content(p, s, sink);
                sink.line_break(Span::new(p, p + 2));
                self.advance(p + 2);
            }
            _ => {
                if let Some(style) = Style::of(b)
                    && s.at(p + 1)? == Some(b)
                {
                    self.format(Format::Style(style), p, p + 2, s, sink);
                } else if is_word(b) {
                    match self.scanner.freestanding(s, p)? {
                        Some(found) => self.freestanding(p, found, s, sink),
                        None => {
                            let end = s.skip_word(p)?;
                            self.push_text(p, p, end, s, sink);
                        }
                    }
                } else {
                    self.push_text(p, p, p + 1, s, sink);
                }
            }
        }
        Ok(())
    }

    /// Tokens that swallow the spaces before them: `(((`, `)))` and the closer
    /// of a heading. `q` is where the spaces end.
    fn after_spaces<'a>(&mut self, q: usize, s: Src<'a>, sink: &mut impl Sink<'a>) -> Lex<bool> {
        match s.at(q)? {
            Some(b'(') if s.starts_with(q, b"(((")? => {
                self.start_group(q, None, q, s, sink)?;
                Ok(true)
            }
            Some(b')') if self.frames.len() > 1 && s.starts_with(q, b")))")? => {
                let next = s.skip_spaces(q + 3)?;
                self.end_group(q + 3, s, sink);
                self.pos = next;
                self.line_start = false;
                Ok(true)
            }
            Some(b'=') if matches!(self.frame().context, Context::Heading) => {
                let end = s.skip_run(q, b'=')?;
                let newline = s.newline(end)?;
                self.end_inline(s, sink);
                sink.end(End::Heading, end);
                let frame = self.frame();
                frame.context = Context::Blocks;
                frame.newlines = usize::from(newline.is_some());
                frame.newline_ends = [newline.unwrap_or(end); 3];
                self.line_start = newline.is_some();
                self.advance(newline.unwrap_or(end));
                self.last_end = end;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn newline<'a>(&mut self, s: Src<'a>, sink: &mut impl Sink<'a>) -> Lex<()> {
        let p = self.pos;
        if self.mode == Mode::Inline {
            let end = s.newline(p)?.unwrap_or(p + 1);
            self.content(p, s, sink);
            sink.soft_break(Span::new(p, end));
            self.advance(end);
            return Ok(());
        }
        let mut count = 0;
        let mut first_end = p;
        let mut second_end = p;
        let mut end = p;
        while let Some(next) = s.newline(end)? {
            count += 1;
            end = next;
            match count {
                1 => first_end = next,
                2 => second_end = next,
                _ => {}
            }
        }
        self.flush_text(s, sink);
        self.pos = end;
        self.line_start = true;
        let frame = self.frame();
        let between_blocks = match frame.context {
            Context::Blocks => true,
            // Parameters after a list belong to no item once the line is blank.
            Context::List { .. } => frame.params.is_some(),
            _ => false,
        };
        if count > 1 || between_blocks {
            if !matches!(frame.context, Context::Blocks) {
                let params = match frame.context {
                    Context::List { .. } => frame.params.take(),
                    _ => None,
                };
                self.end_block(s, sink);
                self.frame().params = params;
            }
            self.empty_params_paragraph(p, sink);
            let frame = self.frame();
            if frame.newlines == 0 {
                frame.newline_ends[0] = first_end;
                frame.newline_ends[1] = second_end;
            } else if frame.newlines == 1 {
                frame.newline_ends[1] = first_end;
            }
            frame.newline_ends[2] = end;
            frame.newlines += count;
        } else if let Context::Quote { .. } = frame.context {
            self.end_inline(s, sink);
        } else if !std::mem::take(&mut frame.after_group) {
            if let Some(b) = frame.line_break {
                let has_markers = frame
                    .suspended
                    .iter()
                    .any(|f| f.marker.is_some_and(|m| m.start > b.start));
                if !has_markers {
                    return Ok(());
                }
                self.content(p, s, sink);
            }
            self.frame().line_break = Some(Span::new(p, first_end));
        }
        Ok(())
    }

    /// Append `from..end` to the current text; the source of it starts at
    /// `start`.
    fn push_text<'a>(
        &mut self,
        start: usize,
        from: usize,
        end: usize,
        s: Src<'a>,
        sink: &mut impl Sink<'a>,
    ) {
        // Void markers don't interrupt the run.
        if !self.frame().suspended.is_empty() {
            self.flush_text(s, sink);
        }
        match &mut self.text {
            Some(run) if run.segment.1 == from => run.segment.1 = end,
            Some(run) => {
                run.done
                    .extend_from_slice(s.bytes(run.segment.0, run.segment.1));
                run.segment = (from, end);
            }
            None => {
                self.content(start, s, sink);
                self.text = Some(TextRun {
                    start,
                    done: Vec::new(),
                    segment: (from, end),
                });
            }
        }
        self.pos = end;
        self.last_end = end;
    }

    fn flush_text<'a>(&mut self, s: Src<'a>, sink: &mut impl Sink<'a>) {
        let Some(mut run) = self.text.take() else {
            return;
        };
        let (from, end) = run.segment;
        let text = if run.done.is_empty() {
            s.text(from, end)
        } else {
            run.done.extend_from_slice(s.bytes(from, end));
            Cow::Owned(String::from_utf8_lossy(&run.done).into_owned())
        };
        if matches!(text, Cow::Owned(_)) && text.contains('\u{FFFD}') {
            self.warn(
                run.start,
                end,
                "xwiki::invalid-utf8",
                "invalid UTF-8 replaced",
            );
        }
        sink.text(text, Span::new(run.start, end));
    }

    fn advance(&mut self, end: usize) {
        self.pos = end;
        self.last_end = end;
    }

    /// Prepare for inline content starting at `at`: open the block that holds
    /// it, emit the line break before it, and open the formats that are on.
    fn content<'a>(&mut self, at: usize, s: Src<'a>, sink: &mut impl Sink<'a>) {
        self.flush_text(s, sink);
        self.frame().after_group = false;
        let marker = self.frame().suspended.iter().find_map(|f| f.marker);
        let marker = marker.map(|m| m.start);
        let mut line_break = self.frame().line_break.take();
        if matches!(self.frame().context, Context::Paragraph { open: false, .. })
            && let Some(b) = line_break
            && marker.is_none_or(|m| m > b.start)
        {
            // Nothing but void markers before it.
            line_break = None;
        }
        let first = [marker, line_break.map(|b| b.start)]
            .into_iter()
            .flatten()
            .fold(at, usize::min);
        if matches!(
            self.frame().context,
            Context::Blocks | Context::Paragraph { open: false, .. }
        ) {
            self.begin_block(sink);
            let begin = match self.frame().context {
                Context::Paragraph { start, .. } => start,
                _ => first,
            };
            let (start, params) = self.take_params(begin);
            sink.start_paragraph(params, Span::new(start, at));
            self.frame().context = Context::Paragraph { start, open: true };
        } else if let Context::Pending(pending) = &self.frame().context {
            let Pending { what, start } = *pending;
            self.begin_block(sink);
            sink.start_paragraph(Params::new(), Span::new(start, at));
            self.frame().context = Context::Paragraph { start, open: true };
            self.emit_standalone(what, start, false, s, sink);
        } else if let Context::List { run_open, .. } = &mut self.frame().context
            && !std::mem::replace(run_open, true)
        {
            sink.start_paragraph(Params::new(), Span::new(first, at));
        }

        let frame = self.frame();
        for Suspended {
            format,
            start: opened,
            marker,
        } in std::mem::take(&mut frame.suspended)
        {
            if let Some(b) = line_break
                && marker.is_some_and(|m| m.start > b.start)
            {
                sink.soft_break(b);
                line_break = None;
            }
            let start = marker
                .map_or(at, |m| m.start)
                .min(line_break.map_or(at, |b| b.start));
            let span = Span::new(start, at);
            match &format {
                Format::Style(style) => sink.start_style(*style, span),
                Format::Params(params) => sink.start_format(params.clone(), span),
            }
            frame.formats.push(Open {
                format,
                start: opened,
            });
        }
        if let Some(b) = line_break {
            sink.soft_break(b);
        }
    }

    // ── Formats ─────────────────────────────────────────────────────────────

    /// The marker at `p..end` toggles a style, or replaces the current
    /// parameters.
    fn format<'a>(
        &mut self,
        format: Format,
        p: usize,
        end: usize,
        s: Src<'a>,
        sink: &mut impl Sink<'a>,
    ) {
        if matches!(self.frame().context, Context::Blocks) {
            self.frame().context = Context::Paragraph {
                start: p,
                open: false,
            };
        }
        let suspended = self
            .frame()
            .suspended
            .iter()
            .position(|f| f.format.is_same_switch(&format));
        if let Some(i) = suspended
            && !self.unused_params(i)
        {
            let old = self.frame().suspended.remove(i);
            if let Some(start) = old.marker {
                self.warn(
                    start.start,
                    end,
                    "xwiki::empty-format",
                    "format without content",
                );
            }
        } else {
            if suspended.is_some() || self.frame().line_break.is_some() && self.is_on(&format) {
                self.content(p, s, sink);
            }
            if self.is_on(&format) {
                self.flush_text(s, sink);
            }
            let frame = self.frame();
            if let Some(i) = frame
                .formats
                .iter()
                .position(|f| f.format.is_same_switch(&format))
            {
                let close_end = match &format {
                    Format::Params(params) if !params.is_empty() => p,
                    _ => end,
                };
                let mut above = Vec::new();
                while frame.formats.len() > i {
                    let closed = frame.formats.pop().expect("longer than i");
                    let last = frame.formats.len() == i;
                    let at = if last { close_end } else { p };
                    end_format(&closed.format, at, sink);
                    if !last {
                        above.push(Suspended {
                            format: closed.format,
                            start: closed.start,
                            marker: None,
                        });
                    }
                }
                above.reverse();
                above.append(&mut frame.suspended);
                frame.suspended = above;
                self.last_end = close_end;
            } else if matches!(format, Format::Style(_)) {
                frame.suspended.push(Suspended {
                    format,
                    start: p,
                    marker: Some(Span::new(p, end)),
                });
                self.pos = end;
                return;
            } else if matches!(&format, Format::Params(params) if params.is_empty()) {
                self.warn(
                    p,
                    end,
                    "xwiki::empty-format",
                    "`(%%)` without parameters to end",
                );
            }
        }
        if let Format::Params(params) = &format
            && !params.is_empty()
        {
            self.frame().suspended.push(Suspended {
                format,
                start: p,
                marker: Some(Span::new(p, end)),
            });
        }
        self.pos = end;
    }

    fn is_on(&mut self, format: &Format) -> bool {
        self.frame()
            .formats
            .iter()
            .any(|f| f.format.is_same_switch(format))
    }

    /// Whether the suspended format is a set of parameters that never applied
    /// to anything. Those are kept as an empty format.
    fn unused_params(&mut self, i: usize) -> bool {
        let f = &self.frame().suspended[i];
        f.marker.is_some() && matches!(f.format, Format::Params(_))
    }

    /// Close the formats. They are reopened after a group, but not after the end
    /// of a block.
    fn end_formats<'a>(&mut self, reopen: bool, s: Src<'a>, sink: &mut impl Sink<'a>) {
        self.flush_text(s, sink);
        let unused = (0..self.frame().suspended.len()).find(|&i| self.unused_params(i));
        if let Some(marker) = unused.and_then(|i| self.frame().suspended[i].marker) {
            self.content(marker.start, s, sink);
            self.last_end = self.last_end.max(marker.end);
        }
        let end = self.last_end;
        let frame = self.frame();
        let mut closed = Vec::new();
        while let Some(Open { format, start }) = frame.formats.pop() {
            end_format(&format, end, sink);
            closed.push(Suspended {
                format,
                start,
                marker: None,
            });
        }
        if reopen {
            closed.reverse();
            closed.append(&mut frame.suspended);
            frame.suspended = closed;
        } else {
            closed.append(&mut frame.suspended);
            for Suspended {
                format,
                start,
                marker,
            } in closed
            {
                if let Some(marker) = marker {
                    let message = "format without content";
                    self.warn(marker.start, marker.end, "xwiki::empty-format", message);
                } else if let Format::Style(style) = format {
                    let message = format!("missing closing `{}`", style.source());
                    self.warn(start, end, "xwiki::unclosed-format", &message);
                }
            }
        }
        self.frame().line_break = None;
    }

    // ── Links, images, macros ───────────────────────────────────────────────

    fn reference<'a>(&mut self, p: usize, end: usize, s: Src<'a>, sink: &mut impl Sink<'a>) {
        self.content(p, s, sink);
        let span = Span::new(p, end);
        let parts = split_reference(s.bytes(p + 2, end - 2), p + 2);
        let mut params = parse_params(&String::from_utf8_lossy(parts.params));
        if let Some(image) = parts.url.strip_prefix(b"image:") {
            let image = Image {
                url: String::from_utf8_lossy(image).into_owned().into(),
                alt: take_param(&mut params, "alt"),
                params,
            };
            if let Some(label) = &parts.label {
                sink.start_captioned_image(image, span);
                self.nested(label, Mode::Document, sink);
                sink.end(End::CaptionedImage, end);
            } else {
                sink.image(image, false, span);
            }
        } else {
            let url = String::from_utf8_lossy(&parts.url).into_owned();
            sink.start_link(url.into(), params, false, span);
            if let Some(label) = &parts.label {
                self.nested(label, Mode::Inline, sink);
            }
            sink.end(End::Link, end);
        }
        self.advance(end);
    }

    /// Parse a label. It is markup in its own right only once a level of escapes
    /// is removed, so it can't be tokenized along with its surroundings. Each
    /// level of nesting doubles the escapes, so depth is logarithmic in length.
    fn nested<'a>(&mut self, label: &Unescaped, mode: Mode, sink: &mut impl Sink<'a>) {
        let src = Src::complete(&label.text);
        let mut machine = Machine::new(mode);
        let mut outer = Label {
            sink,
            at: &label.at,
        };
        while let Step::Continue = machine.step(src, &mut outer) {}
        self.diagnostics
            .extend(machine.diagnostics.into_iter().map(|mut d| {
                d.span = map_span(d.span, &label.at);
                d
            }));
    }

    fn freestanding<'a>(
        &mut self,
        p: usize,
        found: Freestanding,
        s: Src<'a>,
        sink: &mut impl Sink<'a>,
    ) {
        self.content(p, s, sink);
        let end = match found {
            Freestanding::Image(end) => {
                let image = Image {
                    url: s.text(p + b"image:".len(), end),
                    alt: None,
                    params: Params::new(),
                };
                sink.image(image, true, Span::new(p, end));
                end
            }
            Freestanding::Link(end) => {
                sink.start_link(s.text(p, end), Params::new(), true, Span::new(p, end));
                sink.end(End::Link, end);
                end
            }
        };
        self.advance(end);
    }

    fn standalone<'a>(
        &mut self,
        what: Standalone,
        p: usize,
        end: usize,
        s: Src<'a>,
        sink: &mut impl Sink<'a>,
    ) {
        // Block parameters turn a macro into the content of a paragraph.
        let frame = self.frame();
        let begins_block = match frame.context {
            Context::Blocks => true,
            Context::Paragraph { open: false, .. } => frame.suspended.is_empty(),
            _ => false,
        };
        let has_params = frame.params.as_ref().is_some_and(|(_, p)| !p.is_empty());
        if begins_block && (matches!(what, Standalone::Verbatim(_)) || !has_params) {
            if !has_params {
                frame.params = None;
            }
            frame.line_break = None;
            self.frame().context = Context::Pending(Pending { what, start: p });
        } else {
            self.content(p, s, sink);
            self.emit_standalone(what, p, false, s, sink);
        }
        self.advance(end);
    }

    fn emit_standalone<'a>(
        &mut self,
        what: Standalone,
        start: usize,
        block: bool,
        s: Src<'a>,
        sink: &mut impl Sink<'a>,
    ) {
        match what {
            Standalone::Verbatim(c) => {
                let content = unescape_verbatim(s.text(c.range.0, c.range.1));
                let closed = c.closed;
                if block {
                    let (start, params) = self.take_params(start);
                    sink.verbatim_block(params, content, closed, Span::new(start, c.end));
                } else {
                    sink.verbatim(content, closed, Span::new(start, c.end));
                }
            }
            Standalone::Macro(m, c) => {
                let name = s.text(m.name.0, m.name.1);
                let params = s.text(m.params.0, m.params.1);
                let content = c.map(|c| {
                    let (a, b) = if c.closed {
                        trim_macro_content(s, c.range)
                    } else {
                        c.range
                    };
                    s.text(a, b)
                });
                let closed = c.is_none_or(|c| c.closed);
                let span = Span::new(start, c.map_or(m.end, |c| c.end));
                match content {
                    Some(content) if block && name == "code" => {
                        let mut params = parse_params(&params);
                        let language = take_param(&mut params, "language");
                        sink.code_block(language, params, content, closed, span);
                    }
                    content => {
                        let call = MacroCall {
                            name,
                            params,
                            content,
                            closed,
                        };
                        if block {
                            sink.macro_block(call, span);
                        } else {
                            sink.macro_inline(call, span);
                        }
                    }
                }
            }
        }
    }

    // ── Blocks ──────────────────────────────────────────────────────────────

    fn add_params(&mut self, at: usize, params: Params) {
        match &mut self.frame().params {
            Some((_, pending)) => pending.extend(params),
            pending => *pending = Some((at, params)),
        }
    }

    /// Parameters for the block at `start`, and where the block starts with
    /// them included.
    fn take_params(&mut self, start: usize) -> (usize, Params) {
        self.frame()
            .params
            .take()
            .unwrap_or_else(|| (start, Params::new()))
    }

    /// Parameters followed by a blank line apply to an empty paragraph. `end` is
    /// where the line of the parameters ends.
    fn empty_params_paragraph<'a>(&mut self, end: usize, sink: &mut impl Sink<'a>) {
        if let Some((start, params)) = self.frame().params.take()
            && !params.is_empty()
        {
            sink.start_paragraph(params, Span::new(start, end));
            sink.end(End::Paragraph, end);
            // The parameters' own line terminator.
            self.frame().newlines = 1;
            self.frame().newline_ends = [end; 3];
        }
    }

    /// Account for the blank lines before a block. The two line terminators that
    /// separate blocks are not reported.
    fn begin_block<'a>(&mut self, sink: &mut impl Sink<'a>) {
        let frame = self.frame();
        let count = std::mem::take(&mut frame.newlines);
        if count > 2 {
            let [_, start, end] = frame.newline_ends;
            sink.empty_lines(count - 2, Span::new(start, end));
        }
    }

    /// End the inline content of the current line, cell, item or block.
    fn end_inline<'a>(&mut self, s: Src<'a>, sink: &mut impl Sink<'a>) {
        self.end_formats(false, s, sink);
        let end = self.last_end;
        let open = match &mut self.frame().context {
            Context::List { run_open: open, .. }
            | Context::Quote {
                line_open: open, ..
            } => std::mem::take(open),
            _ => false,
        };
        if open {
            sink.end(End::Paragraph, end);
        }
        self.frame().after_group = false;
    }

    /// End the current block, if any.
    fn end_block<'a>(&mut self, s: Src<'a>, sink: &mut impl Sink<'a>) {
        if matches!(self.frame().context, Context::Blocks) {
            return;
        }
        self.end_inline(s, sink);
        let end = self.last_end;
        match std::mem::replace(&mut self.frame().context, Context::Blocks) {
            Context::Blocks => {}
            Context::Paragraph { open: true, .. } => {
                sink.end(End::Paragraph, end);
            }
            Context::Paragraph { open: false, .. } => self.empty_params_paragraph(end, sink),
            Context::Pending(Pending { what, start }) => {
                self.begin_block(sink);
                self.emit_standalone(what, start, true, s, sink);
            }
            Context::Heading => sink.end(End::Heading, end),
            Context::List { levels, .. } => {
                for level in levels.iter().rev() {
                    end_item(level.kind, end, sink);
                    end_list(level.kind, end, sink);
                }
            }
            Context::Table => {
                sink.end(End::TableCell, end);
                sink.end(End::TableRow, end);
                sink.end(End::Table, end);
            }
            Context::Quote { depth, .. } => {
                for _ in 0..depth {
                    sink.end(End::Blockquote, end);
                }
            }
        }
        let frame = self.frame();
        frame.newlines = 0;
        frame.newline_ends = [end; 3];
    }

    /// `start` is where the parameters are, if any; `open` where the `(((` is.
    fn start_group<'a>(
        &mut self,
        start: usize,
        params_end: Option<usize>,
        open: usize,
        s: Src<'a>,
        sink: &mut impl Sink<'a>,
    ) -> Lex<()> {
        let content = s.skip_spaces(open + 3)?;
        let own = params_end.map_or_else(Params::new, |end| decode_params(s, start, end));
        let (start, params) = match self.frame().context {
            Context::Heading | Context::Table | Context::List { .. } => {
                self.end_formats(true, s, sink);
                let end = self.last_end;
                if let Context::List { run_open, .. } = &mut self.frame().context
                    && std::mem::take(run_open)
                {
                    sink.end(End::Paragraph, end);
                }
                (start, own)
            }
            _ => {
                self.end_block(s, sink);
                self.begin_block(sink);
                let (start, mut params) = self.take_params(start);
                params.extend(own);
                (start, params)
            }
        };
        sink.start_group(params, Span::new(start, open + 3));
        self.last_end = open + 3;
        self.pos = content;
        self.line_start = true;
        self.frames.push(Frame::new(content));
        Ok(())
    }

    fn end_group<'a>(&mut self, end: usize, s: Src<'a>, sink: &mut impl Sink<'a>) {
        self.end_blocks(s, sink);
        self.frames.pop();
        sink.end(End::Group, end);
        self.last_end = end;
        let frame = self.frame();
        frame.after_group = !matches!(frame.context, Context::Blocks);
        frame.newlines = 0;
        frame.newline_ends = [end; 3];
    }

    /// End the last block of the document or a group.
    fn end_blocks<'a>(&mut self, s: Src<'a>, sink: &mut impl Sink<'a>) {
        let params = match self.frame().context {
            Context::List { .. } => self.frame().params.take(),
            _ => None,
        };
        self.end_block(s, sink);
        if params.is_some() {
            self.frame().params = params;
        }
        self.empty_params_paragraph(self.pos, sink);
        let frame = self.frame();
        if frame.newlines > 2 {
            let count = std::mem::take(&mut frame.newlines) - 1;
            let [start, _, end] = frame.newline_ends;
            sink.empty_lines(count, Span::new(start, end));
        }
    }

    fn finish<'a>(&mut self, s: Src<'a>, sink: &mut impl Sink<'a>) {
        if self.mode == Mode::Inline {
            self.end_formats(false, s, sink);
            return;
        }
        while self.frames.len() > 1 {
            let end = self.pos;
            self.warn(end, end, "xwiki::unclosed-group", "missing `)))`");
            let last_end = self.last_end;
            self.end_group(last_end, s, sink);
        }
        self.end_blocks(s, sink);
    }
}

/// Passes on the constructs of a label, which is parsed from a copy without its
/// escapes: `at` maps the offsets in the copy to the input.
struct Label<'l, 'a> {
    /// Not generic: labels nest, and so would the type.
    sink: &'l mut dyn Sink<'a>,
    at: &'l [usize],
}

impl Label<'_, '_> {
    fn map(&self, span: Span) -> Span {
        map_span(span, self.at)
    }
}

fn owned<'a>(s: Cow<'_, str>) -> Cow<'a, str> {
    Cow::Owned(s.into_owned())
}

impl Image<'_> {
    fn into_owned<'a>(self) -> Image<'a> {
        Image {
            url: owned(self.url),
            alt: self.alt,
            params: self.params,
        }
    }
}

impl MacroCall<'_> {
    fn into_owned<'a>(self) -> MacroCall<'a> {
        MacroCall {
            name: owned(self.name),
            params: owned(self.params),
            content: self.content.map(owned),
            closed: self.closed,
        }
    }
}

#[rustfmt::skip]
impl<'s> Sink<'s> for Label<'_, '_> {
    fn start_paragraph(&mut self, params: Params, span: Span) {
        self.sink.start_paragraph(params, self.map(span));
    }
    fn start_heading(&mut self, level: u8, params: Params, span: Span) {
        self.sink.start_heading(level, params, self.map(span));
    }
    fn start_blockquote(&mut self, params: Params, span: Span) {
        self.sink.start_blockquote(params, self.map(span));
    }
    fn start_list(&mut self, ordered: bool, params: Params, span: Span) {
        self.sink.start_list(ordered, params, self.map(span));
    }
    fn start_list_item(&mut self, params: Params, span: Span) {
        self.sink.start_list_item(params, self.map(span));
    }
    fn start_definition_list(&mut self, params: Params, span: Span) {
        self.sink.start_definition_list(params, self.map(span));
    }
    fn start_definition_item(&mut self, is_term: bool, params: Params, span: Span) {
        self.sink.start_definition_item(is_term, params, self.map(span));
    }
    fn start_table(&mut self, params: Params, span: Span) {
        self.sink.start_table(params, self.map(span));
    }
    fn start_table_row(&mut self, params: Params, span: Span) {
        self.sink.start_table_row(params, self.map(span));
    }
    fn start_table_cell(&mut self, is_header: bool, bang: bool, params: Params, span: Span) {
        self.sink.start_table_cell(is_header, bang, params, self.map(span));
    }
    fn start_group(&mut self, params: Params, span: Span) {
        self.sink.start_group(params, self.map(span));
    }
    fn start_style(&mut self, style: Style, span: Span) {
        self.sink.start_style(style, self.map(span));
    }
    fn start_format(&mut self, params: Params, span: Span) {
        self.sink.start_format(params, self.map(span));
    }
    fn start_link(&mut self, url: Cow<'s, str>, params: Params, freestanding: bool, span: Span) {
        self.sink.start_link(owned(url), params, freestanding, self.map(span));
    }
    fn start_captioned_image(&mut self, image: Image<'s>, span: Span) {
        self.sink.start_captioned_image(image.into_owned(), self.map(span));
    }
    fn end(&mut self, what: End, at: usize) {
        self.sink.end(what, self.map(Span::new(at, at)).end);
    }
    fn code_block(&mut self, language: Option<String>, params: Params, content: Cow<'s, str>, closed: bool, span: Span) {
        self.sink.code_block(language, params, owned(content), closed, self.map(span));
    }
    fn verbatim_block(&mut self, params: Params, content: Cow<'s, str>, closed: bool, span: Span) {
        self.sink.verbatim_block(params, owned(content), closed, self.map(span));
    }
    fn horizontal_rule(&mut self, params: Params, span: Span) {
        self.sink.horizontal_rule(params, self.map(span));
    }
    fn macro_block(&mut self, call: MacroCall<'s>, span: Span) {
        self.sink.macro_block(call.into_owned(), self.map(span));
    }
    fn empty_lines(&mut self, count: usize, span: Span) {
        self.sink.empty_lines(count, self.map(span));
    }
    fn text(&mut self, text: Cow<'s, str>, span: Span) {
        self.sink.text(owned(text), self.map(span));
    }
    fn soft_break(&mut self, span: Span) {
        self.sink.soft_break(self.map(span));
    }
    fn line_break(&mut self, span: Span) {
        self.sink.line_break(self.map(span));
    }
    fn verbatim(&mut self, content: Cow<'s, str>, closed: bool, span: Span) {
        self.sink.verbatim(owned(content), closed, self.map(span));
    }
    fn macro_inline(&mut self, call: MacroCall<'s>, span: Span) {
        self.sink.macro_inline(call.into_owned(), self.map(span));
    }
    fn image(&mut self, image: Image<'s>, freestanding: bool, span: Span) {
        self.sink.image(image.into_owned(), freestanding, self.map(span));
    }
}

/// Map a span of an unescaped label to the input it came from.
fn map_span(span: Span, at: &[usize]) -> Span {
    let Some(&last) = at.last() else {
        return Span::NONE;
    };
    let start = at.get(span.start).copied().unwrap_or(last + 1);
    let end = match span.end.checked_sub(1) {
        Some(i) => at.get(i).copied().unwrap_or(last) + 1,
        None => start,
    };
    Span::new(start, end)
}

fn end_format<'a>(format: &Format, at: usize, sink: &mut impl Sink<'a>) {
    let what = match format {
        Format::Style(style) => End::Style(*style),
        Format::Params(_) => End::Format,
    };
    sink.end(what, at);
}

fn end_item<'a>(kind: ListKind, at: usize, sink: &mut impl Sink<'a>) {
    let what = match kind {
        ListKind::Definition => End::DefinitionItem,
        _ => End::ListItem,
    };
    sink.end(what, at);
}

fn end_list<'a>(kind: ListKind, at: usize, sink: &mut impl Sink<'a>) {
    let what = match kind {
        ListKind::Definition => End::DefinitionList,
        _ => End::List,
    };
    sink.end(what, at);
}

fn decode_params(s: Src<'_>, start: usize, end: usize) -> Params {
    parse_params(&s.text(start + 2, end - 2))
}

/// `DOC_PARAMETERS`: offset of the `(((` the parameters ending at `end` apply
/// to. It may be on the next line.
fn group_after_params(s: Src<'_>, end: usize) -> Lex<Option<usize>> {
    let mut i = s.skip_spaces(end)?;
    if let Some(next) = s.newline(i)? {
        i = s.skip_spaces(next)?;
    }
    Ok(s.starts_with(i, b"(((")?.then_some(i))
}

#[derive(Clone, Copy)]
struct CellMarker {
    is_header: bool,
    bang: bool,
    end: usize,
}

fn cell_marker(s: Src<'_>, p: usize) -> Lex<Option<CellMarker>> {
    let (is_header, bang, len) = match (s.at(p)?, s.at(p + 1)) {
        (Some(b'|'), Ok(Some(b'='))) => (true, false, 2),
        (Some(b'|'), Ok(_)) => (false, false, 1),
        (Some(b'!'), Ok(Some(b'='))) => (true, true, 2),
        (Some(b'!'), Ok(Some(b'!'))) => (false, true, 2),
        (Some(b'|' | b'!'), Err(need)) => return Err(need),
        _ => return Ok(None),
    };
    Ok(Some(CellMarker {
        is_header,
        bang,
        end: p + len,
    }))
}

/// `LIST_ITEM` at `p`, without the space that must follow: its end.
fn list_marker(s: Src<'_>, p: usize) -> Lex<Option<usize>> {
    let mut i = p;
    let mut has_one = false;
    while let Some(b @ (b'*' | b'1')) = s.at(i)? {
        has_one |= b == b'1';
        i += 1;
    }
    if i > p && s.at(i)? == Some(b'.') {
        i += 1;
    } else if has_one {
        return Ok(None);
    }
    while matches!(s.at(i)?, Some(b':' | b';')) {
        i += 1;
    }
    Ok(matches!(s.at(i)?, Some(b' ' | b'\t')).then_some(i))
}

#[derive(Clone, Copy)]
struct Row {
    kind: ListKind,
    is_term: bool,
}

/// One row per level of a list marker. A term has no sublevels, and `;:` stands
/// for `:`.
fn list_rows(marker: &[u8]) -> Vec<Row> {
    let mut rows = Vec::with_capacity(marker.len());
    let mut bytes = marker.iter().peekable();
    while let Some(&b) = bytes.next() {
        let (kind, is_term) = match b {
            b'*' => (ListKind::Bulleted, false),
            b'1' => (ListKind::Numbered, false),
            b';' if bytes.peek() == Some(&&b':') => continue,
            b';' => (ListKind::Definition, true),
            b':' => (ListKind::Definition, false),
            _ => continue,
        };
        rows.push(Row { kind, is_term });
        if is_term {
            break;
        }
    }
    rows
}
