//! Writing RTF: the streaming [`Writer`], and the serializer it shares with
//! the tree writer.
//!
//! The header has to name every font and color before text refers to them, so
//! [`Event::StartDocument`] carries both tables and `StartFont`, `StartColor`
//! and `StartBgColor` may only use what those tables declare; an event naming
//! anything else is written without its formatting.
//!
//! Everything goes to the sink as it is written, except an outermost table row that comes
//! without properties: its cells have to be counted before `\cellx` can be
//! written for them.

use crate::ast::{Align, Color, Font};
use crate::format::Format;
use crate::props::{has_word, needs_delimiter, push_rtf};
use crate::sem_events::Event;
use crate::tables::{self, FontIndex};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write;

/// Width given to cells that come without a definition, in twips.
pub(crate) const DEFAULT_CELL_WIDTH: usize = 2000;

/// The `\cellx` definitions written for a row that has none.
pub(crate) fn default_row_props(cells: usize) -> String {
    (1..=cells)
        .map(|i| format!("\\cellx{}", i * DEFAULT_CELL_WIDTH))
        .collect()
}

/// What to put before `para_props` to make a paragraph a list item, or empty
/// if they already say which list it is in. `first` is false for paragraphs
/// that continue an item.
pub(crate) fn default_item_props(
    ordered: bool,
    depth: usize,
    first: bool,
    para_props: &str,
) -> String {
    if para_props.contains("{\\*\\pn") || has_word(para_props, "ls") {
        return String::new();
    }
    let mut out = match (first, ordered) {
        (false, _) => "{\\*\\pn\\pnlvlcont}",
        (true, true) => "{\\*\\pn\\pnlvlbody\\pnf0\\pnindent0\\pnstart1\\pndec{\\pntxta.}}",
        (true, false) => "{\\*\\pn\\pnlvlblt\\pnf0\\pnindent0{\\pntxtb\\'b7}}",
    }
    .to_string();
    if depth > 0 {
        let _ = write!(out, "\\ilvl{}", depth.min(8));
    }
    if !has_word(para_props, "li") {
        if first {
            out.push_str("\\fi-360");
        }
        let _ = write!(out, "\\li{}", 720 * (depth + 1));
    }
    out
}

/// Appends `s` as RTF text. The result is ASCII.
pub(crate) fn escape_into(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\t' => out.push_str("\\tab "),
            '\n' => out.push_str("\\'0a"),
            '\r' => out.push_str("\\'0d"),
            '\u{A0}' => out.push_str("\\~"),
            '\u{AD}' => out.push_str("\\-"),
            '\u{2011}' => out.push_str("\\_"),
            '\u{2002}' => out.push_str("\\enspace "),
            '\u{2003}' => out.push_str("\\emspace "),
            '\u{2014}' => out.push_str("\\emdash "),
            '\u{2013}' => out.push_str("\\endash "),
            '\u{2018}' => out.push_str("\\lquote "),
            '\u{2019}' => out.push_str("\\rquote "),
            '\u{201C}' => out.push_str("\\ldblquote "),
            '\u{201D}' => out.push_str("\\rdblquote "),
            '\u{2022}' => out.push_str("\\bullet "),
            c if c.is_ascii() => out.push(c),
            c => {
                // `\u` takes a signed 16-bit value.
                for unit in c.encode_utf16(&mut [0; 2]) {
                    let _ = write!(out, "\\u{}?", *unit as i16);
                }
            }
        }
    }
}

/// Where the serializer is, as far as that decides what to write next.
enum Ctx {
    List {
        ordered: bool,
    },
    Item {
        /// Nothing of the item is written yet.
        first: bool,
    },
    Row {
        definition: Definition,
        cells: usize,
    },
    Cell {
        /// A paragraph is written but for its end: `\par`, or `\cell` if it
        /// turns out to be the last.
        open_paragraph: bool,
    },
    /// The content of a note or shape.
    Flow,
}

/// What is still to be written of a row's definition.
enum Definition {
    Written,
    /// The default for the number of cells, at this place.
    Default(usize),
    /// All of it: rows of nested tables are defined at their end.
    Nested(String),
}

/// A shape's position and properties.
pub(crate) struct ShapeStart<'a> {
    pub(crate) x: i64,
    pub(crate) y: i64,
    pub(crate) width: i64,
    pub(crate) height: i64,
    pub(crate) z_order: i64,
    pub(crate) props: &'a str,
    pub(crate) named_props: &'a [(String, String)],
}

/// Turns document structure into RTF. Both writers drive it, which is what
/// makes their output the same.
#[derive(Default)]
pub(crate) struct Serializer {
    pub(crate) out: String,
    fonts: HashMap<String, i32>,
    colors: HashMap<(u8, u8, u8), usize>,
    ctx: Vec<Ctx>,
}

impl Serializer {
    pub(crate) fn start_document(&mut self, fonts: &[Font], colors: &[Color], prolog: &str) {
        self.fonts = FontIndex::new(fonts).by_name;
        for (i, color) in colors.iter().enumerate() {
            if let Some(rgb) = color.rgb {
                self.colors.entry(rgb).or_insert(i);
            }
        }
        // The grammar puts the character set and defaults before the tables,
        // and everything else after them.
        let split = header_end(prolog);
        self.out.push_str("{\\rtf1");
        self.out.push_str(&prolog[..split]);
        self.out.push_str(&tables::font_table_rtf(fonts));
        self.out.push_str(&tables::color_table_rtf(colors));
        self.out.push_str(&prolog[split..]);
        self.out.push('\n');
    }

    pub(crate) fn end_document(&mut self) {
        self.out.push('}');
    }

    /// Writes what has to come between the previous block and the next one.
    fn next_block(&mut self) {
        if let Some(Ctx::Cell { open_paragraph }) = self.ctx.iter_mut().rfind(|c| {
            // Lists inside the cell do not end its paragraphs differently.
            !matches!(c, Ctx::List { .. } | Ctx::Item { .. })
        }) && std::mem::take(open_paragraph)
        {
            self.out.push_str("\\par\n");
        }
    }

    pub(crate) fn start_paragraph(&mut self, align: Align, level: Option<u8>, props: &str) {
        self.next_block();
        self.out.push_str("\\pard");
        self.table_props();
        let is_list = |c: &&Ctx| matches!(c, Ctx::List { .. } | Ctx::Item { .. });
        let around = self.ctx.iter().rev().take_while(is_list);
        let lists = around.filter(|c| matches!(c, Ctx::List { .. })).count();
        self.out.push_str(match align {
            Align::Default => "",
            Align::Left => "\\ql",
            Align::Center => "\\qc",
            Align::Right => "\\qr",
            Align::Justify => "\\qj",
        });
        if let Some(level) = level {
            let _ = write!(self.out, "\\outlinelevel{}", level.clamp(1, 9) - 1);
        }
        if let [.., Ctx::List { ordered }, Ctx::Item { first }] = &mut self.ctx[..] {
            let first = std::mem::take(first);
            let defaults = default_item_props(*ordered, lists.saturating_sub(1), first, props);
            self.out.push_str(&defaults);
        }
        self.out.push_str(props);
        self.out.push(' ');
    }

    /// How many tables the current position is in.
    fn table_depth(&self) -> usize {
        let inner = self.ctx.iter().rev();
        let inner = inner.take_while(|c| !matches!(c, Ctx::Flow));
        inner.filter(|c| matches!(c, Ctx::Row { .. })).count()
    }

    /// Writes what makes a paragraph part of the tables around it.
    fn table_props(&mut self) {
        match self.table_depth() {
            0 => {}
            1 => self.out.push_str("\\intbl"),
            depth => {
                let _ = write!(self.out, "\\intbl\\itap{depth}");
            }
        }
    }

    pub(crate) fn end_paragraph(&mut self) {
        let around = self
            .ctx
            .iter_mut()
            .rfind(|c| !matches!(c, Ctx::List { .. } | Ctx::Item { .. }));
        match around {
            Some(Ctx::Cell { open_paragraph }) => *open_paragraph = true,
            _ => self.out.push_str("\\par\n"),
        }
    }

    pub(crate) fn raw_block(&mut self, rtf: &str) {
        self.next_block();
        self.mark_item();
        self.out.push_str(rtf);
        self.out.push('\n');
    }

    fn mark_item(&mut self) {
        if let Some(Ctx::Item { first }) = self.ctx.last_mut() {
            *first = false;
        }
    }

    pub(crate) fn start_list(&mut self, ordered: bool) {
        self.mark_item();
        self.ctx.push(Ctx::List { ordered });
    }

    pub(crate) fn start_item(&mut self) {
        self.ctx.push(Ctx::Item { first: true });
    }

    pub(crate) fn start_row(&mut self, props: &str) {
        self.next_block();
        self.mark_item();
        let definition = if self.table_depth() > 0 {
            Definition::Nested(props.to_string())
        } else {
            self.out.push_str("\\trowd");
            self.out.push_str(props);
            let end = self.out.len();
            self.out.push('\n');
            match props.is_empty() {
                true => Definition::Default(end),
                false => Definition::Written,
            }
        };
        self.ctx.push(Ctx::Row {
            definition,
            cells: 0,
        });
    }

    pub(crate) fn end_row(&mut self) {
        let Some(Ctx::Row { definition, cells }) = self.ctx.pop() else {
            return;
        };
        match definition {
            Definition::Written => {}
            Definition::Default(at) => self.out.insert_str(at, &default_row_props(cells)),
            Definition::Nested(props) => {
                self.out.push_str("{\\*\\nesttableprops\\trowd");
                match props.is_empty() {
                    true => self.out.push_str(&default_row_props(cells)),
                    false => self.out.push_str(&props),
                }
                self.out.push_str("\\nestrow}{\\nonesttables\\par}\n");
                return;
            }
        }
        self.out.push_str("\\row\n");
    }

    pub(crate) fn start_cell(&mut self) {
        if let Some(Ctx::Row { cells, .. }) = self.ctx.last_mut() {
            *cells += 1;
        }
        self.ctx.push(Ctx::Cell {
            open_paragraph: false,
        });
    }

    pub(crate) fn end_cell(&mut self) {
        if let Some(Ctx::Cell {
            open_paragraph: false,
        }) = self.ctx.pop()
        {
            self.out.push_str("\\pard");
            self.table_props();
        }
        self.out.push_str(match self.table_depth() {
            0 | 1 => "\\cell\n",
            // Old readers see the paragraphs of the nested table.
            _ => "\\nestcell{\\nonesttables\\par}\n",
        });
    }

    /// Ends a list or list item.
    pub(crate) fn end_block(&mut self) {
        self.ctx.pop();
    }

    pub(crate) fn text(&mut self, text: &str) {
        escape_into(&mut self.out, text);
    }

    pub(crate) fn line_break(&mut self) {
        self.out.push_str("\\line ");
    }

    pub(crate) fn raw_inline(&mut self, rtf: &str) {
        self.out.push_str(rtf);
        if needs_delimiter(rtf) {
            self.out.push(' ');
        } else if rtf.starts_with("\\'") || rtf.starts_with("\\u-") {
            // Keeps half a character from combining with what follows.
            self.out.push_str("{}");
        }
    }

    pub(crate) fn start_format(&mut self, format: &Format) {
        self.out.push('{');
        let out = &mut self.out;
        let _ = match format {
            Format::Lang(lcid) => write!(out, "\\lang{lcid} "),
            Format::Font(name) => match self.fonts.get(&**name) {
                Some(index) => write!(out, "\\f{index} "),
                None => Ok(()),
            },
            Format::BgColor(r, g, b) => match self.colors.get(&(*r, *g, *b)) {
                // The emulation the specification gives, since Word does not
                // know `\cb`.
                Some(index) => write!(out, "\\cb{index}\\chshdng0\\chcbpat{index} "),
                None => Ok(()),
            },
            Format::Color(r, g, b) => match self.colors.get(&(*r, *g, *b)) {
                Some(index) => write!(out, "\\cf{index} "),
                None => Ok(()),
            },
            Format::CharSpan(props) if props.is_empty() => Ok(()),
            Format::CharSpan(props) => write!(out, "{props} "),
            Format::FontSize(size) => write!(out, "\\fs{size} "),
            Format::Superscript => out.write_str("\\super "),
            Format::Subscript => out.write_str("\\sub "),
            Format::Bold => out.write_str("\\b "),
            Format::Italic => out.write_str("\\i "),
            Format::Underline(kind) => write!(out, "\\{} ", kind.word()),
            Format::Strikethrough { double: false } => out.write_str("\\strike "),
            Format::Strikethrough { double: true } => out.write_str("\\striked1 "),
            Format::Hidden => out.write_str("\\v "),
            Format::AllCaps => out.write_str("\\caps "),
            Format::SmallCaps => out.write_str("\\scaps "),
        };
    }

    pub(crate) fn end_format(&mut self) {
        self.out.push('}');
    }

    pub(crate) fn start_field(&mut self, field: &str) {
        self.out.push_str("{\\field");
        push_rtf(&mut self.out, field);
        self.out.push_str("{\\fldrslt ");
    }

    pub(crate) fn start_link(&mut self, url: &str, field: &str) {
        if field.is_empty() {
            self.start_field(&tables::hyperlink_rtf(url, None));
        } else {
            self.start_field(field);
        }
    }

    pub(crate) fn end_field(&mut self) {
        self.out.push_str("}}");
    }

    pub(crate) fn start_footnote(&mut self, endnote: bool) {
        self.out.push_str("{\\footnote");
        if endnote {
            self.out.push_str("\\ftnalt");
        }
        // Readers may let a note inherit the formatting at its anchor.
        self.out.push_str("\\plain ");
        self.ctx.push(Ctx::Flow);
    }

    pub(crate) fn end_footnote(&mut self) {
        self.ctx.pop();
        self.out.push('}');
    }

    pub(crate) fn start_shape(&mut self, shape: &ShapeStart<'_>) {
        let _ = write!(
            self.out,
            "{{\\shp{{\\*\\shpinst\\shpleft{}\\shptop{}\\shpright{}\\shpbottom{}\\shpz{}{}",
            shape.x,
            shape.y,
            shape.x + shape.width,
            shape.y + shape.height,
            shape.z_order,
            shape.props,
        );
        for (name, value) in shape.named_props {
            let _ = write!(self.out, "{{\\sp{{\\sn {name}}}{{\\sv {value}}}}}");
        }
        self.out.push_str("{\\shptxt\\plain ");
        self.ctx.push(Ctx::Flow);
    }

    pub(crate) fn end_shape(&mut self, fallback: &str) {
        self.ctx.pop();
        self.out.push_str("}}");
        if !fallback.is_empty() {
            let _ = write!(self.out, "{{\\shprslt {fallback}}}");
        }
        self.out.push('}');
    }

    /// Whether everything in `out` is final.
    fn is_settled(&self) -> bool {
        !self.ctx.iter().any(|c| {
            matches!(
                c,
                Ctx::Row {
                    definition: Definition::Default(_),
                    ..
                }
            )
        })
    }
}

/// End of the control words that the grammar puts before the font table.
fn header_end(prolog: &str) -> usize {
    let mut end = 0;
    for (token, raw) in crate::lex::tokens(prolog.as_bytes()) {
        let before_tables = matches!(token, crate::lex::Token::Word { name, .. }
            if matches!(name, "ansi" | "mac" | "pc" | "pca" | "ansicpg" | "fbidis" | "deff"
                | "adeff" | "adeflang" | "cocoartf" | "cocoasubrtf")
                || ["stshf", "deflang", "themelang"].iter().any(|p| name.starts_with(p)));
        if !before_tables {
            break;
        }
        end += raw.len();
    }
    end
}

/// Streaming RTF writer.
///
/// Feed it the events of one document with [`write_event`](Writer::write_event),
/// starting with [`Event::StartDocument`], then call [`finish`](Writer::finish).
///
/// ```
/// use rtf_fmt::{Align, Event, sem_writer::Writer};
///
/// let mut w = Writer::new(Vec::new());
/// w.write_event(Event::StartDocument {
///     fonts: vec![],
///     colors: vec![],
///     prolog: r"\ansi".into(),
/// });
/// w.write_event(Event::StartParagraph { align: Align::Center, para_props: "".into() });
/// w.write_event(Event::Text("Hello".into()));
/// w.write_event(Event::EndParagraph);
/// w.write_event(Event::EndDocument);
/// assert_eq!(w.finish(), b"{\\rtf1\\ansi\n\\pard\\qc Hello\\par\n}");
/// ```
pub struct Writer<W: Write> {
    sink: W,
    ser: Serializer,
    /// `\shprslt` content of the open shapes, which goes after their text.
    fallbacks: Vec<String>,
    error: Option<std::io::Error>,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            ser: Serializer::default(),
            fallbacks: Vec::new(),
            error: None,
        }
    }

    /// Write one event. After the sink fails, further events are ignored; see
    /// [`try_finish`](Self::try_finish).
    pub fn write_event(&mut self, event: Event<'_>) {
        if self.error.is_some() {
            return;
        }
        self.serialize(event);
        if self.ser.is_settled() {
            self.flush();
        }
    }

    fn flush(&mut self) {
        if self.error.is_none()
            && let Err(e) = self.sink.write_all(self.ser.out.as_bytes())
        {
            self.error = Some(e);
        }
        self.ser.out.clear();
    }

    fn serialize(&mut self, event: Event<'_>) {
        let ser = &mut self.ser;
        if let Some(format) = event.start_format() {
            return ser.start_format(&format);
        }
        match event {
            Event::StartDocument {
                fonts,
                colors,
                prolog,
            } => ser.start_document(&fonts, &colors, &prolog),
            Event::EndDocument => ser.end_document(),
            Event::StartParagraph { align, para_props } => {
                ser.start_paragraph(align, None, &para_props);
            }
            Event::StartHeading {
                level,
                align,
                para_props,
            } => ser.start_paragraph(align, Some(level), &para_props),
            Event::EndParagraph | Event::EndHeading => ser.end_paragraph(),
            Event::RawBlock(rtf) => ser.raw_block(&rtf),
            Event::StartList { ordered } => ser.start_list(ordered),
            Event::StartListItem => ser.start_item(),
            Event::EndList | Event::EndListItem => ser.end_block(),
            Event::StartTable | Event::EndTable => {}
            Event::StartTableRow { props } => ser.start_row(&props),
            Event::EndTableRow => ser.end_row(),
            Event::StartTableCell => ser.start_cell(),
            Event::EndTableCell => ser.end_cell(),
            Event::Text(text) => ser.text(&text),
            Event::LineBreak => ser.line_break(),
            Event::RawInline(rtf) => ser.raw_inline(&rtf),
            Event::StartLink { url, field } => ser.start_link(&url, &field),
            Event::StartField { field } => ser.start_field(&field),
            Event::EndLink | Event::EndField => ser.end_field(),
            Event::StartFootnote { endnote } => ser.start_footnote(endnote),
            Event::EndFootnote => ser.end_footnote(),
            Event::StartShape {
                x,
                y,
                width,
                height,
                z_order,
                shape_props,
                named_props,
                fallback_raw,
            } => {
                ser.start_shape(&ShapeStart {
                    x,
                    y,
                    width,
                    height,
                    z_order,
                    props: &shape_props,
                    named_props: &named_props,
                });
                self.fallbacks.push(fallback_raw);
            }
            Event::EndShape => {
                let fallback = self.fallbacks.pop().unwrap_or_default();
                ser.end_shape(&fallback);
            }
            // The remaining events open or close character formatting, and the
            // opening ones are handled above.
            _ => ser.end_format(),
        }
    }

    /// Write what is left and return the sink, ignoring errors.
    pub fn finish(mut self) -> W {
        self.flush();
        self.sink
    }

    /// Write what is left and return the sink, or the first error it gave.
    pub fn try_finish(mut self) -> std::io::Result<W> {
        self.flush();
        match self.error {
            Some(e) => Err(e),
            None => Ok(self.sink),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RtfDoc;
    use rescribe_format_api::{Emit, Parse};

    fn stream(input: &str) -> Vec<u8> {
        let mut w = Writer::new(Vec::new());
        for event in crate::events_str(input) {
            w.write_event(event);
        }
        w.finish()
    }

    #[test]
    fn same_bytes_as_emit() {
        for input in crate::parse::SAMPLES {
            let (doc, _) = RtfDoc::parse(input.as_bytes());
            let streamed = stream(input);
            assert_eq!(
                String::from_utf8_lossy(&doc.emit()),
                String::from_utf8_lossy(&streamed),
                "input: {input}"
            );
        }
    }

    #[test]
    fn supplementary_characters_become_surrogates() {
        let mut out = String::new();
        escape_into(&mut out, "é😀");
        assert_eq!(out, "\\u233?\\u-10179?\\u-8704?");
    }

    #[test]
    fn writes_before_the_end() {
        let mut w = Writer::new(Vec::new());
        w.write_event(Event::StartDocument {
            fonts: vec![],
            colors: vec![],
            prolog: String::new(),
        });
        let header = w.sink.len();
        assert!(header > 0);
        w.write_event(Event::StartParagraph {
            align: Align::Default,
            para_props: "".into(),
        });
        w.write_event(Event::Text("x".into()));
        assert!(w.sink.len() > header);
    }
}
