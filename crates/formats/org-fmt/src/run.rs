//! A run of inline objects on its way out: the contents of a paragraph, title,
//! cell and the like.
//!
//! Org has no escape character, and whether text is markup depends on what is
//! around it. So a [`Run`] is written, read back with the parser, and changed
//! wherever that gives something else, until it reads back as what it should
//! be. Text that Org would not misread is never touched.
//!
//! The means, by preference: an entity (`\ast{}` for `*`), which is the same
//! text; another notation for the same object (`~a=b~` for `=a=b=`); a
//! zero-width space, which Org takes for whitespace. The last changes the text,
//! so it comes with a diagnostic, as does anything that cannot be written.

use std::borrow::Cow;

use crate::ast::{Diagnostic, LinkForm, MathDelimiter, Severity, Span};
use crate::events::{Event, OwnedEvent};
use crate::inline::{
    self, Lines, Objects, escape_link_path, is_special, may_follow_markup, may_precede_markup,
};
use crate::sink::{AsEvents, Receive};

const ZERO_WIDTH_SPACE: &str = "\u{200b}";

/// After this many rounds, everything that could be markup is escaped at once.
const MAX_ROUNDS: usize = 24;

/// What a run is the contents of.
#[derive(Clone, Copy, PartialEq, Default)]
pub(crate) enum Context {
    #[default]
    Paragraph,
    Verse,
    /// A heading title or item tag.
    Line,
    Cell,
    Caption,
}

impl Context {
    fn lines(self) -> Lines {
        match self {
            Context::Paragraph => Lines::Fill,
            Context::Verse => Lines::Keep(0),
            Context::Line | Context::Cell | Context::Caption => Lines::Single,
        }
    }

    fn objects(self) -> Objects {
        match self {
            Context::Paragraph | Context::Verse | Context::Line => Objects::Standard,
            Context::Cell => Objects::Cell,
            Context::Caption => Objects::Keyword,
        }
    }
}

enum Kind {
    /// Text that must read back as text.
    Literal,
    ZeroWidthSpace,
    /// Layout that the parser drops.
    Indent,
    SoftBreak,
    /// A whole object, and the event it must read back as.
    Leaf(OwnedEvent),
    /// The start of an object with contents.
    Start(OwnedEvent),
    End,
}

struct Piece {
    kind: Kind,
    text: String,
    /// Another way to write the object, for when this one does not work.
    alternative: Option<Box<Alternative>>,
    /// Cannot be made to read back; already reported.
    broken: bool,
}

struct Alternative {
    event: OwnedEvent,
    open: String,
    close: String,
}

impl Piece {
    fn new(kind: Kind, text: impl Into<String>) -> Self {
        Piece {
            kind,
            text: text.into(),
            alternative: None,
            broken: false,
        }
    }
}

/// An object's place in the written text.
struct Expected {
    piece: usize,
    start: usize,
    end: usize,
}

enum Fix {
    /// Keep the character at this offset from being markup.
    Escape(usize),
    /// Put a zero-width space at this offset.
    Separate(usize),
    /// Write the object of this piece, which starts at the offset, differently.
    Rewrite(usize, usize),
    /// There is no way to write the object of this piece.
    GiveUp(usize, usize),
}

impl Fix {
    fn offset(&self) -> usize {
        match self {
            Fix::Escape(at) | Fix::Separate(at) | Fix::Rewrite(at, _) | Fix::GiveUp(at, _) => *at,
        }
    }
}

/// How to keep a line from starting an element.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Guard {
    /// Escape its first character.
    Escape,
    /// Indent it by one column.
    Indent,
    /// Put a zero-width space at this offset in it.
    Separate(usize),
}

#[derive(Default)]
pub(crate) struct Run {
    context: Context,
    pieces: Vec<Piece>,
    /// Start pieces of the open objects; `None` for one that is not written.
    open: Vec<Option<usize>>,
    diagnostics: Vec<Diagnostic>,
}

/// The entity for a character that can be markup, if there is one.
fn entity_for(c: char) -> Option<&'static str> {
    Some(match c {
        '*' => "ast",
        '/' => "slash",
        '_' => "under",
        '+' => "plus",
        '=' => "equal",
        '~' => "tilde",
        '^' => "asciicirc",
        '$' => "dollar",
        '<' => "lt",
        '>' => "gt",
        '|' => "vert",
        _ => return None,
    })
}

fn entity(name: &'static str) -> Piece {
    let event = Event::Entity {
        name: Cow::Borrowed(name),
        braces: true,
    };
    Piece::new(Kind::Leaf(event), format!("\\{name}{{}}"))
}

/// Objects found by the parser: starts and leaves, in order.
#[derive(Default)]
struct Found<'s> {
    objects: Vec<(Event<'s>, Span)>,
    text: String,
}

impl<'s> Receive<'s> for Found<'s> {
    fn event(&mut self, event: Event<'s>, span: Span) {
        match event {
            Event::Text(text) => self.text.push_str(&text),
            Event::SoftBreak => self.text.push('\n'),
            Event::EndBold
            | Event::EndItalic
            | Event::EndUnderline
            | Event::EndStrikethrough
            | Event::EndSuperscript
            | Event::EndSubscript
            | Event::EndLink
            | Event::EndFootnoteDefinition
            | Event::EndRadioTarget => {}
            object => self.objects.push((object, span)),
        }
    }

    fn diagnostic(&mut self, _diagnostic: Diagnostic) {}
}

/// Whether the object can only stand where [`may_precede_markup`] and
/// [`may_follow_markup`] allow.
fn needs_borders(event: &Event<'_>) -> bool {
    matches!(
        event,
        Event::StartBold
            | Event::StartItalic
            | Event::StartUnderline
            | Event::StartStrikethrough
            | Event::InlineCode { .. }
    )
}

fn describe(event: &Event<'_>) -> &'static str {
    match event {
        Event::StartBold => "bold",
        Event::StartItalic => "italic",
        Event::StartUnderline => "underlined",
        Event::StartStrikethrough => "struck-through",
        Event::StartSuperscript { .. } => "superscript",
        Event::StartSubscript { .. } => "subscript",
        Event::StartLink { .. } => "link",
        Event::StartFootnoteDefinition { .. } => "inline footnote",
        Event::StartRadioTarget => "radio target",
        Event::InlineCode { .. } => "code",
        Event::LineBreak => "line break",
        _ => "inline object",
    }
}

impl Run {
    pub fn new(context: Context) -> Self {
        Run {
            context,
            ..Run::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    fn report(&mut self, code: &'static str, message: String) {
        // One of a kind is enough for a run.
        if !self.diagnostics.iter().any(|d| d.code == code) {
            self.diagnostics
                .push(Diagnostic::new(Severity::Warning, message).with_code(code));
        }
    }

    fn text(&mut self, text: &str) {
        for (index, line) in text.split('\n').enumerate() {
            if index > 0 {
                self.pieces.push(Piece::new(Kind::SoftBreak, "\n"));
            }
            if self.context != Context::Cell {
                self.literal(line);
                continue;
            }
            for (index, part) in line.split('|').enumerate() {
                if index > 0 {
                    self.pieces.push(entity("vert"));
                }
                self.literal(part);
            }
        }
    }

    fn literal(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(Piece {
            kind: Kind::Literal,
            text: last,
            ..
        }) = self.pieces.last_mut()
        {
            last.push_str(text);
        } else {
            self.pieces.push(Piece::new(Kind::Literal, text));
        }
    }

    /// A cell cannot hold a bar, whatever is around it.
    fn without_bars(&mut self, source: String, replacement: &str) -> String {
        if self.context != Context::Cell || !source.contains('|') {
            return source;
        }
        self.report(
            "org::bar-in-cell",
            format!("a table cell cannot hold `|`; written as `{replacement}`"),
        );
        source.replace('|', replacement)
    }

    fn leaf(&mut self, event: OwnedEvent, source: String) {
        self.leaf_or(event, source, None);
    }

    fn leaf_or(&mut self, event: OwnedEvent, source: String, other: Option<(OwnedEvent, String)>) {
        // Line ends in an object are the same as blanks.
        let source = self.without_bars(source.replace('\n', " "), "\\vert{}");
        let mut piece = Piece::new(Kind::Leaf(event), source);
        if let Some((event, open)) = other {
            let open = self.without_bars(open.replace('\n', " "), "\\vert{}");
            piece.alternative = Some(Box::new(Alternative {
                event,
                open,
                close: String::new(),
            }));
        }
        self.pieces.push(piece);
    }

    fn start(&mut self, event: OwnedEvent, source: &str, alternative: Option<Alternative>) {
        self.open.push(Some(self.pieces.len()));
        let mut piece = Piece::new(Kind::Start(event), source);
        piece.alternative = alternative.map(Box::new);
        self.pieces.push(piece);
    }

    fn end(&mut self, source: &str) {
        if let Some(Some(_)) = self.open.pop() {
            self.pieces.push(Piece::new(Kind::End, source));
        }
    }

    fn code(&mut self, content: &str, verbatim: bool) {
        let code = |content: &str, verbatim: bool| {
            let marker = if verbatim { '=' } else { '~' };
            let event = Event::InlineCode {
                content: Cow::Owned(content.to_string()),
                verbatim,
            };
            (event, format!("{marker}{content}{marker}"))
        };
        if self.context != Context::Cell || !content.contains('|') {
            let (event, source) = code(content, verbatim);
            return self.leaf_or(event, source, Some(code(content, !verbatim)));
        }
        self.report(
            "org::bar-in-cell",
            "code in a table cell cannot hold `|`; split around it".to_string(),
        );
        for (index, part) in content.split('|').enumerate() {
            if index > 0 {
                self.pieces.push(entity("vert"));
            }
            // Code cannot have blanks at its ends.
            let inner = part.trim();
            let (before, after) = if inner.is_empty() {
                (part, "")
            } else {
                let start = part.len() - part.trim_start().len();
                (&part[..start], &part[start + inner.len()..])
            };
            self.literal(before);
            if !inner.is_empty() {
                let (event, source) = code(inner, verbatim);
                self.leaf_or(event, source, Some(code(inner, !verbatim)));
            }
            self.literal(after);
        }
    }

    fn start_link(&mut self, url: Cow<'_, str>, form: LinkForm) {
        if form == LinkForm::Radio {
            // Org makes the link from the text.
            self.open.push(None);
            return;
        }
        let url = self.without_bars(url.replace('\n', " "), "%7C");
        let event = |form| Event::StartLink {
            url: Cow::Owned(url.clone()),
            form,
        };
        let bracket = format!("[[{}]", escape_link_path(&url));
        let source = match form {
            LinkForm::Plain => url.clone(),
            LinkForm::Angle => format!("<{url}>"),
            LinkForm::Bracket | LinkForm::Radio => {
                return self.start(event(form), &bracket, None);
            }
        };
        let alternative = Alternative {
            event: event(LinkForm::Bracket),
            open: bracket,
            close: "]".to_string(),
        };
        self.start(event(form), &source, Some(alternative));
    }

    fn end_link(&mut self) {
        let Some(Some(start)) = self.open.pop() else {
            return;
        };
        let has_description = start + 1 < self.pieces.len();
        let piece = &mut self.pieces[start];
        // Only the bracket form has room for a description.
        if has_description && let Some(alternative) = piece.alternative.take() {
            piece.kind = Kind::Start(alternative.event);
            piece.text = alternative.open;
        }
        let close = if has_description {
            piece.text.push('[');
            "]]"
        } else if piece.alternative.is_some() {
            ""
        } else {
            "]"
        };
        self.pieces.push(Piece::new(Kind::End, close));
    }

    fn start_script(&mut self, marker: char, braced: bool) {
        let event = |braced| {
            if marker == '^' {
                Event::StartSuperscript { braced }
            } else {
                Event::StartSubscript { braced }
            }
        };
        if braced {
            return self.start(event(true), &format!("{marker}{{"), None);
        }
        let alternative = Alternative {
            event: event(true),
            open: format!("{marker}{{"),
            close: "}".to_string(),
        };
        self.start(event(false), &marker.to_string(), Some(alternative));
    }

    fn end_script(&mut self) {
        let braced = match self.open.last() {
            Some(Some(start)) => self.pieces[*start].alternative.is_none(),
            _ => false,
        };
        self.end(if braced { "}" } else { "" });
    }

    fn math(&mut self, source: &str, delimiter: MathDelimiter) {
        let math = |delimiter| {
            let (open, close) = match delimiter {
                MathDelimiter::Dollar => ("$", "$"),
                MathDelimiter::DoubleDollar => ("$$", "$$"),
                MathDelimiter::Paren => ("\\(", "\\)"),
                MathDelimiter::Bracket => ("\\[", "\\]"),
            };
            let event = Event::MathInline {
                source: Cow::Owned(source.to_string()),
                delimiter,
            };
            (event, format!("{open}{source}{close}"))
        };
        let other = match delimiter {
            MathDelimiter::Dollar => Some(math(MathDelimiter::Paren)),
            MathDelimiter::DoubleDollar => Some(math(MathDelimiter::Bracket)),
            MathDelimiter::Paren | MathDelimiter::Bracket => None,
        };
        let (event, source) = math(delimiter);
        self.leaf_or(event, source, other);
    }

    fn line_break(&mut self) {
        let in_link = self.open.iter().flatten().any(|start| {
            matches!(
                &self.pieces[*start].kind,
                Kind::Start(Event::StartLink { .. })
            )
        });
        if self.context.lines() == Lines::Single || in_link {
            self.report(
                "org::line-break",
                "Org has no line breaks here; written as a blank".to_string(),
            );
            self.pieces.push(Piece::new(Kind::SoftBreak, "\n"));
        } else {
            self.pieces
                .push(Piece::new(Kind::Leaf(Event::LineBreak), "\\\\\n"));
        }
    }

    /// Add an inline event. Others are ignored.
    pub fn push(&mut self, event: Event<'_>) {
        let source = match &event {
            Event::Text(text) => return self.text(text),
            Event::SoftBreak => return self.pieces.push(Piece::new(Kind::SoftBreak, "\n")),
            Event::LineBreak => return self.line_break(),
            Event::StartBold => return self.start(Event::StartBold, "*", None),
            Event::EndBold => return self.end("*"),
            Event::StartItalic => return self.start(Event::StartItalic, "/", None),
            Event::EndItalic => return self.end("/"),
            Event::StartUnderline => return self.start(Event::StartUnderline, "_", None),
            Event::EndUnderline => return self.end("_"),
            Event::StartStrikethrough => return self.start(Event::StartStrikethrough, "+", None),
            Event::EndStrikethrough => return self.end("+"),
            Event::StartSuperscript { braced } => return self.start_script('^', *braced),
            Event::StartSubscript { braced } => return self.start_script('_', *braced),
            Event::EndSuperscript | Event::EndSubscript => return self.end_script(),
            Event::InlineCode { content, verbatim } => return self.code(content, *verbatim),
            Event::StartLink { url, form } => return self.start_link(url.clone(), *form),
            Event::EndLink => return self.end_link(),
            Event::StartFootnoteDefinition { label } => {
                let source = format!("[fn:{label}: ");
                return self.start(event.into_owned(), &source, None);
            }
            Event::EndFootnoteDefinition => return self.end("]"),
            Event::StartRadioTarget => return self.start(Event::StartRadioTarget, "<<<", None),
            Event::EndRadioTarget => return self.end(">>>"),
            Event::MathInline { source, delimiter } => return self.math(source, *delimiter),
            Event::Entity { name, braces } => {
                let written = |braces| {
                    let event = Event::Entity {
                        name: Cow::Owned(name.to_string()),
                        braces,
                    };
                    (event, format!("\\{name}{}", if braces { "{}" } else { "" }))
                };
                let (event, source) = written(*braces);
                // The blanks of `\\_  ` are part of its name.
                let other = !braces && !name.starts_with('_');
                return self.leaf_or(event, source, other.then(|| written(true)));
            }
            Event::FootnoteRef { label } => format!("[fn:{label}]"),
            Event::LatexMacro(source) | Event::BabelCall(source) => source.to_string(),
            Event::Timestamp { active, value, end } => {
                let (open, close) = if *active { ('<', '>') } else { ('[', ']') };
                let end = end
                    .as_ref()
                    .map_or(String::new(), |end| format!("--{open}{end}{close}"));
                format!("{open}{value}{close}{end}")
            }
            Event::ExportSnippet { backend, value } => format!("@@{backend}:{value}@@"),
            Event::Macro { name, arguments } => match arguments {
                Some(arguments) => format!("{{{{{{{name}({arguments})}}}}}}"),
                None => format!("{{{{{{{name}}}}}}}"),
            },
            Event::StatisticsCookie(value) => format!("[{value}]"),
            Event::Target(value) => format!("<<{value}>>"),
            Event::Citation { style, body } => match style {
                Some(style) => format!("[cite/{style}:{body}]"),
                None => format!("[cite:{body}]"),
            },
            Event::SourceInline {
                language,
                header_args,
                source,
            } => {
                let args = header_args
                    .as_ref()
                    .map_or(String::new(), |a| format!("[{a}]"));
                format!("src_{language}{args}{{{source}}}")
            }
            _ => return,
        };
        self.leaf(event.into_owned(), source);
    }

    /// Drop breaks that separate nothing. Where there is one line only, the
    /// others become blanks.
    fn settle_breaks(&mut self) {
        let mut pieces: Vec<Piece> = Vec::with_capacity(self.pieces.len());
        let single = self.context.lines() == Lines::Single;
        let ends_line = |piece: Option<&Piece>| {
            piece.is_none_or(|p| matches!(p.kind, Kind::SoftBreak | Kind::Leaf(Event::LineBreak)))
        };
        // A line of blanks would end the paragraph.
        let is_blank = |pieces: &[Piece]| {
            matches!(pieces, [.., last] if matches!(last.kind, Kind::Literal)
                && last.text.trim_matches([' ', '\t', '\r']).is_empty()
                && ends_line(pieces[..pieces.len() - 1].last()))
        };
        let mut dropped_blanks = false;
        for piece in self.pieces.drain(..) {
            if matches!(piece.kind, Kind::SoftBreak) {
                if is_blank(&pieces) {
                    pieces.pop();
                    dropped_blanks = true;
                }
                if ends_line(pieces.last()) {
                    continue;
                }
            }
            pieces.push(piece);
        }
        if is_blank(&pieces) {
            pieces.pop();
            dropped_blanks = true;
        }
        while matches!(pieces.last(), Some(p) if matches!(p.kind, Kind::SoftBreak)) {
            pieces.pop();
        }
        if dropped_blanks {
            self.report(
                "org::blanks",
                "Org does not keep blanks at the start or end of a line".to_string(),
            );
        }
        for piece in pieces {
            match piece.kind {
                Kind::SoftBreak if single => self.literal(" "),
                Kind::Literal => self.literal(&piece.text),
                _ => self.pieces.push(piece),
            }
        }
    }

    fn render(&self) -> (String, Vec<usize>) {
        let mut text = String::new();
        let mut starts = Vec::with_capacity(self.pieces.len());
        for piece in &self.pieces {
            starts.push(text.len());
            text.push_str(&piece.text);
        }
        (text, starts)
    }

    /// The piece that holds the character at `offset`.
    fn piece_at(starts: &[usize], offset: usize) -> usize {
        starts.partition_point(|start| *start <= offset).max(1) - 1
    }

    /// Put a zero-width space before piece `index`, or `offset` into it.
    fn separate(&mut self, index: usize, offset: usize) {
        self.report(
            "org::zero-width-space",
            "text would be misread without a zero-width space, which was added".to_string(),
        );
        let space = Piece::new(Kind::ZeroWidthSpace, ZERO_WIDTH_SPACE);
        if offset == 0 || index >= self.pieces.len() {
            return self.pieces.insert(index.min(self.pieces.len()), space);
        }
        let rest = self.pieces[index].text.split_off(offset);
        self.pieces.insert(index + 1, space);
        if !rest.is_empty() {
            let rest = Piece::new(Kind::Literal, rest);
            self.pieces.insert(index + 2, rest);
        }
    }

    /// Replace the character `offset` into the literal piece `index` by an
    /// entity, or follow it by a zero-width space if there is none.
    fn escape(&mut self, index: usize, offset: usize) {
        let text = &mut self.pieces[index].text;
        let Some(c) = text[offset..].chars().next() else {
            return;
        };
        let Some(name) = entity_for(c) else {
            return self.separate(index, offset + c.len_utf8());
        };
        let rest = text.split_off(offset + c.len_utf8());
        text.truncate(offset);
        let mut after = vec![entity(name)];
        if !rest.is_empty() {
            after.push(Piece::new(Kind::Literal, rest));
        }
        self.pieces.splice(index + 1..index + 1, after);
    }

    /// Bold and the like cannot touch a word.
    fn separate_markup(&mut self) {
        let mut open: Vec<bool> = Vec::new();
        let mut index = 0;
        while index < self.pieces.len() {
            let piece = &self.pieces[index];
            let (starts, ends) = match &piece.kind {
                Kind::Start(event) => {
                    let borders = needs_borders(event);
                    open.push(borders);
                    (borders, false)
                }
                Kind::End => (false, open.pop().unwrap_or(false)),
                Kind::Leaf(event) => (needs_borders(event), needs_borders(event)),
                _ => (false, false),
            };
            if starts {
                // The start of the enclosing object is a border.
                let before = self.pieces[..index].iter().rfind(|p| !p.text.is_empty());
                let touches = before.is_some_and(|p| {
                    !matches!(p.kind, Kind::Start(_))
                        && !p.text.chars().next_back().is_some_and(may_precede_markup)
                });
                if touches {
                    self.separate(index, 0);
                    index += 1;
                }
            }
            if ends {
                let after = self.pieces[index + 1..].iter().find(|p| !p.text.is_empty());
                let touches = after.is_some_and(|p| {
                    !matches!(p.kind, Kind::End)
                        && !p.text.chars().next().is_some_and(may_follow_markup)
                });
                if touches {
                    self.separate(index + 1, 0);
                    index += 1;
                }
            }
            index += 1;
        }
    }

    fn expected(&self, starts: &[usize]) -> Vec<Expected> {
        let mut expected: Vec<Expected> = Vec::new();
        let mut open = Vec::new();
        for (index, piece) in self.pieces.iter().enumerate() {
            let start = starts[index];
            let end = start + piece.text.len();
            match &piece.kind {
                Kind::Start(_) => open.push(expected.len()),
                Kind::Leaf(_) => {}
                Kind::End => {
                    if let Some(index) = open.pop() {
                        expected[index].end = end;
                    }
                    continue;
                }
                _ => continue,
            }
            let is_break = matches!(piece.kind, Kind::Leaf(Event::LineBreak));
            expected.push(Expected {
                piece: index,
                start,
                end: end - usize::from(is_break),
            });
        }
        expected
    }

    /// How to fix the object at `expected`, which reads back as something else.
    /// `found_end` is where an object of the same kind ends instead.
    fn repair(&self, expected: &Expected, found_end: Option<usize>, starts: &[usize]) -> Fix {
        let piece = &self.pieces[expected.piece];
        if piece.alternative.is_some() {
            return Fix::Rewrite(expected.start, expected.piece);
        }
        let is_literal =
            |at: usize| matches!(self.pieces[Self::piece_at(starts, at)].kind, Kind::Literal);
        match (&piece.kind, found_end) {
            // It ends early, at something in its contents.
            (Kind::Start(event), Some(end)) if end < expected.end => match event {
                Event::StartLink { .. } => {
                    let index = Self::piece_at(starts, end - 1);
                    if is_literal(end - 1) || starts[index] == end - 1 {
                        return Fix::Separate(end - 1);
                    }
                }
                _ if needs_borders(event) && is_literal(end - 1) => return Fix::Escape(end - 1),
                _ => {}
            },
            _ => {}
        }
        Fix::GiveUp(expected.start, expected.piece)
    }

    /// Compare what the run should be with what it reads back as.
    fn check(&mut self) -> Vec<Fix> {
        let (text, starts) = self.render();
        let blanks = [' ', '\t', '\n', '\r'];
        let (offset, read) = match self.context.lines() {
            Lines::Keep(_) => (0, text.as_str()),
            _ => {
                let rest = text.trim_start_matches(blanks);
                (text.len() - rest.len(), rest.trim_end_matches(blanks))
            }
        };
        let mut sink = AsEvents(Found::default());
        inline::parse(
            read,
            offset,
            self.context.lines(),
            self.context.objects(),
            &mut sink,
        );
        let found = sink.0;
        let expected = self.expected(&starts);

        let mut fixes = Vec::new();
        let mut links_text = false;
        // Everything before this offset will change or is known not to match.
        let mut done = 0;
        // End of the last bracket link, whose description may hold a URL.
        let mut link_end = 0;
        let mut next = expected.iter().peekable();
        for (event, span) in &found.objects {
            while let Some(missing) = next.next_if(|e| e.start < span.start) {
                if missing.start >= done && !self.pieces[missing.piece].broken {
                    fixes.push(self.repair(missing, None, &starts));
                }
            }
            let matching = next.next_if(|e| e.start == span.start);
            if span.start < done {
                continue;
            }
            if let Some(expected) = matching {
                let piece = &self.pieces[expected.piece];
                let (Kind::Start(wanted) | Kind::Leaf(wanted)) = &piece.kind else {
                    continue;
                };
                let same_kind = std::mem::discriminant(wanted) == std::mem::discriminant(event);
                if wanted == event && expected.end == span.end {
                    if matches!(event, Event::StartLink { form, .. } if *form == LinkForm::Bracket)
                    {
                        link_end = expected.end;
                    }
                    continue;
                }
                if !piece.broken {
                    let end = Some(span.end).filter(|_| same_kind);
                    fixes.push(self.repair(expected, end, &starts));
                }
                done = expected.end.max(span.end);
                continue;
            }
            // Markup found in text.
            done = span.end;
            let special = match event {
                Event::SourceInline { .. } => span.start + "src".len(),
                Event::BabelCall(_) => span.start + "call".len(),
                _ => span.start,
            };
            let index = Self::piece_at(&starts, special);
            if !matches!(self.pieces[index].kind, Kind::Literal) {
                continue;
            }
            if matches!(event, Event::StartLink { form, .. } if *form == LinkForm::Plain) {
                links_text |= span.start >= link_end;
                let literal_end = starts[index] + self.pieces[index].text.len();
                if span.end > literal_end {
                    fixes.push(Fix::Separate(literal_end));
                }
            } else {
                fixes.push(Fix::Escape(special));
            }
        }
        for missing in next {
            if missing.start >= done && !self.pieces[missing.piece].broken {
                fixes.push(self.repair(missing, None, &starts));
            }
        }
        if fixes.is_empty() {
            if links_text {
                self.report(
                    "org::text-becomes-link",
                    "Org makes a link of a URL in text".to_string(),
                );
            } else if !self.pieces.iter().any(|p| p.broken) {
                self.check_text(&found.text);
            }
        }
        fixes
    }

    fn check_text(&mut self, found: &str) {
        let is_text = |piece: &&Piece| {
            matches!(
                piece.kind,
                Kind::Literal | Kind::ZeroWidthSpace | Kind::SoftBreak
            )
        };
        let same = self
            .pieces
            .iter()
            .filter(is_text)
            .flat_map(|piece| piece.text.chars())
            .eq(found.chars());
        if !same {
            self.report(
                "org::blanks",
                "Org does not keep blanks at the start or end of a line".to_string(),
            );
        }
    }

    fn apply(&mut self, mut fixes: Vec<Fix>, starts: &[usize]) {
        // From the end, so that the offsets before stay right.
        fixes.sort_by_key(|fix| std::cmp::Reverse(fix.offset()));
        for fix in fixes {
            match fix {
                Fix::Escape(at) => {
                    let index = Self::piece_at(starts, at);
                    self.escape(index, at - starts[index]);
                }
                Fix::Separate(at) => {
                    let index = Self::piece_at(starts, at);
                    self.separate(index, at - starts[index]);
                }
                Fix::Rewrite(_, index) => self.rewrite(index),
                Fix::GiveUp(_, index) => {
                    let piece = &mut self.pieces[index];
                    piece.broken = true;
                    if let Kind::Start(event) | Kind::Leaf(event) = &piece.kind {
                        let message = format!(
                            "this {} cannot be written in Org so that it reads back",
                            describe(event)
                        );
                        self.report("org::not-representable", message);
                    }
                }
            }
        }
    }

    fn rewrite(&mut self, index: usize) {
        let piece = &mut self.pieces[index];
        let Some(alternative) = piece.alternative.take() else {
            return;
        };
        piece.text = alternative.open;
        if matches!(piece.kind, Kind::Leaf(_)) {
            piece.kind = Kind::Leaf(alternative.event);
            return;
        }
        piece.kind = Kind::Start(alternative.event);
        let mut depth = 0;
        for piece in &mut self.pieces[index..] {
            match piece.kind {
                Kind::Start(_) => depth += 1,
                Kind::End => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                piece.text = alternative.close;
                return;
            }
        }
    }

    fn escape_everything(&mut self) {
        let mut index = 0;
        while index < self.pieces.len() {
            let at = match &self.pieces[index] {
                Piece {
                    kind: Kind::Literal,
                    text,
                    ..
                } => text.bytes().position(|b| b != b':' && is_special(b)),
                _ => None,
            };
            if let Some(at) = at {
                self.escape(index, at);
            }
            index += 1;
        }
    }

    /// Keep lines from starting an element. `guard` gets the index and text of
    /// each line, and gets it again if it asked for a change.
    fn guard_lines(&mut self, guard: &mut dyn FnMut(usize, &str) -> Option<Guard>) {
        for _ in 0..MAX_ROUNDS {
            let (text, starts) = self.render();
            let mut start = 0;
            let mut guards = Vec::new();
            for (index, line) in text.split('\n').enumerate() {
                if let Some(guard) = guard(index, line) {
                    guards.push((index, start, guard));
                }
                start += line.len() + 1;
            }
            if guards.is_empty() {
                return;
            }
            // From the end, so that the offsets before stay right.
            for (line, start, guard) in guards.into_iter().rev() {
                self.guard_line(line, start, guard, &starts);
            }
        }
    }

    fn guard_line(&mut self, line: usize, start: usize, guard: Guard, starts: &[usize]) {
        let index = Self::piece_at(starts, start);
        match guard {
            Guard::Indent => self.pieces.insert(index, Piece::new(Kind::Indent, " ")),
            Guard::Separate(offset) => {
                let index = Self::piece_at(starts, start + offset);
                self.separate(index, start + offset - starts[index]);
            }
            Guard::Escape => {
                let piece = &self.pieces[index];
                let has_entity = matches!(piece.kind, Kind::Literal)
                    && piece.text.chars().next().and_then(entity_for).is_some();
                if has_entity {
                    return self.escape(index, 0);
                }
                if line > 0 && self.context == Context::Paragraph {
                    let previous = Self::piece_at(starts, start - 1);
                    if matches!(self.pieces[previous].kind, Kind::SoftBreak) {
                        self.pieces[previous] = Piece::new(Kind::Literal, " ");
                        return self.report(
                            "org::joined-lines",
                            "a line would be misread at its place, so it was joined to the one before"
                                .to_string(),
                        );
                    }
                }
                self.separate(index, 0);
            }
        }
    }

    /// Whether nothing in the run can be misread, line starts aside.
    fn is_plain(&self) -> bool {
        self.pieces.iter().all(|piece| match piece.kind {
            Kind::Literal => {
                let blank = |c: char| matches!(c, ' ' | '\t' | '\r');
                !piece.text.bytes().any(is_special)
                    && !piece.text.starts_with(blank)
                    && !piece.text.ends_with(blank)
            }
            Kind::SoftBreak => true,
            _ => false,
        })
    }

    /// The Org source, whose lines `guard` checks as they will be written.
    pub fn finish(
        mut self,
        guard: &mut dyn FnMut(usize, &str) -> Option<Guard>,
    ) -> (String, Vec<Diagnostic>) {
        for _ in 0..self.open.len() {
            self.end("");
        }
        if self.context != Context::Verse {
            self.settle_breaks();
        }
        self.guard_lines(guard);
        if !self.is_plain() {
            for round in 0..=MAX_ROUNDS {
                self.separate_markup();
                let fixes = self.check();
                if fixes.is_empty() {
                    break;
                }
                if round == MAX_ROUNDS {
                    self.report(
                        "org::not-representable",
                        "text that looks like markup could not be escaped".to_string(),
                    );
                    break;
                }
                if round + 1 == MAX_ROUNDS {
                    self.escape_everything();
                    continue;
                }
                let starts = self.render().1;
                self.apply(fixes, &starts);
            }
        }
        (self.render().0, self.diagnostics)
    }
}
