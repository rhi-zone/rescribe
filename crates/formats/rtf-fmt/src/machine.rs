//! The parser: a state machine over tokens, shared by every reader.
//!
//! [`Machine::step`] takes one token at a time and hands each block to a
//! [`Sink`] as soon as it is finished. It holds no more than the document's
//! tables, one state per open group, and the unfinished paragraph (or table
//! row: a row's definition may come after its cells). Groups are kept on an
//! explicit stack, so nesting in the input costs heap, not call stack.
//!
//! Notes and shapes contain blocks of their own. Each is a [`Flow`] on top of
//! the one it is anchored in.

use crate::ast::{
    Align, Block, Color, Diagnostic, Font, FontName, Inline, Severity, Span, TableCell, TableRow,
    UnderlineKind,
};
use crate::build::{Lists, Marker, Sink, TreeBuilder};
use crate::codepage::{self, Decoded};
use crate::format::Format;
use crate::lex::{Token, next_token};
use crate::para::Para;
use crate::props::{Props, SEARCH_LIMIT, control, word_param};
use crate::raw::RawBuf;
use crate::sem_writer::default_row_props;
use crate::tables::{self, ListTables};
use crate::words::{self, Scope};
use std::collections::HashMap;
use std::sync::Arc;

/// Notes and shapes, and fields, may nest this deep; what is nested deeper is
/// kept as raw source. This bounds the depth of the tree.
const MAX_FLOWS: usize = 5;
const MAX_FIELDS: usize = 4;

/// Tables nested deeper than this are read as if they were at this depth.
const MAX_TABLES: usize = 5;

/// Words that say which script the text after them is in.
const RUNS: &[&str] = &["loch", "hich", "dbch", "ltrch", "rtlch", "fcs0", "fcs1"];

/// Diagnostics kept per document, before one that says there are more.
const MAX_DIAGNOSTICS: usize = 1000;

// ── State saved by groups ─────────────────────────────────────────────────────

#[derive(Clone, Default)]
struct Chars {
    lang: Option<u16>,
    /// Number of a declared font.
    font: Option<i32>,
    background: Option<(u8, u8, u8)>,
    color: Option<(u8, u8, u8)>,
    size: Option<u16>,
    /// `Superscript` or `Subscript`.
    script: Option<Format>,
    bold: bool,
    italic: bool,
    underline: Option<UnderlineKind>,
    /// Double or not.
    strike: Option<bool>,
    hidden: bool,
    all_caps: bool,
    small_caps: bool,
    props: Arc<Props>,
}

#[derive(Clone, Default)]
struct ParaProps {
    align: Align,
    /// Heading level.
    level: Option<u8>,
    in_table: bool,
    itap: i32,
    ls: i32,
    ilvl: u8,
    pn: Option<Marker>,
    props: Arc<Props>,
}

/// What a border description applies to.
#[derive(Clone, Copy, Default, PartialEq)]
enum BorderOwner {
    #[default]
    Para,
    Chars,
    Row,
    Page,
}

#[derive(Clone)]
struct State {
    chars: Chars,
    para: ParaProps,
    border: BorderOwner,
    /// `\ucN`
    fallback_len: usize,
}

// ── Groups ────────────────────────────────────────────────────────────────────

struct Group {
    saved: State,
    start: usize,
    kind: GroupKind,
    /// Unknown words in the group that no content has followed yet, and where
    /// they are.
    pending: Option<(String, Range)>,
    /// The group has content that character properties apply to.
    shown: bool,
}

enum GroupKind {
    Normal,
    /// `{\rtf …}`
    Document,
    /// `{\field …}`; the source of what comes before `{\fldrslt …}`, until that
    /// is reached.
    Field(Option<RawBuf>),
    FieldResult,
    Note {
        endnote: bool,
    },
    Shape(Box<Shape>),
    /// `{\*\shpinst …}`
    ShapeInstruction,
    ShapeText,
    /// `{\upr{ANSI}{\*\ud{Unicode}}}`; the first alternative.
    Alternatives {
        ansi: String,
        has_unicode: bool,
    },
}

#[derive(Default)]
struct Shape {
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
    z_order: i64,
    props: RawBuf,
    named_props: Vec<(String, String)>,
    text: Vec<Block>,
    fallback: String,
}

/// A `{` whose meaning depends on the token after it.
struct Opened {
    start: usize,
    /// `\*` followed.
    ignorable: bool,
}

/// What a group read verbatim is for.
enum Purpose {
    Inline,
    Prolog,
    FontTable,
    ColorTable,
    /// `{\*\nesttableprops …\nestrow}`
    NestedRow,
    /// `{\*\pn …}`
    Numbering,
    /// `{\listtext …}`, `{\pntext …}`
    MarkerText,
    FieldPart,
    ShapeProperty,
    ShapePart,
    ShapeFallback,
    AnsiAlternative,
}

struct Capture {
    purpose: Purpose,
    raw: RawBuf,
    depth: usize,
    start: usize,
    /// `\ucN` in force outside the group, to be stated inside it, where it is
    /// not going to be in force any more.
    fallback_len: Option<usize>,
}

// ── Flows ─────────────────────────────────────────────────────────────────────

/// A sequence of paragraphs: the document's body, or a note's or shape's text.
#[derive(Default)]
struct Flow {
    para: Para,
    /// The character state has changed since the paragraph's wrappers were
    /// last brought in line with it.
    stale: bool,
    fields: Vec<OpenField>,
    lists: Lists,
    /// The open rows, one for each level of nested tables, outermost first.
    rows: Vec<Row>,
    row_def: RowDef,
    in_table: bool,
    /// End of the last row.
    table_end: usize,
    /// The finished blocks. Unused for the body, whose blocks go to the sink.
    tree: TreeBuilder,
}

struct OpenField {
    /// Offset of its group.
    start: usize,
    url: Option<String>,
    field: String,
    /// It has a frame in the current paragraph.
    active: bool,
}

#[derive(Default)]
struct Row {
    start: usize,
    cells: Vec<TableCell>,
    /// Paragraphs of the cell being read.
    cell: TreeBuilder,
    cell_lists: Lists,
    cell_start: Option<usize>,
    /// End of the last row of the table that is open in the cell.
    table: Option<usize>,
}

impl Row {
    /// Ends the table in the cell, if one is open.
    fn close_table(&mut self) {
        if let Some(end) = self.table.take() {
            self.cell.end_table(end);
        }
    }
}

/// The definition last given for a row of an outermost table. It stays in force
/// until the next `\trowd`.
#[derive(Default)]
struct RowDef {
    props: String,
    /// Source range, if no row has used it yet.
    unused: Option<(usize, usize)>,
}

#[derive(Clone, Copy, PartialEq)]
enum ParaEnd {
    Par,
    Cell,
    NestedCell,
    /// The flow or the row ended.
    Cut,
}

#[derive(Clone, Copy)]
struct Range {
    start: usize,
    end: usize,
}

struct FontUse {
    name: FontName,
    codepage: Option<u16>,
}

pub(crate) struct Machine<S> {
    pub(crate) sink: S,
    diagnostics: Vec<Diagnostic>,

    /// Everything read so far belongs to the header.
    in_prolog: bool,
    prolog: String,
    /// Spaces between parts of the header, which count if text follows them.
    prolog_space: Option<(String, Range)>,
    fonts: Vec<Font>,
    font_uses: HashMap<i32, FontUse>,
    default_font: i32,
    colors: Vec<Color>,
    color_values: Vec<Option<(u8, u8, u8)>>,
    list_tables: ListTables,
    codepage: u16,

    state: State,
    groups: Vec<Group>,
    opened: Option<Opened>,
    capture: Option<Capture>,
    /// The body first, the innermost last. Never empty.
    flows: Vec<Flow>,
    /// The document's group has been opened, or closed.
    seen_header: bool,
    closed: bool,

    /// Units of fallback text still to be skipped after `\uN`.
    skip: usize,
    /// First half of a surrogate pair.
    high_surrogate: Option<(u16, Range)>,
    /// Bytes of an unfinished multi-byte character.
    partial: Vec<u8>,
    partial_range: Range,
}

impl<S: Sink> Machine<S> {
    pub(crate) fn new(sink: S) -> Self {
        Machine {
            sink,
            diagnostics: Vec::new(),
            in_prolog: true,
            prolog: String::new(),
            prolog_space: None,
            fonts: Vec::new(),
            font_uses: HashMap::new(),
            default_font: 0,
            colors: Vec::new(),
            color_values: Vec::new(),
            list_tables: ListTables::default(),
            codepage: codepage::DEFAULT,
            state: State {
                chars: Chars::default(),
                para: ParaProps::default(),
                border: BorderOwner::default(),
                fallback_len: 1,
            },
            groups: Vec::new(),
            opened: None,
            capture: None,
            flows: vec![Flow::default()],
            seen_header: false,
            closed: false,
            skip: 0,
            high_surrogate: None,
            partial: Vec::new(),
            partial_range: Range { start: 0, end: 0 },
        }
    }

    /// Diagnostics so far.
    pub(crate) fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    pub(crate) fn into_parts(self) -> (S, Vec<Diagnostic>) {
        (self.sink, self.diagnostics)
    }

    fn report(
        &mut self,
        severity: Severity,
        code: &'static str,
        at: Range,
        message: impl Into<String>,
    ) {
        let diagnostic = match self.diagnostics.len() {
            0..MAX_DIAGNOSTICS => Diagnostic::new(severity, message).with_code(code),
            MAX_DIAGNOSTICS => {
                Diagnostic::new(Severity::Warning, "further problems are not reported")
                    .with_code("too-many-problems")
            }
            _ => return,
        };
        self.diagnostics
            .push(diagnostic.with_span(Span::new(at.start, at.end)));
    }

    fn flow(&mut self) -> &mut Flow {
        let last = self.flows.len() - 1;
        &mut self.flows[last]
    }

    fn para(&mut self) -> &mut Para {
        &mut self.flow().para
    }

    // ── Tokens ────────────────────────────────────────────────────────────────

    /// Processes one token. `source` is its text, found at `start` in the input.
    pub(crate) fn step(&mut self, token: Token<'_>, source: &[u8], start: usize) {
        let at = Range {
            start,
            end: start + source.len(),
        };
        if self.capture.is_some() {
            self.capture_token(token, source, at);
            return;
        }
        if token == Token::Newline {
            if self.field_source().is_some() || self.shape_source().is_some() {
                self.group_token(token, source);
            }
            return;
        }

        if let Some(opened) = self.opened.take() {
            match token {
                Token::Symbol(b'*') if !opened.ignorable => {
                    self.opened = Some(Opened {
                        ignorable: true,
                        ..opened
                    });
                    return;
                }
                // An empty group has no effect.
                Token::Close => {
                    self.para().brace_closed(at.end);
                    return;
                }
                Token::Word { name, .. } => {
                    if self.open_group(&opened, name, at) {
                        return;
                    }
                }
                _ => self.open_group_without_word(&opened),
            }
            if self.capture.is_some() {
                self.capture_token(token, source, at);
                return;
            }
        }

        let token = match self.skip_fallback(token, at) {
            Some(token) => token,
            None => return,
        };
        // Skipping may have used up the beginning of a text token.
        let at = match token {
            Token::Text(rest) => Range {
                start: at.end - rest.len(),
                ..at
            },
            _ => at,
        };
        self.finish_characters(&token);

        if token != Token::Close {
            let para = self.para();
            para.start.get_or_insert(at.start);
            para.change.get_or_insert(at.start);
        }
        match token {
            Token::Open => {
                self.opened = Some(Opened {
                    start: at.start,
                    ignorable: false,
                });
            }
            Token::Close => self.close_group(at),
            _ if self.group_token(token, source) => {}
            Token::Word { name, param } => self.word(name, param, at),
            Token::Symbol(b) => self.symbol(b, at),
            Token::Hex(b) => {
                if self.starts_text(&[b], at) {
                    self.byte(b, at);
                }
            }
            Token::Text(bytes) => self.text_bytes(bytes, at),
            Token::Bin([]) | Token::Newline => {}
            Token::Bin(_) => {
                self.report(
                    Severity::Warning,
                    "stray-binary",
                    at,
                    "binary data outside of a picture or object",
                );
                let mut raw = RawBuf::default();
                raw.push(token, source);
                // Not a destination readers know, so they skip it.
                self.push_raw(format!("{{\\*\\binarydata {}}}", raw.rtf), at);
            }
            Token::Literal(text) => {
                self.report(Severity::Warning, "bad-escape", at, "malformed escape");
                self.push_text(text, at);
            }
        }
    }

    /// Ends the input at offset `end`.
    pub(crate) fn finish(&mut self, end: usize) {
        let at = Range { start: end, end };
        self.finish_characters(&Token::Close);
        self.opened = None;
        if self.capture.is_some() || !self.groups.is_empty() {
            self.report(
                Severity::Warning,
                "unclosed-group",
                at,
                "group is not closed at the end of the document",
            );
        }
        while self.capture.is_some() {
            self.capture_token(Token::Close, b"}", at);
        }
        while !self.groups.is_empty() {
            self.close_group(at);
        }
        self.begin_body();
        self.finish_flow(at);
        self.sink.end();
    }

    /// Takes the fallback for a `\uN` off `token`. Returns what is left of it.
    ///
    /// The specification counts every control word as one character of the
    /// fallback. Here a word that does not stand for a character ends it, since
    /// skipping one would lose what it says: a writer that leaves the fallback
    /// out gives `\u8364\par`.
    fn skip_fallback<'t>(&mut self, token: Token<'t>, at: Range) -> Option<Token<'t>> {
        if self.skip == 0 {
            return Some(token);
        }
        let (used, rest) = match token {
            Token::Text(bytes) => {
                let n = self.skip.min(bytes.len());
                (n, (n < bytes.len()).then(|| Token::Text(&bytes[n..])))
            }
            Token::Hex(_) | Token::Literal(_) | Token::Bin(_) => (1, None),
            Token::Symbol(b) if !matches!(b, b'\r' | b'\n') => (1, None),
            Token::Word { name, .. } if words::special_char(name).is_some() => (1, None),
            _ => {
                self.skip = 0;
                return Some(token);
            }
        };
        self.skip -= used;
        let end = match rest {
            Some(Token::Text(rest)) => at.end - rest.len(),
            _ => at.end,
        };
        match &mut self.high_surrogate {
            Some((_, range)) => range.end = end,
            None => self.para().extend(end),
        }
        rest
    }

    // ── Characters ────────────────────────────────────────────────────────────

    /// Gives up on characters that `next` does not complete.
    fn finish_characters(&mut self, next: &Token<'_>) {
        if !matches!(next, Token::Word { name: "u", .. })
            && let Some((unit, range)) = self.high_surrogate.take()
        {
            self.lone_surrogate(unit, range);
        }
        // The second byte of a character can be one that text has to escape.
        let is_byte = matches!(
            next,
            Token::Text(_) | Token::Hex(_) | Token::Symbol(b'\\' | b'{' | b'}')
        );
        if !is_byte {
            self.finish_partial();
        }
    }

    fn lone_surrogate(&mut self, unit: u16, at: Range) {
        self.report(
            Severity::Warning,
            "lone-surrogate",
            at,
            "half of a surrogate pair",
        );
        self.push_raw(format!("\\u{}?", unit as i16), at);
    }

    fn unicode(&mut self, param: i32, at: Range) {
        self.begin_body();
        self.skip = self.state.fallback_len;
        // Values above 32767 should be written as negative numbers, but some
        // writers do not, and some give whole code points.
        if param > 0xFFFF
            && let Some(c) = u32::try_from(param).ok().and_then(char::from_u32)
        {
            self.flush_high_surrogate();
            self.push_text(c.encode_utf8(&mut [0; 4]), at);
            return;
        }
        let unit = param as u16;
        let pair = self.high_surrogate.take();
        match (pair, unit) {
            (None, 0xD800..=0xDBFF) => self.high_surrogate = Some((unit, at)),
            (Some((high, range)), 0xDC00..=0xDFFF) => {
                let at = Range {
                    start: range.start,
                    end: at.end,
                };
                match char::decode_utf16([high, unit]).next() {
                    Some(Ok(c)) => self.push_text(c.encode_utf8(&mut [0; 4]), at),
                    _ => self.lone_surrogate(high, at),
                }
            }
            (Some((high, range)), _) => {
                self.lone_surrogate(high, range);
                self.unicode(param, at);
            }
            (None, 0xDC00..=0xDFFF) => self.lone_surrogate(unit, at),
            (None, _) => {
                if let Some(c) = char::from_u32(u32::from(unit)) {
                    self.push_text(c.encode_utf8(&mut [0; 4]), at);
                }
            }
        }
    }

    fn flush_high_surrogate(&mut self) {
        if let Some((unit, range)) = self.high_surrogate.take() {
            self.lone_surrogate(unit, range);
        }
    }

    fn current_codepage(&self) -> u16 {
        let font = self.state.chars.font.unwrap_or(self.default_font);
        self.font_uses
            .get(&font)
            .and_then(|f| f.codepage)
            .unwrap_or(self.codepage)
    }

    /// Whether 8-bit text belongs to the body. Spaces do not end the header.
    fn starts_text(&mut self, bytes: &[u8], at: Range) -> bool {
        if self.closed && self.groups.is_empty() {
            self.report_trailing(at);
        }
        if self.in_prolog && self.groups.len() <= 1 && bytes.iter().all(|b| *b == b' ') {
            let (text, range) = self.prolog_space.get_or_insert((String::new(), at));
            text.extend(bytes.iter().map(|b| *b as char));
            range.end = at.end;
            return false;
        }
        self.begin_body();
        true
    }

    fn report_trailing(&mut self, at: Range) {
        self.closed = false;
        // How much of the content is at hand depends on how the input arrives.
        let end = at.start + 1;
        self.report(
            Severity::Warning,
            "trailing-content",
            Range { end, ..at },
            "content after the end of the document",
        );
    }

    fn text_bytes(&mut self, bytes: &[u8], mut at: Range) {
        let mut bytes = bytes;
        if self.closed && self.groups.is_empty() {
            // Files are often padded.
            let is_blank = |b: &u8| matches!(b, b' ' | b'\0' | b'\t' | b'\x1a');
            let blank = bytes.iter().take_while(|b| is_blank(b)).count();
            bytes = &bytes[blank..];
            at.start += blank;
            if bytes.is_empty() {
                return;
            }
        }
        if !self.starts_text(bytes, at) {
            return;
        }
        let mut pos = 0;
        while pos < bytes.len() {
            let start = at.start + pos;
            let ascii = bytes[pos..].iter().take_while(|b| b.is_ascii()).count();
            if ascii > 0
                && self.partial.is_empty()
                && let Ok(text) = std::str::from_utf8(&bytes[pos..pos + ascii])
            {
                let end = start + ascii;
                self.push_text(text, Range { start, end });
                pos += ascii;
            } else {
                let end = start + 1;
                self.byte(bytes[pos], Range { start, end });
                pos += 1;
            }
        }
    }

    /// One byte of 8-bit text.
    fn byte(&mut self, b: u8, at: Range) {
        let cp = self.current_codepage();
        if cp != codepage::UTF8
            && let Some(lead) = self.partial.first().copied()
        {
            self.partial_range.end = at.end;
            let mut text = String::new();
            if codepage::decode_pair(cp, lead, b, &mut text) {
                self.partial.clear();
                self.push_text(&text, self.partial_range);
            } else {
                self.partial.push(b);
                self.finish_partial();
            }
            return;
        }
        if !self.partial.is_empty() && b & 0xC0 != 0x80 {
            self.finish_partial();
        }
        if cp == codepage::UTF8 && b >= 0x80 {
            if self.partial.is_empty() {
                self.partial_range = at;
            }
            self.partial.push(b);
            self.partial_range.end = at.end;
            let bytes = std::mem::take(&mut self.partial);
            match std::str::from_utf8(&bytes) {
                Ok(text) => self.push_text(text, self.partial_range),
                Err(e) => {
                    self.partial = bytes;
                    if e.error_len().is_some() {
                        self.finish_partial();
                    }
                }
            }
            return;
        }
        match codepage::decode(cp, b) {
            Decoded::Char(c) => self.push_text(c.encode_utf8(&mut [0; 4]), at),
            Decoded::Lead => {
                self.partial.push(b);
                self.partial_range = at;
            }
            Decoded::Undefined => {
                self.partial.push(b);
                self.partial_range = at;
                self.finish_partial();
            }
        }
    }

    /// Keeps bytes that were not decoded as they are, with the number of their
    /// font: another font of the same name can have another code page.
    fn finish_partial(&mut self) {
        if self.partial.is_empty() {
            return;
        }
        let at = self.partial_range;
        let bytes = std::mem::take(&mut self.partial);
        let raw: String = bytes.iter().map(|b| format!("\\'{b:02x}")).collect();
        let cp = self.current_codepage();
        self.report(
            Severity::Warning,
            "undecoded-text",
            at,
            format!("no character known for {raw} in code page {cp}"),
        );
        let raw = match self.state.chars.font {
            Some(font) => format!("{{\\f{font}{raw}}}"),
            None => raw,
        };
        self.push_raw(raw, at);
    }

    // ── Content ───────────────────────────────────────────────────────────────

    /// Ends the header, if it has not ended yet.
    fn begin_body(&mut self) {
        if !self.in_prolog {
            return;
        }
        self.in_prolog = false;
        if !self.seen_header {
            self.report(
                Severity::Warning,
                "missing-header",
                Range { start: 0, end: 0 },
                "the document does not start with {\\rtf",
            );
        }
        self.sink.start(
            std::mem::take(&mut self.fonts),
            std::mem::take(&mut self.colors),
            std::mem::take(&mut self.prolog),
        );
        if let Some((text, at)) = self.prolog_space.take() {
            self.push_text(&text, at);
        }
    }

    fn formats(&self) -> Vec<Format> {
        let chars = &self.state.chars;
        let mut out = Vec::new();
        out.extend(chars.lang.map(Format::Lang));
        out.extend(self.font_format().map(Format::Font));
        out.extend(chars.background.map(|(r, g, b)| Format::BgColor(r, g, b)));
        if !chars.props.is_empty() {
            // Writers give the background a second time, for readers that do
            // not know `\cb`.
            let shading = chars.props.get("chcbpat");
            let shading = shading.and_then(|rtf| self.color(word_param(rtf, "chcbpat")?));
            let props = match chars.background.is_some() && shading == Some(chars.background) {
                true => chars.props.render_without(&["chcbpat"]),
                false => chars.props.render(),
            };
            if !props.is_empty() {
                out.push(Format::CharSpan(Arc::from(props)));
            }
        }
        out.extend(chars.color.map(|(r, g, b)| Format::Color(r, g, b)));
        out.extend(chars.size.map(Format::FontSize));
        out.extend(chars.script.clone());
        out.extend(chars.bold.then_some(Format::Bold));
        out.extend(chars.italic.then_some(Format::Italic));
        out.extend(chars.underline.map(Format::Underline));
        out.extend(chars.strike.map(|double| Format::Strikethrough { double }));
        out.extend(chars.hidden.then_some(Format::Hidden));
        out.extend(chars.all_caps.then_some(Format::AllCaps));
        out.extend(chars.small_caps.then_some(Format::SmallCaps));
        out
    }

    /// The color table's entry for the parameter of a control word.
    fn color(&self, param: Option<i32>) -> Option<Option<(u8, u8, u8)>> {
        let index = usize::try_from(param.unwrap_or(0)).ok()?;
        self.color_values.get(index).copied()
    }

    /// The font in force, unless it is the document's default.
    fn font_format(&self) -> Option<FontName> {
        let name = &self.font_uses.get(&self.state.chars.font?)?.name;
        let default = self.font_uses.get(&self.default_font).map(|f| &f.name);
        (Some(name) != default).then(|| name.clone())
    }

    /// Prepares the paragraph for content that character formatting applies to.
    fn sync(&mut self, at: Range) {
        self.begin_body();
        if !self.state.chars.props.is_empty()
            && let Some(group) = self.groups.last_mut()
        {
            group.shown = true;
            group.pending = None;
        }
        if !self.flow().stale {
            return;
        }
        let formats = self.formats();
        let flow = self.flow();
        flow.stale = false;
        let start = flow.para.change.unwrap_or(at.start);
        for field in flow.fields.iter_mut().filter(|f| !f.active) {
            field.active = true;
            flow.para
                .open_field(field.url.clone(), field.field.clone(), start, at.end);
        }
        flow.para.sync(&formats, at.start);
    }

    fn push_text(&mut self, text: &str, at: Range) {
        self.sync(at);
        self.para().text(text, at.start, at.end);
    }

    fn push_raw(&mut self, rtf: String, at: Range) {
        self.begin_body();
        if words::raw_is_formatted(&rtf) {
            self.sync(at);
        }
        self.para().push(Inline::Raw {
            rtf,
            span: Span::new(at.start, at.end),
        });
    }

    fn symbol(&mut self, b: u8, at: Range) {
        if self.closed && self.groups.is_empty() {
            self.report_trailing(at);
        }
        match b {
            b'\\' | b'{' | b'}' if !self.partial.is_empty() => self.byte(b, at),
            b'\\' | b'{' | b'}' => self.push_text((b as char).encode_utf8(&mut [0; 4]), at),
            b'~' => self.push_text("\u{A0}", at),
            b'-' => self.push_text("\u{AD}", at),
            b'_' => self.push_text("\u{2011}", at),
            b'\t' => self.push_text("\t", at),
            b'\r' | b'\n' => self.word("par", None, at),
            // Formula character and index subentry.
            b'|' | b':' => self.push_raw(format!("\\{}", b as char), at),
            _ => {
                self.report(
                    Severity::Info,
                    "unknown-symbol",
                    at,
                    format!("unknown control symbol: \\{}", b.escape_ascii()),
                );
                if b.is_ascii() {
                    self.push_raw(format!("\\{}", b as char), at);
                } else {
                    self.begin_body();
                    self.byte(b, at);
                }
            }
        }
    }

    // ── Control words ─────────────────────────────────────────────────────────

    fn word(&mut self, name: &str, param: Option<i32>, at: Range) {
        // The value of a word that switches something: on unless it says 0.
        let on = param != Some(0);
        let number = param.unwrap_or(0);
        match name {
            "par" => {
                self.begin_body();
                self.end_paragraph(at, ParaEnd::Par);
            }
            "sect" => self.section_break(at),
            "line" => {
                self.sync(at);
                self.para().push(Inline::LineBreak {
                    span: Span::new(at.start, at.end),
                });
            }
            "cell" => {
                self.begin_body();
                self.end_paragraph(at, ParaEnd::Cell);
                self.end_cell(1, at.end);
            }
            "nestcell" => {
                self.begin_body();
                let level = self.table_level(ParaEnd::NestedCell);
                self.end_paragraph(at, ParaEnd::NestedCell);
                self.end_cell(level, at.end);
            }
            "row" => self.end_row(at),
            "nestrow" if self.in_nested_row() => self.end_nested_row(String::new(), at),
            "trowd" => {
                self.begin_body();
                self.state.border = BorderOwner::Row;
                let start = self.pending_start(at);
                let def = &mut self.flow().row_def;
                def.props.clear();
                def.unused = Some((start, at.end));
            }
            "u" => self.unicode(number, at),
            "uc" => self.state.fallback_len = usize::try_from(param.unwrap_or(1)).unwrap_or(1),

            "pard" => {
                self.state.para = ParaProps::default();
                self.state.border = BorderOwner::Para;
            }
            "plain" => {
                self.set_chars(|chars| *chars = Chars::default());
                self.state.border = BorderOwner::Para;
            }

            "b" => self.set_chars(|c| c.bold = on),
            "i" => self.set_chars(|c| c.italic = on),
            "ulnone" => self.set_chars(|c| c.underline = None),
            "strike" => self.set_chars(|c| c.strike = on.then_some(false)),
            "striked" => self.set_chars(|c| c.strike = on.then_some(true)),
            "v" => self.set_chars(|c| c.hidden = on),
            "caps" => self.set_chars(|c| c.all_caps = on),
            "scaps" => self.set_chars(|c| c.small_caps = on),
            "super" => self.set_chars(|c| c.script = on.then_some(Format::Superscript)),
            "sub" => self.set_chars(|c| c.script = on.then_some(Format::Subscript)),
            "nosupersub" => self.set_chars(|c| c.script = None),
            "fs" => {
                let size = u16::try_from(number).ok().filter(|n| *n > 0);
                let known = size.is_some() || param.is_none();
                self.set_chars(|c| c.size = size);
                self.keep_unless(known, name, param, at);
            }
            "lang" => {
                let lang = param.and_then(|n| u16::try_from(n).ok());
                self.drop_associated("alang");
                self.set_chars(|c| c.lang = lang);
                self.keep_unless(lang.is_some() || param.is_none(), name, param, at);
            }
            "f" => {
                let known = self.font_uses.contains_key(&number);
                self.drop_associated("af");
                self.set_chars(|c| c.font = known.then_some(number));
                self.keep_unless(known || number == self.default_font, name, param, at);
            }
            "cf" | "cb" => {
                let color = self.color(param);
                let value = color.flatten();
                self.set_chars(|c| match name {
                    "cf" => c.color = value,
                    _ => c.background = value,
                });
                self.keep_unless(color.is_some() || number == 0, name, param, at);
            }

            "ql" => self.align(Align::Left),
            "qc" => self.align(Align::Center),
            "qr" => self.align(Align::Right),
            "qj" => self.align(Align::Justify),
            "qd" | "qk" | "qt" => {
                self.align(Align::Default);
                self.para_props().set("q", control(name, param));
            }
            "outlinelevel" => {
                let level = u8::try_from(number).ok().filter(|n| *n <= 8);
                self.state.para.level = level.map(|n| n + 1);
                match level {
                    Some(_) => self.para_props().remove(name),
                    None => self.para_props().set(name, control(name, param)),
                }
            }
            "intbl" => self.state.para.in_table = on,
            "itap" => {
                self.state.para.itap = number;
                self.para_props().set(name, control(name, param));
            }
            "ls" => {
                self.state.para.ls = number;
                self.para_props().set(name, control(name, param));
            }
            "ilvl" => {
                self.state.para.ilvl = number.clamp(0, 8) as u8;
                self.para_props().set(name, control(name, param));
            }
            _ => {
                if let Some(c) = words::special_char(name) {
                    self.push_text(c.encode_utf8(&mut [0; 4]), at);
                } else if let Some(kind) = UnderlineKind::from_word(name) {
                    self.set_chars(|c| c.underline = on.then_some(kind));
                } else {
                    self.other_word(name, param, at);
                }
            }
        }
    }

    /// Control words that are kept as they are, by what they apply to.
    fn other_word(&mut self, name: &str, param: Option<i32>, at: Range) {
        let rtf = control(name, param);
        match words::scope(name) {
            Scope::Char => {
                // For these, 0 is a value like any other.
                let zero_is_off = !name.contains("auth") && !name.starts_with("lang");
                self.set_chars(|chars| {
                    let props = Arc::make_mut(&mut chars.props);
                    // The order of properties must not depend on the one that
                    // goes with a background around them.
                    if name == "chcbpat" {
                        props.remove(name);
                    }
                    if param == Some(0) && zero_is_off {
                        props.remove(name);
                    } else {
                        props.set(name, rtf);
                    }
                });
            }
            Scope::CharRun => self.set_chars(|c| {
                let props = Arc::make_mut(&mut c.props);
                match name {
                    // Belongs to the run for a direction, or starts one.
                    "fcs" if props.extend_last(&["ltrch", "rtlch"], name, &rtf) => {}
                    "fcs" => props.resume(&rtf[1..], rtf.clone()),
                    _ => props.resume(name, rtf),
                }
            }),
            Scope::CharBorder => {
                self.state.border = BorderOwner::Chars;
                self.set_chars(|c| Arc::make_mut(&mut c.props).begin(name, rtf));
            }
            Scope::CharRunPart => {
                self.set_chars(|c| Arc::make_mut(&mut c.props).extend(name, rtf));
            }
            Scope::Para => self.para_props().set(name, rtf),
            Scope::ParaArray => self.para_props().begin(&rtf, rtf.clone()),
            Scope::ParaArrayPart => self.para_props().append(name, &rtf),
            Scope::ParaBorder => {
                self.state.border = BorderOwner::Para;
                self.para_props().begin(name, rtf);
            }
            Scope::BorderPart => match self.state.border {
                BorderOwner::Para => self.para_props().extend(name, rtf),
                BorderOwner::Chars => {
                    self.set_chars(|c| Arc::make_mut(&mut c.props).extend(name, rtf));
                }
                BorderOwner::Row => self.row_prop(&rtf, at),
                BorderOwner::Page => self.document_prop(rtf, at),
            },
            Scope::TabKind => self.para_props().push_prefix(&rtf),
            Scope::Tab => self.para_props().set_prefixed(&rtf, &rtf),
            Scope::Row => self.row_prop(&rtf, at),
            Scope::RowBorder => {
                self.state.border = BorderOwner::Row;
                self.row_prop(&rtf, at);
            }
            Scope::Generated | Scope::Mark => self.push_raw(rtf, at),
            Scope::Document => {
                if self.in_prolog {
                    self.prolog_word(name, param, at);
                }
                self.document_prop(rtf, at);
            }
            Scope::PageBorder => {
                self.state.border = BorderOwner::Page;
                self.document_prop(rtf, at);
            }
            Scope::Unknown => {
                self.report(
                    Severity::Info,
                    "unknown-control-word",
                    at,
                    format!("unknown control word: \\{name}"),
                );
                self.unknown_word(name, rtf, at);
            }
        }
    }

    fn document_prop(&mut self, rtf: String, at: Range) {
        match self.in_prolog {
            true => self.add_to_prolog(&rtf),
            false => self.push_raw(rtf, at),
        }
    }

    /// Whatever an unknown word means, a group limits it. So in a group it is
    /// kept like a character property, which puts a group around the text.
    fn unknown_word(&mut self, name: &str, rtf: String, at: Range) {
        let has_room = self.state.chars.props.len() < SEARCH_LIMIT;
        match self.groups.last_mut() {
            Some(group) if has_room && matches!(group.kind, GroupKind::Normal) => {
                let (pending, range) = group.pending.get_or_insert((String::new(), at));
                pending.push_str(&rtf);
                range.end = at.end;
                self.set_chars(|c| Arc::make_mut(&mut c.props).set(name, rtf));
            }
            _ if self.in_prolog => self.add_to_prolog(&rtf),
            _ => {
                self.para().close_formats();
                self.flow().stale = true;
                self.push_raw(rtf, at);
            }
        }
    }

    /// Takes `name` out of the current run's associated properties, which the
    /// property it is the counterpart of replaces.
    fn drop_associated(&mut self, name: &str) {
        if self.state.chars.props.is_in(RUNS) {
            self.set_chars(|c| Arc::make_mut(&mut c.props).retract(name));
        }
    }

    fn prolog_word(&mut self, name: &str, param: Option<i32>, at: Range) {
        if name == "deff" {
            self.default_font = param.unwrap_or(0);
        }
        if let Some(cp) = codepage::from_header_word(name, param) {
            self.codepage = cp;
            self.check_codepage(cp, at);
        }
    }

    fn check_codepage(&mut self, cp: u16, at: Range) {
        if !codepage::is_supported(cp) {
            self.report(
                Severity::Warning,
                "unknown-codepage",
                at,
                format!("code page {cp} is not supported, keeping its text as bytes"),
            );
        }
    }

    fn add_to_prolog(&mut self, rtf: &str) {
        self.prolog.push_str(rtf);
        self.prolog_space = None;
        let para = self.para();
        para.start = None;
        para.change = None;
    }

    fn set_chars(&mut self, change: impl FnOnce(&mut Chars)) {
        change(&mut self.state.chars);
        self.flow().stale = true;
    }

    /// Keeps a character property that refers to nothing.
    fn keep_unless(&mut self, known: bool, name: &str, param: Option<i32>, at: Range) {
        if !known {
            self.report(
                Severity::Warning,
                "bad-reference",
                at,
                format!("{} has no meaning in this document", control(name, param)),
            );
        }
        // Do not copy shared properties for nothing.
        if !known || !self.state.chars.props.is_empty() {
            self.set_chars(|c| {
                let props = Arc::make_mut(&mut c.props);
                if known {
                    props.remove(name);
                } else {
                    props.set(name, control(name, param));
                }
            });
        }
    }

    fn para_props(&mut self) -> &mut Props {
        Arc::make_mut(&mut self.state.para.props)
    }

    fn align(&mut self, align: Align) {
        self.state.para.align = align;
        self.para_props().remove("q");
    }

    fn row_prop(&mut self, rtf: &str, at: Range) {
        self.begin_body();
        let start = self.pending_start(at);
        let def = &mut self.flow().row_def;
        match &mut def.unused {
            Some((_, end)) => *end = at.end,
            None => {
                def.props.clear();
                def.unused = Some((start, at.end));
            }
        }
        def.props.push_str(rtf);
    }

    // ── Paragraphs ────────────────────────────────────────────────────────────

    /// Where a construct starts whose first token is at `at`.
    fn pending_start(&mut self, at: Range) -> usize {
        self.para().change.unwrap_or(at.start)
    }

    fn marker(&self) -> Option<Marker> {
        let para = &self.state.para;
        if para.ls != 0 {
            // Files for old readers describe the numbering both ways.
            let ordered = self.list_tables.is_ordered(para.ls, para.ilvl);
            return Some(Marker {
                level: para.ilvl,
                ordered: ordered.or(para.pn.map(|pn| pn.ordered)).unwrap_or(false),
                ls: Some(para.ls),
                continues: false,
            });
        }
        para.pn.map(|pn| Marker {
            level: pn.level.max(para.ilvl),
            ..pn
        })
    }

    /// How many tables the current paragraph is in, if it ends by `how`.
    fn table_level(&mut self, how: ParaEnd) -> usize {
        let open = self.flow().rows.len();
        let para = &self.state.para;
        let itap = usize::try_from(para.itap).unwrap_or(0);
        match how {
            ParaEnd::Cell => 1,
            ParaEnd::NestedCell if itap < 2 => open.max(2),
            ParaEnd::NestedCell => itap.min(MAX_TABLES),
            ParaEnd::Par | ParaEnd::Cut if para.in_table => itap.clamp(1, MAX_TABLES),
            ParaEnd::Cut => open.min(1),
            ParaEnd::Par => 0,
        }
    }

    /// Finishes the current paragraph and puts it where it belongs.
    fn end_paragraph(&mut self, at: Range, how: ParaEnd) {
        let marker = self.marker();
        let align = self.state.para.align;
        let level = self.state.para.level;
        let tables = self.table_level(how);
        // The place in the tree says so already.
        let is_implied = tables > 0 && usize::try_from(self.state.para.itap) == Ok(tables);
        let own_props = match is_implied {
            true => self.state.para.props.render_without(&["itap"]),
            false => self.state.para.props.render(),
        };

        let flow = self.flow();
        if tables == 0
            && flow.rows.is_empty()
            && let Some((start, end)) = flow.row_def.unused.take()
        {
            // The definition of a row that never came.
            flow.para.push_first(Inline::Raw {
                rtf: format!("\\trowd{}", flow.row_def.props),
                span: Span::new(start, end),
            });
        }
        let inlines = flow.para.finish();
        let start = flow.para.start.unwrap_or(at.start).min(at.start);
        let end = match how {
            ParaEnd::Cut => flow.para.end().max(start + 1),
            ParaEnd::Par | ParaEnd::Cell | ParaEnd::NestedCell => at.end,
        };
        let mut para_props = std::mem::take(&mut flow.para.marker_text);
        para_props.push_str(&own_props);
        flow.para = Para::default();
        flow.stale = true;
        let mut cut_field = false;
        for field in &mut flow.fields {
            field.active = false;
            cut_field |= field.url.is_none();
        }
        flow.fields.retain(|f| f.url.is_some());
        if cut_field {
            self.report(
                Severity::Info,
                "split-field",
                at,
                "only the first paragraph of the field's result is kept as part of the field",
            );
        }

        let is_plain = align == Align::Default && level.is_none() && para_props.is_empty();
        if matches!(how, ParaEnd::Cell | ParaEnd::NestedCell) && inlines.is_empty() && is_plain {
            let row = self.open_row(tables, start);
            row.cell_start.get_or_insert(start);
            // A cell without content, rather than one with an empty paragraph,
            // or the paragraph that RTF needs to end a cell after a table.
            if row.cell.is_empty() || row.table.is_some() {
                return;
            }
        }
        let span = Span::new(start, end);
        let block = match level {
            Some(level) => Block::Heading {
                level,
                inlines,
                align,
                para_props,
                span,
            },
            None => Block::Paragraph {
                inlines,
                align,
                para_props,
                span,
            },
        };
        if tables > 0 {
            let row = self.open_row(tables, start);
            row.cell_start.get_or_insert(start);
            row.close_table();
            row.cell_lists.place(marker, start, end, &mut row.cell);
            row.cell.block(block);
        } else {
            self.push_block(block, marker);
        }
    }

    /// Adds a block to the flow, outside of any table.
    fn push_block(&mut self, block: Block, marker: Option<Marker>) {
        self.finish_row(block.span().start);
        let (mut flow, out) = self.output();
        flow.close_table(out);
        let span = block.span();
        flow.lists.place(marker, span.start, span.end, out);
        out.block(block);
    }

    /// The current flow's bookkeeping, and where its blocks go.
    fn output(&mut self) -> (FlowParts<'_>, &mut dyn Sink) {
        let is_body = self.flows.len() == 1;
        let last = self.flows.len() - 1;
        let flow = &mut self.flows[last];
        let parts = FlowParts {
            lists: &mut flow.lists,
            in_table: &mut flow.in_table,
            table_end: &mut flow.table_end,
        };
        let out: &mut dyn Sink = if is_body {
            &mut self.sink
        } else {
            &mut flow.tree
        };
        (parts, out)
    }

    fn section_break(&mut self, at: Range) {
        self.begin_body();
        if !self.flow().rows.is_empty() {
            self.push_raw("\\sect".to_string(), at);
            return;
        }
        if self.para().has_visible() {
            self.end_paragraph(at, ParaEnd::Par);
        } else {
            self.push_pending_raws();
        }
        let raw = Block::Raw {
            rtf: "\\sect".to_string(),
            span: Span::new(at.start, at.end),
        };
        self.push_block(raw, None);
        self.flow().para = Para::default();
        self.flow().stale = true;
    }

    /// Turns raw content that no paragraph followed into blocks.
    fn push_pending_raws(&mut self) {
        for inline in self.para().finish() {
            if let Inline::Raw { rtf, span } = inline {
                self.push_block(Block::Raw { rtf, span }, None);
            }
        }
    }

    /// Finishes the last paragraph, row, table and lists of the current flow.
    fn finish_flow(&mut self, at: Range) {
        if self.para().has_visible() {
            self.end_paragraph(at, ParaEnd::Cut);
        }
        self.finish_row(at.start);
        self.push_pending_raws();
        if let Some((start, end)) = self.flow().row_def.unused.take() {
            let raw = Block::Raw {
                rtf: format!("\\trowd{}", self.flow().row_def.props),
                span: Span::new(start, end),
            };
            self.push_block(raw, None);
        }
        let (mut flow, out) = self.output();
        flow.close_table(out);
        flow.lists.close_all(out);
        self.flow().para = Para::default();
        self.flow().stale = true;
    }

    // ── Tables ────────────────────────────────────────────────────────────────

    /// The row at nesting level `level`, from 1, with none open inside of it.
    fn open_row(&mut self, level: usize, start: usize) -> &mut Row {
        self.close_nested_rows(level, start);
        let rows = &mut self.flow().rows;
        while rows.len() < level {
            if let Some(outer) = rows.last_mut() {
                outer.cell_start.get_or_insert(start);
            }
            rows.push(Row {
                start,
                ..Row::default()
            });
        }
        &mut rows[level - 1]
    }

    fn end_cell(&mut self, level: usize, end: usize) {
        let row = self.open_row(level, end);
        row.close_table();
        let mut cell = std::mem::take(&mut row.cell);
        std::mem::take(&mut row.cell_lists).close_all(&mut cell);
        let start = row.cell_start.take().unwrap_or(end);
        row.cells.push(TableCell {
            blocks: cell.finish(),
            span: Span::new(start, end),
        });
    }

    fn end_row(&mut self, at: Range) {
        self.begin_body();
        if self.para().has_visible() {
            if self.flow().rows.is_empty() {
                self.open_row(1, at.start);
            }
            self.end_paragraph(at, ParaEnd::Cut);
        }
        let start = self.pending_start(at);
        self.open_row(1, start);
        self.close_row(at, String::new());
        self.drop_empty_paragraph();
    }

    /// Whether what was read last can end a row of a nested table.
    fn in_nested_row(&mut self) -> bool {
        self.flow().rows.len() > 1
            || self.table_level(ParaEnd::Cut) > 1 && self.para().has_visible()
    }

    /// Ends the innermost row, which is in a nested table.
    fn end_nested_row(&mut self, props: String, at: Range) {
        if self.para().has_visible() {
            self.end_paragraph(at, ParaEnd::Cut);
        }
        if self.flow().rows.len() > 1 {
            self.close_row(at, props);
            self.drop_empty_paragraph();
        }
    }

    /// Raw content waits for the next paragraph; anything else after the last
    /// cell of a row is part of the row.
    fn drop_empty_paragraph(&mut self) {
        if self.para().is_empty() {
            self.flow().para = Para::default();
        }
    }

    /// Ends the rows inside of a cell at nesting level `level`.
    fn close_nested_rows(&mut self, level: usize, end: usize) {
        while self.flow().rows.len() > level {
            let at = Range { start: end, end };
            self.report(
                Severity::Warning,
                "unfinished-row",
                at,
                "table row is not ended by \\row or \\nestrow",
            );
            self.close_row(at, String::new());
        }
    }

    /// Ends a row that `\row` does not end.
    fn finish_row(&mut self, end: usize) {
        self.close_nested_rows(0, end);
    }

    /// Ends the innermost row. `nested_props` is its definition if it is in a
    /// nested table.
    fn close_row(&mut self, at: Range, nested_props: String) {
        let level = self.flow().rows.len();
        let has_rest = |row: &Row| row.cell_start.is_some();
        if self.flow().rows.last().is_some_and(has_rest) {
            self.report(
                Severity::Warning,
                "unfinished-cell",
                at,
                "table cell is not ended by \\cell",
            );
            self.end_cell(level, at.start);
        }
        let flow = self.flow();
        let Some(row) = flow.rows.pop() else {
            return;
        };
        let mut start = row.start;
        let mut props = nested_props;
        if flow.rows.is_empty() {
            let def = &mut flow.row_def;
            start = def.unused.take().map_or(start, |(s, _)| s.min(start));
            props = def.props.clone();
        }
        if props.is_empty() && !row.cells.is_empty() {
            props = default_row_props(row.cells.len());
            self.report(
                Severity::Info,
                "undefined-row",
                at,
                "table row has no definition, using default cell widths",
            );
        }
        let end = at.end.max(start + 1);
        let row = TableRow {
            cells: row.cells,
            props,
            span: Span::new(start, end),
        };
        if let Some(outer) = self.flow().rows.last_mut() {
            if outer.table.replace(end).is_none() {
                outer.cell_lists.close_all(&mut outer.cell);
                outer.cell.start_table(start);
            }
            outer.cell.row(row);
            return;
        }
        let (flow, out) = self.output();
        if !std::mem::replace(flow.in_table, true) {
            flow.lists.close_all(out);
            out.start_table(start);
        }
        *flow.table_end = end;
        out.row(row);
    }

    // ── Groups ────────────────────────────────────────────────────────────────

    fn push_group(&mut self, start: usize, kind: GroupKind) {
        self.groups.push(Group {
            saved: self.state.clone(),
            start,
            kind,
            pending: None,
            shown: false,
        });
    }

    fn begin_capture(&mut self, opened: &Opened, purpose: Purpose) {
        let mut raw = RawBuf::default();
        raw.push(Token::Open, b"{");
        if opened.ignorable {
            raw.push(Token::Symbol(b'*'), b"\\*");
        }
        let outer = self.state.fallback_len;
        self.capture = Some(Capture {
            purpose,
            raw,
            depth: 1,
            start: opened.start,
            fallback_len: (outer != 1).then_some(outer),
        });
    }

    /// Opens a group that starts with something other than a control word.
    fn open_group_without_word(&mut self, opened: &Opened) {
        let purpose = match self.groups.last().map(|g| &g.kind) {
            Some(GroupKind::Field(Some(_))) => Purpose::FieldPart,
            Some(GroupKind::Shape(_) | GroupKind::ShapeInstruction) => Purpose::ShapePart,
            Some(GroupKind::Alternatives { .. }) => Purpose::AnsiAlternative,
            _ if opened.ignorable => {
                self.begin_body();
                Purpose::Inline
            }
            _ => {
                self.push_group(opened.start, GroupKind::Normal);
                return;
            }
        };
        self.begin_capture(opened, purpose);
    }

    /// Opens a group that starts with control word `name`, at `at`. Returns
    /// whether the word itself is dealt with.
    fn open_group(&mut self, opened: &Opened, name: &str, at: Range) -> bool {
        let special = match self.groups.last().map(|g| &g.kind) {
            Some(GroupKind::Field(Some(_))) => {
                if name == "fldrslt" {
                    self.start_field_result(at);
                    self.push_group(opened.start, GroupKind::FieldResult);
                    return true;
                }
                Some(Purpose::FieldPart)
            }
            Some(GroupKind::Shape(_)) if name == "shpinst" => {
                self.push_group(opened.start, GroupKind::ShapeInstruction);
                return true;
            }
            Some(GroupKind::Shape(_) | GroupKind::ShapeInstruction) => match name {
                "shptxt" => {
                    self.push_flow(opened.start, GroupKind::ShapeText);
                    return true;
                }
                "shprslt" => Some(Purpose::ShapeFallback),
                "sp" => Some(Purpose::ShapeProperty),
                _ => Some(Purpose::ShapePart),
            },
            Some(GroupKind::Alternatives { .. }) if name != "ud" => Some(Purpose::AnsiAlternative),
            _ => None,
        };
        if let Some(purpose) = special {
            self.begin_capture(opened, purpose);
            return false;
        }

        let starts_document =
            name == "rtf" && !self.seen_header && self.in_prolog && self.groups.is_empty();
        if starts_document {
            self.seen_header = true;
            self.push_group(opened.start, GroupKind::Document);
            let para = self.para();
            para.start = None;
            para.change = None;
            return true;
        }
        let purpose = match name {
            "field" if self.flow().fields.len() < MAX_FIELDS => {
                self.begin_body();
                self.push_group(opened.start, GroupKind::Field(Some(RawBuf::default())));
                return true;
            }
            "footnote" if self.flows.len() < MAX_FLOWS => {
                self.begin_body();
                self.push_flow(opened.start, GroupKind::Note { endnote: false });
                return true;
            }
            "shp" if self.flows.len() < MAX_FLOWS => {
                self.begin_body();
                self.push_group(opened.start, GroupKind::Shape(Box::default()));
                return true;
            }
            "upr" => {
                let kind = GroupKind::Alternatives {
                    ansi: String::new(),
                    has_unicode: false,
                };
                self.push_group(opened.start, kind);
                return true;
            }
            "ud" => {
                if let Some(Group {
                    kind: GroupKind::Alternatives { has_unicode, .. },
                    ..
                }) = self.groups.last_mut()
                {
                    *has_unicode = true;
                }
                self.push_group(opened.start, GroupKind::Normal);
                return true;
            }
            "fldrslt" | "shptxt" => {
                self.push_group(opened.start, GroupKind::Normal);
                return true;
            }
            "field" | "footnote" | "shp" => {
                self.report(
                    Severity::Warning,
                    "deep-nesting",
                    at,
                    format!("{{\\{name}}} is nested too deeply, keeping its source"),
                );
                Purpose::Inline
            }
            "nesttableprops" => {
                self.begin_body();
                Purpose::NestedRow
            }
            "listtext" | "pntext" => Purpose::MarkerText,
            "pn" => Purpose::Numbering,
            "fonttbl" if self.in_prolog => Purpose::FontTable,
            "colortbl" if self.in_prolog => Purpose::ColorTable,
            _ if self.in_prolog && words::belongs_to_prolog(name, opened.ignorable) => {
                Purpose::Prolog
            }
            _ if opened.ignorable || words::is_destination(name) => {
                if matches!(name, "fonttbl" | "colortbl") {
                    self.report(
                        Severity::Warning,
                        "late-table",
                        at,
                        format!("{{\\{name}}} after the header has no effect"),
                    );
                }
                self.begin_body();
                Purpose::Inline
            }
            _ => {
                self.push_group(opened.start, GroupKind::Normal);
                return false;
            }
        };
        self.begin_capture(opened, purpose);
        false
    }

    fn push_flow(&mut self, start: usize, kind: GroupKind) {
        // The specification exempts notes from inheriting formatting.
        let inherits = !matches!(kind, GroupKind::Note { .. });
        self.push_group(start, kind);
        if !inherits {
            self.state.chars = Chars::default();
        }
        self.state.para = ParaProps::default();
        self.state.border = BorderOwner::Para;
        self.flows.push(Flow {
            stale: true,
            ..Flow::default()
        });
    }

    /// The source of the field whose instruction is being read.
    fn field_source(&mut self) -> Option<&mut RawBuf> {
        match self.groups.last_mut().map(|g| &mut g.kind) {
            Some(GroupKind::Field(source)) => source.as_mut(),
            _ => None,
        }
    }

    /// The shape whose properties are being read.
    fn shape_source(&mut self) -> Option<&mut Shape> {
        let last = self.groups.len().checked_sub(1)?;
        let index = match self.groups[last].kind {
            GroupKind::Shape(_) => last,
            GroupKind::ShapeInstruction => last.checked_sub(1)?,
            _ => return None,
        };
        match &mut self.groups[index].kind {
            GroupKind::Shape(shape) => Some(shape),
            _ => None,
        }
    }

    /// Handles tokens directly in groups that hold something else than text.
    fn group_token(&mut self, token: Token<'_>, source: &[u8]) -> bool {
        if let Token::Word { name: "ftnalt", .. } = token
            && let Some(Group {
                kind: GroupKind::Note { endnote },
                ..
            }) = self.groups.last_mut()
        {
            *endnote = true;
            return true;
        }
        if let Some(field) = self.field_source() {
            field.push(token, source);
            return true;
        }
        if let Some(shape) = self.shape_source() {
            match token {
                Token::Word { name, param } => shape.word(name, param),
                _ => shape.props.push(token, source),
            }
            return true;
        }
        if let Some(Group {
            kind: GroupKind::Alternatives { ansi, .. },
            ..
        }) = self.groups.last_mut()
        {
            let mut raw = RawBuf::default();
            raw.push(token, source);
            // A group each keeps the pieces apart.
            if !raw.rtf.trim().is_empty() {
                ansi.push('{');
                ansi.push_str(&raw.rtf);
                ansi.push('}');
            }
            return true;
        }
        false
    }

    fn start_field_result(&mut self, at: Range) {
        let Some(group) = self.groups.last_mut() else {
            return;
        };
        let start = group.start;
        let GroupKind::Field(source) = &mut group.kind else {
            return;
        };
        let Some(source) = source.take() else {
            return;
        };
        let mut field = source.rtf;
        let url = tables::hyperlink(&field, self.codepage).map(|link| link.url);
        if let Some(url) = &url
            && field == tables::hyperlink_rtf(url, None)
        {
            field.clear();
        }
        let flow = self.flow();
        // Links around this one that a paragraph end interrupted.
        for outer in flow.fields.iter_mut().filter(|f| !f.active) {
            outer.active = true;
            flow.para
                .open_field(outer.url.clone(), outer.field.clone(), start, at.end);
        }
        flow.para
            .open_field(url.clone(), field.clone(), start, at.end);
        flow.fields.push(OpenField {
            start,
            url,
            field,
            active: true,
        });
        flow.stale = true;
    }

    fn close_group(&mut self, at: Range) {
        let Some(group) = self.groups.pop() else {
            self.report(
                Severity::Warning,
                "unmatched-brace",
                at,
                "closing brace without an opening one",
            );
            self.closed = false;
            self.push_text("}", at);
            return;
        };
        if group.shown
            && let Some(outer) = self.groups.last_mut()
        {
            outer.shown = true;
            outer.pending = None;
        }
        let span = Span::new(group.start, at.end);
        let here = Range {
            start: group.start,
            end: at.end,
        };
        match group.kind {
            GroupKind::Normal => {
                if let Some((words, range)) = group.pending {
                    self.document_prop(format!("{{{words}}}"), range);
                }
                self.check_lost_props(&group.saved, at);
                self.state = group.saved;
            }
            GroupKind::Document => {
                self.begin_body();
                self.finish_flow(at);
                self.state = group.saved;
                self.closed = true;
            }
            GroupKind::Field(None) => {
                self.state = group.saved;
                let flow = self.flow();
                // It is not open any more if a paragraph ended in it.
                if let Some(field) = flow.fields.pop_if(|f| f.start == group.start)
                    && field.active
                {
                    flow.para.close_field(at.end);
                }
                flow.stale = true;
                return;
            }
            GroupKind::Field(source) => {
                self.groups.push(Group {
                    saved: group.saved,
                    start: group.start,
                    kind: GroupKind::Field(source),
                    pending: None,
                    shown: false,
                });
                self.start_field_result(at);
                self.close_group(at);
                return;
            }
            GroupKind::FieldResult | GroupKind::ShapeInstruction => self.state = group.saved,
            GroupKind::Note { endnote } => {
                self.finish_flow(at);
                let content = self.pop_flow();
                self.state = group.saved;
                self.sync(here);
                self.para().push(Inline::Footnote {
                    endnote,
                    content,
                    span,
                });
                return;
            }
            GroupKind::ShapeText => {
                self.finish_flow(at);
                let text = self.pop_flow();
                self.state = group.saved;
                if let Some(shape) = self.shape_source() {
                    shape.text.extend(text);
                }
            }
            GroupKind::Shape(shape) => {
                self.state = group.saved;
                self.sync(here);
                self.para().push(Inline::Shape {
                    x: shape.left,
                    y: shape.top,
                    width: shape.right - shape.left,
                    height: shape.bottom - shape.top,
                    z_order: shape.z_order,
                    shape_props: shape.props.rtf,
                    named_props: shape.named_props,
                    text: shape.text,
                    fallback_raw: shape.fallback,
                    span,
                });
                return;
            }
            GroupKind::Alternatives { ansi, has_unicode } => {
                self.state = group.saved;
                if !has_unicode && !ansi.is_empty() {
                    self.push_raw(format!("{{\\upr{ansi}}}"), here);
                    return;
                }
            }
        }
        let flow = self.flow();
        flow.stale = true;
        flow.para.brace_closed(at.end);
    }

    fn pop_flow(&mut self) -> Vec<Block> {
        match self.flows.pop() {
            Some(flow) => flow.tree.finish(),
            None => Vec::new(),
        }
    }

    /// Paragraph properties set in a group end with it, which leaves a paragraph
    /// that goes on after it without them.
    fn check_lost_props(&mut self, saved: &State, at: Range) {
        let para = &self.state.para;
        let changed = para.align != saved.para.align
            || para.level != saved.para.level
            || !Arc::ptr_eq(&para.props, &saved.para.props) && para.props != saved.para.props;
        if changed && self.para().has_visible() {
            self.report(
                Severity::Warning,
                "lost-paragraph-properties",
                at,
                "paragraph properties set in a group that ends before the paragraph does",
            );
        }
    }

    // ── Groups read verbatim ──────────────────────────────────────────────────

    fn capture_token(&mut self, token: Token<'_>, source: &[u8], at: Range) {
        let Some(capture) = &mut self.capture else {
            return;
        };
        match token {
            Token::Open => capture.depth += 1,
            Token::Close => capture.depth -= 1,
            Token::Word { name: "uc", .. } => capture.fallback_len = None,
            Token::Word { name: "u", .. } => {
                if let Some(n) = capture.fallback_len {
                    capture.raw.push_word("uc", i32::try_from(n).ok());
                }
            }
            _ => {}
        }
        capture.raw.push(token, source);
        if capture.depth == 0
            && let Some(capture) = self.capture.take()
        {
            let at = Range {
                start: capture.start,
                end: at.end,
            };
            self.finish_capture(capture.purpose, capture.raw.rtf, at);
        }
    }

    fn finish_capture(&mut self, purpose: Purpose, rtf: String, at: Range) {
        match purpose {
            // The specification has readers that know nested tables ignore it;
            // the writer puts it back.
            Purpose::Inline if tables::is_cell_separator(&rtf) => self.drop_empty_paragraph(),
            Purpose::Inline => self.push_raw(rtf, at),
            Purpose::NestedRow => match tables::nested_row_props(&rtf) {
                Some(props) if self.in_nested_row() => self.end_nested_row(props, at),
                _ => self.push_raw(rtf, at),
            },
            Purpose::Prolog => {
                match words::group_name(&rtf) {
                    "info" if !tables::parse_info(&rtf, self.codepage).1 => self.report(
                        Severity::Warning,
                        "undecoded-text",
                        at,
                        "document information has text that is not in the document's code page",
                    ),
                    "listtable" => self.list_tables.read_lists(&rtf),
                    "listoverridetable" => self.list_tables.read_overrides(&rtf),
                    _ => {}
                }
                self.add_to_prolog(&rtf);
            }
            Purpose::FontTable => {
                self.add_to_prolog("");
                self.add_fonts(&rtf, at);
            }
            Purpose::ColorTable => {
                self.add_to_prolog("");
                let colors = tables::parse_color_table(&rtf);
                self.color_values.extend(colors.iter().map(|c| c.rgb));
                self.colors.extend(colors);
            }
            Purpose::Numbering => {
                self.state.para.pn = tables::parse_pn(&rtf).map(|pn| Marker {
                    level: pn.level,
                    ordered: pn.ordered,
                    ls: None,
                    continues: pn.continues,
                });
                self.para_props().set("pn", rtf);
            }
            Purpose::MarkerText => {
                self.begin_body();
                self.para().marker_text.push_str(&rtf);
            }
            Purpose::FieldPart => {
                if let Some(field) = self.field_source() {
                    field.push_group(&rtf);
                }
            }
            Purpose::ShapeProperty => {
                if let Some(shape) = self.shape_source() {
                    match tables::parse_shape_property(&rtf) {
                        Some(property) => shape.named_props.push(property),
                        None => shape.props.push_group(&rtf),
                    }
                }
            }
            Purpose::ShapePart => {
                if let Some(shape) = self.shape_source() {
                    shape.props.push_group(&rtf);
                }
            }
            Purpose::ShapeFallback => {
                let content = rtf.strip_prefix('{').and_then(|r| r.strip_suffix('}'));
                let content = tables::after_word(content.unwrap_or(&rtf)).to_string();
                if let Some(shape) = self.shape_source() {
                    shape.fallback.push_str(&content);
                }
            }
            Purpose::AnsiAlternative => {
                if let Some(Group {
                    kind: GroupKind::Alternatives { ansi, .. },
                    ..
                }) = self.groups.last_mut()
                {
                    ansi.push_str(&rtf);
                }
            }
        }
    }

    fn add_fonts(&mut self, rtf: &str, at: Range) {
        let (fonts, incomplete) = tables::parse_font_table(rtf, self.codepage);
        if fonts.iter().any(|f| !f.raw_name.is_empty()) {
            self.report(
                Severity::Warning,
                "undecoded-text",
                at,
                "font name that is not in the font's code page",
            );
        }
        if incomplete {
            self.report(
                Severity::Warning,
                "bad-font",
                at,
                "font table entry without a font number",
            );
        }
        for font in &fonts {
            // A number declared twice means its last entry.
            let codepage = tables::font_codepage(&font.props);
            if let Some(cp) = codepage {
                self.check_codepage(cp, at);
            }
            let name = Arc::from(font.name.as_str());
            self.font_uses
                .insert(font.index, FontUse { name, codepage });
        }
        self.fonts.extend(fonts);
    }
}

struct FlowParts<'a> {
    lists: &'a mut Lists,
    in_table: &'a mut bool,
    table_end: &'a mut usize,
}

impl FlowParts<'_> {
    fn close_table(&mut self, out: &mut dyn Sink) {
        if std::mem::take(self.in_table) {
            out.end_table(*self.table_end);
        }
    }
}

impl Shape {
    fn word(&mut self, name: &str, param: Option<i32>) {
        let value = i64::from(param.unwrap_or(0));
        match name {
            "shpleft" => self.left = value,
            "shptop" => self.top = value,
            "shpright" => self.right = value,
            "shpbottom" => self.bottom = value,
            "shpz" => self.z_order = value,
            _ => self.props.push_word(name, param),
        }
    }
}

/// Tokenizes input that arrives in chunks and runs a [`Machine`] on it.
///
/// Holds the bytes of at most one unfinished token.
pub(crate) struct Feeder<S> {
    machine: Machine<S>,
    buf: Vec<u8>,
    /// Offset of `buf` in the input.
    base: usize,
}

impl<S: Sink> Feeder<S> {
    pub(crate) fn new(sink: S) -> Self {
        Feeder {
            machine: Machine::new(sink),
            buf: Vec::new(),
            base: 0,
        }
    }

    /// `each` is called whenever the sink may have received something.
    pub(crate) fn feed(&mut self, chunk: &[u8], mut each: impl FnMut(&mut S)) {
        self.buf.extend_from_slice(chunk);
        self.run(false, &mut each);
    }

    pub(crate) fn finish(mut self, mut each: impl FnMut(&mut S)) -> (S, Vec<Diagnostic>, usize) {
        self.run(true, &mut each);
        let end = self.base;
        self.machine.finish(end);
        each(&mut self.machine.sink);
        let (sink, diagnostics) = self.machine.into_parts();
        (sink, diagnostics, end)
    }

    pub(crate) fn diagnostics(&self) -> &[Diagnostic] {
        self.machine.diagnostics()
    }

    fn run(&mut self, eof: bool, each: &mut impl FnMut(&mut S)) {
        let mut pos = 0;
        while let Some((token, end)) = next_token(&self.buf, pos, eof) {
            self.machine
                .step(token, &self.buf[pos..end], self.base + pos);
            each(&mut self.machine.sink);
            pos = end;
        }
        if pos > 0 {
            self.buf.drain(..pos);
            self.base += pos;
        }
    }
}
