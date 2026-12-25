//! The parser: a state machine over the input bytes, shared by the three readers.
//!
//! [`Machine::step`] consumes one token and reports what it means to a [`Sink`]. It never looks
//! further than the end of that token, and remembers how far it has scanned, so input that arrives
//! in pieces is not scanned again from the start of the token.
//!
//! Recovery from malformed XML: markup that can't be a tag is text, an end tag closes the elements
//! left open inside the one it names, and an end tag that names no open element is skipped. What
//! the writer couldn't write as well-formed XML (control characters, impossible attribute names,
//! `--` in a comment) is replaced. Each case is diagnosed.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use encoding_rs::{Encoding, UTF_8};
use rescribe_format_api::{Diagnostic, Severity, Span};

use crate::ast::{Attribute, FB2_NAMESPACE, Tag, XLINK_NAMESPACE, local_name};
use crate::encoding::{self, Trails, Utf16};
use crate::entities::Entities;
use crate::xml::{self, DoctypeScan};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Leaf {
    Text,
    Comment,
    ProcessingInstruction,
    Doctype,
}

/// Receives the document as it is recognized. Offsets are into the whole input.
pub(crate) trait Sink<'a> {
    fn start(&mut self, tag: &Tag, attributes: Vec<Attribute<'a>>, start: usize);
    fn end(&mut self, tag: Tag, end: usize);
    fn leaf(&mut self, kind: Leaf, text: Cow<'a, str>, span: Span);
}

struct Open {
    tag: Tag,
    has_text: bool,
}

/// Character data not yet reported: more may follow, through references, CDATA sections and
/// malformed markup.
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

#[derive(Clone, Copy, PartialEq)]
enum Scan {
    /// In the tag's name.
    Start,
    Between,
    AfterEquals,
    Unquoted,
    Quoted(u8),
    Doctype(DoctypeScan),
}

/// Where a token ends, as a length from its start.
enum Extent {
    /// The token's end isn't in the buffer yet.
    Unknown,
    /// Complete.
    Closed(usize),
    /// Cut off by the `<` of the next token.
    Interrupted(usize),
    /// Not a token; this much of it is text.
    Text(usize),
}

pub(crate) struct Machine {
    encoding: &'static Encoding,
    /// Ignore the encoding named by the XML declaration.
    fixed_encoding: bool,
    /// Offset of the buffer's first byte in the whole input, or for UTF-16 in the text converted
    /// from it, like all offsets until [`Machine::span`] translates them.
    base: usize,
    /// Start of the next token in the buffer.
    pos: usize,
    /// How much of the next token has been scanned, and the state the scan was in.
    scanned: usize,
    scan: Scan,
    trails: Trails,
    /// The converter that the buffer's text comes from, if the input is UTF-16.
    utf16: Option<Utf16>,
    pending: Pending,
    open: Vec<Open>,
    /// How many times each tag is open, to recognize a stray end tag without searching `open`.
    open_count: HashMap<Tag, usize>,
    /// A prefix the root element binds to the FB2 namespace.
    prefix: Option<String>,
    entities: Entities,
    before_declaration: bool,
    doctype_seen: bool,
    root_seen: bool,
    finished: bool,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

impl Default for Machine {
    fn default() -> Self {
        Machine {
            encoding: UTF_8,
            fixed_encoding: false,
            base: 0,
            pos: 0,
            scanned: 0,
            scan: Scan::Start,
            trails: Trails::default(),
            utf16: None,
            pending: Pending::None,
            open: Vec::new(),
            open_count: HashMap::new(),
            prefix: None,
            entities: Entities::default(),
            before_declaration: true,
            doctype_seen: false,
            root_seen: false,
            finished: false,
            diagnostics: Vec::new(),
        }
    }
}

const BOM: &[u8] = b"\xEF\xBB\xBF";
const DECLARATION: &[u8] = b"<?xml";
const COMMENT: &[u8] = b"<!--";
const CDATA: &[u8] = b"<![CDATA[";
const DOCTYPE: &[u8] = b"<!DOCTYPE";

const MISPLACED_DECLARATION: &str = "fb2::misplaced-declaration";

impl Machine {
    /// A machine for input that is UTF-8, whatever its XML declaration says.
    #[cfg(feature = "reader-ast")]
    pub(crate) fn for_utf8() -> Self {
        Machine {
            fixed_encoding: true,
            ..Machine::default()
        }
    }

    /// A machine for the whole of `input`, and the buffer to run it on.
    #[cfg(any(feature = "reader-ast", feature = "reader-streaming"))]
    pub(crate) fn for_input(input: &[u8]) -> (Self, Cow<'_, [u8]>) {
        let mut machine = Machine::default();
        let Some((utf16, rest)) = Utf16::detect(input) else {
            return (machine, Cow::Borrowed(input));
        };
        let mut buffer = Vec::with_capacity(rest.len());
        machine.set_utf16(utf16);
        machine.receive(rest, true, &mut buffer);
        (machine, Cow::Owned(buffer))
    }

    pub(crate) fn set_utf16(&mut self, utf16: Utf16) {
        self.utf16 = Some(utf16);
        self.fixed_encoding = true;
    }

    /// Append input to the buffer, converted if it is UTF-16.
    pub(crate) fn receive(&mut self, chunk: &[u8], last: bool, buffer: &mut Vec<u8>) {
        match &mut self.utf16 {
            Some(utf16) => utf16.push(chunk, last, buffer),
            None => buffer.extend_from_slice(chunk),
        }
    }

    /// Where a range of offsets is in the original input.
    fn span(&self, start: usize, end: usize) -> Span {
        Span::new(self.origin(start), self.origin(end))
    }

    fn origin(&self, offset: usize) -> usize {
        match &self.utf16 {
            Some(utf16) => utf16.origin(offset),
            None => offset,
        }
    }

    /// Consume the next token of `buf`, or finish the document at the end of input. False if there
    /// is nothing more to do, or nothing until more input arrives.
    ///
    /// `buf` must be the same from call to call, except that it may grow, and lose the bytes given
    /// to [`Machine::discard`].
    pub(crate) fn step<'a>(&mut self, buf: &'a [u8], eof: bool, sink: &mut impl Sink<'a>) -> bool {
        if self.finished || (self.before_declaration && !self.declaration(buf, eof)) {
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
            Some(b'&') => self.reference(buf, eof),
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
    /// [`Machine::consumed`].
    #[cfg(feature = "reader-batch")]
    pub(crate) fn discard(&mut self, len: usize) {
        self.base += len;
        self.pos -= len;
        if let Pending::Raw { start, end } = &mut self.pending {
            *start -= len;
            *end -= len;
        }
        let oldest = match self.pending {
            Pending::Owned { start, .. } => start.min(self.base),
            _ => self.base,
        };
        if let Some(utf16) = &mut self.utf16 {
            utf16.forget_before(oldest);
        }
    }

    fn here(&self) -> usize {
        self.base + self.pos
    }

    fn advance(&mut self, len: usize) {
        self.pos += len;
        self.scanned = 0;
        self.scan = Scan::Start;
        self.trails = Trails::default();
    }

    fn diagnose(
        &mut self,
        start: usize,
        end: usize,
        code: &'static str,
        message: impl FnOnce() -> String,
    ) {
        let span = self.span(start, end);
        self.diagnostics.push(
            Diagnostic::new(Severity::Warning, message())
                .with_span(span)
                .with_code(code),
        );
    }

    /// Diagnose the next `len` bytes.
    fn diagnose_next(&mut self, len: usize, code: &'static str, message: &str) {
        let start = self.here();
        self.diagnose(start, start + len, code, || message.to_string());
    }

    /// Decode `bytes`, which start at `offset` in the input, normalize line ends as XML requires,
    /// and replace what XML can't represent.
    fn decode<'a>(&mut self, bytes: &'a [u8], offset: usize) -> Cow<'a, str> {
        let name = self.encoding.name();
        let (text, valid) = encoding::decode(self.encoding, bytes);
        if !valid {
            self.diagnose(
                offset,
                offset + bytes.len(),
                "fb2::invalid-encoding",
                || format!("bytes that aren't valid {name} were replaced"),
            );
        }
        let text = match xml::legal_text(text) {
            Cow::Owned(legal) if valid && legal.contains(xml::REPLACEMENT) => {
                self.diagnose(
                    offset,
                    offset + bytes.len(),
                    "fb2::invalid-character",
                    || "characters that XML doesn't allow were replaced".to_string(),
                );
                Cow::Owned(legal)
            }
            text => text,
        };
        if text.contains('\r') {
            Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
        } else {
            text
        }
    }

    /// Decode a name. Invalid bytes need no diagnosis of their own, since U+FFFD may stand in names.
    fn decode_name<'a>(&self, bytes: &'a [u8]) -> Cow<'a, str> {
        encoding::decode(self.encoding, bytes).0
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
        let token_end = self.here() + len;
        match std::mem::replace(&mut self.pending, Pending::None) {
            Pending::None => {
                self.pending = Pending::Owned {
                    text: text.to_string(),
                    start: self.here(),
                    end: token_end,
                }
            }
            Pending::Raw { start, end } => {
                let mut all = self
                    .decode(&buf[start..end], self.base + start)
                    .into_owned();
                all.push_str(text);
                self.pending = Pending::Owned {
                    text: all,
                    start: self.base + start,
                    end: token_end,
                }
            }
            Pending::Owned {
                text: mut all,
                start,
                ..
            } => {
                all.push_str(text);
                self.pending = Pending::Owned {
                    text: all,
                    start,
                    end: token_end,
                }
            }
        }
        self.advance(len);
    }

    fn flush<'a>(&mut self, buf: &'a [u8], sink: &mut impl Sink<'a>) {
        let (text, start, end) = match std::mem::replace(&mut self.pending, Pending::None) {
            Pending::None => return,
            Pending::Raw { start, end } => {
                let offset = self.base + start;
                let text = self.decode(&buf[start..end], offset);
                (text, offset, self.base + end)
            }
            Pending::Owned { text, start, end } => (Cow::Owned(text), start, end),
        };
        if text.is_empty() {
            return;
        }
        if !self.open.last().is_some_and(|open| open.has_text) {
            if text.bytes().all(is_space) {
                return;
            }
            self.diagnose(start, end, "fb2::misplaced-text", || {
                "text isn't allowed here".to_string()
            });
        }
        sink.leaf(Leaf::Text, text, self.span(start, end));
    }

    fn reference(&mut self, buf: &[u8], eof: bool) -> bool {
        let rest = &buf[self.pos..];
        let from = self.scanned.max(1);
        // A second byte that is ASCII would be cut off from its character.
        let has_ascii_trails = encoding::has_ascii_trails(self.encoding);
        let len = match rest[from..]
            .iter()
            .position(|&b| !is_reference_byte(b) || (b >= 0x80 && has_ascii_trails))
        {
            Some(i) => from + i,
            None if eof => rest.len(),
            None => {
                self.scanned = rest.len();
                return false;
            }
        };
        let resolved = (rest.get(len) == Some(&b';'))
            .then(|| self.decode_name(&rest[1..len]))
            .and_then(|name| self.entities.resolve(&name));
        match resolved {
            Some(text) => self.push_text(buf, &text, len + 1),
            None => {
                self.diagnose_next(
                    len,
                    "fb2::unknown-reference",
                    "`&` doesn't start a known reference; kept as text",
                );
                self.push_raw(buf, len);
            }
        }
        true
    }

    // ── Markup ──────────────────────────────────────────────────────────────

    /// Handle the byte order mark and the XML declaration. False if more input is needed.
    fn declaration(&mut self, buf: &[u8], eof: bool) -> bool {
        if self.here() == 0 {
            if buf.starts_with(BOM) {
                self.advance(BOM.len());
                self.fixed_encoding = true;
            } else if !eof && BOM.starts_with(buf) {
                return false;
            }
        }
        // Not allowed before the declaration, but it still says how to read the rest.
        let space = buf[self.pos..].iter().take_while(|&&b| is_space(b)).count();
        if space > 0 {
            let rest = &buf[self.pos + space..];
            if !eof && rest.len() <= DECLARATION.len() && DECLARATION.starts_with(rest) {
                return false;
            }
            let is_declaration = rest.starts_with(DECLARATION)
                && rest.get(DECLARATION.len()).copied().is_some_and(is_space);
            if is_declaration {
                self.diagnose_next(
                    space,
                    MISPLACED_DECLARATION,
                    "space before the XML declaration",
                );
                self.advance(space);
            }
        }
        let rest = &buf[self.pos..];
        if rest.len() <= DECLARATION.len() && DECLARATION.starts_with(rest) && !eof {
            return false;
        }
        if rest.starts_with(DECLARATION)
            && rest.get(DECLARATION.len()).copied().is_some_and(is_space)
        {
            match self.delimited(rest, DECLARATION.len(), b"?>", eof) {
                Extent::Unknown => return false,
                Extent::Closed(len) => {
                    let attributes = &rest[DECLARATION.len()..len - 2];
                    let offset = self.here() + DECLARATION.len();
                    let encoding = self
                        .attributes(attributes, offset)
                        .into_iter()
                        .find(|a| a.name == "encoding");
                    if let Some(encoding) = encoding.filter(|_| !self.fixed_encoding) {
                        match encoding::from_name(&encoding.value) {
                            Some(encoding) => self.encoding = encoding,
                            None => self.diagnose_next(
                                len,
                                "fb2::unsupported-encoding",
                                "unsupported encoding; read as UTF-8",
                            ),
                        }
                    }
                    self.advance(len);
                }
                Extent::Interrupted(_) | Extent::Text(_) => {}
            }
        }
        self.before_declaration = false;
        true
    }

    fn markup<'a>(&mut self, buf: &'a [u8], eof: bool, sink: &mut impl Sink<'a>) -> bool {
        let rest = &buf[self.pos..];
        match rest.get(1) {
            None if !eof => false,
            Some(b'/') => self.end_tag(buf, eof, sink),
            Some(b'?') => {
                let extent = self.delimited(rest, 2, b"?>", eof);
                if let Extent::Closed(len) = extent {
                    let (text, _) = encoding::decode(self.encoding, &rest[2..len - 2]);
                    if !xml::is_instruction(&text) {
                        if rest.starts_with(DECLARATION) {
                            self.diagnose_next(
                                len,
                                MISPLACED_DECLARATION,
                                "XML declaration after the start; ignored",
                            );
                            self.advance(len);
                        } else {
                            self.not_markup(buf, len);
                        }
                        return true;
                    }
                }
                self.construct(buf, extent, Leaf::ProcessingInstruction, 2, 2, sink)
            }
            Some(b'!') => {
                for (open, close, kind) in [
                    (COMMENT, &b"-->"[..], Leaf::Comment),
                    (CDATA, b"]]>", Leaf::Text),
                    (DOCTYPE, b">", Leaf::Doctype),
                ] {
                    if rest.starts_with(open) {
                        if kind == Leaf::Doctype && (self.root_seen || self.doctype_seen) {
                            break;
                        }
                        let extent = match kind {
                            Leaf::Doctype => self.doctype(rest, eof),
                            Leaf::Text if encoding::has_ascii_trails(self.encoding) => {
                                self.cdata_with_trails(rest, eof)
                            }
                            _ => self.delimited(rest, open.len(), close, eof),
                        };
                        return self.construct(buf, extent, kind, open.len(), close.len(), sink);
                    }
                    if !eof && open.starts_with(rest) {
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
            "fb2::malformed-markup",
            "malformed markup; kept as text",
        );
        self.push_raw(buf, len);
    }

    /// Extent of a token that runs from its `open` bytes long start to `close`. One that never
    /// closes makes the rest of the input text, so that input is scanned only once.
    fn delimited(&mut self, rest: &[u8], open: usize, close: &[u8], eof: bool) -> Extent {
        let from = self.scanned.max(open);
        let found = rest
            .get(from..)
            .and_then(|tail| tail.windows(close.len()).position(|w| w == close));
        match found {
            Some(i) => Extent::Closed(from + i + close.len()),
            None if eof => Extent::Text(rest.len()),
            None => {
                self.scanned = (rest.len() + 1).saturating_sub(close.len()).max(open);
                Extent::Unknown
            }
        }
    }

    /// Like [`Machine::delimited`] for a CDATA section, where the `]` of `]]>` may be the second
    /// byte of a character.
    fn cdata_with_trails(&mut self, rest: &[u8], eof: bool) -> Extent {
        for i in self.scanned.max(CDATA.len())..rest.len() {
            self.trails.step(self.encoding, i, rest[i]);
            let content = &rest[CDATA.len()..=i];
            if content.ends_with(b"]]>") && !self.trails.is_last(i - 2) {
                return Extent::Closed(i + 1);
            }
        }
        self.scanned = rest.len();
        if eof {
            Extent::Text(rest.len())
        } else {
            Extent::Unknown
        }
    }

    fn doctype(&mut self, rest: &[u8], eof: bool) -> Extent {
        let mut scan = match self.scan {
            Scan::Doctype(scan) => scan,
            _ => DoctypeScan::Outside,
        };
        let has_ascii_trails = encoding::has_ascii_trails(self.encoding);
        for end in self.scanned.max(DOCTYPE.len()) + 1..=rest.len() {
            if has_ascii_trails {
                self.trails.step(self.encoding, end - 1, rest[end - 1]);
                if self.trails.is_last(end - 1) {
                    continue;
                }
            }
            if scan.step(&rest[..end]) {
                return Extent::Closed(end);
            }
        }
        self.scan = Scan::Doctype(scan);
        self.scanned = rest.len();
        if eof {
            Extent::Text(rest.len())
        } else {
            Extent::Unknown
        }
    }

    /// Take a comment, CDATA section, processing instruction or doctype, whose content stands
    /// between `open` and `close` bytes of delimiters.
    fn construct<'a>(
        &mut self,
        buf: &'a [u8],
        extent: Extent,
        kind: Leaf,
        open: usize,
        close: usize,
        sink: &mut impl Sink<'a>,
    ) -> bool {
        let len = match extent {
            Extent::Unknown => return false,
            Extent::Closed(len) => len,
            Extent::Interrupted(len) | Extent::Text(len) => {
                self.not_markup(buf, len);
                return true;
            }
        };
        let start = self.here();
        let content = &buf[self.pos + open..self.pos + len - close];
        let mut content = self.decode(content, start + open);
        if kind == Leaf::Comment {
            let decoded_len = content.len();
            content = xml::legal_comment(content);
            if content.len() != decoded_len {
                self.diagnose(start, start + len, "fb2::malformed-comment", || {
                    "`--` in a comment was separated".to_string()
                });
            }
        } else if kind == Leaf::Doctype {
            if !xml::is_doctype(&content) {
                self.not_markup(buf, len);
                return true;
            }
            self.doctype_seen = true;
            self.entities.declare(&content);
        }
        if kind == Leaf::Text {
            self.push_text(buf, &content, len);
        } else {
            self.flush(buf, sink);
            sink.leaf(kind, content, self.span(start, start + len));
            self.advance(len);
        }
        true
    }

    fn start_tag<'a>(&mut self, buf: &'a [u8], eof: bool, sink: &mut impl Sink<'a>) -> bool {
        let rest = &buf[self.pos..];
        let extent = self.start_tag_extent(rest, eof);
        let (len, content) = match extent {
            Extent::Unknown => return false,
            Extent::Closed(len) => (len, &rest[1..len - 1]),
            Extent::Interrupted(len) => (len, &rest[1..len]),
            Extent::Text(len) => {
                self.not_markup(buf, len);
                return true;
            }
        };
        let start = self.here();
        let name_len = content
            .iter()
            .position(|&b| is_space(b) || b == b'/')
            .unwrap_or(content.len());
        let name = self.decode_name(&content[..name_len]);
        if !xml::is_name(&name) {
            self.not_markup(buf, 1);
            return true;
        }
        let is_root = self.open.is_empty() && !self.root_seen && local_name(&name) == "FictionBook";
        let tag = if is_root {
            Tag::FictionBook
        } else {
            self.tag(&name)
        };

        let interrupted = matches!(extent, Extent::Interrupted(_));
        if interrupted {
            // `a <b and c <d>`: only a name from the schema makes this a tag missing its `>`.
            if matches!(tag, Tag::Other(_)) {
                self.not_markup(buf, len);
                return true;
            }
            self.diagnose_next(len, "fb2::unclosed-tag", "start tag without `>`");
        }
        let empty = !interrupted && content.ends_with(b"/");
        let content = &content[..content.len() - usize::from(empty)];
        let mut attributes = self.attributes(&content[name_len..], start + 1 + name_len);

        self.flush(buf, sink);
        if is_root {
            self.root_seen = true;
            self.root_namespaces(&mut attributes);
        } else if !self.root_seen {
            self.diagnose_next(len, "fb2::missing-root", "no `FictionBook` root element");
            self.open_root(sink);
        }
        let allowed = match self.open.last() {
            Some(parent) => parent.tag.allows(&tag),
            None => is_root,
        };
        if !allowed || matches!(tag, Tag::Other(_)) {
            self.diagnose(start, start + len, "fb2::misplaced-element", || {
                format!("`<{}>` isn't allowed here", tag.name())
            });
        }

        sink.start(&tag, attributes, self.origin(start));
        if empty {
            sink.end(tag, self.origin(start + len));
        } else {
            self.push_open(tag);
        }
        self.advance(len);
        true
    }

    fn start_tag_extent(&mut self, rest: &[u8], eof: bool) -> Extent {
        for (i, &b) in rest.iter().enumerate().skip(self.scanned.max(1)) {
            self.scan = match (self.scan, b) {
                (Scan::Quoted(_), b'<') => return Extent::Text(i),
                (Scan::Quoted(quote), _) if b == quote => Scan::Between,
                (Scan::Quoted(quote), _) => Scan::Quoted(quote),
                (_, b'>') => return Extent::Closed(i + 1),
                (_, b'<') => return Extent::Interrupted(i),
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

    /// Parse the attributes of a tag; `offset` is where `bytes` start in the input. Must agree
    /// with [`Machine::start_tag_extent`] on what is quoted.
    fn attributes<'a>(&mut self, bytes: &'a [u8], offset: usize) -> Vec<Attribute<'a>> {
        let skip_space = |from: usize| {
            bytes[from..]
                .iter()
                .position(|&b| !is_space(b))
                .map_or(bytes.len(), |i| from + i)
        };
        let find = |from: usize, end: &dyn Fn(u8) -> bool| {
            bytes[from..]
                .iter()
                .position(|&b| end(b))
                .map_or(bytes.len(), |i| from + i)
        };
        let mut attributes = Vec::new();
        let mut at = 0;
        loop {
            at = find(at, &|b| !is_space(b) && b != b'/');
            if at == bytes.len() {
                self.drop_repeated(&mut attributes, offset, offset + bytes.len());
                return attributes;
            }
            let name_start = at;
            at = find(at, &|b| is_space(b) || matches!(b, b'=' | b'/'));
            let written = self.decode(&bytes[name_start..at], offset + name_start);
            let name = xml::legal_name(written.clone());
            let equals = skip_space(at);
            let mut value = Cow::Borrowed("");
            let mut well_formed = false;
            if bytes.get(equals) == Some(&b'=') {
                let value_start = skip_space(equals + 1);
                match bytes.get(value_start) {
                    Some(&quote @ (b'"' | b'\'')) => {
                        let end = find(value_start + 1, &|b| b == quote);
                        value = self.attribute_value(
                            &bytes[value_start + 1..end],
                            offset + value_start + 1,
                        );
                        at = (end + 1).min(bytes.len());
                        well_formed = true;
                    }
                    _ => {
                        at = find(value_start, &is_space);
                        value = self.attribute_value(&bytes[value_start..at], offset + value_start);
                    }
                }
            }
            if !well_formed || name != written {
                self.diagnose(
                    offset + name_start,
                    offset + at,
                    "fb2::malformed-attribute",
                    || format!("attribute `{written}` has a malformed name or no quoted value"),
                );
            }
            attributes.push(Attribute { name, value });
        }
    }

    fn drop_repeated(&mut self, attributes: &mut Vec<Attribute<'_>>, start: usize, end: usize) {
        if attributes.len() < 2 {
            return;
        }
        let mut seen = HashSet::new();
        let keep: Vec<bool> = attributes.iter().map(|a| seen.insert(&*a.name)).collect();
        if keep.iter().all(|&keep| keep) {
            return;
        }
        let mut keep = keep.into_iter();
        attributes.retain(|a| {
            let keep = keep.next().unwrap_or(true);
            if !keep {
                self.diagnose(start, end, "fb2::repeated-attribute", || {
                    format!("attribute `{}` is repeated; only the first is kept", a.name)
                });
            }
            keep
        });
    }

    fn attribute_value<'a>(&mut self, bytes: &'a [u8], offset: usize) -> Cow<'a, str> {
        let raw = self.decode(bytes, offset);
        if !raw.contains(['&', '\t', '\n']) {
            return raw;
        }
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
            let resolved = after[len..]
                .starts_with(';')
                .then(|| self.entities.resolve(&after[..len]))
                .flatten();
            match resolved {
                Some(text) => {
                    value.push_str(&text);
                    rest = &after[len + 1..];
                }
                None => {
                    self.diagnose(
                        offset,
                        offset + bytes.len(),
                        "fb2::unknown-reference",
                        || "`&` doesn't start a known reference; kept as text".to_string(),
                    );
                    value.push('&');
                    rest = after;
                }
            }
        }
        value.push_str(rest);
        Cow::Owned(value)
    }

    fn end_tag<'a>(&mut self, buf: &'a [u8], eof: bool, sink: &mut impl Sink<'a>) -> bool {
        let rest = &buf[self.pos..];
        let from = self.scanned.max(2);
        let found = rest
            .get(from..)
            .and_then(|tail| tail.iter().position(|b| matches!(b, b'<' | b'>')));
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
        if name_len == 0 {
            self.not_markup(buf, 1);
            return true;
        }
        let start = self.here();
        let name = self.decode_name(&content[..name_len]);
        // The root may carry a prefix that `Machine::tag` doesn't strip.
        let tag = match self.tag(&name) {
            Tag::Other(name) if local_name(&name) == "FictionBook" && self.open.len() == 1 => {
                Tag::FictionBook
            }
            tag => tag,
        };
        let is_open = self.open_count.get(&tag).is_some_and(|&n| n > 0);
        let closed = rest[content_end] == b'>';
        if !closed && !is_open {
            self.not_markup(buf, content_end);
            return true;
        }
        let len = content_end + usize::from(closed);
        if !closed || !content[name_len..].iter().all(|&b| is_space(b)) {
            self.diagnose_next(len, "fb2::unclosed-tag", "malformed end tag");
        }
        if !is_open {
            self.diagnose(start, start + len, "fb2::stray-end-tag", || {
                format!("`</{name}>` closes nothing; ignored")
            });
            self.advance(len);
            return true;
        }
        self.flush(buf, sink);
        while let Some(open) = self.pop_open() {
            if open == tag {
                sink.end(open, self.origin(start + len));
                break;
            }
            self.diagnose(start, start + len, "fb2::unclosed-element", || {
                format!("`<{}>` is closed by `</{name}>`", open.name())
            });
            sink.end(open, self.origin(start));
        }
        self.advance(len);
        true
    }

    fn finish<'a>(&mut self, buf: &'a [u8], sink: &mut impl Sink<'a>) {
        if let Some((span, count)) = self.utf16.as_ref().and_then(Utf16::invalid_input) {
            let message = format!("invalid UTF-16 was replaced in {count} places, first here");
            self.diagnostics.push(
                Diagnostic::new(Severity::Warning, message)
                    .with_span(span)
                    .with_code("fb2::invalid-encoding"),
            );
        }
        self.flush(buf, sink);
        let end = self.here();
        if !self.root_seen {
            self.diagnose(0, end, "fb2::missing-root", || {
                "no `FictionBook` root element".to_string()
            });
            self.open_root(sink);
        }
        while let Some(open) = self.pop_open() {
            self.diagnose(end, end, "fb2::unclosed-element", || {
                format!("`<{}>` is never closed", open.name())
            });
            sink.end(open, self.origin(end));
        }
        self.finished = true;
    }

    // ── Elements ────────────────────────────────────────────────────────────

    fn tag(&self, name: &str) -> Tag {
        let local = match (&self.prefix, name.split_once(':')) {
            (Some(prefix), Some((p, local))) if p == prefix => local,
            _ => name,
        };
        Tag::from_name(local)
    }

    /// Start the root element that the input lacks.
    fn open_root<'a>(&mut self, sink: &mut impl Sink<'a>) {
        self.root_seen = true;
        sink.start(&Tag::FictionBook, Vec::new(), self.origin(self.here()));
        self.push_open(Tag::FictionBook);
    }

    fn root_namespaces(&mut self, attributes: &mut Vec<Attribute<'_>>) {
        // Prefixed names become unprefixed ones, which mean the same only if the default
        // namespace is, or on writing will be, FB2's.
        let is_fb2 = |a: &Attribute| {
            a.value
                .starts_with("http://www.gribuser.ru/xml/fictionbook/")
        };
        if attributes.iter().all(|a| a.name != "xmlns" || is_fb2(a)) {
            self.prefix = attributes
                .iter()
                .filter(|a| is_fb2(a))
                .find_map(|a| a.name.strip_prefix("xmlns:").map(str::to_string));
        }
        attributes.retain(|a| {
            !(a.name == "xmlns" && a.value == FB2_NAMESPACE
                || a.name == "xmlns:l" && a.value == XLINK_NAMESPACE)
        });
    }

    fn push_open(&mut self, tag: Tag) {
        *self.open_count.entry(tag.clone()).or_insert(0) += 1;
        let has_text = tag.has_text(self.open.last().map(|parent| &parent.tag));
        self.open.push(Open { tag, has_text });
    }

    fn pop_open(&mut self) -> Option<Tag> {
        let open = self.open.pop()?;
        if let Some(count) = self.open_count.get_mut(&open.tag) {
            *count -= 1;
        }
        Some(open.tag)
    }
}

pub(crate) fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

fn is_reference_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'#' | b'.' | b'-' | b'_' | b':' | 0x80..)
}
