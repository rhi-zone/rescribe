//! Streaming writer: turns events into man page source as they arrive.
//!
//! What it holds back is one macro argument, because whether an argument needs
//! quotes is only known at its end, and up to a few kilobytes of output.
//!
//! ```no_run
//! use man_fmt::{ManEvent, Writer};
//!
//! let mut w = Writer::new(Vec::<u8>::new());
//! w.write_event(ManEvent::StartHeading { level: 1 });
//! w.write_event(ManEvent::Text("NAME".into()));
//! w.write_event(ManEvent::EndHeading);
//! let bytes = w.finish();
//! ```

use std::borrow::Cow;
use std::io::Write;

use crate::ast::{InlineMacro, LinkForm, TagForm};
use crate::events::ManEvent;
use crate::parse::{Marker, RULE};

const FLUSH_AT: usize = 4096;

#[derive(Clone, Copy, Default, PartialEq)]
struct Style {
    shift: i8,
    bold: bool,
    italic: bool,
    code: bool,
}

impl Style {
    fn font_escape(self) -> &'static str {
        match (self.bold, self.italic, self.code) {
            (false, false, false) => "\\fR",
            (true, false, false) => "\\fB",
            (false, true, false) => "\\fI",
            (true, true, false) => "\\f(BI",
            (false, false, true) => "\\f(CW",
            (true, false, true) => "\\f(CB",
            (false, true, true) => "\\f(CI",
            (true, true, true) => "\\f[CBI]",
        }
    }
}

/// The block before the next one at the same level, as far as it matters.
#[derive(Clone, Copy, PartialEq)]
enum Previous {
    Closed,
    /// Goes on until a blank line or a macro ends it.
    Paragraph,
    /// Goes on until a paragraph macro, a heading or another kind of list.
    List(Marker),
    Definitions,
}

/// Where the output is relative to the text lines of the current block.
/// Mirrors when the parser reports a break between lines.
#[derive(Clone, Copy, PartialEq)]
enum Line {
    /// At the start of a line that isn't separated from what's before: the first
    /// one, or after `.br` or `\c`.
    Fresh,
    /// In a text line, even if nothing is on it yet.
    Open,
    /// At the start of a line, after a control line that ended a text line.
    Ended,
}

#[derive(Clone, Copy, PartialEq)]
enum Leaf {
    Fill,
    NoFill,
    /// A tag, which is one line.
    Term,
    /// The tag of `.IP`, which is an argument.
    TermArg,
    /// A heading of which only the macro name is written.
    HeadingStart,
    HeadingArg,
    /// A heading on the line after the macro.
    HeadingLine,
}

#[derive(Default)]
struct Arg {
    text: String,
    /// Offsets of `"` to double if the argument is quoted.
    quotes: Vec<usize>,
}

struct Link {
    form: LinkForm,
    /// It's in a macro argument, where only its text can be written.
    dropped: bool,
    in_trailing: bool,
}

struct Macro {
    name: InlineMacro,
    /// As for [`Link::dropped`].
    dropped: bool,
    args: usize,
    /// Its argument is the macro on the next line.
    continued: bool,
    font_before: Style,
}

/// Streaming man page writer.
///
/// Feed events with [`write_event`](Writer::write_event), then call
/// [`finish`](Writer::finish) to get the sink back.
pub struct Writer<W: Write> {
    sink: W,
    out: String,
    /// One for each open block level.
    previous: Vec<Previous>,
    first_item: bool,
    /// A definition list item whose macro isn't written yet.
    item: Option<(TagForm, Option<String>)>,
    leaf: Option<Leaf>,
    /// The heading or tag before this had no text, so the parser still waits for it.
    unfinished: bool,
    /// The last thing in the leaf is `\c`.
    joined: bool,
    /// Selected before the open `.EX`.
    outside_example: Style,
    line: Line,
    /// Nothing is on the current output line.
    column_zero: bool,
    /// The style the output has selected.
    current: Style,
    /// The styles the open events add up to.
    wanted: Vec<Style>,
    /// A style ended that `current` may still include.
    style_ended: bool,
    arg: Option<Arg>,
    macros: Vec<Macro>,
    links: Vec<Link>,
    /// The output line is a macro name or a link target, which a `\c` would become part of.
    needs_space: bool,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            out: String::new(),
            previous: vec![Previous::Closed],
            first_item: false,
            item: None,
            leaf: None,
            unfinished: false,
            joined: false,
            outside_example: Style::default(),
            line: Line::Fresh,
            column_zero: true,
            current: Style::default(),
            wanted: Vec::new(),
            style_ended: false,
            arg: None,
            macros: Vec::new(),
            links: Vec::new(),
            needs_space: false,
        }
    }

    /// Write one event. Errors of the sink are ignored; use a sink that records
    /// them if they matter.
    pub fn write_event(&mut self, event: ManEvent<'_>) {
        self.process(event);
        if self.leaf.is_none() || self.out.len() >= FLUSH_AT {
            self.flush();
        }
    }

    /// Write what's left and return the sink.
    pub fn finish(mut self) -> W {
        self.flush();
        self.sink
    }

    fn flush(&mut self) {
        if !self.out.is_empty() {
            let _ = self.sink.write_all(self.out.as_bytes());
            self.out.clear();
        }
    }

    // ── Output ────────────────────────────────────────────────────────────────

    /// Write to the current argument or text line.
    fn put(&mut self, s: &str) {
        if let Some(arg) = &mut self.arg {
            arg.text.push_str(s);
        } else if !s.is_empty() {
            self.out.push_str(s);
            self.column_zero = false;
        }
    }

    fn newline(&mut self) {
        self.needs_space = false;
        self.out.push('\n');
        self.column_zero = true;
    }

    fn begin_macro(&mut self, name: &str) {
        self.out.push('.');
        self.out.push_str(name);
        self.column_zero = false;
    }

    fn control(&mut self, name: &str, args: &[&str]) {
        self.begin_macro(name);
        for arg in args {
            self.out.push(' ');
            self.out.push_str(&quote(arg));
        }
        self.newline();
    }

    fn control_with(&mut self, name: &str, arg: Option<&str>) {
        self.control(name, arg.as_slice());
    }

    fn comment_line(&mut self, control: char, text: &str) {
        self.out.push(control);
        self.comment(text);
        self.newline();
    }

    fn comment(&mut self, text: &str) {
        self.out.push_str("\\\"");
        if !text.is_empty() {
            self.out.push(' ');
            self.out.push_str(&text.replace('\n', " "));
        }
        self.column_zero = false;
    }

    /// Write the current argument. If `joined`, the macro takes the rest of the
    /// line as one argument, but reduces the spaces in it.
    fn end_arg(&mut self, joined: bool) {
        let Some(Arg { text, quotes }) = self.arg.take() else {
            return;
        };
        let spaces = if joined {
            text.starts_with(' ') || text.ends_with(' ') || text.contains("  ")
        } else {
            text.contains(' ')
        };
        self.out.push(' ');
        self.column_zero = false;
        if !(text.is_empty() || spaces || !quotes.is_empty()) {
            self.out.push_str(&text);
            return;
        }
        self.out.push('"');
        let mut from = 0;
        for at in quotes {
            self.out.push_str(&text[from..=at]);
            from = at;
        }
        self.out.push_str(&text[from..]);
        self.out.push('"');
    }

    // ── Style ─────────────────────────────────────────────────────────────────

    fn wanted(&self) -> Style {
        self.wanted.last().copied().unwrap_or_default()
    }

    fn select(&mut self, style: Style) {
        self.style_ended = false;
        let from = std::mem::replace(&mut self.current, style);
        for _ in from.shift..style.shift {
            self.put("\\u");
        }
        for _ in style.shift..from.shift {
            self.put("\\d");
        }
        if from.font_escape() != style.font_escape() {
            self.put(style.font_escape());
        }
    }

    fn sync(&mut self) {
        self.select(self.wanted());
    }

    fn start_style(&mut self, change: impl FnOnce(&mut Style)) {
        if self.style_ended {
            // Otherwise two adjacent styles would be read as one.
            self.sync();
        }
        let mut style = self.wanted();
        change(&mut style);
        self.wanted.push(style);
    }

    fn end_style(&mut self) {
        self.wanted.pop();
        self.style_ended = true;
    }

    /// Forget the selected style, after a macro that resets it.
    fn reset_style(&mut self) {
        self.current = Style::default();
        self.style_ended = false;
    }

    // ── Blocks ────────────────────────────────────────────────────────────────

    /// Separate the next block from the one before, if it would otherwise
    /// continue a paragraph or a list item.
    fn begin_block(&mut self, continues_paragraph: bool, ends_list: bool) {
        self.write_item_without_term();
        self.unfinished = false;
        let Some(previous) = self.previous.last_mut() else {
            return;
        };
        match std::mem::replace(previous, Previous::Closed) {
            Previous::Paragraph if continues_paragraph => self.newline(),
            Previous::List(_) | Previous::Definitions if !ends_list => self.control("PP", &[]),
            _ => {}
        }
    }

    /// Write a line without text that ends a heading or tag that had none, for a
    /// block whose start doesn't.
    fn finish_leaf(&mut self) {
        self.write_item_without_term();
        if std::mem::take(&mut self.unfinished) {
            self.out.push_str("\\fR");
            self.newline();
        }
    }

    fn set_previous(&mut self, previous: Previous) {
        if let Some(last) = self.previous.last_mut() {
            *last = previous;
        }
    }

    fn begin_leaf(&mut self, leaf: Leaf) {
        self.leaf = Some(leaf);
        self.joined = false;
        self.line = Line::Fresh;
        self.wanted.clear();
        self.style_ended = false;
    }

    fn end_leaf(&mut self) {
        if self.line == Line::Open {
            self.sync();
            self.newline();
        }
        self.leaf = None;
        self.current.shift = 0;
    }

    /// End a heading or a tag, which ends with the line that has its text.
    fn end_one_line_leaf(&mut self) {
        if self.line == Line::Open {
            self.sync();
            self.newline();
        } else if self.leaf == Some(Leaf::Term) && self.joined {
            // Otherwise the next line would belong to it.
            self.newline();
        } else {
            self.unfinished = true;
        }
        self.leaf = None;
        self.reset_style();
    }

    fn write_item_without_term(&mut self) {
        if let Some((_, indent)) = self.item.take() {
            self.control_with("TP", indent.as_deref());
            self.unfinished = true;
        }
    }

    fn start_term(&mut self) {
        self.reset_style();
        self.unfinished = false;
        match self.item.take() {
            Some((TagForm::Ip, indent)) => {
                self.begin_macro("IP");
                self.begin_leaf(Leaf::TermArg);
                self.arg = Some(Arg::default());
                self.item = Some((TagForm::Ip, indent));
            }
            item => {
                let (form, indent) = item.unwrap_or((TagForm::Tq, None));
                let name = if form == TagForm::Tq { "TQ" } else { "TP" };
                self.control_with(name, indent.as_deref());
                self.begin_leaf(Leaf::Term);
            }
        }
    }

    fn end_term(&mut self) {
        if self.leaf != Some(Leaf::TermArg) {
            return self.end_one_line_leaf();
        }
        if self.arg.as_ref().is_some_and(|arg| arg.text.is_empty()) {
            // An empty tag would make this a paragraph without one.
            self.put("\\fR");
        }
        self.end_arg(false);
        if let Some((_, Some(indent))) = self.item.take() {
            self.out.push(' ');
            self.out.push_str(&quote(&indent));
        }
        self.newline();
        self.leaf = None;
        self.reset_style();
    }

    fn header(&mut self, fields: [Option<Cow<'_, str>>; 5], extra: &[Cow<'_, str>]) {
        self.begin_block(false, true);
        self.reset_style();
        self.begin_macro("TH");
        let mut len = fields
            .iter()
            .rposition(Option::is_some)
            .map_or(1, |n| n + 1);
        if !extra.is_empty() {
            len = fields.len();
        }
        let fields = fields[..len].iter().map(|f| f.as_deref().unwrap_or(""));
        for field in fields.chain(extra.iter().map(|s| &**s)) {
            self.out.push(' ');
            self.out.push_str(&quote(&escape_backslashes(field)));
        }
        self.newline();
    }

    // ── Inline content ────────────────────────────────────────────────────────

    fn begin_inline(&mut self) {
        self.joined = false;
        if self.leaf.is_none() {
            self.finish_leaf();
            self.begin_block(true, false);
            self.begin_leaf(Leaf::Fill);
        }
    }

    /// Get ready to write text or an escape sequence.
    fn begin_content(&mut self) {
        self.begin_inline();
        if self.leaf == Some(Leaf::HeadingStart) {
            self.leaf = Some(Leaf::HeadingArg);
            self.arg = Some(Arg::default());
        }
        if self.arg.is_none() {
            self.line = Line::Open;
        }
    }

    /// Get ready to write a control line. Returns false if that's impossible
    /// because this is a macro argument.
    fn begin_control(&mut self) -> bool {
        self.begin_inline();
        if self.leaf == Some(Leaf::HeadingStart) {
            self.leaf = Some(Leaf::HeadingLine);
            self.newline();
        }
        self.arg.is_none() && self.leaf != Some(Leaf::HeadingArg)
    }

    /// End the text line so that a control line can follow that belongs to the
    /// style that's open.
    fn end_text_line(&mut self) {
        match self.line {
            Line::Open => {
                self.sync();
                self.newline();
                self.line = Line::Ended;
            }
            // A line with nothing but the font change prints nothing.
            _ if self.style_ended && self.leaf == Some(Leaf::Fill) => {
                self.sync();
                if !self.column_zero {
                    self.newline();
                }
            }
            _ => {}
        }
    }

    fn text(&mut self, text: &str) {
        if !text.is_empty() {
            self.begin_content();
            self.sync();
            self.write_text(text);
        }
    }

    fn write_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let blank = text.bytes().all(|b| matches!(b, b' ' | b'\t'));
        if self.arg.is_none()
            && self.column_zero
            && (text.starts_with(['.', '\'']) || blank && self.leaf != Some(Leaf::NoFill))
        {
            // Selecting the current font does nothing, except that the line no
            // longer starts with a control character or is blank.
            self.put(self.current.font_escape());
        }
        let mut from = 0;
        for (i, c) in text.char_indices() {
            if !matches!(c, '\\' | '\n' | '"') {
                continue;
            }
            self.put(&text[from..i]);
            from = i + 1;
            match c {
                '\\' => self.put("\\e"),
                '\n' => self.put(" "),
                _ => {
                    if let Some(arg) = &mut self.arg {
                        arg.quotes.push(arg.text.len());
                    }
                    self.put("\"");
                }
            }
        }
        self.put(&text[from..]);
    }

    fn code(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.begin_content();
        if self.style_ended {
            self.sync();
        }
        self.select(Style {
            code: true,
            ..self.wanted()
        });
        let mut from = 0;
        for (i, c) in text.char_indices() {
            let escape = match c {
                '-' => "\\-",
                '\'' => "\\(aq",
                '`' => "\\(ga",
                _ => continue,
            };
            self.write_text(&text[from..i]);
            self.put(escape);
            from = i + 1;
        }
        self.write_text(&text[from..]);
        self.style_ended = true;
    }

    fn soft_break(&mut self) {
        let one_line = matches!(
            self.leaf,
            Some(
                Leaf::Term
                    | Leaf::TermArg
                    | Leaf::HeadingStart
                    | Leaf::HeadingArg
                    | Leaf::HeadingLine
            )
        );
        if self.arg.is_some() || one_line && self.links.is_empty() {
            return self.text(" ");
        }
        let no_fill = self.leaf == Some(Leaf::NoFill);
        match self.line {
            Line::Open => {
                self.sync();
                self.newline();
            }
            Line::Fresh if no_fill => self.newline(),
            Line::Fresh => return,
            Line::Ended => {}
        }
        self.line = Line::Open;
    }

    fn line_join(&mut self) {
        if self.begin_control() {
            self.line = Line::Open;
            self.sync();
            if std::mem::take(&mut self.needs_space) {
                self.put(" ");
            }
            self.put("\\c");
            self.newline();
            self.line = Line::Fresh;
            self.joined = true;
        }
    }

    fn trailing_comment(&mut self, text: &str) {
        self.begin_content();
        match self.leaf {
            Some(Leaf::HeadingArg) => self.end_arg(true),
            _ if self.arg.is_some() => return,
            _ => self.sync(),
        }
        self.comment(text);
    }

    fn start_macro(&mut self, name: InlineMacro) {
        let next_line = self.arg.as_ref().is_some_and(|arg| arg.text.is_empty())
            && self
                .macros
                .last()
                .is_some_and(|outer| !outer.dropped && outer.name.joins_args());
        if next_line {
            self.arg = None;
            if let Some(outer) = self.macros.last_mut() {
                outer.continued = true;
            }
        }
        let dropped = !next_line && !self.begin_control();
        if !dropped {
            if !self.column_zero {
                self.newline();
            }
            self.current.shift = 0;
            self.begin_macro(name.name());
            self.line = Line::Open;
        }
        self.macros.push(Macro {
            name,
            dropped,
            args: 0,
            continued: false,
            font_before: self.current,
        });
    }

    fn start_macro_arg(&mut self) {
        let Some(call) = self.macros.last_mut() else {
            return;
        };
        let (bold, italic) = call.name.base(call.args);
        call.args += 1;
        if call.dropped {
            if call.args > 1 && call.name == InlineMacro::Op {
                self.text(" ");
            }
            return;
        }
        if call.name != InlineMacro::Sm {
            self.current = Style {
                bold,
                italic,
                ..Style::default()
            };
        }
        self.style_ended = false;
        self.wanted.push(self.wanted());
        self.arg = Some(Arg::default());
    }

    fn end_macro_arg(&mut self) {
        if let Some(call) = self.macros.last()
            && !call.dropped
        {
            let (joined, continued) = (call.name.joins_args(), call.continued);
            self.wanted.pop();
            if !continued {
                self.select(Style {
                    shift: 0,
                    ..self.current
                });
                self.end_arg(joined);
            }
        }
    }

    fn end_macro(&mut self) {
        if let Some(call) = self.macros.pop().filter(|call| !call.dropped) {
            self.reset_style();
            if call.name.keeps_font(call.args) {
                self.current = call.font_before;
            }
        }
    }

    fn start_link(&mut self, form: LinkForm, url: &str) {
        let dropped = !self.begin_control();
        if !dropped {
            if !self.column_zero {
                self.newline();
            }
            self.begin_macro(match form {
                LinkForm::Ur => "UR",
                LinkForm::Mt => "MT",
                LinkForm::Url => "URL",
            });
            self.out.push(' ');
            self.out.push_str(&quote(&escape_backslashes(url)));
            if form == LinkForm::Url {
                self.arg = Some(Arg::default());
            } else {
                self.newline();
            }
            self.line = Line::Fresh;
        }
        self.links.push(Link {
            form,
            dropped,
            in_trailing: false,
        });
    }

    fn end_link_text(&mut self, form: LinkForm) {
        if form == LinkForm::Url {
            return self.end_arg(false);
        }
        self.end_text_line();
        self.begin_macro(if form == LinkForm::Mt { "ME" } else { "UE" });
    }

    fn start_trailing(&mut self) {
        if let Some(link) = self.links.last_mut()
            && !link.dropped
        {
            link.in_trailing = true;
            let form = link.form;
            self.end_link_text(form);
            self.arg = Some(Arg::default());
        }
    }

    fn end_link(&mut self) {
        let Some(link) = self.links.pop().filter(|link| !link.dropped) else {
            return;
        };
        if link.in_trailing {
            self.end_arg(false);
        } else if link.form == LinkForm::Url
            && self.arg.as_ref().is_some_and(|arg| arg.text.is_empty())
        {
            self.arg = None;
        } else {
            self.end_link_text(link.form);
        }
        self.needs_space = !link.in_trailing;
        self.line = Line::Open;
    }

    // ── Events ────────────────────────────────────────────────────────────────

    #[allow(clippy::too_many_lines)]
    fn process(&mut self, event: ManEvent<'_>) {
        use ManEvent as E;
        match event {
            E::StartDocument | E::EndDocument => {}
            E::Metadata {
                title,
                section,
                date,
                source,
                manual,
                extra,
            } => self.header([title, section, date, source, manual], &extra),

            E::StartHeading { level } => {
                self.begin_block(false, true);
                self.reset_style();
                self.begin_macro(if level <= 1 { "SH" } else { "SS" });
                self.begin_leaf(Leaf::HeadingStart);
            }
            E::EndHeading => {
                match self.leaf {
                    // Without an argument the next line would become the heading.
                    Some(Leaf::HeadingStart) => self.out.push_str(" \"\""),
                    Some(Leaf::HeadingArg) => self.end_arg(true),
                    _ => {}
                }
                self.end_one_line_leaf();
            }
            E::StartParagraph { form, indent } => {
                let Some(name) = form.name() else {
                    self.finish_leaf();
                    self.begin_block(true, false);
                    return self.begin_leaf(Leaf::Fill);
                };
                self.begin_block(false, true);
                self.reset_style();
                self.control_with(name, indent.as_deref());
                self.begin_leaf(Leaf::Fill);
            }
            E::StartIndentedParagraph { indent } => {
                self.begin_block(false, false);
                self.reset_style();
                match &indent {
                    Some(indent) => self.control("IP", &["", indent]),
                    None => self.control("IP", &[]),
                }
                self.begin_leaf(Leaf::Fill);
            }
            E::EndParagraph | E::EndIndentedParagraph => {
                self.end_leaf();
                self.set_previous(Previous::Paragraph);
            }
            E::StartCodeBlock => {
                self.finish_leaf();
                self.begin_block(false, false);
                self.control("nf", &[]);
                self.begin_leaf(Leaf::NoFill);
            }
            E::EndCodeBlock => {
                self.end_leaf();
                self.control("fi", &[]);
            }
            E::StartExampleBlock => {
                self.finish_leaf();
                self.begin_block(false, false);
                self.control("EX", &[]);
                self.outside_example = std::mem::take(&mut self.current);
                self.begin_leaf(Leaf::NoFill);
            }
            E::EndExampleBlock => {
                self.end_leaf();
                self.control("EE", &[]);
                self.current = self.outside_example;
            }
            E::StartSynopsis => {
                self.begin_block(false, false);
                self.reset_style();
                self.begin_leaf(Leaf::Fill);
            }
            E::EndSynopsis => {
                self.end_leaf();
                self.control("YS", &[]);
            }
            E::StartInset { indent } => {
                self.begin_block(false, false);
                self.control_with("RS", indent.as_deref());
                self.previous.push(Previous::Closed);
            }
            E::EndInset => {
                self.write_item_without_term();
                self.previous.pop();
                self.unfinished = false;
                self.control("RE", &[]);
            }

            E::StartList { .. } => {
                self.write_item_without_term();
                self.first_item = true;
            }
            E::EndList | E::EndDefinitionList => {}
            E::StartListItem { marker, indent } => {
                let parsed = Marker::new(&marker);
                if std::mem::take(&mut self.first_item)
                    && let Some(Previous::List(last)) = self.previous.last()
                    && parsed.is_some_and(|marker| marker.follows(*last))
                {
                    self.control("PP", &[]);
                }
                self.set_previous(parsed.map_or(Previous::Definitions, Previous::List));
                self.reset_style();
                match &indent {
                    Some(indent) => self.control("IP", &[&marker, indent]),
                    None => self.control("IP", &[&marker]),
                }
                self.previous.push(Previous::Closed);
            }
            E::EndListItem => {
                self.previous.pop();
            }
            E::StartDefinitionList => {
                self.write_item_without_term();
                if self.previous.last() == Some(&Previous::Definitions) {
                    self.control("PP", &[]);
                }
                self.set_previous(Previous::Definitions);
            }
            E::StartDefinitionItem { form, indent } => {
                self.previous.push(Previous::Closed);
                self.item = Some((form, indent.map(Cow::into_owned)));
            }
            E::EndDefinitionItem => {
                self.write_item_without_term();
                self.previous.pop();
            }
            E::StartDefinitionTerm => self.start_term(),
            E::EndDefinitionTerm => self.end_term(),

            E::VerticalSpace { distance } => {
                self.finish_leaf();
                self.begin_block(false, false);
                self.control_with("sp", distance.as_deref());
            }
            E::HorizontalRule => {
                self.finish_leaf();
                self.begin_block(false, false);
                self.out.push_str(RULE);
                self.newline();
            }
            E::Comment { text, hint } => {
                self.finish_leaf();
                self.begin_block(true, false);
                self.comment_line(if hint { '\'' } else { '.' }, &text);
            }
            E::RawBlock { source } => {
                self.finish_leaf();
                self.begin_block(true, false);
                self.out.push_str(&source);
                self.newline();
            }

            E::Text(text) => self.text(&text),
            E::Code(text) => self.code(&text),
            E::Escape { source, .. } => {
                self.begin_content();
                self.sync();
                self.put(&source);
            }
            E::StartBold => self.start_style(|s| s.bold = true),
            E::StartItalic => self.start_style(|s| s.italic = true),
            E::StartSuperscript => self.start_style(|s| s.shift = 1),
            E::StartSubscript => self.start_style(|s| s.shift = -1),
            E::EndBold | E::EndItalic | E::EndSuperscript | E::EndSubscript => self.end_style(),
            E::StartLink { form, url } => self.start_link(form, &url),
            E::StartTrailing => self.start_trailing(),
            E::EndTrailing => {}
            E::EndLink => self.end_link(),
            E::StartMacro { name } => self.start_macro(name),
            E::StartMacroArg => self.start_macro_arg(),
            E::EndMacroArg => self.end_macro_arg(),
            E::EndMacro => self.end_macro(),
            E::SoftBreak => self.soft_break(),
            E::LineBreak => {
                if self.begin_control() {
                    self.end_text_line();
                    self.control("br", &[]);
                    self.line = Line::Fresh;
                } else {
                    self.text(" ");
                }
            }
            E::LineJoin => self.line_join(),
            E::InlineComment { text, own_line } => {
                if !own_line {
                    self.trailing_comment(&text);
                } else if self.begin_control() {
                    self.end_text_line();
                    self.comment_line('.', &text);
                }
            }
            E::RawInline { source } => {
                if self.begin_control() {
                    self.end_text_line();
                    self.out.push_str(&source);
                    self.newline();
                }
            }
        }
    }
}

fn escape_backslashes(text: &str) -> Cow<'_, str> {
    if text.contains('\\') {
        text.replace('\\', "\\e").into()
    } else {
        text.into()
    }
}

/// Quote a macro argument if it needs it.
fn quote(arg: &str) -> Cow<'_, str> {
    if arg.is_empty() || arg.contains([' ', '"', '\n']) {
        format!("\"{}\"", arg.replace('"', "\"\"").replace('\n', " ")).into()
    } else {
        arg.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::ParagraphForm;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Clone, Default)]
    struct Shared(Rc<RefCell<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn output_is_not_held_back() {
        let sink = Shared::default();
        let mut writer = Writer::new(sink.clone());
        writer.write_event(ManEvent::StartParagraph {
            form: ParagraphForm::Pp,
            indent: None,
        });
        for n in 1..=1000 {
            writer.write_event(ManEvent::Text("0123456789".into()));
            assert!(sink.0.borrow().len() + 2 * FLUSH_AT > 10 * n);
        }
        writer.write_event(ManEvent::EndParagraph);
        assert_eq!(sink.0.borrow().len(), ".PP\n\n".len() + 10_000);
    }
}
