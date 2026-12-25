//! Streaming writer: turns [`Event`]s into Typst markup as they arrive.
//!
//! Text is escaped so that it reads back as the same text. Whether a
//! character needs an escape can depend on the next one, so the writer holds
//! back one character; everything else is written at once.

use std::borrow::Cow;
use std::io::{self, Write};

use typst_syntax::{is_id_continue, is_id_start, is_ident, is_newline, link_prefix};

use crate::ast::{LinkForm, RowKind, Span};
use crate::events::{Event, feed};
use crate::sink::Sink;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Document,
    Paragraph,
    Heading,
    List {
        ordered: bool,
        tight: bool,
        started: bool,
    },
    Definitions {
        tight: bool,
        started: bool,
    },
    Item,
    Term,
    Desc,
    /// Content between brackets.
    Bracket,
    /// `*` or `_`.
    Delimited(char),
    BareLink,
    /// `#link("url")` without a body.
    LinkCall,
    Reference {
        supplement: bool,
    },
    Table {
        group: Option<RowKind>,
    },
    Row {
        started: bool,
    },
    Cell,
    Figure {
        content: bool,
        body: FigureBody,
    },
    /// A figure after its body.
    FigureArgs,
    Caption,
}

#[derive(Clone, Copy, PartialEq)]
enum FigureBody {
    None,
    Direct,
    Bracketed,
}

/// What a block looks like, as far as it affects what surrounds it.
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Paragraph,
    /// Lists, which are recognized by the column of their marker.
    List,
    Heading,
    /// Figures and tables.
    Float,
    /// `#image(..)`.
    Image,
    Statement,
    Label,
    Other,
}

struct Open {
    kind: Kind,
    /// Whether children are inline content.
    inline: bool,
    /// Whether whitespace at the edges is insignificant.
    trim: bool,
    /// Whether a line break would end the construct.
    single_line: bool,
    /// Indentation to return to when closing.
    indent: usize,
    empty: bool,
    /// The preceding block, if nothing followed it yet.
    after: Option<Shape>,
    multiline: bool,
}

/// What the last thing written could still continue into.
#[derive(Clone, Copy, PartialEq)]
enum Tail {
    None,
    /// `#f(..)`: arguments, a method, or a semicolon.
    Call,
    /// `#x`: also a longer identifier or number.
    Code {
        number: bool,
    },
    /// `#let x = ..`, up to the end of the line.
    Statement,
    /// `@name`.
    Reference,
    /// `https://..`.
    Link,
}

/// Position relative to where a line starts, for list and heading markers.
#[derive(Clone, Copy, PartialEq)]
enum Column {
    Start,
    /// After digits at the start.
    Digits,
    Other,
}

/// A text character whose escaping depends on the next character.
struct Held {
    c: char,
    column: Column,
    /// The previous character.
    prev: Option<char>,
    prev_is_text: bool,
    tail: Tail,
}

/// Event-driven Typst writer.
pub struct Writer<W: Write> {
    sink: W,
    error: Option<io::Error>,
    /// Output of the current event.
    buf: String,
    open: Vec<Open>,
    indent: usize,
    held: Option<Held>,
    last: Option<char>,
    last_is_text: bool,
    tail: Tail,
    column: Column,
    /// Whether whitespace would have no effect here.
    absorb: bool,
    /// Whether the current line ends in a `//` comment.
    line_comment: bool,
    /// Whether the last character is a delimiter with a letter or digit
    /// before it, which would not count as one before another of these.
    delimiter_after_word: bool,
    /// Number of open terms, in which a colon must be escaped.
    terms: usize,
    /// Whether a `\` still needs the whitespace that makes it a line break.
    /// Any whitespace that is written next serves.
    line_break: bool,
    /// A bare link or reference, held in `buf` until it is known whether
    /// what follows would become part of it.
    short: Option<Short>,
    /// Whether the last character is a closing `*` of strong text, which
    /// would make a following `/*` the end of a comment.
    after_star: bool,
    /// Whether an `else` would continue what was written last.
    after_conditional: bool,
    /// Whether the last characters are the empty raw text ``, which another
    /// backtick would turn into a fence.
    after_empty_raw: bool,
}

struct Short {
    /// Where it starts in `buf`.
    at: usize,
    /// The equivalent call.
    call: String,
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t') || is_newline(c)
}

/// Characters that extend a bare link.
fn is_link_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "!#$%&*+,-./:;=?@_~'[(".contains(c)
}

/// Characters that extend a reference.
fn is_ref_char(c: char) -> bool {
    is_id_continue(c) || matches!(c, '.' | ':')
}

/// Whether `url` is recognized as a link without markup.
fn is_bare_link(url: &str) -> bool {
    (url.starts_with("http://") || url.starts_with("https://")) && link_prefix(url) == (url, true)
}

fn is_statement(source: &str) -> bool {
    ["let", "set", "show", "import", "include", "return"]
        .iter()
        .any(|keyword| {
            source
                .strip_prefix('#')
                .and_then(|s| s.strip_prefix(keyword))
                .is_some_and(|s| !s.starts_with(is_id_continue))
        })
        || source.starts_with("#!")
}

fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn longest_backtick_run(s: &str) -> usize {
    s.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            error: None,
            buf: String::new(),
            open: Vec::new(),
            indent: 0,
            held: None,
            last: None,
            last_is_text: false,
            tail: Tail::None,
            column: Column::Start,
            absorb: true,
            line_comment: false,
            delimiter_after_word: false,
            terms: 0,
            line_break: false,
            short: None,
            after_star: false,
            after_conditional: false,
            after_empty_raw: false,
        }
    }

    /// The first error the sink reported. Nothing is written after it.
    pub fn error(&self) -> Option<&io::Error> {
        self.error.as_ref()
    }

    /// Return the sink. Constructs that are still open stay incomplete.
    pub fn finish(mut self) -> W {
        self.settle(None);
        self.short = None;
        self.flush();
        self.sink
    }

    fn flush(&mut self) {
        if self.short.is_some() {
            return;
        }
        if self.error.is_none()
            && !self.buf.is_empty()
            && let Err(error) = self.sink.write_all(self.buf.as_bytes())
        {
            self.error = Some(error);
        }
        self.buf.clear();
    }

    // ── Characters ───────────────────────────────────────────────────────

    fn out(&mut self, s: &str) {
        if let Some(c) = s.chars().next_back() {
            self.buf.push_str(s);
            self.last = Some(c);
            self.last_is_text = false;
            self.after_star = false;
            self.after_conditional = false;
            self.after_empty_raw = false;
        }
    }

    fn out_text(&mut self, c: char) {
        self.after_star = false;
        self.after_conditional = false;
        self.after_empty_raw = false;
        self.buf.push(c);
        self.last = Some(c);
        self.last_is_text = true;
    }

    fn escaped(&mut self, c: char, next: Option<char>) {
        if is_space(c) || (c == 'u' && next == Some('{')) {
            self.out(&format!("\\u{{{:x}}}", c as u32));
        } else {
            self.out(&format!("\\{c}"));
        }
    }

    /// Write the held character, given what comes next; `None` is the end of
    /// a construct at whose edges whitespace is insignificant.
    fn settle(&mut self, next: Option<char>) {
        let Some(held) = self.held.take() else {
            return;
        };
        let c = held.c;
        let marker_ends = next.is_none_or(|n| n.is_whitespace() || n == '/');
        let at_start = held.column == Column::Start;
        let next_is = |set: &str| next.is_some_and(|n| set.contains(n));
        let next_id = next.is_some_and(is_id_continue);
        let escape = match c {
            ' ' => next.is_none_or(is_space),
            '.' => {
                next_is(".")
                    || (held.column == Column::Digits && marker_ends)
                    || (held.tail == Tail::Reference && (next_id || next_is(".:")))
                    || (held.tail == Tail::Link && next.is_some_and(is_link_char))
            }
            ':' => {
                (held.tail == Tail::Reference && (next_id || next_is(".:")))
                    || (held.tail == Tail::Link && next.is_some_and(is_link_char))
            }
            '!' | ',' | ';' | '?' => held.tail == Tail::Link && next.is_some_and(is_link_char),
            '-' => {
                let in_word = held.prev_is_text && held.prev.is_some_and(char::is_alphanumeric);
                next_is("-?")
                    || held.prev == Some('-')
                    || (!in_word && next.is_some_and(char::is_numeric))
                    || (at_start && marker_ends)
            }
            '+' => at_start && marker_ends,
            '/' => next_is("/*") || held.prev == Some('*') || (at_start && marker_ends),
            '=' => at_start,
            '<' | '@' => next_id || next_is(".:"),
            _ => false,
        };
        if escape {
            self.escaped(c, next);
        } else {
            let method = c == '.' && next.is_some_and(is_id_start);
            if method && matches!(held.tail, Tail::Call | Tail::Code { .. }) {
                self.out(";");
            }
            self.out_text(c);
        }
    }

    fn text_char(&mut self, c: char) {
        self.complete_line_break();
        if self.line_comment {
            self.newline();
        }
        self.short = None;
        self.settle(Some(c));
        let tail = std::mem::replace(&mut self.tail, Tail::None);
        let mut escape = matches!(
            c,
            '\\' | '*' | '_' | '`' | '$' | '#' | '[' | ']' | '"' | '\'' | '~'
        ) || (c != ' ' && is_space(c))
            || (c == ':' && self.terms > 0);
        match tail {
            Tail::None => {}
            Tail::Call if matches!(c, '(' | ';') => self.out(";"),
            Tail::Call => {}
            Tail::Code { number } => {
                if matches!(c, '(' | ';')
                    || (!escape && is_id_continue(c))
                    || (number && matches!(c, '.' | '%'))
                {
                    self.out(";");
                }
            }
            Tail::Statement => self.out(";"),
            Tail::Reference => escape |= is_id_continue(c),
            Tail::Link => escape |= is_link_char(c) && !"!,.:;?".contains(c),
        }
        if std::mem::take(&mut self.delimiter_after_word) && c.is_alphanumeric() {
            escape = true;
        }
        if std::mem::take(&mut self.absorb) && c == ' ' {
            escape = true;
        }
        let column = self.column;
        self.column = match (column, c) {
            _ if escape => Column::Other,
            (Column::Start, ' ') => Column::Start,
            (Column::Start | Column::Digits, '0'..='9') => Column::Digits,
            _ => Column::Other,
        };
        if escape {
            // `\u{` would start a code point, so don't let it depend on what
            // follows.
            self.escaped(c, Some('{'));
        } else {
            self.held = Some(Held {
                c,
                column,
                prev: self.last,
                prev_is_text: self.last_is_text,
                tail,
            });
        }
    }

    /// Write markup or code.
    fn markup(&mut self, s: &str) {
        let Some(first) = s.chars().next() else {
            return;
        };
        if !is_space(first) {
            self.complete_line_break();
        }
        self.line_break = false;
        self.settle(Some(first));
        self.expand_short(first);
        if self.line_comment && !is_newline(first) {
            self.newline();
        }
        let separate = match std::mem::replace(&mut self.tail, Tail::None) {
            Tail::Call => matches!(first, '(' | '[' | ';'),
            Tail::Code { .. } => is_id_continue(first) || matches!(first, '(' | '[' | ';'),
            Tail::Statement => !is_newline(first) && first != ']',
            _ => false,
        };
        if separate {
            self.out(";");
        }
        self.out(s);
        self.column = Column::Other;
        self.absorb = false;
        self.delimiter_after_word = false;
    }

    /// Replace a bare link or reference that `next` would become part of.
    fn expand_short(&mut self, next: char) {
        let joins = match self.tail {
            Tail::Link => is_link_char(next),
            Tail::Reference => is_ref_char(next),
            _ => false,
        };
        if let Some(short) = self.short.take()
            && joins
        {
            self.buf.truncate(short.at);
            self.out(&short.call);
            self.tail = Tail::Call;
        }
    }

    fn complete_line_break(&mut self) {
        if std::mem::take(&mut self.line_break) {
            self.break_line();
            self.absorb = true;
        }
    }

    fn newline(&mut self) {
        self.settle(Some('\n'));
        self.short = None;
        self.line_break = false;
        self.line_comment = false;
        self.tail = Tail::None;
        self.delimiter_after_word = false;
        self.out("\n");
        let indent = " ".repeat(self.indent);
        self.out(&indent);
        self.column = Column::Start;
        self.absorb = true;
        if let Some(open) = self.open.last_mut() {
            open.multiline = true;
        }
    }

    fn blank_line(&mut self) {
        self.settle(Some('\n'));
        self.short = None;
        self.line_comment = false;
        self.tail = Tail::None;
        self.out("\n");
        self.newline();
    }

    // ── Structure ────────────────────────────────────────────────────────

    fn push(&mut self, kind: Kind, inline: bool, trim: bool) {
        let single_line = match kind {
            Kind::Heading | Kind::Term => true,
            Kind::Delimited(_) => self.open.last().is_some_and(|o| o.single_line),
            _ => false,
        };
        self.open.push(Open {
            kind,
            inline,
            trim,
            single_line,
            indent: self.indent,
            empty: true,
            after: None,
            multiline: false,
        });
        if trim {
            self.absorb = true;
        }
    }

    fn pop(&mut self) -> Option<Open> {
        if self.open.last().is_some_and(|o| o.trim) {
            self.settle(None);
        }
        let open = self.open.pop()?;
        self.indent = open.indent;
        Some(open)
    }

    fn open_bracket(&mut self, kind: Kind, inline: bool, trim: bool) {
        self.out("[");
        self.tail = Tail::None;
        self.push(kind, inline, trim);
        self.column = Column::Start;
        self.absorb = trim;
    }

    fn close_bracket(&mut self) {
        if let Some(open) = self.pop()
            && !open.inline
            && open.multiline
        {
            self.newline();
        }
        self.markup("]");
        self.tail = Tail::Call;
    }

    fn in_inline(&self) -> bool {
        self.open.last().is_some_and(|o| o.inline)
    }

    /// Separate inline content from a preceding block.
    fn before_inline(&mut self) {
        let Some(open) = self.open.last_mut() else {
            return;
        };
        open.empty = false;
        let (after, single_line) = (open.after.take(), open.single_line);
        match after {
            None => {}
            Some(Shape::List | Shape::Heading) if !single_line => self.newline(),
            Some(_) => {
                self.markup(" ");
                self.absorb = true;
            }
        }
    }

    /// Separate a block from what precedes it.
    fn before_block(&mut self, shape: Shape) {
        if let Some(Open {
            kind: Kind::Figure { content, body },
            ..
        }) = self.open.last_mut()
            && *body == FigureBody::None
        {
            let direct = !*content && matches!(shape, Shape::Image | Shape::Float);
            *body = if direct {
                FigureBody::Direct
            } else {
                FigureBody::Bracketed
            };
            self.newline();
            if direct {
                return;
            }
            self.out("[");
            self.column = Column::Start;
            self.absorb = true;
        }
        let Some(open) = self.open.last_mut() else {
            return;
        };
        let empty = std::mem::replace(&mut open.empty, false);
        let previous = open.after.replace(shape);
        let (kind, inline, single_line) = (open.kind, open.inline, open.single_line);
        if inline {
            self.settle(None);
            let by_line = |shape| matches!(shape, Shape::List | Shape::Heading);
            match shape {
                _ if !single_line && (by_line(shape) || previous.is_some_and(by_line)) => {
                    self.newline();
                }
                _ if empty => {}
                _ => self.markup(" "),
            }
            return;
        }
        match (kind, previous, shape) {
            (Kind::Document | Kind::Item, None, _) => {}
            // A list inside of a line would end at the next line.
            (_, None, Shape::List) => self.newline(),
            (_, None, _) => {}
            (Kind::Item, Some(Shape::Paragraph), Shape::List)
            | (_, Some(Shape::Heading | Shape::Float), Shape::Label)
            | (_, Some(Shape::Statement), Shape::Statement) => self.newline(),
            _ => self.blank_line(),
        }
    }

    /// Whether the next block is a figure's body in code.
    fn in_code(&self) -> bool {
        matches!(
            self.open.last(),
            Some(Open {
                kind: Kind::Figure {
                    body: FigureBody::Direct,
                    ..
                },
                ..
            })
        )
    }

    fn call(&mut self, name: &str, args: Option<&str>) {
        self.markup("#");
        self.out(name);
        if let Some(args) = args {
            self.out("(");
            self.out(args);
            self.out(")");
        }
    }

    fn wrapper(&mut self, name: &str, trim: bool) {
        self.before_inline();
        self.call(name, None);
        self.open_bracket(Kind::Bracket, true, trim);
    }

    fn start_delimited(&mut self, call: bool, name: &str, delimiter: char) {
        let nested = matches!(
            self.open.last(),
            Some(Open { kind: Kind::Delimited(d), .. }) if *d == delimiter
        );
        if call || nested {
            self.wrapper(name, false);
            return;
        }
        self.before_inline();
        self.delimiter(delimiter);
        self.push(Kind::Delimited(delimiter), true, false);
        self.absorb = false;
    }

    fn delimiter(&mut self, delimiter: char) {
        self.settle(Some(delimiter));
        self.expand_short(delimiter);
        let after_word = self.last.is_some_and(char::is_alphanumeric);
        self.markup(delimiter.encode_utf8(&mut [0; 4]));
        self.delimiter_after_word = after_word;
        self.after_star = delimiter == '*';
    }

    fn end_inline(&mut self) {
        match self.open.last().map(|o| (o.kind, o.after)) {
            Some((Kind::Delimited(delimiter), after)) => {
                if matches!(after, Some(Shape::List | Shape::Heading)) {
                    self.newline();
                }
                self.pop();
                self.delimiter(delimiter);
            }
            Some((Kind::BareLink, _)) => {
                self.pop();
                self.tail = Tail::Link;
            }
            Some((Kind::LinkCall, _)) => {
                self.pop();
                self.tail = Tail::Call;
            }
            Some((Kind::Reference { supplement: false }, _)) => {
                self.pop();
                self.tail = Tail::Reference;
            }
            Some((Kind::Reference { supplement: true }, _)) => {
                self.close_bracket();
                self.tail = Tail::None;
            }
            _ => self.close_bracket(),
        }
    }

    fn start_item(&mut self, marker: &str) {
        if let Some(Kind::List { tight, started, .. } | Kind::Definitions { tight, started }) =
            self.open.last_mut().map(|o| &mut o.kind)
        {
            let tight = *tight;
            if std::mem::replace(started, true) {
                if tight {
                    self.newline();
                } else {
                    self.blank_line();
                }
            }
        }
        self.markup(marker);
    }

    /// Finish the body of the innermost figure, if that is still to be done.
    fn end_figure_body(&mut self) {
        let Some(open) = self.open.last_mut() else {
            return;
        };
        let Kind::Figure { content, body } = open.kind else {
            return;
        };
        open.kind = Kind::FigureArgs;
        match body {
            FigureBody::None if content => {
                self.newline();
                self.markup("[]");
            }
            FigureBody::None => return,
            FigureBody::Direct => {}
            FigureBody::Bracketed => {
                self.settle(None);
                self.markup("]");
            }
        }
        self.markup(",");
    }

    fn raw_string_call(&mut self, content: &str, lang: Option<&str>, block: bool) {
        self.markup("#raw(");
        self.out(&quote(content));
        if let Some(lang) = lang {
            self.out(", lang: ");
            self.out(&quote(lang));
        }
        if block {
            self.out(", block: true");
        }
        self.out(")");
        self.tail = Tail::Call;
    }

    fn write_code(&mut self, lang: Option<&str>, content: &str, fence: usize) {
        self.before_inline();
        if self.after_empty_raw && self.held.is_none() {
            self.raw_string_call(content, lang, false);
            return;
        }
        let run = longest_backtick_run(content);
        if fence == 1
            && lang.is_none()
            && run == 0
            && !content.contains(|c| c != '\n' && is_newline(c))
        {
            self.markup("`");
            self.out(content);
            self.out("`");
            self.after_empty_raw = content.is_empty();
            return;
        }
        let blank = content.chars().all(char::is_whitespace);
        if fence == 0 || blank || content.contains(is_newline) || !lang.is_none_or(is_ident) {
            self.raw_string_call(content, lang, false);
            return;
        }
        let fence = "`".repeat(fence.max(run + 1).max(3));
        self.markup(&fence);
        self.out(lang.unwrap_or(""));
        self.out(" ");
        self.out(content);
        if content.trim_end().ends_with('`') {
            self.out(" ");
        }
        self.out(&fence);
    }

    fn write_code_block(&mut self, lang: Option<&str>, content: &str, fence: usize) {
        self.before_block(Shape::Other);
        let other_newline = content.contains(|c| c != '\n' && is_newline(c));
        if fence == 0 || other_newline || !lang.is_none_or(is_ident) {
            self.raw_string_call(content, lang, true);
            return;
        }
        let fence = "`".repeat(fence.max(longest_backtick_run(content) + 1).max(3));
        let indent = " ".repeat(self.indent);
        self.markup(&fence);
        self.out(lang.unwrap_or(""));
        if !content.is_empty() {
            for line in content.split('\n') {
                self.out("\n");
                if !line.is_empty() {
                    self.out(&indent);
                    self.out(line);
                }
            }
        }
        self.out("\n");
        self.out(&indent);
        self.out(&fence);
    }

    fn write_comment(&mut self, text: &str) {
        let column = self.column;
        if self.held.is_none() && self.after_star {
            self.markup(" ");
        }
        self.markup(text);
        self.column = column;
        self.line_comment = text.starts_with("//");
    }

    fn write_image(&mut self, url: &str, alt: Option<&str>, args: Option<&str>) {
        if self.in_inline() {
            self.before_inline();
        } else {
            self.before_block(Shape::Image);
        }
        self.markup(if self.in_code() { "image(" } else { "#image(" });
        self.out(&quote(url));
        if let Some(alt) = alt {
            self.out(", alt: ");
            self.out(&quote(alt));
        }
        if let Some(args) = args {
            self.out(", ");
            self.out(args);
        }
        self.out(")");
        self.tail = Tail::Call;
    }

    fn table_group(&mut self, kind: Option<RowKind>) {
        let Some(Open {
            kind: Kind::Table { group },
            ..
        }) = self.open.last_mut()
        else {
            return;
        };
        let previous = std::mem::replace(group, kind);
        if previous == kind {
            return;
        }
        if matches!(previous, Some(RowKind::Header | RowKind::Footer)) {
            self.indent = self.indent.saturating_sub(2);
            self.newline();
            self.markup("),");
        }
        let name = match kind {
            Some(RowKind::Header) => "table.header(",
            Some(RowKind::Footer) => "table.footer(",
            _ => return,
        };
        self.newline();
        self.markup(name);
        self.indent += 2;
    }

    fn start_cell(&mut self, colspan: usize, rowspan: usize, args: Option<&str>) {
        if let Some(Kind::Row { started }) = self.open.last_mut().map(|o| &mut o.kind)
            && std::mem::replace(started, true)
        {
            self.markup(" ");
        }
        let mut parts: Vec<Cow<'_, str>> = Vec::new();
        if colspan != 1 {
            parts.push(format!("colspan: {colspan}").into());
        }
        if rowspan != 1 {
            parts.push(format!("rowspan: {rowspan}").into());
        }
        parts.extend(args.map(Cow::Borrowed));
        if !parts.is_empty() {
            self.markup("table.cell(");
            self.out(&parts.join(", "));
            self.out(")");
        }
        self.open_bracket(Kind::Cell, true, true);
    }

    /// Write one event.
    pub fn write_event(&mut self, event: Event<'_>) {
        feed(event, self);
        self.flush();
    }

    /// Prepare for something that is a block unless it is in inline content.
    fn before(&mut self, shape: Shape) {
        if self.in_inline() {
            self.before_inline();
        } else {
            self.before_block(shape);
        }
    }

    /// A paragraph of its own can't follow in `*..*` or in a line.
    fn paragraph_breaks_out(&self) -> bool {
        self.open
            .last()
            .is_some_and(|o| o.single_line || matches!(o.kind, Kind::Delimited(_)))
    }

    fn break_line(&mut self) {
        if self.open.last().is_some_and(|o| o.single_line) {
            self.markup(" ");
        } else {
            self.newline();
        }
    }

    /// End a conditional if `text` could begin its `else`.
    fn end_conditional(&mut self, text: &str) {
        let text = text.trim_start_matches([' ', '\t']);
        if self.after_conditional && (text.starts_with("else") || "else".starts_with(text)) {
            self.out(";");
            self.tail = Tail::None;
        }
    }
}

impl<'a, W: Write> Sink<'a> for Writer<W> {
    fn end(&mut self, _: Span) {
        let Some(open) = self.open.last() else {
            return;
        };
        match open.kind {
            Kind::Document => {
                self.pop();
                if self.last.is_some_and(|c| c != '\n') {
                    self.out("\n");
                }
            }
            Kind::Paragraph
            | Kind::Heading
            | Kind::List { .. }
            | Kind::Definitions { .. }
            | Kind::Item
            | Kind::Desc
            | Kind::Row { .. } => {
                self.pop();
            }
            Kind::Term => {
                self.pop();
                self.terms = self.terms.saturating_sub(1);
                self.markup(":");
            }
            Kind::Cell | Kind::Caption => {
                self.close_bracket();
                self.markup(",");
            }
            Kind::Table { .. } => {
                self.table_group(None);
                self.pop();
                self.newline();
                self.markup(")");
                self.tail = Tail::Call;
            }
            Kind::Figure { .. } | Kind::FigureArgs => {
                self.end_figure_body();
                self.pop();
                self.newline();
                self.markup(")");
                self.tail = Tail::Call;
            }
            Kind::Bracket
            | Kind::Delimited(_)
            | Kind::BareLink
            | Kind::LinkCall
            | Kind::Reference { .. } => self.end_inline(),
        }
    }

    fn start_document(&mut self, _: Span) {
        self.push(Kind::Document, false, true);
    }

    fn start_paragraph(&mut self, _: Span) {
        self.before_block(Shape::Paragraph);
        self.push(Kind::Paragraph, true, true);
    }

    fn start_heading(&mut self, level: usize, _: Span) {
        self.before_block(Shape::Heading);
        self.markup(&"=".repeat(level.max(1)));
        self.out(" ");
        self.push(Kind::Heading, true, true);
    }

    fn start_list(&mut self, ordered: bool, tight: bool, _: Span) {
        self.before_block(Shape::List);
        let kind = Kind::List {
            ordered,
            tight,
            started: false,
        };
        self.push(kind, false, true);
    }

    fn start_list_item(&mut self, number: Option<u64>, _: Span) {
        let ordered = matches!(
            self.open.last(),
            Some(Open {
                kind: Kind::List { ordered: true, .. },
                ..
            })
        );
        let marker = match number {
            Some(number) if ordered => format!("{number}. "),
            _ if ordered => "+ ".to_owned(),
            _ => "- ".to_owned(),
        };
        self.start_item(&marker);
        self.push(Kind::Item, false, true);
        self.indent += marker.len();
        self.column = Column::Start;
    }

    fn start_definition_list(&mut self, tight: bool, _: Span) {
        self.before_block(Shape::List);
        let kind = Kind::Definitions {
            tight,
            started: false,
        };
        self.push(kind, false, true);
    }

    fn start_term(&mut self, _: Span) {
        self.start_item("/ ");
        self.push(Kind::Term, true, true);
        self.terms += 1;
    }

    fn start_desc(&mut self, _: Span) {
        self.markup(" ");
        self.push(Kind::Desc, true, true);
        self.indent += 2;
        self.column = Column::Start;
    }

    fn start_quote(&mut self, args: Option<Cow<'a, str>>, _: Span) {
        self.before_block(Shape::Other);
        self.call("quote", args.as_deref());
        self.open_bracket(Kind::Bracket, false, true);
    }

    fn start_table(
        &mut self,
        columns: usize,
        tracks: Option<Cow<'a, str>>,
        args: Option<Cow<'a, str>>,
        _: Span,
    ) {
        self.before_block(Shape::Float);
        self.markup(if self.in_code() { "table(" } else { "#table(" });
        self.push(Kind::Table { group: None }, false, true);
        self.indent += 2;
        self.newline();
        self.markup("columns: ");
        match tracks {
            Some(tracks) => self.out(&tracks),
            None => self.out(&columns.to_string()),
        }
        self.out(",");
        if let Some(args) = args {
            self.newline();
            self.markup(&args);
            self.out(",");
        }
    }

    fn start_table_row(&mut self, kind: RowKind, _: Span) {
        self.table_group(Some(kind));
        self.newline();
        self.push(Kind::Row { started: false }, false, true);
    }

    fn start_table_cell(
        &mut self,
        colspan: usize,
        rowspan: usize,
        args: Option<Cow<'a, str>>,
        _: Span,
    ) {
        self.start_cell(colspan, rowspan, args.as_deref());
    }

    fn start_figure(&mut self, content: bool, args: Option<Cow<'a, str>>, _: Span) {
        self.before_block(Shape::Float);
        self.markup("#figure(");
        let kind = Kind::Figure {
            content,
            body: FigureBody::None,
        };
        self.push(kind, false, true);
        self.indent += 2;
        if let Some(args) = args {
            self.newline();
            self.markup(&args);
            self.out(",");
        }
    }

    fn start_caption(&mut self, _: Span) {
        self.end_figure_body();
        self.newline();
        self.markup("caption: ");
        self.open_bracket(Kind::Caption, true, true);
    }

    fn start_call(&mut self, name: Cow<'a, str>, args: Option<Cow<'a, str>>, _: Span) {
        let inline = self.in_inline();
        self.before(Shape::Other);
        self.call(&name, args.as_deref());
        self.open_bracket(Kind::Bracket, inline, !inline);
    }

    fn start_strong(&mut self, call: bool, _: Span) {
        self.start_delimited(call, "strong", '*');
    }

    fn start_emph(&mut self, call: bool, _: Span) {
        self.start_delimited(call, "emph", '_');
    }

    fn start_underline(&mut self, _: Span) {
        self.wrapper("underline", false);
    }

    fn start_strike(&mut self, _: Span) {
        self.wrapper("strike", false);
    }

    fn start_subscript(&mut self, _: Span) {
        self.wrapper("sub", false);
    }

    fn start_superscript(&mut self, _: Span) {
        self.wrapper("super", false);
    }

    fn start_small_caps(&mut self, _: Span) {
        self.wrapper("smallcaps", false);
    }

    fn start_footnote(&mut self, _: Span) {
        self.wrapper("footnote", true);
    }

    fn start_link(&mut self, url: Cow<'a, str>, form: LinkForm, _: Span) {
        self.before_inline();
        let after_word = self.delimiter_after_word;
        let form = match form {
            // After a delimiter, a letter would make it text.
            LinkForm::Bare if after_word || !is_bare_link(&url) => LinkForm::Call,
            form => form,
        };
        if form == LinkForm::Bare {
            self.markup(&url);
            self.short = Some(Short {
                at: self.buf.len() - url.len(),
                call: format!("#link({})", quote(&url)),
            });
            self.push(Kind::BareLink, true, false);
            return;
        }
        self.markup("#link(");
        self.out(&quote(&url));
        self.out(")");
        if form == LinkForm::Call {
            self.push(Kind::LinkCall, true, false);
        } else {
            self.open_bracket(Kind::Bracket, true, false);
        }
    }

    fn start_ref(&mut self, target: Cow<'a, str>, supplement: bool, _: Span) {
        self.before_inline();
        self.markup("@");
        self.out(&target);
        if supplement {
            self.open_bracket(Kind::Reference { supplement }, true, true);
        } else {
            self.short = Some(Short {
                at: self.buf.len() - target.len() - 1,
                call: format!("#ref(<{target}>)"),
            });
            self.push(Kind::Reference { supplement }, true, false);
        }
    }

    fn code_block(
        &mut self,
        lang: Option<Cow<'a, str>>,
        content: Cow<'a, str>,
        fence: usize,
        _: Span,
    ) {
        self.write_code_block(lang.as_deref(), &content, fence);
    }

    fn list_comment(&mut self, text: Cow<'a, str>, _: Span) {
        self.end_conditional("");
        self.markup(" ");
        self.write_comment(&text);
    }

    fn horizontal_rule(&mut self, _: Span) {
        self.before_block(Shape::Other);
        self.markup("#line(length: 100%)");
        self.tail = Tail::Call;
    }

    fn image(
        &mut self,
        url: Cow<'a, str>,
        alt: Option<Cow<'a, str>>,
        args: Option<Cow<'a, str>>,
        _: Span,
    ) {
        self.write_image(&url, alt.as_deref(), args.as_deref());
    }

    fn label(&mut self, name: Cow<'a, str>, _: Span) {
        self.before(Shape::Label);
        self.markup("<");
        self.out(&name);
        self.out(">");
    }

    fn comment(&mut self, text: Cow<'a, str>, _: Span) {
        self.end_conditional("");
        self.before(Shape::Other);
        self.write_comment(&text);
    }

    fn raw(&mut self, source: Cow<'a, str>, _: Span) {
        let statement = is_statement(&source);
        // These two produce content, so they need a paragraph of their own.
        let content = source.starts_with("#include") || source.starts_with("#return");
        self.before(if statement && !content {
            Shape::Statement
        } else {
            Shape::Other
        });
        self.markup(&source);
        self.tail = if statement {
            Tail::Statement
        } else if !source.starts_with('#') {
            Tail::None
        } else if source.ends_with(is_id_continue) {
            Tail::Code {
                number: source.ends_with(|c: char| c.is_ascii_digit()),
            }
        } else {
            Tail::Call
        };
        self.after_conditional = source.starts_with("#if") || source.starts_with("#context");
    }

    fn text(&mut self, text: Cow<'a, str>, _: Span) {
        if !text.is_empty() {
            self.end_conditional(&text);
            self.before_inline();
            for c in text.chars() {
                self.text_char(c);
            }
        }
    }

    fn code(&mut self, lang: Option<Cow<'a, str>>, content: Cow<'a, str>, fence: usize, _: Span) {
        self.write_code(lang.as_deref(), &content, fence);
    }

    fn line_break(&mut self, _: Span) {
        self.before_inline();
        self.markup("\\");
        self.line_break = true;
        self.absorb = true;
    }

    fn soft_break(&mut self, _: Span) {
        self.before_inline();
        self.break_line();
    }

    fn parbreak(&mut self, _: Span) {
        self.before_inline();
        if self.paragraph_breaks_out() {
            self.markup("#parbreak()");
            self.tail = Tail::Call;
        } else {
            self.blank_line();
        }
    }

    fn math_inline(&mut self, source: Cow<'a, str>, _: Span) {
        self.before_inline();
        self.markup("$");
        self.out(&source);
        self.out("$");
    }

    fn math_display(&mut self, source: Cow<'a, str>, _: Span) {
        self.before_inline();
        self.markup("$ ");
        if !source.is_empty() {
            self.out(&source);
            let last_line = source.rsplit(is_newline).next().unwrap_or("");
            self.out(if last_line.contains("//") { "\n" } else { " " });
        }
        self.out("$");
    }

    fn smart_quote(&mut self, double: bool, _: Span) {
        self.before_inline();
        self.markup(if double { "\"" } else { "'" });
    }

    fn shorthand(&mut self, source: Cow<'a, str>, _: Span) {
        self.before_inline();
        if source == "-"
            && let Some(held) = self.held.take()
        {
            // Inside of a word, the dash would be text.
            if held.c == ' ' {
                self.held = Some(held);
            } else {
                self.escaped(held.c, Some('-'));
            }
        }
        self.markup(&source);
    }
}

#[cfg(all(
    test,
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "writer-builder"
))]
mod tests {
    use crate::parse_str;
    use rescribe_format_api::Emit;

    fn check(input: &str) {
        let (doc, errors) = parse_str(input);
        let built = String::from_utf8(doc.emit()).unwrap();
        let mut writer = super::Writer::new(Vec::new());
        for event in crate::events_str(input) {
            writer.write_event(event);
        }
        assert_eq!(built, String::from_utf8(writer.finish()).unwrap());
        let (again, new_errors) = parse_str(&built);
        assert!(
            !errors.is_empty() || new_errors.is_empty(),
            "{input:?} became {built:?}"
        );
        assert_eq!(
            doc.strip_spans(),
            again.strip_spans(),
            "{input:?} became {built:?}"
        );
    }

    #[test]
    fn output_reads_back() {
        for input in [
            "= Title <t>\n\nHello world.\n",
            "a *b* _c_ `d` ```rs e``` \"q\" -- it's ... -1 ~",
            "\\- a\\-1 \\(-1 1\\. x \\= \\u{20} a\\u{20}\\u{20}b http:\\//x",
            "- one\n  - two\n    cont\n- three // c\n- four\n\n  para\n\n+ x\n\n+ y\n3. z",
            "/ Term\\: x: Desc\n  more\n/ b: - c\n  - d\n",
            "#quote[Quoted text]\n\n#quote(block: true, attribution: [Me])[a\n\nb]",
            "#table(columns: 2, table.header([A], [B]), [C], table.cell(colspan: 2)[D], [- x])",
            "#figure(image(\"cat.png\", alt: \"c\", width: 1cm), caption: [A cat]) <f>",
            "#figure(caption: [x])[a\n\nb]",
            "#footnote[note\n\n- a\n- b] #sub[2]\\[x] #super[3];(y)",
            "$x^2$ and $ y // z\n $ and #strong[*x*]y *x*\\y",
            "Visit #link(\"https://e.com\")[here], https://e.com\\/a, #link(\"u\").",
            "#let x = 1\n#set text(1pt); foo #x.y #x;.y #x;b #foo(1)[a *b*]\n",
            "*unclosed\n\n#foo(\n\n/ no colon\n\n]",
            "@ref[p. 1] @a.b\\_c @a. // end",
            "```rust\nfn x() {\n\n}\n```\n- ```\n    a\n  b\n  ```",
            "/* unclosed",
            "#table(columns: 2, -1, 1 + 2, not x, y => y, a, f(x).b, if c [a], (1, 2), [c])",
            "#table(columns: 1, table.cell(fill: red, -1), a\n  .b())",
            "#figure(-1, caption: [c])",
            "#table(table.header([A]), table.header([B]), [C])",
            "#table(table.header(), [C])",
            "#if c [a]; else b",
            "#if c [a]; /* c */ else b",
            "#context if c [a]; else b",
            "a `` b ``",
            "#include \"a\"\n\n#set text(1pt)\n#let x = 1",
            "a \\\nb\\ c",
        ] {
            check(input);
        }
    }

    #[test]
    fn short_forms_do_not_absorb_what_follows() {
        use crate::{Block, BlockKind, Inline, InlineKind, LinkForm, TypstDoc};
        let text = || Inline::from(InlineKind::Text("b".to_owned()));
        let link = |url: &str| {
            Inline::from(InlineKind::Link {
                url: url.to_owned(),
                form: LinkForm::Bare,
                body: Vec::new(),
            })
        };
        let reference = || {
            Inline::from(InlineKind::Ref {
                target: "a".to_owned(),
                supplement: None,
            })
        };
        let strong = || {
            Inline::from(InlineKind::Strong {
                call: false,
                body: vec![text()],
            })
        };
        let dash = || Inline::from(InlineKind::Shorthand("--".to_owned()));
        let comment = || Inline::from(InlineKind::Comment("/* c */".to_owned()));
        for (body, expected) in [
            (vec![link("https://a.b"), text()], "https://a.b\\b\n"),
            (
                vec![link("https://a.b"), strong()],
                "#link(\"https://a.b\")*b*\n",
            ),
            (vec![link("a.b"), text()], "#link(\"a.b\")b\n"),
            (
                vec![strong(), link("https://a.b")],
                "*b*#link(\"https://a.b\")\n",
            ),
            (vec![reference(), strong()], "@a*b*\n"),
            (vec![reference(), dash()], "#ref(<a>)--\n"),
            (vec![strong(), comment(), text()], "*b* /* c */b\n"),
        ] {
            let doc = TypstDoc {
                blocks: vec![Block::from(BlockKind::Paragraph(body))],
                ..TypstDoc::default()
            };
            assert_eq!(String::from_utf8(doc.emit()).unwrap(), expected);
        }
    }

    fn emit(
        body: Vec<crate::InlineKind>,
        wrap: fn(Vec<crate::Inline>) -> crate::BlockKind,
    ) -> String {
        let body = body.into_iter().map(Into::into).collect();
        let doc = crate::TypstDoc {
            blocks: vec![wrap(body).into()],
            ..Default::default()
        };
        String::from_utf8(doc.emit()).unwrap()
    }

    #[test]
    fn paragraph_break_stays_inside() {
        use crate::{BlockKind, InlineKind};
        let text = |s: &str| InlineKind::Text(s.to_owned());
        let body = || {
            vec![
                text("a").into(),
                InlineKind::Parbreak.into(),
                text("b").into(),
            ]
        };
        let strong = InlineKind::Strong {
            call: false,
            body: body(),
        };
        let emph = InlineKind::Emph {
            call: true,
            body: body(),
        };
        assert_eq!(
            emit(vec![strong, emph], BlockKind::Paragraph),
            "*a#parbreak()b*#emph[a\n\nb]\n"
        );
        let heading = |body| BlockKind::Heading { level: 1, body };
        assert_eq!(
            emit(vec![text("a"), InlineKind::Parbreak, text("b")], heading),
            "= a#parbreak()b\n"
        );
    }

    #[test]
    fn empty_raw_text_does_not_become_a_fence() {
        use crate::{BlockKind, InlineKind};
        let code = |content: &str| InlineKind::Code {
            lang: None,
            content: content.to_owned(),
            fence: 1,
        };
        assert_eq!(
            emit(vec![code(""), code("x")], BlockKind::Paragraph),
            "``#raw(\"x\")\n"
        );
    }

    #[test]
    fn deep_nesting() {
        for unit in [
            "#[", "#emph[", "- ", "#(", "*_", "#if ", "#while ", "#import ",
        ] {
            let deep = unit.repeat(3000);
            let input = format!("Before\n\n{deep}");
            let (doc, diagnostics) = parse_str(&input);
            assert_eq!(diagnostics.len(), 1, "{unit}");
            assert_eq!(diagnostics[0].severity, crate::Severity::Error);
            assert_eq!(diagnostics[0].span.start, "Before\n\n".len());
            let mut text = String::new();
            for event in crate::events_str(&input) {
                if let crate::Event::Text(t) = event {
                    text.push_str(&t);
                }
            }
            assert_eq!(text, format!("Before{deep}").trim_end(), "{unit}");
            assert!(!doc.emit().is_empty());
        }
    }
}
