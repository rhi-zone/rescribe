//! Inline markup writer.
//!
//! Text is written verbatim and the parser is run over the result. What it
//! takes for markup by mistake is escaped, so a document that came from the
//! parser gets no escapes beyond those its source had. If the parser still
//! reads something else than was written, stricter [`Level`]s follow, and
//! what even the last one can't express is reported.

use crate::ast::*;
use crate::attrs;
use crate::block;
use crate::events::Event;
use crate::inline::{Context, DocAttrs, Newlines, Notes, comment_line, scan};
use crate::sink::Events;
use crate::tree::visit_inlines;
use std::collections::VecDeque;
use std::ops::Range;

/// How far to go to keep text from being read as markup.
#[derive(Clone, Copy, PartialEq)]
enum Level {
    /// Escape what the parser takes for markup.
    Fixes,
    /// Write formatting marks in text as character references.
    Marks,
    /// Write every special character in text as a reference.
    All,
    /// Also drop what the language can't nest.
    Flat,
}

const LEVELS: [Level; 4] = [Level::Fixes, Level::Marks, Level::All, Level::Flat];

/// Escaping one construct can expose another, but rarely more than once. More
/// rounds are left to the next level, so that the time stays linear.
const ROUNDS: usize = 3;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Place {
    /// A paragraph of its own.
    Paragraph,
    /// The first paragraph of a list item or description, after the marker.
    Item,
    /// After `NOTE: `, or inside the quotes of a quoted paragraph.
    Prefixed,
    Verse,
    Heading,
    Term,
    Cell,
    /// A literal table cell: nothing is parsed.
    Literal,
}

#[derive(Clone, Copy)]
pub(crate) struct Mode<'m> {
    pub place: Place,
    /// Whether the paragraph has a style.
    pub styled: bool,
    pub hard_breaks: bool,
    /// Whether list markers interrupt the paragraph.
    pub in_item: bool,
    /// Whether the text could start a checkbox.
    pub checkbox: bool,
    pub top_level: bool,
    /// Marker after a description list term.
    pub marker: &'m str,
}

/// What a losing conversion is reported as.
pub(crate) type Loss = &'static str;

// ── Meaning ───────────────────────────────────────────────────────────────────

/// Inline content without the choice between equivalent notations.
#[derive(Clone, PartialEq)]
enum Unit {
    Text(String),
    /// Raw output.
    Raw(String),
    /// AsciiDoc source, whose meaning depends on the document attributes.
    Source(String),
    /// The mark and the attributes in front of it.
    Format(&'static str, String),
    Link(String, Option<String>, AttrList),
    Footnote(Option<String>),
    End,
    Other(Event<'static>),
}

#[derive(Clone, Default, PartialEq)]
struct Meaning(Vec<Unit>);

impl Meaning {
    fn text(&mut self, text: &str) {
        match self.0.last_mut() {
            Some(Unit::Text(last)) => last.push_str(text),
            _ if text.is_empty() => {}
            _ => self.0.push(Unit::Text(text.to_string())),
        }
    }

    fn raw(&mut self, content: &str) {
        match self.0.last_mut() {
            Some(Unit::Raw(last)) => last.push_str(content),
            _ if content.is_empty() => {}
            _ => self.0.push(Unit::Raw(content.to_string())),
        }
    }

    fn event(&mut self, event: &Event<'_>) {
        if let Some((mark, attrs, _)) = mark_of(event) {
            self.0.push(Unit::Format(mark, attrs));
            return;
        }
        let unit = match event {
            Event::Text(text) => return self.text(text),
            Event::Symbol { text, .. } => return self.text(text),
            Event::SoftBreak => return self.text("\n"),
            Event::Passthrough {
                content,
                form,
                children,
            } => match form {
                PassForm::Plus | PassForm::DoublePlus | PassForm::Dollars => {
                    return self.text(content);
                }
                PassForm::TriplePlus => return self.raw(content),
                PassForm::Macro(names) if names.is_empty() => return self.raw(content),
                PassForm::Macro(_) => {
                    return visit_inlines(children, &mut |event| self.event(&event));
                }
            },
            Event::RawInline { content, .. } => return self.raw(content),
            Event::AttributeRef { name, content, .. } if name.contains(':') => {
                debug_assert!(content.is_empty());
                Unit::Other(event.clone().into_owned())
            }
            Event::AttributeRef { value, content, .. } => {
                if content.is_empty() {
                    self.text(value);
                } else {
                    visit_inlines(content, &mut |event| self.event(&event));
                }
                return;
            }
            Event::IndexTerm {
                terms,
                visible: true,
            } => return self.text(&terms.join(",")),
            Event::StartLink {
                url, target, attrs, ..
            } => Unit::Link(url.clone(), target.clone(), attrs.clone()),
            Event::StartFootnoteDef { label } => Unit::Footnote(label.clone()),
            Event::InlineImage { image } => Unit::Other(Event::InlineImage {
                image: ImageData {
                    resolved: None,
                    ..image.clone()
                },
            }),
            Event::MathInline { content, flavor } => Unit::Other(Event::MathInline {
                content: content.clone(),
                flavor: Some(flavor.clone().unwrap_or_else(|| "stem".to_string())),
            }),
            Event::LineBreak
            | Event::FootnoteRef { .. }
            | Event::Anchor { .. }
            | Event::IndexTerm { .. }
            | Event::InlineMacro { .. }
            | Event::InlineComment { .. }
            | Event::InlineDirective { .. } => Unit::Other(event.clone().into_owned()),
            _ => Unit::End,
        };
        self.0.push(unit);
    }

    /// Drop the spaces that don't count: at the ends of lines and of the whole.
    fn settle(self) -> Self {
        let mut out = Meaning::default();
        for unit in self.0 {
            match unit {
                Unit::Text(text) => out.text(&text),
                Unit::Raw(content) => out.raw(&content),
                unit => {
                    if unit == Unit::Other(Event::LineBreak) {
                        out.trim_end();
                    }
                    out.0.push(unit);
                }
            }
        }
        out.trim_end();
        for unit in &mut out.0 {
            if let Unit::Text(text) = unit
                && text.contains([' ', '\t', '\r'])
                && text.contains('\n')
            {
                let lines = text.split('\n');
                let count = lines.clone().count();
                let lines = lines.enumerate().map(|(index, line)| {
                    if index + 1 < count {
                        line.trim_ascii_end()
                    } else {
                        line
                    }
                });
                *text = lines.collect::<Vec<_>>().join("\n");
            }
        }
        if let Some(Unit::Text(text)) = out.0.first_mut() {
            *text = text.trim_ascii_start().to_string();
        }
        out.0.retain(|unit| *unit != Unit::Text(String::new()));
        out
    }

    fn trim_end(&mut self) {
        if let Some(Unit::Text(text)) = self.0.last_mut() {
            text.truncate(text.trim_ascii_end().len());
        }
    }

    /// The meaning at [`Level::Flat`].
    fn flat(self) -> Self {
        let mut out = Meaning::default();
        let mut open: Vec<Option<&'static str>> = Vec::new();
        for unit in self.0 {
            match unit {
                Unit::Text(text) => out.text(&text),
                Unit::Format(mark, _) if is_quotes(mark) => {
                    out.text(curved(mark).0);
                    open.push(Some(mark));
                }
                Unit::Format(mark, _) if open.contains(&Some(mark)) => open.push(None),
                Unit::Format(mark, attrs) => {
                    open.push(Some(mark));
                    out.0.push(Unit::Format(mark, attrs));
                }
                Unit::Link(..) | Unit::Footnote(_) => {
                    open.push(Some(""));
                    out.0.push(unit);
                }
                Unit::End => match open.pop().flatten() {
                    Some(mark) if is_quotes(mark) => out.text(curved(mark).1),
                    Some(_) => out.0.push(Unit::End),
                    None => {}
                },
                unit => out.0.push(unit),
            }
        }
        out
    }
}

fn is_quotes(mark: &str) -> bool {
    mark.len() == 2
}

/// The characters that curved quotes stand for.
fn curved(mark: &str) -> (&'static str, &'static str) {
    if mark.starts_with('"') {
        ("\u{201c}", "\u{201d}")
    } else {
        ("\u{2018}", "\u{2019}")
    }
}

// ── Pieces ────────────────────────────────────────────────────────────────────

#[derive(Clone)]
enum Piece {
    /// Text that must not be parsed as markup.
    Literal(String, Escaped),
    Markup(String),
    /// Markup that the parser may not recognize where it stands, and what
    /// means the same everywhere.
    Either(String, Box<Piece>),
    /// A whole line, with its line end.
    Line(String),
    Open {
        attrs: String,
        mark: &'static str,
        double: bool,
    },
    /// Index of the `Open` piece.
    Close(usize),
}

/// Characters of a literal that already have a backslash in front of them.
#[derive(Clone, Copy, Default)]
struct Escaped {
    brackets: bool,
    quotes: bool,
}

impl Escaped {
    /// The text without these backslashes.
    fn undo(self, text: &str) -> String {
        let mut text = text.to_string();
        if self.quotes {
            text = text.replace("\\\"", "\"");
        }
        if self.brackets {
            text = text.replace("\\]", "]");
        }
        text
    }
}

#[derive(Clone)]
struct OpenLink {
    /// Index of the two pieces for what comes before the text.
    piece: usize,
    /// Index of its unit.
    unit: usize,
    url: String,
    target: Option<String>,
    form: LinkForm,
    attrs: AttrList,
}

#[derive(Clone, Default)]
pub(crate) struct Markup {
    pieces: Vec<Piece>,
    meaning: Meaning,
    /// `Open` pieces not yet closed; `None` for formatting that can't nest here.
    formats: Vec<Option<usize>>,
    link: Option<OpenLink>,
    /// Depth of links that are inside a link.
    inner_links: usize,
    footnotes: usize,
    single_line: bool,
    /// Whether every line end is a line break, as with the `hardbreaks` option.
    pub hard_breaks: bool,
    losses: Vec<Loss>,
}

fn mark_of(event: &Event<'_>) -> Option<(&'static str, String, bool)> {
    let bracketed = |mark: &Mark, default: &str| match &mark.attrs {
        Some(attrs) => format!("[{attrs}]"),
        None => default.to_string(),
    };
    let (text, mark, default) = match event {
        Event::StartStrong(mark) => ("*", mark, ""),
        Event::StartEmphasis(mark) => ("_", mark, ""),
        Event::StartCode(mark) => ("`", mark, ""),
        Event::StartSuperscript(mark) => ("^", mark, ""),
        Event::StartSubscript(mark) => ("~", mark, ""),
        Event::StartHighlight(mark) | Event::StartStyled(mark) => ("#", mark, ""),
        Event::StartStrikeout(mark) => ("#", mark, "[.line-through]"),
        Event::StartUnderline(mark) => ("#", mark, "[.underline]"),
        Event::StartSmallCaps(mark) => ("#", mark, "[.small-caps]"),
        Event::StartQuoted { quote_type, mark } => match quote_type {
            QuoteType::Double => ("\"`", mark, ""),
            QuoteType::Single => ("'`", mark, ""),
        },
        _ => return None,
    };
    Some((text, bracketed(mark, default), mark.double))
}

fn can_double(mark: &str) -> bool {
    matches!(mark, "*" | "_" | "`" | "#")
}

fn escape_brackets(text: &str) -> String {
    text.replace(']', "\\]")
}

/// Percent-encode the characters of `url` for which `bad` holds.
fn percent_encoded(url: &str, bad: impl Fn(char) -> bool) -> String {
    let mut out = String::new();
    for c in url.chars() {
        if bad(c) {
            let mut bytes = [0; 4];
            for byte in c.encode_utf8(&mut bytes).bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

const PERCENT: Loss = "a character that can't be in a target is percent-encoded";

/// A target that an image macro can have.
pub(crate) fn image_target(url: &str) -> (String, Option<Loss>) {
    let trimmed = url.trim_ascii();
    let fits = !url.contains(['[', ']', '\n', '\r']) && trimmed == url && !url.starts_with(':');
    if fits {
        return (url.to_string(), None);
    }
    let bad = |c: char| matches!(c, '[' | ']' | ':') || c.is_ascii_whitespace();
    (percent_encoded(url, bad), Some(PERCENT))
}

fn valid_label(label: &str) -> bool {
    label
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
}

// ── Collecting ────────────────────────────────────────────────────────────────

impl Markup {
    pub(crate) fn new(single_line: bool) -> Self {
        Markup {
            single_line,
            ..Markup::default()
        }
    }

    fn lose(&mut self, loss: Loss) {
        if !self.losses.contains(&loss) {
            self.losses.push(loss);
        }
    }

    fn markup(&mut self, text: impl Into<String>) {
        self.pieces.push(Piece::Markup(text.into()));
    }

    fn in_script(&self) -> bool {
        let mut open = self.formats.iter().flatten();
        open.any(|&open| {
            matches!(
                self.pieces[open],
                Piece::Open {
                    mark: "^" | "~",
                    ..
                }
            )
        })
    }

    /// Whether a closing bracket would end the current element.
    fn in_brackets(&self) -> bool {
        self.footnotes > 0
            || self
                .link
                .as_ref()
                .is_some_and(|link| link.form != LinkForm::Xref)
    }

    fn literal(&mut self, text: &str) {
        let text = if self.single_line {
            text.replace('\n', " ")
        } else {
            text.to_string()
        };
        self.meaning.text(&text);
        let escaped = Escaped {
            brackets: self.in_brackets(),
            quotes: false,
        };
        let written = |text: &str| {
            let text = if escaped.brackets {
                escape_brackets(text)
            } else {
                text.to_string()
            };
            Piece::Literal(text, escaped)
        };
        if self.in_script() && text.contains([' ', '\n']) {
            // Superscript and subscript can't contain spaces.
            for (index, part) in text.split([' ', '\n']).enumerate() {
                if index > 0 {
                    self.markup("&#32;");
                }
                self.pieces.push(written(part));
            }
        } else if !text.is_empty() {
            self.pieces.push(written(&text));
        }
    }

    /// Content for a macro, which goes to the output as it is. Lines that
    /// would end the paragraph are joined.
    fn verbatim(&mut self, content: &str) -> String {
        let breaks = |line: &str| {
            let line = line.trim_ascii_end();
            line.is_empty()
                || block::is_attribute_line(line)
                || block::delimiter(line).is_some()
                || line == "+"
                || block::list_line(line).is_some()
        };
        if !content.contains('\n') || !self.single_line && !content.split('\n').skip(1).any(breaks)
        {
            return content.to_string();
        }
        self.lose("line ends inside raw content are written as spaces");
        content.replace('\n', " ")
    }

    fn raw(&mut self, content: &str, form: &PassForm) {
        let content = self.verbatim(content);
        self.meaning.raw(&content);
        let macro_form = PassForm::Macro(String::new());
        let fits_plus = !content.contains("+++") && !content.ends_with('+');
        let fits_macro = !content.ends_with('\\');
        if content.is_empty() {
            return;
        }
        if fits_plus && (*form == PassForm::TriplePlus || !fits_macro) {
            self.markup(passthrough_source(&content, &PassForm::TriplePlus));
        } else if fits_macro {
            self.markup(passthrough_source(&content, &macro_form));
        } else {
            let start = &content[..content.len() - 1];
            self.markup(passthrough_source(start, &macro_form));
            self.markup("+++\\+++");
        }
    }

    fn open(&mut self, mark: &'static str, attrs: String, double: bool) {
        let is_open = |double: bool| {
            self.formats.iter().flatten().any(|&open| {
                matches!(&self.pieces[open], Piece::Open { mark: m, double: d, .. }
                    if *m == mark && *d == double)
            })
        };
        // Formatting can't contain formatting with the same mark.
        let double = if !is_open(double) {
            Some(double)
        } else if can_double(mark) && !is_open(!double) {
            Some(!double)
        } else {
            None
        };
        self.formats.push(double.map(|_| self.pieces.len()));
        match double {
            Some(double) => {
                self.meaning.0.push(Unit::Format(mark, attrs.clone()));
                self.pieces.push(Piece::Open {
                    attrs,
                    mark,
                    double,
                });
            }
            None => self.lose(NESTED),
        }
    }

    fn close(&mut self) {
        let Some(Some(open)) = self.formats.pop() else {
            return;
        };
        if open + 1 == self.pieces.len() {
            self.lose("formatting without content is dropped");
            self.pieces.pop();
            self.meaning.0.pop();
        } else {
            self.pieces.push(Piece::Close(open));
            self.meaning.0.push(Unit::End);
        }
    }

    fn either(&mut self, markup: impl Into<String>, safe: Piece) {
        self.pieces
            .push(Piece::Either(markup.into(), Box::new(safe)));
    }

    /// Markup that stands for `text`.
    fn stands_for(&mut self, markup: String, text: &str) {
        let escaped = Escaped {
            brackets: self.in_brackets(),
            quotes: false,
        };
        self.either(markup, Piece::Literal(text.to_string(), escaped));
    }

    fn line(&mut self, line: &str, event: &Event<'_>) {
        let starts_line = match self.pieces.last() {
            Some(Piece::Markup(last) | Piece::Line(last)) => last.ends_with('\n'),
            Some(Piece::Literal(last, _)) => last.ends_with('\n'),
            _ => false,
        };
        if self.single_line || self.pieces.is_empty() || line.contains('\n') {
            self.lose("a comment or directive is dropped where only text can be");
            return;
        }
        if !starts_line {
            self.markup("\n");
            self.meaning.text("\n");
        }
        self.meaning.event(event);
        self.pieces.push(Piece::Line(format!("{line}\n")));
    }

    fn label(&mut self, label: String) -> String {
        if valid_label(&label) {
            return label;
        }
        self.lose("characters of a footnote label are replaced");
        let word = |c: char| if c.is_alphanumeric() { c } else { '_' };
        label.chars().map(word).collect()
    }

    pub(crate) fn event(&mut self, event: Event<'_>) {
        if let Some((mark, attrs, double)) = mark_of(&event) {
            if let Event::StartStrikeout(own)
            | Event::StartUnderline(own)
            | Event::StartSmallCaps(own) = &event
                && own.attrs.is_some()
                && !["line-through", "underline", "small-caps"]
                    .contains(&attrs.trim_matches(['[', ']']))
            {
                self.lose("strikeout, underline or small caps with other attributes is a span");
            }
            self.open(mark, attrs, double);
            return;
        }
        match event {
            Event::Text(text) => self.literal(&text),
            Event::SoftBreak if self.single_line || self.hard_breaks || self.in_script() => {
                self.literal(" ")
            }
            Event::SoftBreak => {
                self.meaning.event(&event);
                self.markup("\n");
            }
            Event::LineBreak if self.single_line => {
                self.lose("a line break in a title or term is written as a space");
                self.literal(" ");
            }
            Event::LineBreak => {
                self.meaning.event(&event);
                self.markup(if self.hard_breaks { "\n" } else { " +\n" });
            }
            Event::EndStrong
            | Event::EndEmphasis
            | Event::EndCode
            | Event::EndSuperscript
            | Event::EndSubscript
            | Event::EndHighlight
            | Event::EndStrikeout
            | Event::EndUnderline
            | Event::EndSmallCaps
            | Event::EndStyled
            | Event::EndQuoted => self.close(),
            Event::StartLink { .. } if self.link.is_some() => {
                self.lose("a link inside a link is written as its text");
                self.inner_links += 1;
            }
            Event::StartLink {
                url,
                target,
                mut form,
                attrs,
                ..
            } => {
                if form == LinkForm::Xref && (target.is_some() || !attrs.is_empty()) {
                    form = LinkForm::XrefMacro;
                }
                self.link = Some(OpenLink {
                    piece: self.pieces.len(),
                    unit: self.meaning.0.len(),
                    url: url.clone(),
                    target: target.clone(),
                    form,
                    attrs: attrs.clone(),
                });
                self.meaning.0.push(Unit::Link(url, target, attrs));
                self.markup("");
                self.markup("");
            }
            Event::EndLink if self.inner_links > 0 => self.inner_links -= 1,
            Event::EndLink => self.end_link(),
            Event::InlineImage { mut image } => {
                let (url, loss) = image_target(&image.url);
                if let Some(loss) = loss {
                    self.lose(loss);
                }
                if url.is_empty() {
                    self.lose("an image without a target is written as its text");
                    return self.literal(image.alt.as_deref().unwrap_or(""));
                }
                image.url = url;
                for value in [&mut image.alt, &mut image.width, &mut image.height] {
                    *value = value.take().filter(|value| !value.is_empty());
                }
                let source = attrs::image_source(&image);
                self.markup(macro_source("image", ":", &image.url, &source));
                self.meaning.event(&Event::InlineImage { image });
            }
            Event::FootnoteRef { label } => {
                let label = self.label(label);
                self.markup(format!("footnote:{label}[]"));
                self.meaning.event(&Event::FootnoteRef { label });
            }
            Event::StartFootnoteDef { label } => {
                self.footnotes += 1;
                if self.footnotes > 1 {
                    self.lose("a footnote inside a footnote is written as text");
                    return self.literal(" (");
                }
                let label = label.map(|label| self.label(label));
                self.markup(format!("footnote:{}[", label.as_deref().unwrap_or("")));
                self.meaning.event(&Event::StartFootnoteDef { label });
            }
            Event::EndFootnoteDef if self.footnotes > 1 => {
                self.literal(")");
                self.footnotes -= 1;
            }
            Event::EndFootnoteDef => {
                self.footnotes = 0;
                self.markup("]");
                self.meaning.event(&event);
            }
            Event::MathInline {
                ref content,
                ref flavor,
            } => {
                let mut content = self.verbatim(content);
                if content.ends_with('\\') {
                    self.lose("a space is added after a backslash at the end of math");
                    content.push(' ');
                }
                let name = flavor.as_deref().unwrap_or("stem");
                self.markup(macro_source(name, ":", "", &escape_brackets(&content)));
                self.meaning.event(&Event::MathInline {
                    content,
                    flavor: flavor.clone(),
                });
            }
            Event::RawInline { format, content } if format == "asciidoc" => {
                self.meaning.0.push(Unit::Source(content.clone()));
                self.markup(content);
            }
            Event::RawInline { format, content } => {
                if format != "html" {
                    self.lose(
                        "raw content in a format other than HTML goes to the output as it is",
                    );
                }
                self.raw(&content, &PassForm::TriplePlus);
            }
            Event::Passthrough {
                ref content,
                ref form,
                ref children,
            } => match form {
                PassForm::Macro(names) if !names.is_empty() => {
                    let source = passthrough_source(content, form);
                    if children.is_empty() {
                        self.meaning.0.push(Unit::Source(source.clone()));
                    } else {
                        self.meaning.event(&event);
                    }
                    self.markup(source);
                }
                PassForm::TriplePlus | PassForm::Macro(_) => self.raw(content, form),
                _ => {
                    self.meaning.event(&event);
                    self.stands_for(passthrough_source(content, form), content);
                }
            },
            Event::Anchor {
                ref id,
                ref reftext,
                form,
            } => {
                let text = reftext.as_deref().unwrap_or("");
                let comma = if text.is_empty() { "" } else { "," };
                self.markup(match form {
                    AnchorForm::Brackets => format!("[[{id}{comma}{text}]]"),
                    AnchorForm::Bibliography => format!("[[[{id}{comma}{text}]]]"),
                    AnchorForm::Macro => macro_source("anchor", ":", id, &escape_brackets(text)),
                });
                self.meaning.event(&event);
            }
            Event::AttributeRef {
                ref name,
                ref value,
                ..
            } => {
                self.meaning.event(&event);
                self.stands_for(format!("{{{name}}}"), value);
            }
            Event::Symbol {
                ref source,
                ref text,
            } => {
                self.meaning.event(&event);
                self.stands_for(source.clone(), text);
            }
            Event::IndexTerm { ref terms, visible } => {
                self.meaning.event(&event);
                let source = index_term_source(terms, visible);
                if visible {
                    self.stands_for(source, &terms.join(","));
                } else {
                    self.markup(source);
                }
            }
            Event::InlineMacro {
                ref name,
                ref target,
                ref text,
            } => {
                self.meaning.event(&event);
                self.markup(macro_source(name, ":", target, text));
            }
            Event::InlineComment { ref text } => {
                let line = format!("//{text}");
                self.line(&line, &event);
            }
            Event::InlineDirective {
                ref name,
                ref target,
                ref text,
            } => {
                let line = macro_source(name, "::", target, text);
                self.line(&line, &event);
            }
            _ => {}
        }
    }

    fn end_link(&mut self) {
        let Some(link) = self.link.take() else {
            return;
        };
        let start = link.piece + 2;
        let has_text = self.pieces.len() > start;
        let has_attrs = link.target.is_some() || !link.attrs.is_empty();
        let mut url = link.url;
        let mut form = match link.form {
            LinkForm::Bare | LinkForm::Angle if has_text || has_attrs => LinkForm::Url,
            LinkForm::Email if has_text || has_attrs => LinkForm::Mailto,
            form => form,
        };
        let is_bad = |c: char| matches!(c, '[' | ']') || c.is_ascii_whitespace();
        let is_plain = !url.contains(is_bad);
        let mut quoted = false;
        match form {
            LinkForm::Bare | LinkForm::Angle | LinkForm::Url | LinkForm::Macro => {
                quoted = !is_plain && !url.contains("++") && !url.contains('\n');
                if !is_plain && !quoted {
                    url = percent_encoded(&url, is_bad);
                }
                if quoted || url.contains(['<', '>']) {
                    form = LinkForm::Macro;
                }
            }
            LinkForm::Xref | LinkForm::XrefMacro => {
                if form == LinkForm::Xref && url.contains([',', '>']) {
                    form = LinkForm::XrefMacro;
                }
                // Unlike in URLs, spaces are allowed inside.
                let fits = !url.contains(['[', ']', '\n']) && url.trim_ascii() == url;
                if !fits {
                    url = percent_encoded(&url, is_bad);
                }
            }
            LinkForm::Mailto | LinkForm::Email => {
                if !is_plain {
                    url = percent_encoded(&url, is_bad);
                }
            }
        }
        if let Some(Unit::Link(expected, ..)) = self.meaning.0.get_mut(link.unit)
            && *expected != url
        {
            expected.clone_from(&url);
            self.lose(PERCENT);
        }
        self.meaning.0.push(Unit::End);

        let either =
            |markup: String, safe: String| Piece::Either(markup, Box::new(Piece::Markup(safe)));
        let markup = |text: String| Piece::Markup(text);
        let prefix = match form {
            LinkForm::Bare => either(url.clone(), format!("link:{url}[]")),
            LinkForm::Angle => either(format!("<{url}>"), format!("link:{url}[]")),
            LinkForm::Email => either(url.clone(), format!("mailto:{url}[]")),
            LinkForm::Xref => {
                let comma = if has_text { "," } else { "" };
                either(format!("<<{url}{comma}"), format!("xref:{url}["))
            }
            LinkForm::XrefMacro => markup(format!("xref:{url}[")),
            LinkForm::Mailto => markup(format!("mailto:{url}[")),
            LinkForm::Url => either(format!("{url}["), format!("link:{url}[")),
            LinkForm::Macro if quoted => markup(format!("link:++{url}++[")),
            LinkForm::Macro => markup(format!("link:{url}[")),
        };
        self.pieces[link.piece] = prefix;
        match form {
            LinkForm::Bare | LinkForm::Angle | LinkForm::Email => return,
            LinkForm::Xref => {
                return self.either(">>", Piece::Markup("]".to_string()));
            }
            _ => {}
        }

        let any = |set: &[char]| {
            self.pieces[start..].iter().any(|piece| match piece {
                Piece::Literal(text, _) | Piece::Markup(text) | Piece::Either(text, _) => {
                    text.contains(set)
                }
                Piece::Open { attrs, .. } => attrs.contains(set),
                _ => false,
            })
        };
        let is_list = has_attrs || any(&['=']) || (form == LinkForm::Mailto && any(&[',']));
        if is_list && has_text && any(&[',', '"', '=']) {
            for piece in &mut self.pieces[start..] {
                if let Piece::Literal(text, escaped) = piece {
                    *text = text.replace('"', "\\\"");
                    escaped.quotes = true;
                }
            }
            let quote = || {
                let nothing = Piece::Markup(String::new());
                match has_attrs {
                    true => Piece::Markup("\"".to_string()),
                    false => Piece::Either("\"".to_string(), Box::new(nothing)),
                }
            };
            self.pieces[link.piece + 1] = quote();
            self.pieces.push(quote());
        } else if !is_list
            && let Some(Piece::Literal(text, _)) = self.pieces[start..].last_mut()
            && text.ends_with('^')
        {
            // A caret at the end would mean `window=_blank`.
            text.pop();
            self.markup("&#94;");
        }
        if has_attrs {
            let mut positional = vec![""];
            positional.extend(link.attrs.positional.iter().map(String::as_str));
            let window = link.target.iter().map(|target| ("window", target.as_str()));
            let named = link
                .attrs
                .named
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str()));
            let source = attrs::write_list(&positional, window.chain(named));
            if has_text && positional.len() == 1 {
                self.markup(",");
            }
            self.markup(escape_brackets(&source));
        }
        self.markup("]");
    }
}

// ── Rendering ─────────────────────────────────────────────────────────────────

const NESTED: Loss = "formatting inside formatting with the same mark is dropped";

struct Rendered {
    text: String,
    /// The range of each piece.
    ranges: Vec<Range<usize>>,
}

impl Rendered {
    fn new(pieces: &[Piece]) -> Self {
        let mut text = String::new();
        let mut ranges = Vec::with_capacity(pieces.len());
        for piece in pieces {
            let start = text.len();
            match piece {
                Piece::Literal(source, _)
                | Piece::Markup(source)
                | Piece::Either(source, _)
                | Piece::Line(source) => text.push_str(source),
                Piece::Open {
                    attrs,
                    mark,
                    double,
                } => {
                    text.push_str(attrs);
                    text.push_str(mark);
                    if *double {
                        text.push_str(mark);
                    }
                }
                Piece::Close(open) => {
                    if let Piece::Open { mark, double, .. } = &pieces[*open] {
                        text.extend(mark.chars().rev());
                        if *double {
                            text.push_str(mark);
                        }
                    }
                }
            }
            ranges.push(start..text.len());
        }
        Rendered { text, ranges }
    }

    /// Index of the piece that has the character at `at`.
    fn piece_at(&self, at: usize) -> usize {
        self.ranges.partition_point(|range| range.end <= at)
    }
}

/// Double the marks that wouldn't be recognized where they are.
fn double_marks(pieces: &mut [Piece], rendered: &Rendered) -> bool {
    let text = &rendered.text;
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut doubled = Vec::new();
    for (index, piece) in pieces.iter().enumerate() {
        let Piece::Close(open) = *piece else {
            continue;
        };
        let Piece::Open {
            mark,
            double: false,
            ..
        } = &pieces[open]
        else {
            continue;
        };
        if !can_double(mark) {
            continue;
        }
        let (opening, closing) = (&rendered.ranges[open], &rendered.ranges[index]);
        let quotes = |c: char| *mark == "`" && matches!(c, '"' | '\'' | '`');
        let before = text[..opening.start].chars().next_back();
        let after = text[closing.end..].chars().next();
        let ends_inside = [
            text[opening.end..].chars().next(),
            text[..closing.start].chars().next_back(),
        ];
        let invalid = before
            .is_some_and(|c| is_word(c) || matches!(c, ';' | ':' | '}') || quotes(c))
            || after.is_some_and(|c| is_word(c) || quotes(c))
            || ends_inside.iter().flatten().any(char::is_ascii_whitespace);
        if invalid {
            doubled.push(open);
        }
    }
    for &open in &doubled {
        if let Piece::Open { double, .. } = &mut pieces[open] {
            *double = true;
        }
    }
    !doubled.is_empty()
}

/// Write the characters of `text` that `level` doesn't allow as references.
fn encode(text: &str, escaped: Escaped, level: Level, out: &mut Vec<Piece>) {
    let is_special = |at: usize, c: char| match c {
        '*' | '_' | '`' | '#' | '^' | '~' | '\\' | ']' => true,
        // So that the content of a link's brackets isn't an attribute list.
        '"' | '=' | ',' if escaped.brackets => true,
        _ if level == Level::Marks => false,
        '-' | '.' => {
            let mut bytes = [0; 4];
            let mark = &*c.encode_utf8(&mut bytes);
            text[..at].ends_with(mark) || text[at + 1..].starts_with(mark)
        }
        _ => "[]{}<>()\"'&+$=@:,".contains(c),
    };
    let mut from = 0;
    for (at, c) in text.char_indices() {
        if is_special(at, c) {
            if from < at {
                out.push(Piece::Literal(
                    text[from..at].to_string(),
                    Escaped::default(),
                ));
            }
            out.push(Piece::Markup(reference(c)));
            from = at + c.len_utf8();
        }
    }
    if from < text.len() {
        out.push(Piece::Literal(text[from..].to_string(), Escaped::default()));
    }
}

fn reference(c: char) -> String {
    format!("&#{};", u32::from(c))
}

/// The pieces as `level` writes them.
fn prepared(pieces: &[Piece], level: Level) -> Vec<Piece> {
    let mut out = Vec::with_capacity(pieces.len());
    // Where the pieces that are referred to by index went; `None` if dropped.
    let mut moved: Vec<Option<usize>> = Vec::with_capacity(pieces.len());
    let mut open: Vec<usize> = Vec::new();
    for piece in pieces {
        let mut position = Some(out.len());
        match piece {
            Piece::Literal(text, escaped) => {
                encode(&escaped.undo(text), *escaped, level, &mut out);
            }
            Piece::Either(_, safe) => match &**safe {
                Piece::Literal(text, escaped) => encode(text, *escaped, level, &mut out),
                safe => out.push(safe.clone()),
            },
            Piece::Open { mark, .. } if level == Level::Flat && is_quotes(mark) => {
                out.push(Piece::Markup(curved(mark).0.to_string()));
            }
            Piece::Open {
                attrs,
                mark,
                double,
            } => {
                let outer = open.iter().copied().find(
                    |&at| matches!(&out[at], Piece::Open { mark: other, .. } if other == mark),
                );
                let mut double = *double;
                if let Some(outer) = outer {
                    if level == Level::Flat {
                        position = None;
                    } else if level == Level::All && can_double(mark) {
                        // Only a double mark can close directly before a single one.
                        double = true;
                        if let Piece::Open { double, .. } = &mut out[outer] {
                            *double = false;
                        }
                        if outer + 1 == out.len() && attrs.is_empty() {
                            out.push(Piece::Markup("{empty}".to_string()));
                            position = Some(out.len());
                        }
                    }
                }
                if let Some(position) = position {
                    open.push(position);
                    out.push(Piece::Open {
                        attrs: attrs.clone(),
                        mark,
                        double,
                    });
                }
            }
            Piece::Close(opener) => match moved[*opener] {
                None => {}
                Some(at) => {
                    open.retain(|&other| other != at);
                    out.push(match &pieces[*opener] {
                        Piece::Open { mark, .. } if level == Level::Flat && is_quotes(mark) => {
                            Piece::Markup(curved(mark).1.to_string())
                        }
                        _ => Piece::Close(at),
                    });
                }
            },
            piece => out.push(piece.clone()),
        }
        moved.push(position);
    }
    out
}

impl Markup {
    /// Render as source text, with escapes where `mode` and `attrs` need them,
    /// and what is lost.
    pub(crate) fn finish(mut self, mode: &Mode<'_>, attrs: &DocAttrs) -> (String, Vec<Loss>) {
        if mode.place == Place::Literal {
            let mut text = String::new();
            for unit in std::mem::take(&mut self.meaning.0) {
                match unit {
                    Unit::Text(part) => text.push_str(&part),
                    _ => self.lose("only text can be in a literal cell"),
                }
            }
            if text.trim_ascii() != text {
                self.lose("spaces around the content of a literal cell are dropped");
            }
            return (text, self.losses);
        }
        let newlines = match mode {
            Mode {
                place: Place::Verse,
                ..
            } => Newlines::Keep,
            Mode {
                hard_breaks: true, ..
            } => Newlines::Hard,
            _ => Newlines::Soft,
        };
        let lines = matches!(mode.place, Place::Paragraph | Place::Item | Place::Prefixed);
        let context = Context::new(attrs, newlines, lines);
        let mut expected = expanded(self.meaning, &context).settle();
        let is_redefined = attrs.get("empty").is_some_and(|own| !own.value.is_empty());
        let empty = if is_redefined { "pass:[]" } else { "{empty}" };

        let mut fallback = None;
        for level in LEVELS {
            let mut pieces = match level {
                Level::Fixes => self.pieces.clone(),
                level => prepared(&self.pieces, level),
            };
            if level == Level::Flat {
                expected = expected.flat().settle();
            }
            for _ in 0..ROUNDS {
                let mut rendered = Rendered::new(&pieces);
                if double_marks(&mut pieces, &rendered) {
                    rendered = Rendered::new(&pieces);
                }
                let (events, notes) = scanned(&rendered.text, &context);
                let fixes = fixes(&pieces, &rendered, mode, empty, &events, &notes);
                if !fixes.is_empty() {
                    pieces = applied(pieces, &rendered, fixes);
                    continue;
                }
                if meaning_of(&events).settle() == expected {
                    if level == Level::Flat {
                        self.losses.push(NESTED);
                    }
                    return (rendered.text, self.losses);
                }
                fallback.get_or_insert(rendered.text);
                break;
            }
        }
        self.losses
            .push("inline content is written that reads back differently");
        let text = fallback.unwrap_or_else(|| Rendered::new(&self.pieces).text);
        (text, self.losses)
    }
}

type Scanned<'s> = VecDeque<(Event<'s>, Span)>;

fn scanned<'s>(text: &'s str, context: &Context<'_>) -> (Scanned<'s>, Notes) {
    let mut events = Events::new(Scanned::new());
    let mut notes = Notes::default();
    scan(text, 0, context, &mut events, &mut notes);
    (events.target, notes)
}

fn meaning_of(events: &Scanned<'_>) -> Meaning {
    let mut out = Meaning::default();
    for (event, _) in events {
        out.event(event);
    }
    out
}

/// Replace AsciiDoc source by what it means.
fn expanded(meaning: Meaning, context: &Context<'_>) -> Meaning {
    if !meaning.0.iter().any(|unit| matches!(unit, Unit::Source(_))) {
        return meaning;
    }
    let units = meaning.0.into_iter().flat_map(|unit| match unit {
        Unit::Source(source) => meaning_of(&scanned(&source, context).0).0,
        unit => vec![unit],
    });
    Meaning(units.collect())
}

// ── Fixes ─────────────────────────────────────────────────────────────────────

/// A change at a position of the rendered text.
struct Fix {
    at: usize,
    text: String,
    /// Length of the character there if it is replaced, or 0.
    replaces: usize,
}

impl Fix {
    fn insert(at: usize, text: &str) -> Self {
        Fix {
            at,
            text: text.to_string(),
            replaces: 0,
        }
    }

    /// Write the character that the byte at `at` belongs to as a reference.
    fn encode(at: usize, text: &str) -> Self {
        let mut at = at;
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        let c = text[at..].chars().next().unwrap_or(' ');
        Fix {
            at,
            text: reference(c),
            replaces: c.len_utf8(),
        }
    }
}

fn is_end(event: &Event<'_>) -> bool {
    matches!(
        event,
        Event::EndStrong
            | Event::EndEmphasis
            | Event::EndCode
            | Event::EndSuperscript
            | Event::EndSubscript
            | Event::EndHighlight
            | Event::EndStrikeout
            | Event::EndUnderline
            | Event::EndSmallCaps
            | Event::EndStyled
            | Event::EndQuoted
            | Event::EndLink
            | Event::EndFootnoteDef
    )
}

/// Changes needed for the parser to see literal text as text.
fn fixes(
    pieces: &[Piece],
    rendered: &Rendered,
    mode: &Mode<'_>,
    empty: &str,
    events: &Scanned<'_>,
    notes: &Notes,
) -> Vec<Fix> {
    let text = &rendered.text;
    let bytes = text.as_bytes();
    let piece_at = |at: usize| pieces.get(rendered.piece_at(at));
    let is_literal = |at: usize| matches!(piece_at(at), Some(Piece::Literal(..)));
    let is_line = |at: usize| matches!(piece_at(at), Some(Piece::Line(_)));
    // Backslashes that escape something in the text.
    let mut fixes: Vec<Fix> = notes
        .escapes
        .iter()
        .filter(|&&at| is_literal(at))
        .map(|&at| Fix::encode(at, text))
        .collect();
    for (event, span) in events {
        let start = span.start;
        let is_mark = mark_of(event).is_some();
        match event {
            Event::Text(_) | Event::SoftBreak => {}
            _ if is_end(event) => {}
            Event::LineBreak => {
                let plus = text[start..span.end].find('+').map(|n| start + n);
                if let Some(plus) = plus.filter(|&plus| is_literal(plus)) {
                    fixes.push(Fix::encode(plus, text));
                }
            }
            Event::InlineComment { .. } | Event::InlineDirective { .. } => {
                if !is_line(start) {
                    fixes.push(Fix::insert(start, empty));
                }
            }
            _ if is_mark && is_literal(start) => {
                let bracket = text[start..].starts_with('[');
                let end = text[start..].find(']').filter(|_| bracket);
                let at = end.map_or(start, |end| start + end + 1);
                if !is_literal(at) {
                    fixes.push(Fix::insert(start, "\\"));
                } else if !is_literal(span.end - 1)
                    || text[..at].ends_with('\\')
                    || matches!(bytes[at], b'"' | b'\'')
                {
                    // A backslash would let the closing mark pair up with an
                    // earlier one, be escaped itself, or, in front of quotes,
                    // take a code mark with it.
                    fixes.push(Fix::encode(at, text));
                } else {
                    let is_double = bytes.get(at + 1) == Some(&bytes[at]);
                    fixes.push(Fix::insert(at, if is_double { "\\\\" } else { "\\" }));
                }
            }
            // Formatting closed too early, by a mark in literal text.
            _ if is_mark => {
                if span.end > 0 && is_literal(span.end - 1) {
                    fixes.push(Fix::encode(span.end - 1, text));
                }
            }
            _ if span.end > start && is_literal(start) => {
                if text[..start].ends_with('\\') {
                    fixes.push(Fix::encode(start, text));
                } else {
                    fixes.push(Fix::insert(start, "\\"));
                }
            }
            _ => {}
        }
    }
    guard_lines(text, mode, is_line, &mut |at| {
        fixes.push(Fix::insert(at, empty))
    });
    fixes.sort_by_key(|fix| fix.at);
    fixes.dedup_by_key(|fix| fix.at);
    fixes
}

fn applied(pieces: Vec<Piece>, rendered: &Rendered, fixes: Vec<Fix>) -> Vec<Piece> {
    let mut fixes = fixes.into_iter().peekable();
    let mut out = Vec::with_capacity(pieces.len());
    let mut moved = Vec::with_capacity(pieces.len());
    for (range, piece) in rendered.ranges.iter().zip(pieces) {
        let mut from = range.start;
        while let Some(fix) = fixes.next_if(|fix| fix.at < range.end) {
            let part = from - range.start..fix.at.max(from) - range.start;
            match &piece {
                Piece::Literal(text, escaped) => {
                    out.push(Piece::Literal(text[part].to_string(), *escaped));
                    from = fix.at + fix.replaces;
                }
                Piece::Markup(text) if fix.replaces == 0 => {
                    out.push(Piece::Markup(text[part].to_string()));
                    from = fix.at;
                }
                _ => {}
            }
            out.push(Piece::Markup(fix.text));
        }
        moved.push(out.len());
        let rest = from - range.start;
        out.push(match piece {
            Piece::Close(open) => Piece::Close(moved[open]),
            Piece::Literal(text, escaped) if rest > 0 => {
                Piece::Literal(text[rest..].to_string(), escaped)
            }
            Piece::Markup(text) if rest > 0 => Piece::Markup(text[rest..].to_string()),
            piece => piece,
        });
    }
    out.extend(fixes.map(|fix| Piece::Markup(fix.text)));
    out
}

/// Call `guard` with the start of each line that would be read as block markup.
fn guard_lines(
    text: &str,
    mode: &Mode<'_>,
    is_line: impl Fn(usize) -> bool,
    guard: &mut dyn FnMut(usize),
) {
    match mode.place {
        Place::Cell | Place::Literal | Place::Verse => return,
        Place::Heading => {
            if text.trim_ascii().is_empty() {
                guard(0);
            }
            return;
        }
        Place::Term => {
            let line = format!("{text}{}", mode.marker);
            match block::list_line(&line) {
                Some(item) if matches!(item.kind, block::LineKind::Term(_)) => {
                    let end = marker_end(&line, &item);
                    if end < line.len() {
                        guard(end);
                    } else if item.marker != mode.marker {
                        guard(text.len());
                    } else if starts_block(&line, false, false) {
                        guard(0);
                    }
                }
                _ => guard(0),
            }
            return;
        }
        Place::Paragraph | Place::Item | Place::Prefixed => {}
    }
    let mut start = 0;
    let mut first = "";
    for (index, line) in text.split('\n').enumerate() {
        let at = start;
        start += line.len() + 1;
        let trimmed = line.trim_ascii_end();
        let needed = if index == 0 {
            first = trimmed;
            trimmed.is_empty()
                || match mode.place {
                    Place::Item => {
                        line.starts_with([' ', '\t'])
                            || (mode.checkbox
                                && ["[ ] ", "[x] ", "[*] "]
                                    .iter()
                                    .any(|checkbox| line.starts_with(checkbox)))
                    }
                    Place::Prefixed => line.starts_with([' ', '\t']),
                    _ => {
                        (line.starts_with([' ', '\t']) && !mode.styled)
                            || (!mode.styled
                                && (line.starts_with("> ")
                                    || block::quoted_paragraph(text.trim_ascii_end()).is_some()))
                            || block::list_line(trimmed).is_some()
                            || starts_block(trimmed, mode.top_level, !mode.styled)
                    }
                }
        } else if trimmed.is_empty() {
            start <= text.len()
        } else {
            block::is_attribute_line(trimmed)
                || block::delimiter(trimmed).is_some()
                || (mode.in_item && (trimmed == "+" || block::list_line(trimmed).is_some()))
                || (index == 1
                    && mode.top_level
                    && block::underline_level(first, trimmed).is_some())
        };
        if needed && !is_line(at) {
            // Text in front of a description list marker would be its term.
            let item = block::list_line(trimmed)
                .filter(|item| matches!(item.kind, block::LineKind::Term(_)));
            guard(item.map_or(at, |item| at + marker_end(trimmed, &item)));
        }
    }
}

/// Position in `line` after the marker of `item`, which was parsed from it.
fn marker_end(line: &str, item: &block::ListLine<'_>) -> usize {
    item.marker.as_ptr() as usize - line.as_ptr() as usize + item.marker.len()
}

/// Whether a line starts something other than a paragraph or list item.
pub(crate) fn starts_block(line: &str, top_level: bool, prefixes: bool) -> bool {
    comment_line(line).is_some()
        || block::parse_directive(line).is_some()
        || line.starts_with(':')
        || block::is_attribute_line(line)
        || block::block_title(line).is_some()
        || (top_level && block::heading(line).is_some())
        || block::delimiter(line).is_some()
        || block::is_rule(line)
        || line.bytes().all(|b| b == b'<')
        || block::block_macro(line).is_some()
        || (prefixes
            && line
                .split_once(':')
                .is_some_and(|(name, _)| block::is_admonition(name)))
}
