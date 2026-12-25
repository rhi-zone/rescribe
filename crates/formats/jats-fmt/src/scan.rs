//! The parser: a state machine over the input bytes, shared by the readers.
//!
//! [`Scanner::step`] consumes one token and reports what it means to a [`Sink`]. It never looks
//! further than the end of that token, and remembers how far it has scanned, so input that arrives
//! in pieces is not scanned again from the start of the token.
//!
//! Recovery from malformed XML: markup that can't be a tag is text, an end tag closes the elements
//! left open inside the one it names, and an end tag that names no open element is kept raw. Each
//! case is diagnosed.
//!
//! Positions are in the text given to `step`. For UTF-16 that is a conversion of the input, and
//! [`Scanner::span`] converts back.

use std::borrow::Cow;
use std::collections::HashMap;

use rescribe_format_api::{Diagnostic, Severity, Span};
use xml_entities::DtdEntities;

use crate::ast::{AttrPart, AttrValue, Attribute};
use crate::attlist::{self, Declarations};
use crate::encoding::{Encoding, SourceMap, Utf16, normalize_line_ends};
use crate::entities::{Entities, Unresolved, is_reference_byte};
use crate::events::Attributes;
use crate::names::{SPACE, is_char, is_name, replace_invalid};

/// Receives the document as it is recognized. Offsets are into the whole input.
pub(crate) trait Sink<'a> {
    fn declaration(
        &mut self,
        version: Cow<'a, str>,
        encoding: Option<Cow<'a, str>>,
        standalone: Option<Cow<'a, str>>,
        span: Span,
    );
    fn start(&mut self, name: Cow<'a, str>, attrs: Attributes<'a>, start: usize);
    fn empty(&mut self, name: Cow<'a, str>, attrs: Attributes<'a>, span: Span);
    fn end(&mut self, name: Cow<'a, str>, end: usize);
    fn instruction(&mut self, target: Cow<'a, str>, data: Cow<'a, str>, span: Span);
    fn text(&mut self, text: Cow<'a, str>, span: Span);
    fn cdata(&mut self, text: Cow<'a, str>, span: Span);
    fn comment(&mut self, text: Cow<'a, str>, span: Span);
    fn doctype(&mut self, content: Cow<'a, str>, span: Span);
    fn entity_ref(&mut self, name: Cow<'a, str>, span: Span);
    /// Malformed markup that can't be told as anything else.
    fn raw(&mut self, xml: Cow<'a, str>, span: Span);
}

/// Character data not yet reported: more may follow, through references and malformed markup.
enum Pending {
    None,
    /// An uninterrupted range of the buffer.
    Raw {
        start: usize,
        end: usize,
    },
    /// Offsets are into the whole input.
    Owned {
        text: String,
        start: usize,
        end: usize,
    },
}

/// State of the scan for the end of a tag or doctype.
#[derive(Clone, Copy)]
enum Scan {
    /// In the tag's name, or in a doctype outside its internal subset.
    Start,
    Between,
    AfterEquals,
    Unquoted,
    Quoted(u8),
    Subset,
    SubsetMarkup,
    SubsetQuoted(u8),
    SubsetComment,
    SubsetInstruction,
}

/// Where a token ends, as a length from its start.
enum Extent {
    /// The token's end isn't in the buffer yet.
    Unknown,
    /// Complete.
    Closed(usize),
    /// Not a token; this much of it is text.
    Text(usize),
}

/// Constructs that end at a delimiter of their own, whatever stands in between.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Construct {
    Comment,
    Cdata,
    Instruction,
    Doctype,
}

impl Construct {
    fn delimiters(self) -> (&'static [u8], &'static [u8]) {
        match self {
            Construct::Comment => (b"<!--", b"-->"),
            Construct::Cdata => (b"<![CDATA[", b"]]>"),
            Construct::Instruction => (b"<?", b"?>"),
            Construct::Doctype => (b"<!DOCTYPE", b">"),
        }
    }
}

pub(crate) struct Scanner {
    encoding: Encoding,
    /// Ignore the encoding named by the XML declaration.
    fixed_encoding: bool,
    entities: Entities,
    attributes: Declarations,
    source: SourceMap,
    /// Offset of the buffer's first byte in the whole input.
    base: usize,
    /// Start of the next token in the buffer.
    pos: usize,
    /// How much of the next token has been scanned, and the state the scan was in.
    scanned: usize,
    scan: Scan,
    /// The internal subset of the doctype being scanned, relative to the token's start.
    subset: Option<(usize, usize)>,
    /// Constructs whose closing delimiter doesn't occur in the rest of the input, so that it isn't
    /// searched for again and again.
    never_closed: Vec<Construct>,
    pending: Pending,
    open: Vec<String>,
    /// How many times each name is open, to recognize a stray end tag without searching `open`.
    open_count: HashMap<String, usize>,
    before_declaration: bool,
    doctype_seen: bool,
    root_seen: bool,
    finished: bool,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

const BOM: &[u8] = b"\xEF\xBB\xBF";
const DECLARATION: &[u8] = b"<?xml";

/// No more problems than this are reported, so that input made of nothing else doesn't take many
/// times its own size.
const MAX_DIAGNOSTICS: usize = 1000;

impl Scanner {
    pub(crate) fn new() -> Self {
        Scanner {
            encoding: Encoding::Utf8,
            fixed_encoding: false,
            entities: Entities::new(DtdEntities::empty()),
            attributes: Declarations::new(),
            source: SourceMap::default(),
            base: 0,
            pos: 0,
            scanned: 0,
            scan: Scan::Start,
            subset: None,
            never_closed: Vec::new(),
            pending: Pending::None,
            open: Vec::new(),
            open_count: HashMap::new(),
            before_declaration: true,
            doctype_seen: false,
            root_seen: false,
            finished: false,
            diagnostics: Vec::new(),
        }
    }

    /// For input known to be UTF-8, whatever its XML declaration says.
    #[cfg(feature = "reader-ast")]
    pub(crate) fn utf8() -> Self {
        Scanner {
            fixed_encoding: true,
            ..Scanner::new()
        }
    }

    /// Consume the next token of `buf`, or finish the document at the end of input. False if there
    /// is nothing more to do, or nothing until more input arrives.
    ///
    /// `buf` must be the same from call to call, except that it may grow, and lose the bytes given
    /// to [`Scanner::discard`].
    pub(crate) fn step<'a>(&mut self, buf: &'a [u8], eof: bool, sink: &mut impl Sink<'a>) -> bool {
        if self.finished || (self.before_declaration && !self.declaration(buf, eof, sink)) {
            return false;
        }
        let rest = &buf[self.pos..];
        match rest.first() {
            None if eof => {
                self.finish(buf, sink);
                true
            }
            None => false,
            Some(b'<') => self.markup(buf, eof, sink),
            Some(b'&') => self.reference(buf, eof, sink),
            Some(_) => {
                let found = rest[self.scanned..]
                    .iter()
                    .position(|b| matches!(b, b'<' | b'&'));
                let len = match found {
                    Some(i) => self.scanned + i,
                    None if eof => rest.len(),
                    None => {
                        self.scanned = rest.len();
                        return false;
                    }
                };
                if let Some(at) = rest[..len].windows(3).position(|w| w == b"]]>") {
                    let start = self.here() + at;
                    self.diagnose(start, start + 3, "jats::cdata-end", "`]]>` in text");
                }
                self.push_raw(buf, len);
                true
            }
        }
    }

    /// How many bytes at the start of the buffer are no longer needed.
    #[cfg(feature = "reader-batch")]
    pub(crate) fn consumed(&self) -> usize {
        match self.pending {
            Pending::Raw { start, .. } => start,
            _ => self.pos,
        }
    }

    /// Account for the caller having removed the first `len` bytes of the buffer, at most
    /// [`Scanner::consumed`].
    #[cfg(feature = "reader-batch")]
    pub(crate) fn discard(&mut self, len: usize) {
        self.base += len;
        self.pos -= len;
        let needed = match &mut self.pending {
            Pending::None => self.here(),
            Pending::Raw { start, end } => {
                *start -= len;
                *end -= len;
                self.base + *start
            }
            Pending::Owned { start, .. } => *start,
        };
        self.source.forget(needed);
    }

    fn here(&self) -> usize {
        self.base + self.pos
    }

    /// Where in the input the text from `start` to `end` is.
    fn span(&self, start: usize, end: usize) -> Span {
        Span::new(self.source.source(start), self.source.source(end))
    }

    fn advance(&mut self, len: usize) {
        self.pos += len;
        self.scanned = 0;
        self.scan = Scan::Start;
        self.subset = None;
    }

    fn diagnose(
        &mut self,
        start: usize,
        end: usize,
        code: &'static str,
        message: impl Into<String>,
    ) {
        let (code, message) = match self.diagnostics.len() {
            0..MAX_DIAGNOSTICS => (code, message.into()),
            MAX_DIAGNOSTICS => (
                "jats::too-many-problems",
                "too many problems; the rest is not reported".to_string(),
            ),
            _ => return,
        };
        self.diagnostics.push(
            Diagnostic::new(Severity::Warning, message)
                .with_span(self.span(start, end))
                .with_code(code),
        );
    }

    /// Diagnose the next `len` bytes.
    fn diagnose_next(&mut self, len: usize, code: &'static str, message: impl Into<String>) {
        let start = self.here();
        self.diagnose(start, start + len, code, message);
    }

    /// Decode `bytes`, which start at `offset` in the input, and normalize line ends as XML
    /// requires.
    fn decode<'a>(&mut self, bytes: &'a [u8], offset: usize) -> Cow<'a, str> {
        let (text, valid) = self.encoding.decode(bytes);
        if !valid {
            self.diagnose(
                offset,
                offset + bytes.len(),
                "jats::invalid-utf8",
                "bytes that aren't valid UTF-8 were replaced",
            );
        }
        let text = normalize_line_ends(text);
        if text.chars().all(is_char) {
            return text;
        }
        self.diagnose(
            offset,
            offset + bytes.len(),
            "jats::invalid-character",
            "characters that XML doesn't allow were replaced",
        );
        Cow::Owned(replace_invalid(&text))
    }

    // ── Character data ──────────────────────────────────────────────────────

    /// Take the next `len` bytes as character data without references.
    fn push_raw(&mut self, buf: &[u8], len: usize) {
        let (from, to) = (self.pos, self.pos + len);
        match &mut self.pending {
            Pending::None => {
                self.pending = Pending::Raw {
                    start: from,
                    end: to,
                }
            }
            Pending::Raw { end, .. } if *end == from => *end = to,
            _ => {
                let text = self.decode(&buf[from..to], self.base + from);
                self.push_text(buf, &text, len);
                return;
            }
        }
        self.advance(len);
    }

    /// Take the next `len` bytes as character data that means `text`.
    fn push_text(&mut self, buf: &[u8], text: &str, len: usize) {
        let here = self.here();
        let (mut all, start) = match std::mem::replace(&mut self.pending, Pending::None) {
            Pending::None => (String::new(), here),
            Pending::Raw { start, end } => {
                let offset = self.base + start;
                (self.decode(&buf[start..end], offset).into_owned(), offset)
            }
            Pending::Owned { text, start, .. } => (text, start),
        };
        all.push_str(text);
        self.pending = Pending::Owned {
            text: all,
            start,
            end: here + len,
        };
        self.advance(len);
    }

    fn flush<'a>(&mut self, buf: &'a [u8], sink: &mut impl Sink<'a>) {
        let (text, start, end) = match std::mem::replace(&mut self.pending, Pending::None) {
            Pending::None => return,
            Pending::Raw { start, end } => {
                let (from, to) = (self.base + start, self.base + end);
                (self.decode(&buf[start..end], from), from, to)
            }
            Pending::Owned { text, start, end } => (Cow::Owned(text), start, end),
        };
        if text.is_empty() {
            return;
        }
        if self.open.is_empty() && !text.bytes().all(is_space) {
            self.diagnose(
                start,
                end,
                "jats::text-outside-root",
                "text outside the root element",
            );
        }
        sink.text(text, self.span(start, end));
    }

    fn reference<'a>(&mut self, buf: &'a [u8], eof: bool, sink: &mut impl Sink<'a>) -> bool {
        let rest = &buf[self.pos..];
        let from = self.scanned.max(1);
        let len = match rest[from..].iter().position(|&b| !is_reference_byte(b)) {
            Some(i) => from + i,
            None if eof => rest.len(),
            None => {
                self.scanned = rest.len();
                return false;
            }
        };
        let start = self.here();
        let mut text = String::new();
        let (name, resolved) = if rest.get(len) == Some(&b';') {
            let name = self.decode(&rest[1..len], start + 1);
            let resolved = self.entities.append(&name, start, false, &mut text);
            (name, resolved)
        } else {
            (Cow::Borrowed(""), Err(Unresolved::Malformed))
        };
        match resolved {
            Ok(()) => self.push_text(buf, &text, len + 1),
            Err(Unresolved::Malformed) => {
                self.diagnose_next(
                    len,
                    "jats::malformed-reference",
                    "`&` doesn't start a reference; kept as text",
                );
                self.push_raw(buf, len);
            }
            Err(reason) => {
                let len = len + 1;
                self.flush(buf, sink);
                self.diagnose_unresolved(&name, reason, start, start + len);
                if self.open.is_empty() {
                    self.diagnose_next(
                        len,
                        "jats::text-outside-root",
                        "reference outside the root element",
                    );
                }
                sink.entity_ref(name, self.span(start, start + len));
                self.advance(len);
            }
        }
        true
    }

    fn diagnose_unresolved(&mut self, name: &str, reason: Unresolved, start: usize, end: usize) {
        let (code, reason) = match reason {
            Unresolved::Malformed | Unresolved::Undeclared => {
                ("jats::undeclared-entity", "it isn't declared".into())
            }
            Unresolved::External => (
                "jats::external-entity",
                "it is defined in another file".into(),
            ),
            Unresolved::NotText(reason) => ("jats::unexpanded-entity", reason),
        };
        let message = format!("entity `{name}` is kept as a reference: {reason}");
        self.diagnose(start, end, code, message);
    }

    // ── UTF-16 ──────────────────────────────────────────────────────────────

    /// Convert the whole of an input in UTF-16.
    #[cfg(any(feature = "reader-ast", feature = "reader-streaming"))]
    pub(crate) fn transcode(&mut self, input: &[u8]) -> Option<Vec<u8>> {
        let (mut utf16, mark) = self.detect_utf16(input)?;
        let mut text = Vec::with_capacity(input.len());
        self.decode_utf16(&mut utf16, &input[mark..], true, &mut text);
        Some(text)
    }

    /// Tell from the first two bytes of the input whether it is UTF-16, and how long its byte order
    /// mark is.
    pub(crate) fn detect_utf16(&mut self, start: &[u8]) -> Option<(Utf16, usize)> {
        let (utf16, mark) = Utf16::detect(start)?;
        self.fixed_encoding = true;
        self.source = SourceMap::starting_at(mark);
        Some((utf16, mark))
    }

    /// Append text to `out`, which with the text before it is what [`Scanner::step`] is given.
    pub(crate) fn decode_utf16(
        &mut self,
        utf16: &mut Utf16,
        bytes: &[u8],
        eof: bool,
        out: &mut Vec<u8>,
    ) {
        let start = self.source.end();
        if !utf16.decode(bytes, eof, out, &mut self.source) {
            self.diagnose(
                start,
                self.source.end(),
                "jats::invalid-utf16",
                "bytes that aren't valid UTF-16 were replaced",
            );
        }
    }

    // ── Markup ──────────────────────────────────────────────────────────────

    /// Handle the byte order mark and the XML declaration. False if more input is needed.
    fn declaration<'a>(&mut self, buf: &'a [u8], eof: bool, sink: &mut impl Sink<'a>) -> bool {
        if self.here() == 0 {
            if buf.starts_with(BOM) {
                self.advance(BOM.len());
                self.fixed_encoding = true;
            } else if !eof && BOM.starts_with(buf) {
                return false;
            }
        }
        let rest = &buf[self.pos..];
        if rest.len() <= DECLARATION.len() && DECLARATION.starts_with(rest) && !eof {
            return false;
        }
        if rest.starts_with(DECLARATION)
            && rest.get(DECLARATION.len()).copied().is_some_and(is_space)
        {
            match self.delimited(rest, Construct::Instruction, eof) {
                Extent::Unknown => return false,
                Extent::Closed(len) => self.take_declaration(&rest[..len], sink),
                Extent::Text(_) => {}
            }
        }
        self.before_declaration = false;
        true
    }

    /// Take `token` as the XML declaration if it is well-formed.
    fn take_declaration<'a>(&mut self, token: &'a [u8], sink: &mut impl Sink<'a>) {
        let start = self.here();
        let from = DECLARATION.len();
        let (attributes, well_formed) =
            self.attributes(None, &token[from..token.len() - 2], start + from);
        let mut attributes = attributes.into_iter().peekable();
        let mut take = |name, is_valid: fn(&str) -> bool| {
            let is_wanted = |a: &Attribute<'_>| match &a.value {
                AttrValue::Text(value) => a.name == name && is_valid(value),
                AttrValue::Mixed(_) => false,
            };
            attributes.next_if(is_wanted).and_then(|a| match a.value {
                AttrValue::Text(value) => Some(value),
                AttrValue::Mixed(_) => None,
            })
        };
        let version = take("version", |v| {
            v.strip_prefix("1.")
                .is_some_and(|minor| !minor.is_empty() && minor.bytes().all(|b| b.is_ascii_digit()))
        });
        let encoding = take("encoding", |v| {
            v.starts_with(|c: char| c.is_ascii_alphabetic())
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        });
        let standalone = take("standalone", |v| matches!(v, "yes" | "no"));
        let Some(version) = version.filter(|_| well_formed && attributes.next().is_none()) else {
            // It is read again as a processing instruction.
            self.scanned = 0;
            return;
        };
        if let Some(name) = encoding.as_deref().filter(|_| !self.fixed_encoding) {
            match Encoding::from_name(name) {
                Some(encoding) => self.encoding = encoding,
                None => self.diagnose_next(
                    token.len(),
                    "jats::unsupported-encoding",
                    format!("encoding `{name}` isn't supported; read as UTF-8"),
                ),
            }
        }
        let span = self.span(start, start + token.len());
        sink.declaration(version, encoding, standalone, span);
        self.advance(token.len());
    }

    fn markup<'a>(&mut self, buf: &'a [u8], eof: bool, sink: &mut impl Sink<'a>) -> bool {
        let rest = &buf[self.pos..];
        match rest.get(1) {
            None if !eof => false,
            Some(b'/') => self.end_tag(buf, eof, sink),
            Some(b'?') => self.construct(buf, eof, Construct::Instruction, sink),
            Some(b'!') => {
                for construct in [Construct::Comment, Construct::Cdata, Construct::Doctype] {
                    let (open, _) = construct.delimiters();
                    let shared = open.len().min(rest.len());
                    if !open[..shared].eq_ignore_ascii_case(&rest[..shared])
                        || (construct == Construct::Cdata && !open.starts_with(&rest[..shared]))
                    {
                        continue;
                    }
                    if shared == open.len() {
                        return self.construct(buf, eof, construct, sink);
                    }
                    if !eof {
                        return false;
                    }
                }
                self.not_markup(buf, 1);
                true
            }
            Some(&b) if b.is_ascii_alphabetic() || matches!(b, b'_' | b':') || b >= 0x80 => {
                self.start_tag(buf, eof, sink)
            }
            _ => {
                self.not_markup(buf, 1);
                true
            }
        }
    }

    fn not_markup(&mut self, buf: &[u8], len: usize) {
        self.diagnose_next(
            len,
            "jats::malformed-markup",
            "malformed markup; kept as text",
        );
        self.push_raw(buf, len);
    }

    fn delimited(&mut self, rest: &[u8], construct: Construct, eof: bool) -> Extent {
        let (open, close) = construct.delimiters();
        if self.never_closed.contains(&construct) {
            return Extent::Text(open.len());
        }
        let from = self.scanned.max(open.len());
        let found = rest
            .get(from..)
            .and_then(|tail| tail.windows(close.len()).position(|w| w == close));
        match found {
            Some(i) => Extent::Closed(from + i + close.len()),
            None if eof => {
                self.never_closed.push(construct);
                Extent::Text(open.len())
            }
            None => {
                self.scanned = (rest.len() + 1).saturating_sub(close.len()).max(open.len());
                Extent::Unknown
            }
        }
    }

    fn doctype(&mut self, rest: &[u8], eof: bool) -> Extent {
        let open = Construct::Doctype.delimiters().0.len();
        if self.never_closed.contains(&Construct::Doctype) {
            return Extent::Text(open);
        }
        for (i, &b) in rest.iter().enumerate().skip(self.scanned.max(open)) {
            let ends_with = |delimiter: &[u8]| rest[..=i].ends_with(delimiter);
            self.scan = match (self.scan, b) {
                (Scan::Quoted(quote), _) if b == quote => Scan::Start,
                (Scan::Start, b'"' | b'\'') => Scan::Quoted(b),
                (Scan::Start, b'>') => return Extent::Closed(i + 1),
                (Scan::Start, b'[') => {
                    self.subset = Some((i + 1, i + 1));
                    Scan::Subset
                }
                (Scan::Subset, b']') => {
                    if let Some((_, end)) = &mut self.subset {
                        *end = i;
                    }
                    Scan::Start
                }
                (Scan::Subset, b'<') => Scan::SubsetMarkup,
                (Scan::SubsetMarkup, b'-') if ends_with(b"<!--") => Scan::SubsetComment,
                (Scan::SubsetMarkup, b'?') if ends_with(b"<?") => Scan::SubsetInstruction,
                (Scan::SubsetMarkup, b'"' | b'\'') => Scan::SubsetQuoted(b),
                (Scan::SubsetMarkup, b'>') => Scan::Subset,
                (Scan::SubsetQuoted(quote), _) if b == quote => Scan::SubsetMarkup,
                (Scan::SubsetComment, b'>') if ends_with(b"-->") => Scan::Subset,
                (Scan::SubsetInstruction, b'>') if ends_with(b"?>") => Scan::Subset,
                (scan, _) => scan,
            };
        }
        if eof {
            self.never_closed.push(Construct::Doctype);
            Extent::Text(open)
        } else {
            self.scanned = rest.len();
            Extent::Unknown
        }
    }

    fn construct<'a>(
        &mut self,
        buf: &'a [u8],
        eof: bool,
        construct: Construct,
        sink: &mut impl Sink<'a>,
    ) -> bool {
        let rest = &buf[self.pos..];
        let extent = match construct {
            Construct::Doctype => self.doctype(rest, eof),
            _ => self.delimited(rest, construct, eof),
        };
        let len = match extent {
            Extent::Unknown => return false,
            Extent::Closed(len) => len,
            Extent::Text(len) => {
                self.not_markup(buf, len);
                return true;
            }
        };
        self.flush(buf, sink);
        let start = self.here();
        let span = self.span(start, start + len);
        let (open, close) = construct.delimiters();
        let content = self.decode(&rest[open.len()..len - close.len()], start + open.len());
        match construct {
            Construct::Comment => {
                if content.contains("--") || content.ends_with('-') {
                    self.diagnose_next(
                        len,
                        "jats::malformed-comment",
                        "`--` in a comment, or `-` at its end; kept raw",
                    );
                    sink.raw(Cow::Owned(format!("<!--{content}-->")), span);
                } else {
                    sink.comment(content, span);
                }
            }
            Construct::Cdata => {
                if self.open.is_empty() {
                    self.diagnose_next(
                        len,
                        "jats::text-outside-root",
                        "CDATA section outside the root element",
                    );
                }
                sink.cdata(content, span);
            }
            Construct::Instruction => {
                let (target, data) = split_at_space(content);
                if target.eq_ignore_ascii_case("xml") {
                    self.diagnose_next(
                        len,
                        "jats::malformed-declaration",
                        "malformed or misplaced XML declaration",
                    );
                } else if !is_name(&target) {
                    self.diagnose_next(
                        len,
                        "jats::malformed-instruction",
                        "processing instruction without a target",
                    );
                }
                sink.instruction(target, data, span);
            }
            Construct::Doctype => {
                let is_misplaced =
                    self.root_seen || std::mem::replace(&mut self.doctype_seen, true);
                if !rest.starts_with(open) || is_misplaced {
                    self.diagnose_next(
                        len,
                        "jats::malformed-doctype",
                        "malformed or misplaced doctype",
                    );
                }
                if let Some((from, to)) = self.subset.filter(|_| !is_misplaced) {
                    // What is invalid in it was diagnosed with the whole doctype.
                    let subset = normalize_line_ends(self.encoding.decode(&rest[from..to]).0);
                    let (declared, diagnostics) = DtdEntities::parse_subset(&subset);
                    for diagnostic in diagnostics {
                        self.diagnose_next(
                            len,
                            "jats::doctype",
                            format!("internal subset, {diagnostic}"),
                        );
                    }
                    self.entities = Entities::new(declared);
                    self.attributes = attlist::parse(&subset);
                }
                sink.doctype(trim_start(content), span);
            }
        }
        self.advance(len);
        true
    }

    fn start_tag<'a>(&mut self, buf: &'a [u8], eof: bool, sink: &mut impl Sink<'a>) -> bool {
        let rest = &buf[self.pos..];
        let len = match self.start_tag_extent(rest, eof) {
            Extent::Unknown => return false,
            Extent::Closed(len) => len,
            Extent::Text(len) => {
                self.not_markup(buf, len);
                return true;
            }
        };
        let start = self.here();
        let content = &rest[1..len - 1];
        let name_len = content
            .iter()
            .position(|&b| is_space(b) || b == b'/')
            .unwrap_or(content.len());
        let name = self.decode(&content[..name_len], start + 1);
        if !is_name(&name) {
            self.not_markup(buf, len);
            return true;
        }
        self.flush(buf, sink);
        let empty = content.ends_with(b"/");
        let content = &content[..content.len() - usize::from(empty)];
        let (attributes, _) =
            self.attributes(Some(&name), &content[name_len..], start + 1 + name_len);
        if self.open.is_empty() && std::mem::replace(&mut self.root_seen, true) {
            self.diagnose_next(len, "jats::second-root", "more than one root element");
        }
        if empty {
            sink.empty(name, attributes, self.span(start, start + len));
        } else {
            *self.open_count.entry(name.to_string()).or_insert(0) += 1;
            self.open.push(name.to_string());
            sink.start(name, attributes, self.source.source(start));
        }
        self.advance(len);
        true
    }

    fn start_tag_extent(&mut self, rest: &[u8], eof: bool) -> Extent {
        for (i, &b) in rest.iter().enumerate().skip(self.scanned.max(1)) {
            self.scan = match (self.scan, b) {
                (_, b'<') => return Extent::Text(i),
                (Scan::Quoted(quote), _) if b == quote => Scan::Between,
                (Scan::Quoted(quote), _) => Scan::Quoted(quote),
                (_, b'>') => return Extent::Closed(i + 1),
                (Scan::Start, b'/') => Scan::Between,
                (Scan::Start | Scan::Unquoted, _) if is_space(b) => Scan::Between,
                (Scan::Between, b'=') => Scan::AfterEquals,
                (Scan::AfterEquals, b'"' | b'\'') => Scan::Quoted(b),
                (Scan::AfterEquals, _) if !is_space(b) => Scan::Unquoted,
                (scan, _) => scan,
            };
        }
        self.scanned = rest.len();
        if eof {
            Extent::Text(rest.len())
        } else {
            Extent::Unknown
        }
    }

    /// Parse the attributes of a tag, and tell whether they were well-formed; `offset` is where
    /// `bytes` start in the input. Adds the defaults declared for `element`. Must agree with
    /// [`Scanner::start_tag_extent`] on what is quoted.
    fn attributes<'a>(
        &mut self,
        element: Option<&str>,
        bytes: &'a [u8],
        offset: usize,
    ) -> (Attributes<'a>, bool) {
        let find = |from: usize, end: &dyn Fn(u8) -> bool| {
            bytes[from..]
                .iter()
                .position(|&b| end(b))
                .map_or(bytes.len(), |i| from + i)
        };
        let not_space = |b| !is_space(b);
        let declared = element.and_then(|element| self.attributes.remove_entry(element));
        let is_tokenized = |name: &str| {
            let (_, declared) = declared.as_ref()?;
            Some(declared.iter().find(|d| d.name == name)?.is_tokenized)
        };
        let mut attributes: Attributes<'a> = Vec::new();
        let mut all_well_formed = true;
        let mut at = 0;
        loop {
            let from = at;
            at = find(at, &|b| !is_space(b) && b != b'/');
            let mut well_formed = !bytes[from..at].contains(&b'/');
            let name_start = at;
            if at < bytes.len() {
                // White space is required before each attribute.
                well_formed &= at > from;
                at = find(at, &|b| is_space(b) || matches!(b, b'=' | b'/'));
                let name = self.decode(&bytes[name_start..at], offset + name_start);
                well_formed &= is_name(&name);
                let is_tokenized = is_tokenized(&name).unwrap_or(false);
                let mut value = AttrValue::Text(Cow::Borrowed(""));
                let equals = find(at, &not_space);
                if bytes.get(equals) == Some(&b'=') {
                    let value_start = find(equals + 1, &not_space);
                    let quote = bytes
                        .get(value_start)
                        .copied()
                        .filter(|b| matches!(b, b'"' | b'\''));
                    let (from, end) = match quote {
                        Some(quote) => {
                            let from = value_start + 1;
                            let end = find(from, &|b| b == quote);
                            at = (end + 1).min(bytes.len());
                            (from, end)
                        }
                        None => {
                            well_formed = false;
                            at = find(value_start, &is_space);
                            (value_start, at)
                        }
                    };
                    let raw = self.decode(&bytes[from..end], offset + from);
                    let span = (offset + from, offset + end);
                    value = self.attribute_value(raw, is_tokenized, span);
                } else {
                    well_formed = false;
                }
                attributes.push(Attribute::new(name, value));
            }
            if !well_formed {
                all_well_formed = false;
                self.diagnose(
                    offset + from,
                    offset + at,
                    "jats::malformed-attribute",
                    "malformed attribute",
                );
            }
            if at == bytes.len() {
                break;
            }
        }
        let mut names: Vec<String> = attributes.iter().map(|a| a.name.to_string()).collect();
        names.sort_unstable();
        if names.windows(2).any(|pair| pair[0] == pair[1]) {
            all_well_formed = false;
            self.diagnose(
                offset,
                offset + bytes.len(),
                "jats::duplicate-attribute",
                "two attributes with the same name",
            );
        }
        if let Some((element, declared)) = declared {
            for declaration in &declared {
                let Some(default) = &declaration.default else {
                    continue;
                };
                if names.binary_search(&declaration.name).is_ok() {
                    continue;
                }
                let raw = Cow::Owned(default.clone());
                let span = (offset, offset + bytes.len());
                attributes.push(Attribute {
                    is_default: true,
                    ..Attribute::new(
                        declaration.name.clone(),
                        self.attribute_value(raw, declaration.is_tokenized, span),
                    )
                });
            }
            self.attributes.insert(element, declared);
        }
        (attributes, all_well_formed)
    }

    /// Normalize the value `raw` of an attribute (section 3.3.3), found at `span`.
    fn attribute_value<'a>(
        &mut self,
        raw: Cow<'a, str>,
        is_tokenized: bool,
        span: (usize, usize),
    ) -> AttrValue<'a> {
        if !is_tokenized && !raw.contains(['&', '\t', '\n']) {
            return AttrValue::Text(raw);
        }
        let mut parts = Vec::new();
        let mut value = String::with_capacity(raw.len());
        let mut rest = &*raw;
        while let Some(i) = rest.find(['&', '\t', '\n']) {
            value.push_str(&rest[..i]);
            let after = &rest[i + 1..];
            if !rest[i..].starts_with('&') {
                value.push(' ');
                rest = after;
                continue;
            }
            let len = after
                .bytes()
                .position(|b| !is_reference_byte(b))
                .unwrap_or(after.len());
            let name = &after[..len];
            let resolved = if after[len..].starts_with(';') {
                self.entities.append(name, span.0, true, &mut value)
            } else {
                Err(Unresolved::Malformed)
            };
            match resolved {
                Ok(()) => rest = &after[len + 1..],
                Err(Unresolved::Malformed) => {
                    self.diagnose(
                        span.0,
                        span.1,
                        "jats::malformed-reference",
                        "`&` doesn't start a reference; kept as text",
                    );
                    value.push('&');
                    rest = after;
                }
                Err(reason) => {
                    self.diagnose_unresolved(name, reason, span.0, span.1);
                    if !value.is_empty() {
                        parts.push(AttrPart::Text(std::mem::take(&mut value).into()));
                    }
                    parts.push(AttrPart::EntityRef(name.to_string().into()));
                    rest = &after[len + 1..];
                }
            }
        }
        value.push_str(rest);
        if !parts.is_empty() {
            if !value.is_empty() {
                parts.push(AttrPart::Text(value.into()));
            }
            return AttrValue::Mixed(parts);
        }
        if is_tokenized {
            let words: Vec<&str> = value.split(' ').filter(|word| !word.is_empty()).collect();
            value = words.join(" ");
        }
        AttrValue::Text(value.into())
    }

    fn end_tag<'a>(&mut self, buf: &'a [u8], eof: bool, sink: &mut impl Sink<'a>) -> bool {
        let rest = &buf[self.pos..];
        let from = self.scanned.max(2);
        let found = rest[from..].iter().position(|b| matches!(b, b'<' | b'>'));
        let Some(content_end) = found.map(|i| from + i) else {
            if !eof {
                self.scanned = rest.len();
                return false;
            }
            self.not_markup(buf, rest.len());
            return true;
        };
        let content = &rest[2..content_end];
        let name_len = content
            .iter()
            .position(|&b| is_space(b))
            .unwrap_or(content.len());
        let start = self.here();
        let name = self.decode(&content[..name_len], start + 2);
        let is_open = self.open_count.contains_key(&*name);
        let closed = rest[content_end] == b'>';
        let len = content_end + usize::from(closed);
        if !is_name(&name) || (!closed && !is_open) {
            self.not_markup(buf, len);
            return true;
        }
        if !closed || !content[name_len..].iter().all(|&b| is_space(b)) {
            self.diagnose_next(len, "jats::malformed-end-tag", "malformed end tag");
        }
        self.flush(buf, sink);
        if !is_open {
            self.diagnose_next(
                len,
                "jats::stray-end-tag",
                format!("`</{name}>` closes nothing; kept raw"),
            );
            let raw = self.decode(&rest[..len], start);
            sink.raw(raw, self.span(start, start + len));
            self.advance(len);
            return true;
        }
        while let Some(open) = self.pop_open() {
            if open == name {
                break;
            }
            self.diagnose_next(
                len,
                "jats::unclosed-element",
                format!("`<{open}>` is closed by `</{name}>`"),
            );
            sink.end(Cow::Owned(open), self.source.source(start));
        }
        sink.end(name, self.source.source(start + len));
        self.advance(len);
        true
    }

    fn pop_open(&mut self) -> Option<String> {
        let name = self.open.pop()?;
        if let Some(count) = self.open_count.get_mut(&name) {
            *count -= 1;
            if *count == 0 {
                self.open_count.remove(&name);
            }
        }
        Some(name)
    }

    fn finish<'a>(&mut self, buf: &'a [u8], sink: &mut impl Sink<'a>) {
        self.flush(buf, sink);
        let end = self.here();
        if !self.root_seen {
            self.diagnose(end, end, "jats::no-root", "there is no root element");
        }
        while let Some(open) = self.pop_open() {
            self.diagnose(
                end,
                end,
                "jats::unclosed-element",
                format!("`<{open}>` is never closed"),
            );
            sink.end(Cow::Owned(open), self.source.source(end));
        }
        self.finished = true;
    }
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

fn trim_start(text: Cow<'_, str>) -> Cow<'_, str> {
    match text {
        Cow::Borrowed(text) => Cow::Borrowed(text.trim_start_matches(SPACE)),
        Cow::Owned(text) => Cow::Owned(text.trim_start_matches(SPACE).to_string()),
    }
}

/// Split a processing instruction into its target and data.
fn split_at_space(text: Cow<'_, str>) -> (Cow<'_, str>, Cow<'_, str>) {
    let at = text.find(SPACE).unwrap_or(text.len());
    match text {
        Cow::Borrowed(text) => (
            Cow::Borrowed(&text[..at]),
            trim_start(Cow::Borrowed(&text[at..])),
        ),
        Cow::Owned(mut text) => {
            let data = text.split_off(at);
            (Cow::Owned(text), trim_start(Cow::Owned(data)))
        }
    }
}
