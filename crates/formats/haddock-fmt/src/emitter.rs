//! Turns events into Haddock markup.
//!
//! Text is escaped only where Haddock would take it for markup. Where a
//! backslash can't do that, a character reference is used: it also ends a run
//! of ordinary characters, after which markup is recognized again (see
//! [`crate::inline`]).

use std::borrow::Cow;

use crate::ast::{ImageSyntax, LinkSyntax, ListMarker};
use crate::block::{ListKind, is_version, marker};
use crate::events::Event;
use crate::inline::{Scanner, URL_SCHEMES, URL_TRAILERS};
use crate::source::{is_blank, is_space};
use crate::table::{self, DrawnCell};

/// What Haddock can't express, and what is written instead.
mod loss {
    pub const NESTED: &str = "bold, emphasis, monospace and links can't contain their own kind; the inner one is dropped";
    pub const EMPTY: &str = "empty paragraphs, lists, tables and markup are left out";
    pub const EMPTY_HEADING: &str = "an empty heading is written with a space as its title";
    pub const EMPTY_LABEL: &str = "an empty link label or term is written as a space";
    pub const SOLE_CODE: &str = "a paragraph that consists of monospace text reads as a code block";
    pub const ADJACENT_LISTS: &str = "adjacent lists of the same kind read as one list";
    pub const MATH: &str = "math that contains the delimiter of its own or of enclosing markup is \
         written as text";
    pub const MATH_LINES: &str = "line breaks in math are written as spaces";
    pub const NAME: &str = "an identifier or module that Haddock wouldn't recognize is written as \
         text";
    pub const ANCHOR: &str = "an anchor whose name Haddock wouldn't recognize is left out";
    pub const LABEL: &str = "markup, line breaks and outer spaces in the label of <url label> are \
         dropped";
    pub const URL_SPACE: &str = "white space in a URL is percent-encoded";
    pub const TABLE: &str = "cells are added or spans shortened so that the table forms a grid";
    pub const HEADER: &str = "header rows below other rows are written as ordinary rows";
    pub const VERBATIM: &str = "line breaks or outer spaces of a code block, example or property \
         can't be written as they are";
    pub const VERSION: &str = "@since takes only a dotted version number; this reads as text";
}

/// Where a passage of inline markup is, which determines what it could be
/// mistaken for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Passage {
    /// At the start of a paragraph.
    Paragraph,
    /// After a list marker. Later lines could start another item.
    Item(ListKind),
    Heading,
    Term,
    /// Code block content.
    Code,
    Cell,
}

/// What follows a piece of text.
#[derive(Clone, Copy)]
enum After<'a> {
    Text(&'a str),
    Markup(Markup),
    /// The end of the container or passage.
    End,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Markup {
    /// Recognized anywhere.
    Delimited,
    /// Starts with `[`.
    Bracket,
    /// An identifier without namespace.
    Quote,
    /// Not recognized within a run of ordinary characters.
    AtRunStart,
}

enum BlockFrame {
    List {
        started: bool,
        /// The last item had nested paragraphs, which a blank line must end.
        nested: bool,
    },
    Item {
        kind: ListKind,
        content: ItemContent,
        /// The kind of the last block, if that is a list.
        last_list: Option<ListKind>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemContent {
    None,
    MarkerLine,
    Nested,
}

enum InlineFrame {
    /// Closing delimiter, and the output length after the opening one.
    Delimited {
        delimiter: &'static str,
        start: usize,
        /// Length of `Emitter::brackets` at the start.
        brackets: usize,
        /// `at_start`, `first_in_line` and `in_run` before the opening
        /// delimiter, to go back to if the content is empty.
        before: [bool; 3],
    },
    /// A container within one of the same kind: left out.
    Skipped,
    /// `(target)` to write after the label.
    Bracketed { target: String, start: usize },
    /// `<url label>` or `<<url label>>`; only the text of the label is kept.
    Angle {
        url: String,
        double: bool,
        label: String,
        /// Number of open links and images within the label.
        nested: usize,
    },
    /// An unlabeled module link or bare URL. It has no content.
    Leaf,
}

#[derive(Default)]
struct TableState {
    rows: Vec<Vec<DrawnCell>>,
    header: usize,
    outer_out: String,
    colspan: usize,
    rowspan: usize,
}

#[derive(Default)]
struct Open {
    code: bool,
    strong: bool,
    emphasis: bool,
    label: usize,
}

pub(crate) struct Emitter {
    pub out: String,
    /// Each message at most once.
    pub losses: Vec<&'static str>,
    /// The current output line is empty; indentation is still to be written.
    line_start: bool,
    /// Number of list items that the current block is nested in.
    depth: usize,
    /// Whether a block was written at the top level.
    started: bool,
    /// Like `BlockFrame::Item::last_list`, at the top level.
    last_list: Option<ListKind>,
    blocks: Vec<BlockFrame>,
    /// A paragraph whose content hasn't started.
    pending_paragraph: bool,
    table: Option<TableState>,

    passage: Passage,
    /// Whether the last definition term is followed by `:`.
    colon: bool,
    inlines: Vec<InlineFrame>,
    open: Open,
    /// The last character of a text, held until it is known what follows.
    tail: Option<char>,
    /// A bare URL, held likewise.
    auto_url: Option<String>,
    /// The output ends in a run of ordinary characters.
    in_run: bool,
    /// Nothing was written in the passage or container yet.
    at_start: bool,
    /// Only white space was written since the last line break of the passage.
    first_in_line: bool,
    /// The previous character, if it was text.
    prev: Option<char>,
    /// Each unescaped `[` in `out` that no unescaped `]` follows yet, and
    /// whether it is within a run. If the next one is that of a link, they have
    /// to be escaped, or else the link would start there.
    brackets: Vec<(usize, bool)>,
    /// Only white space came after an unescaped `]` of the text.
    after_bracket: bool,
    /// The last inline was an identifier, and nothing came after it that would
    /// keep a further quote from extending it.
    in_name: bool,
    /// The passage consists of a single `@...@` so far.
    sole_code: bool,
}

impl Default for Emitter {
    fn default() -> Self {
        Emitter {
            out: String::new(),
            losses: Vec::new(),
            line_start: true,
            depth: 0,
            started: false,
            last_list: None,
            blocks: Vec::new(),
            pending_paragraph: false,
            table: None,
            passage: Passage::Paragraph,
            colon: true,
            inlines: Vec::new(),
            open: Open::default(),
            tail: None,
            auto_url: None,
            in_run: false,
            at_start: true,
            first_in_line: true,
            prev: None,
            brackets: Vec::new(),
            after_bracket: false,
            in_name: false,
            sole_code: false,
        }
    }
}

impl Emitter {
    /// Whether everything in `out` is final.
    pub fn is_settled(&self) -> bool {
        self.table.is_none()
            && self.brackets.is_empty()
            && self.inlines.len() == usize::from(self.in_fence())
    }

    fn lose(&mut self, loss: &'static str) {
        if !self.losses.contains(&loss) {
            self.losses.push(loss);
        }
    }

    /// Complete a document whose events broke off.
    pub fn finish(&mut self) {
        self.end_passage();
        if !self.line_start {
            self.newline();
        }
    }

    pub fn event(&mut self, event: Event<'_>) {
        if let Some(InlineFrame::Angle { label, nested, .. }) = self.inlines.last_mut() {
            match &event {
                Event::StartLink { .. }
                | Event::StartImage { .. }
                | Event::StartModuleLink { .. } => {
                    *nested += 1;
                    self.lose(loss::LABEL);
                    return;
                }
                Event::EndLink | Event::EndImage | Event::EndModuleLink if *nested > 0 => {
                    *nested -= 1;
                    return;
                }
                Event::Text(s) => {
                    label.push_str(s);
                    return;
                }
                Event::MathInline(s)
                | Event::MathDisplay(s)
                | Event::Identifier { name: s, .. } => {
                    label.push_str(s);
                    self.lose(loss::LABEL);
                    return;
                }
                Event::EndLink | Event::EndImage => {}
                _ => {
                    self.lose(loss::LABEL);
                    return;
                }
            }
        }
        match event {
            Event::StartParagraph => self.pending_paragraph = true,
            Event::EndParagraph => {
                if std::mem::take(&mut self.pending_paragraph) {
                    self.lose(loss::EMPTY);
                    return;
                }
                self.end_passage();
                self.newline();
                if self.sole_code && self.passage != Passage::Item(ListKind::Definition) {
                    self.lose(loss::SOLE_CODE);
                }
            }
            Event::StartHeading { level } => {
                self.start_block();
                for _ in 0..level.clamp(1, 6) {
                    self.write("=");
                }
                self.write(" ");
                self.start_passage(Passage::Heading);
            }
            Event::EndHeading => {
                self.end_passage();
                if self.at_start {
                    // Without a title it would be text.
                    self.lose(loss::EMPTY_HEADING);
                    self.write("\\ ");
                }
                self.newline();
            }
            Event::CodeBlock { content } => {
                self.start_block();
                for line in content.split('\n') {
                    if line.ends_with('\r') {
                        self.lose(loss::VERBATIM);
                    }
                    self.write(">");
                    if !line.is_empty() {
                        self.write(" ");
                        self.write(line);
                    }
                    self.newline();
                }
            }
            Event::StartAtCodeBlock { fenced } => {
                self.start_block();
                self.write("@");
                if fenced {
                    self.newline();
                }
                self.start_passage(Passage::Code);
                self.at_start = !fenced;
                self.inlines.push(InlineFrame::Delimited {
                    delimiter: if fenced { "\n@" } else { "@" },
                    start: self.out.len(),
                    brackets: 0,
                    before: [true, false, false],
                });
                self.open.code = true;
            }
            Event::EndAtCodeBlock => {
                self.settle(After::End);
                if let Some(InlineFrame::Delimited {
                    delimiter, start, ..
                }) = self.inlines.pop()
                {
                    if delimiter == "\n@" {
                        self.newline();
                    } else if self.out.len() == start {
                        // `@@` is text.
                        self.newline();
                        self.newline();
                    }
                    self.write("@");
                }
                self.end_passage();
                self.newline();
            }
            Event::StartUnorderedList | Event::StartOrderedList | Event::StartDefinitionList => {
                self.blocks.push(BlockFrame::List {
                    started: false,
                    nested: false,
                });
            }
            Event::EndUnorderedList | Event::EndOrderedList | Event::EndDefinitionList => {
                if let Some(BlockFrame::List { started: false, .. }) = self.blocks.pop() {
                    self.lose(loss::EMPTY);
                }
            }
            Event::StartListItem { marker } => {
                self.start_item(match &marker {
                    ListMarker::Asterisk | ListMarker::Dash => ListKind::Unordered,
                    ListMarker::Paren(_) | ListMarker::Dot(_) => ListKind::Ordered,
                });
                let kind = match &marker {
                    ListMarker::Asterisk => {
                        self.write("*");
                        ListKind::Unordered
                    }
                    ListMarker::Dash => {
                        self.write("-");
                        ListKind::Unordered
                    }
                    ListMarker::Paren(number) => {
                        self.write("(");
                        self.write(number);
                        self.write(")");
                        ListKind::Ordered
                    }
                    ListMarker::Dot(number) => {
                        self.write(number);
                        self.write(".");
                        ListKind::Ordered
                    }
                };
                self.blocks.push(BlockFrame::Item {
                    kind,
                    content: ItemContent::None,
                    last_list: None,
                });
            }
            Event::StartDefinitionTerm { colon } => {
                self.start_item(ListKind::Definition);
                self.colon = colon;
                self.write("[");
                self.start_passage(Passage::Term);
                self.open.label = 1;
                self.inlines.push(InlineFrame::Bracketed {
                    target: if colon { ":" } else { "" }.to_string(),
                    start: self.out.len(),
                });
            }
            Event::EndDefinitionTerm => {
                self.end_bracketed();
                self.end_passage();
            }
            Event::StartDefinitionDesc => self.blocks.push(BlockFrame::Item {
                kind: ListKind::Definition,
                content: ItemContent::None,
                last_list: None,
            }),
            Event::EndListItem | Event::EndDefinitionDesc => self.end_item(),
            Event::DocTest { expression, result } => {
                self.start_block();
                let is_exact = |line: &str| {
                    let start = line.trim_start_matches(is_space);
                    let blank = start.is_empty() && !line.is_empty();
                    !blank
                        && line != "<BLANKLINE>"
                        && !line.ends_with('\r')
                        && !start.starts_with(">>>")
                };
                if !is_trimmed_line(&expression)
                    || !result.iter().flat_map(|r| r.split('\n')).all(is_exact)
                {
                    self.lose(loss::VERBATIM);
                }
                self.write(">>>");
                if !expression.is_empty() {
                    self.write(" ");
                    self.write(&expression.replace('\n', " "));
                }
                self.newline();
                for line in result.iter().flat_map(|result| result.split('\n')) {
                    self.write(if is_blank(line) { "<BLANKLINE>" } else { line });
                    self.newline();
                }
            }
            Event::Property { content } => {
                self.start_block();
                if content.is_empty() || !is_trimmed_line(&content) {
                    self.lose(loss::VERBATIM);
                }
                self.write("prop> ");
                self.write(&content.replace('\n', " "));
                self.newline();
            }
            Event::Since { version } => {
                self.start_block();
                if !is_version(&version) {
                    self.lose(loss::VERSION);
                }
                self.write("@since ");
                self.write(&version.replace('\n', " "));
                self.newline();
            }
            Event::StartTable => {
                self.table = Some(TableState::default());
                self.line_start = false;
            }
            Event::StartTableRow { header } => {
                if let Some(table) = &mut self.table {
                    // A header can only be at the top.
                    let below = header && table.header < table.rows.len();
                    table.header += usize::from(header && !below);
                    table.rows.push(Vec::new());
                    if below {
                        self.lose(loss::HEADER);
                    }
                }
            }
            Event::EndTableRow => {}
            Event::StartTableCell { colspan, rowspan } => {
                if let Some(table) = &mut self.table {
                    table.colspan = colspan;
                    table.rowspan = rowspan;
                    table.outer_out = std::mem::take(&mut self.out);
                }
                self.start_passage(Passage::Cell);
            }
            Event::EndTableCell => {
                self.end_passage();
                if let Some(table) = &mut self.table {
                    let outer = std::mem::take(&mut table.outer_out);
                    let cell = DrawnCell {
                        colspan: table.colspan,
                        rowspan: table.rowspan,
                        text: std::mem::replace(&mut self.out, outer),
                    };
                    if let Some(row) = table.rows.last_mut() {
                        row.push(cell);
                    }
                }
            }
            Event::EndTable => {
                let (lines, exact) = self
                    .table
                    .take()
                    .map(|table| table::draw(&table.rows, table.header))
                    .unwrap_or_default();
                if lines.is_empty() {
                    self.lose(loss::EMPTY);
                } else if !exact {
                    self.lose(loss::TABLE);
                }
                self.line_start = true;
                if !lines.is_empty() {
                    self.start_block();
                    for line in lines {
                        self.write(&line);
                        self.newline();
                    }
                }
            }

            Event::Text(text) => self.text(&text),
            Event::StartCode => self.start_delimited("@"),
            Event::StartStrong => self.start_delimited("__"),
            Event::StartEmphasis => self.start_delimited("/"),
            Event::EndCode | Event::EndStrong | Event::EndEmphasis => self.end_delimited(),
            Event::Identifier {
                namespace,
                open,
                name,
                close,
            } => {
                let mut raw = String::with_capacity(name.len() + 3);
                raw.extend(namespace);
                raw.push(open);
                raw.push_str(&name);
                raw.push(close);
                // A quote after an identifier would extend that.
                if self.in_name || !self.is_recognized(&raw) {
                    self.lose(loss::NAME);
                    self.text(&name);
                    return;
                }
                self.start_markup(match namespace {
                    Some(_) => Markup::AtRunStart,
                    None => Markup::Quote,
                });
                self.write_raw(&raw);
                self.in_name = true;
            }
            Event::StartModuleLink { module, labeled } => {
                let raw = format!("\"{module}\"");
                let recognized = self.is_recognized(&raw);
                if labeled {
                    if recognized && self.open.label == 0 {
                        self.start_bracketed("[", format!("({raw})"));
                    } else {
                        self.lose(if recognized { loss::NESTED } else { loss::NAME });
                        self.inlines.push(InlineFrame::Skipped);
                    }
                    return;
                }
                if recognized {
                    self.start_markup(Markup::Delimited);
                    self.write_raw(&raw);
                } else {
                    self.lose(loss::NAME);
                    self.text(&module);
                }
                self.inlines.push(InlineFrame::Leaf);
            }
            Event::StartLink { url, syntax } => match syntax {
                LinkSyntax::Markdown if !url.is_empty() && self.open.label == 0 => {
                    let target = self.target(&url);
                    self.start_bracketed("[", target);
                }
                LinkSyntax::Auto if self.is_auto_url(&url) => {
                    self.start_markup(Markup::AtRunStart);
                    self.auto_url = Some(url.into_owned());
                    self.inlines.push(InlineFrame::Leaf);
                }
                _ => self.start_angle(&url, false),
            },
            Event::StartImage { url, syntax } => match syntax {
                ImageSyntax::Markdown if !url.is_empty() && self.open.label == 0 => {
                    let target = self.target(&url);
                    self.start_bracketed("![", target);
                }
                _ => self.start_angle(&url, true),
            },
            Event::EndModuleLink | Event::EndLink | Event::EndImage => match self.inlines.last() {
                Some(InlineFrame::Bracketed { .. }) => {
                    self.end_bracketed();
                    self.open.label = self.open.label.saturating_sub(1);
                }
                Some(InlineFrame::Angle { .. }) => self.end_angle(),
                _ => {
                    self.inlines.pop();
                }
            },
            Event::Anchor(name) => {
                let raw = format!("#{name}#");
                if self.is_recognized(&raw) {
                    self.start_markup(Markup::Delimited);
                    self.write_raw(&raw);
                } else {
                    self.lose(loss::ANCHOR);
                }
            }
            Event::MathInline(tex) => self.math(&tex, "\\(", "\\)"),
            Event::MathDisplay(tex) => self.math(&tex, "\\[", "\\]"),
        }
    }

    // ── Raw output ────────────────────────────────────────────────────────

    /// Write text without line breaks.
    fn write(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        if std::mem::take(&mut self.line_start) {
            for _ in 0..self.depth {
                self.out.push_str("    ");
            }
        }
        self.out.push_str(s);
    }

    fn write_lines(&mut self, s: &str) {
        for (i, line) in s.split('\n').enumerate() {
            if i > 0 {
                self.newline();
            }
            self.write(line);
        }
    }

    /// Write markup whose content can't be escaped.
    fn write_raw(&mut self, raw: &str) {
        if raw.contains(']') {
            self.escape_brackets();
        }
        self.write_lines(raw);
    }

    fn newline(&mut self) {
        self.out.push('\n');
        // Lines of a table cell are indented when the table is drawn.
        self.line_start = self.table.is_none();
    }

    // ── Blocks ────────────────────────────────────────────────────────────

    /// Separate a block from what precedes it.
    fn start_block(&mut self) {
        match self.blocks.last_mut() {
            Some(BlockFrame::Item {
                content, last_list, ..
            }) => {
                *last_list = None;
                let before = std::mem::replace(content, ItemContent::Nested);
                if before == ItemContent::None {
                    self.newline();
                }
                self.newline();
                if before != ItemContent::Nested {
                    self.depth += 1;
                }
            }
            Some(BlockFrame::List { .. }) => {}
            None => {
                self.last_list = None;
                if std::mem::replace(&mut self.started, true) {
                    self.newline();
                }
            }
        }
    }

    fn start_item(&mut self, kind: ListKind) {
        let Some(BlockFrame::List { started, nested }) = self.blocks.last_mut() else {
            return;
        };
        if std::mem::replace(started, true) {
            if std::mem::take(nested) {
                self.newline();
            }
            return;
        }
        let list = self.blocks.pop();
        if self.last_list() == Some(kind) {
            self.lose(loss::ADJACENT_LISTS);
        }
        self.start_block();
        match self.blocks.last_mut() {
            Some(BlockFrame::Item { last_list, .. }) => *last_list = Some(kind),
            _ => self.last_list = Some(kind),
        }
        self.blocks.extend(list);
    }

    /// The kind of the last block at the current level, if it is a list.
    fn last_list(&self) -> Option<ListKind> {
        match self.blocks.last() {
            Some(BlockFrame::Item { last_list, .. }) => *last_list,
            _ => self.last_list,
        }
    }

    fn end_item(&mut self) {
        if let Some(BlockFrame::Item { content, .. }) = self.blocks.pop() {
            match content {
                ItemContent::None => self.newline(),
                ItemContent::MarkerLine => {}
                ItemContent::Nested => {
                    self.depth -= 1;
                    if let Some(BlockFrame::List { nested, .. }) = self.blocks.last_mut() {
                        *nested = true;
                    }
                }
            }
        }
    }

    /// Start a pending paragraph, now that it is known not to be empty.
    fn ensure_paragraph(&mut self) {
        if !std::mem::take(&mut self.pending_paragraph) {
            return;
        }
        if let Some(BlockFrame::Item { kind, content, .. }) = self.blocks.last_mut()
            && *content == ItemContent::None
        {
            *content = ItemContent::MarkerLine;
            let kind = *kind;
            self.write(" ");
            self.start_passage(Passage::Item(kind));
        } else {
            self.start_block();
            self.start_passage(Passage::Paragraph);
        }
    }

    fn start_passage(&mut self, passage: Passage) {
        self.passage = passage;
        self.inlines.clear();
        self.open = Open::default();
        self.in_run = false;
        self.at_start = true;
        self.first_in_line = passage == Passage::Paragraph;
        self.prev = None;
        self.brackets.clear();
        self.after_bracket = false;
        self.in_name = false;
        self.sole_code = false;
    }

    fn end_passage(&mut self) {
        self.settle(After::End);
        self.brackets.clear();
        self.inlines.clear();
        self.open = Open::default();
    }

    // ── Inline markup ─────────────────────────────────────────────────────

    /// Write what was held, given what follows it.
    fn settle(&mut self, after: After) {
        if let Some(url) = self.auto_url.take() {
            self.write_auto_url(&url, after);
        }
        if let Some(c) = self.tail.take() {
            self.tail(c, after);
        }
    }

    fn start_markup(&mut self, markup: Markup) {
        self.ensure_paragraph();
        self.settle(After::Markup(markup));
        self.after_markup();
        self.first_in_line = false;
    }

    fn start_delimited(&mut self, delimiter: &'static str) {
        let open = match delimiter {
            "@" => &mut self.open.code,
            "__" => &mut self.open.strong,
            _ => &mut self.open.emphasis,
        };
        if std::mem::replace(open, true) {
            self.lose(loss::NESTED);
            self.inlines.push(InlineFrame::Skipped);
            return;
        }
        self.ensure_paragraph();
        self.settle(After::Markup(Markup::Delimited));
        let before = [self.at_start, self.first_in_line, self.in_run];
        let sole_code = delimiter == "@" && self.at_start && self.inlines.is_empty();
        self.start_markup(Markup::Delimited);
        self.sole_code = sole_code;
        self.write(delimiter);
        self.at_start = true;
        self.inlines.push(InlineFrame::Delimited {
            delimiter,
            start: self.out.len(),
            brackets: self.brackets.len(),
            before,
        });
    }

    fn end_delimited(&mut self) {
        let Some(InlineFrame::Delimited { .. }) = self.inlines.last() else {
            self.inlines.pop();
            return;
        };
        self.settle(After::End);
        let Some(InlineFrame::Delimited {
            delimiter,
            start,
            brackets,
            before,
        }) = self.inlines.pop()
        else {
            return;
        };
        self.brackets.truncate(brackets);
        match delimiter {
            "@" => self.open.code = false,
            "__" => self.open.strong = false,
            _ => self.open.emphasis = false,
        }
        if self.out.len() == start {
            self.out.truncate(start - delimiter.len());
            self.lose(loss::EMPTY);
            self.after_markup();
            [self.at_start, self.first_in_line, self.in_run] = before;
            return;
        }
        self.write(delimiter);
        let sole_code = self.sole_code;
        self.after_markup();
        self.sole_code = sole_code;
    }

    fn after_markup(&mut self) {
        self.in_run = false;
        self.at_start = false;
        self.prev = None;
        self.after_bracket = false;
        self.in_name = false;
        if self.inlines.is_empty() {
            self.sole_code = false;
        }
    }

    /// Whether `raw`, which can't be escaped, reads as a single piece of markup
    /// here. The closers of enclosing markup are searched for first.
    fn is_recognized(&self, raw: &str) -> bool {
        let mut chars = raw.chars().peekable();
        while let Some(c) = chars.next() {
            let closes = match c {
                '\\' => {
                    chars.next();
                    false
                }
                '@' => self.open.code,
                '/' => self.open.emphasis,
                '_' => self.open.strong && chars.peek() == Some(&'_'),
                ']' => self.open.label > 0,
                '\n' => self.is_single_line(),
                _ => false,
            };
            if closes {
                return false;
            }
        }
        Scanner::recognizes(raw)
    }

    fn math(&mut self, tex: &str, opener: &str, closer: &str) {
        self.ensure_paragraph();
        let breaks = opener == "\\[" && !self.is_single_line() && self.can_hold_lines(tex);
        let tex = if tex.contains('\n') && !breaks {
            self.lose(loss::MATH_LINES);
            Cow::Owned(tex.replace('\n', " "))
        } else {
            Cow::Borrowed(tex)
        };
        let raw = format!("{opener}{tex}{closer}");
        if self.is_recognized(&raw) {
            self.start_markup(Markup::AtRunStart);
            self.write_raw(&raw);
        } else {
            self.lose(loss::MATH);
            self.text(&tex);
        }
    }

    /// Whether all lines of `s` keep their meaning and their white space here,
    /// with markup before the first and after the last.
    fn can_hold_lines(&self, s: &str) -> bool {
        let last = s.matches('\n').count();
        s.split('\n').enumerate().all(|(i, line)| {
            let start = line.trim_start_matches(is_space);
            let blank = start.is_empty() && 0 < i && i < last;
            let fits = match self.passage {
                Passage::Cell => {
                    (i == 0 || start.len() == line.len())
                        && (i == last || !line.ends_with(is_space))
                }
                Passage::Item(kind) => !blank && (i == 0 || marker(kind, start).is_none()),
                Passage::Code => !blank || (self.depth == 0 && self.in_fence()),
                _ => !blank,
            };
            fits && (i == last || !line.ends_with('\r'))
        })
    }

    /// Escape the brackets that would otherwise pair up with a `]` that is about
    /// to be written.
    fn escape_brackets(&mut self) {
        let Some(&(first, _)) = self.brackets.first() else {
            return;
        };
        let rest = self.out.split_off(first);
        let mut done = 0;
        for (at, in_run) in self.brackets.drain(..) {
            self.out.push_str(&rest[done..at - first]);
            // At the start of a run, `\[` would open math.
            self.out.push_str(if in_run { "\\[" } else { "&#91;" });
            done = at - first + 1;
        }
        self.out.push_str(&rest[done..]);
    }

    fn start_bracketed(&mut self, opener: &str, target: String) {
        self.start_markup(if opener == "[" {
            Markup::Bracket
        } else {
            Markup::AtRunStart
        });
        self.escape_brackets();
        self.write(opener);
        self.at_start = true;
        self.open.label += 1;
        self.inlines.push(InlineFrame::Bracketed {
            target,
            start: self.out.len(),
        });
    }

    fn end_bracketed(&mut self) {
        self.settle(After::End);
        if let Some(InlineFrame::Bracketed { target, start }) = self.inlines.pop() {
            // The brackets must not be empty.
            if self.out.len() == start {
                self.lose(loss::EMPTY_LABEL);
                self.write(" ");
            }
            self.write("]");
            self.write(&target);
        }
        self.after_markup();
    }

    fn start_angle(&mut self, url: &str, double: bool) {
        self.start_markup(Markup::Delimited);
        self.inlines.push(InlineFrame::Angle {
            url: url.to_string(),
            double,
            label: String::new(),
            nested: 0,
        });
    }

    fn end_angle(&mut self) {
        if let Some(InlineFrame::Angle {
            url, double, label, ..
        }) = self.inlines.pop()
        {
            self.write_angle(&url, &label, double);
        }
        self.after_markup();
    }

    fn write_angle(&mut self, url: &str, label: &str, double: bool) {
        if url.contains(']') {
            self.escape_brackets();
        }
        if url.contains(is_space) {
            self.lose(loss::URL_SPACE);
        }
        if label.contains('\n') || label.trim_matches(is_space) != label {
            self.lose(loss::LABEL);
        }
        self.write(if double { "<<" } else { "<" });
        let url = self.escape_url(url, &['\\', '<', '>']);
        self.write(&url);
        let label = label.trim_matches(is_space);
        if !label.is_empty() {
            // Without a URL, the space would be trimmed.
            self.write(if url.is_empty() { "\\ " } else { " " });
            for (i, line) in label.split('\n').enumerate() {
                if i > 0 {
                    self.write(" ");
                }
                for c in line.chars() {
                    if needs_raw_escape(c) {
                        self.write("\\");
                    }
                    self.write(c.encode_utf8(&mut [0; 4]));
                }
            }
        } else if url.is_empty() {
            self.write(" ");
        }
        self.write(if double { ">>" } else { ">" });
    }

    /// Escape a URL for its own delimiter and for those of the containers
    /// around it, whose closers are searched for first.
    fn escape_url(&self, url: &str, delimiters: &[char]) -> String {
        let nested =
            self.open.code || self.open.strong || self.open.emphasis || self.open.label > 0;
        let mut out = String::with_capacity(url.len());
        for c in url.chars() {
            if is_space(c) {
                for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                    out.push_str(&format!("%{byte:02X}"));
                }
                continue;
            }
            if delimiters.contains(&c) || (nested && matches!(c, '/' | '@' | '_' | ']')) {
                out.push('\\');
            }
            out.push(c);
        }
        out
    }

    fn target(&mut self, url: &str) -> String {
        if url.contains(is_space) {
            self.lose(loss::URL_SPACE);
        }
        // `("` could start a module name.
        format!("({})", self.escape_url(url, &['\\', ')', '"']))
    }

    /// Whether a bare URL is possible here, apart from what follows it.
    fn is_auto_url(&self, url: &str) -> bool {
        URL_SCHEMES
            .iter()
            .any(|scheme| url.len() > scheme.len() && url.starts_with(scheme))
            && !url.contains(is_space)
            && !self.open.emphasis
            && !(self.open.strong && (url.contains("__") || url.ends_with('_')))
            && !(self.open.code && url.contains('@'))
            && !(self.open.label > 0 && url.contains(']'))
    }

    fn write_auto_url(&mut self, url: &str, after: After) {
        let trailer = url.ends_with(URL_TRAILERS);
        let ends = match after {
            After::End => !trailer,
            After::Markup(_) => false,
            After::Text(s) => {
                let mut chars = s.chars();
                match chars.next() {
                    Some('\n') => {
                        !trailer && !self.needs_reference('\n', After::Text(chars.as_str()))
                    }
                    Some(c) if is_space(c) => !trailer,
                    Some(c) if URL_TRAILERS.contains(&c) => chars
                        .next()
                        .is_none_or(|c| is_space(c) && (c != '\n' || !self.is_single_line())),
                    _ => false,
                }
            }
        };
        if ends {
            self.write_raw(url);
        } else {
            self.write_angle(url, "", false);
        }
    }

    // ── Text ──────────────────────────────────────────────────────────────

    /// Whether markup around the text, or its block, ends at a line break.
    fn is_single_line(&self) -> bool {
        self.open.strong
            || self.open.emphasis
            || matches!(self.passage, Passage::Heading | Passage::Term)
    }

    fn text(&mut self, text: &str) {
        let Some(last) = text.chars().next_back() else {
            return;
        };
        self.ensure_paragraph();
        self.settle(After::Text(text));
        let body = &text[..text.len() - last.len_utf8()];
        for (i, c) in body.char_indices() {
            self.char(c, After::Text(&text[i + c.len_utf8()..]));
        }
        self.tail = Some(last);
    }

    /// Write the last character of a text. If it would keep the markup after
    /// it from being recognized, or change its meaning, use a reference.
    fn tail(&mut self, c: char, after: After) {
        let reference = match after {
            After::Markup(Markup::Bracket) => {
                (c == '!' && !self.in_run)
                    || (self.passage == Passage::Item(ListKind::Definition)
                        && (c == '\n' || (self.first_in_line && is_space(c))))
            }
            After::Markup(Markup::Quote) => matches!(c, 'v' | 't') && !self.in_run,
            // A delimiter doesn't end the run if it is escaped.
            After::Markup(Markup::AtRunStart) => {
                c != ' ' || self.at_start || self.needs_reference(c, after)
            }
            // The space around a label is trimmed.
            After::End => {
                is_space(c)
                    && matches!(self.inlines.last(), Some(InlineFrame::Bracketed { .. }))
                    && self.passage != Passage::Term
            }
            After::Text(_) | After::Markup(Markup::Delimited) => false,
        };
        if reference {
            self.reference(c);
        } else {
            self.char(c, after);
        }
    }

    fn reference(&mut self, c: char) {
        self.write(&format!("&#{};", c as u32));
        self.in_run = false;
        self.at_start = false;
        self.first_in_line = false;
        self.prev = Some(c);
        self.after_bracket = false;
        self.in_name = false;
        if self.inlines.is_empty() {
            self.sole_code = false;
        }
    }

    /// Whether `c` has to be written as a character reference.
    fn needs_reference(&self, c: char, after: After) -> bool {
        let rest = match after {
            After::Text(s) => s,
            _ => "",
        };
        let paragraph_start = self.first_in_line && self.passage == Passage::Paragraph;
        match c {
            '\n' => {
                // Blank lines would end the block, or the nesting in a list.
                // In a cell they are fine, and in a code block at the top level.
                let blank_ok = self.passage == Passage::Cell
                    || (self.passage == Passage::Code && self.depth == 0 && self.in_fence());
                let next = rest.trim_start_matches(|c| c != '\n' && is_space(c));
                let next_blank = match after {
                    After::Markup(_) => false,
                    _ => next.is_empty() || next.starts_with('\n'),
                };
                self.is_single_line()
                    || self.at_start
                    || (next_blank && !blank_ok)
                    || (next.is_empty() && matches!(after, After::End))
            }
            // It would end the line together with the line break.
            '\r' => true,
            // `\[` and `\(` would open math.
            '[' => {
                paragraph_start
                    || (self.first_in_line && self.passage == Passage::Item(ListKind::Definition))
            }
            // The lines of a cell are trimmed.
            c if is_space(c) && self.passage == Passage::Cell => {
                (self.at_start && self.inlines.is_empty())
                    || self.prev == Some('\n')
                    || rest.starts_with('\n')
                    || (rest.is_empty() && matches!(after, After::End) && self.inlines.is_empty())
            }
            '(' if self.after_bracket => true,
            '(' => {
                let numbered = is_number(rest, ')');
                (numbered && paragraph_start)
                    || (numbered
                        && self.first_in_line
                        && self.passage == Passage::Item(ListKind::Ordered))
                    || (self.at_start
                        && !self.colon
                        && self.passage == Passage::Item(ListKind::Definition))
            }
            _ => false,
        }
    }

    /// Whether the text is directly within an `@` block with its delimiters on
    /// lines of their own.
    fn in_fence(&self) -> bool {
        matches!(
            self.inlines.first(),
            Some(InlineFrame::Delimited {
                delimiter: "\n@",
                ..
            })
        )
    }

    fn char(&mut self, c: char, after: After) {
        if self.needs_reference(c, after) {
            self.reference(c);
            return;
        }
        if c == '\n' {
            self.newline();
            self.in_run = true;
            self.at_start = false;
            self.first_in_line = matches!(self.passage, Passage::Item(_));
            self.prev = Some(c);
            self.in_name = false;
            return;
        }
        let escape = self.needs_escape(c, after);
        if escape {
            self.write("\\");
        }
        self.write(c.encode_utf8(&mut [0; 4]));
        match c {
            _ if escape => self.after_bracket = false,
            '[' if self.open.label == 0 => self.brackets.push((self.out.len() - 1, self.in_run)),
            ']' => {
                self.after_bracket = !self.brackets.is_empty();
                self.brackets.clear();
            }
            _ => self.after_bracket &= is_space(c),
        }
        self.in_name &=
            !escape && (c.is_alphanumeric() || matches!(c, '_' | '\'' | '`' | '.' | '#'));
        if self.inlines.is_empty() && !is_space(c) {
            self.sole_code = false;
        }
        self.in_run = escape || !matches!(c, '_' | '"' | '&' | '\'' | '`' | '#' | '[' | ' ');
        self.at_start = false;
        self.first_in_line &= is_space(c) && !escape;
        self.prev = Some(c);
    }

    fn needs_escape(&self, c: char, after: After) -> bool {
        let (rest, more) = match after {
            After::Text(s) => (s, false),
            After::Markup(_) => ("", true),
            After::End => ("", false),
        };
        let next = rest.chars().next();
        let paragraph_start = self.first_in_line && self.passage == Passage::Paragraph;
        let item_start =
            |kind| paragraph_start || (self.first_in_line && self.passage == Passage::Item(kind));
        match c {
            '\\' | '/' | '@' | '<' => true,
            '_' => matches!(self.prev, None | Some('_')) || matches!(next, None | Some('_')),
            '"' => more || next.is_some_and(char::is_uppercase),
            '#' => more || next.is_some_and(|c| !is_space(c)),
            '&' => more || next == Some('#'),
            '\'' | '`' => {
                if self.in_name {
                    return true;
                }
                // Could this open an identifier?
                let word = rest
                    .find(|c: char| !c.is_alphanumeric())
                    .unwrap_or(rest.len());
                match rest[word..].chars().next() {
                    None => more || word > 0,
                    Some(c) if word == 0 => !is_space(c),
                    Some(c) => matches!(c, '\'' | '`' | '.' | '#' | '_'),
                }
            }
            ']' => {
                self.open.label > 0
                    || (!self.brackets.is_empty()
                        && rest.trim_start_matches(is_space).starts_with('('))
            }
            '*' | '-' => item_start(ListKind::Unordered),
            c if c.is_ascii_digit() => {
                item_start(ListKind::Ordered) && (rest.starts_with('.') || is_number(rest, '.'))
            }
            '>' | '=' => paragraph_start,
            '+' => paragraph_start && matches!(next, Some('+' | '-')),
            'p' => paragraph_start && rest.starts_with("rop>"),
            c if is_space(c) => {
                // Leading white space is dropped.
                self.at_start
                    && match self.inlines.last() {
                        None => matches!(
                            self.passage,
                            Passage::Paragraph | Passage::Item(_) | Passage::Heading
                        ),
                        Some(InlineFrame::Bracketed { .. }) => true,
                        _ => false,
                    }
            }
            _ => false,
        }
    }
}

/// Characters that end an angle bracket label or a container around it.
fn needs_raw_escape(c: char) -> bool {
    matches!(c, '\\' | '>' | '/' | '@' | '_' | ']')
}

/// Whether `s` starts with digits followed by `closer`.
fn is_number(s: &str, closer: char) -> bool {
    let rest = s.trim_start_matches(|c: char| c.is_ascii_digit());
    rest.len() < s.len() && rest.starts_with(closer)
}

/// Whether an example or property keeps `s` as it is.
fn is_trimmed_line(s: &str) -> bool {
    !s.contains('\n') && s.trim_matches(is_space) == s
}
