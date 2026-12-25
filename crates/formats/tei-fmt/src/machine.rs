//! The parser: a state machine over the input bytes, shared by the readers.
//!
//! [`Machine::step`] consumes one token and reports what it means to a [`Sink`]. It never looks
//! further than the end of that token, and remembers how far it has scanned, so input that arrives
//! in pieces is not scanned again from the start of the token.
//!
//! Recovery from malformed XML, each case with a diagnostic: markup that isn't well-formed is
//! text; an end tag closes the elements left open inside the one it names; an end tag that names
//! no open element is text; elements still open at the end of the input are closed there.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rescribe_format_api::{Diagnostic, Severity, Span};
use xml_entities::{DtdEntities, EntityDeclKind, EntityResolver, Resolution, ResolveError, Source};

use crate::ast::AttrValue;
use crate::chars::{is_char, is_name};
use crate::encoding::Encoding;
use crate::events::Attrs;
use crate::tree::Sink;
use crate::utf16::Utf16;

struct Open {
    name: String,
    /// Offsets are into the input as it was given.
    tag: Span,
}

/// Character data not yet reported: more may follow.
enum Pending {
    None,
    /// An uninterrupted range of the buffer.
    Raw {
        start: usize,
        end: usize,
    },
    Owned {
        text: String,
        start: usize,
        end: usize,
    },
}

/// Where the scan of an unfinished start tag or doctype stands.
#[derive(Clone, Copy, PartialEq)]
enum Scan {
    /// In a tag's name, or in a doctype outside everything below.
    Start,
    /// Between a tag's attributes, or in an attribute's name.
    Between,
    AfterEquals,
    Unquoted,
    Quoted(u8),
    /// In a doctype's internal subset, which starts at `subset`.
    Subset {
        subset: usize,
    },
    SubsetQuoted {
        subset: usize,
        quote: u8,
    },
    /// `open` is the offset just after the opening delimiter.
    SubsetComment {
        subset: usize,
        open: usize,
    },
    SubsetInstruction {
        subset: usize,
        open: usize,
    },
}

/// Where a token ends, as a length from its start.
enum Extent {
    /// The token's end isn't in the buffer yet.
    Unknown,
    Closed(usize),
    /// Not a token; this much of it is text.
    Text(usize),
}

#[derive(Clone, Copy)]
enum Construct {
    Comment,
    Cdata,
    Doctype,
    Instruction,
}

impl Construct {
    fn delimiters(self) -> (&'static [u8], &'static [u8]) {
        match self {
            Construct::Comment => (b"<!--", b"-->"),
            Construct::Cdata => (b"<![CDATA[", b"]]>"),
            Construct::Doctype => (b"<!DOCTYPE", b">"),
            Construct::Instruction => (b"<?", b"?>"),
        }
    }
}

const BOM: &[u8] = b"\xEF\xBB\xBF";

/// Limits how much entity text is copied into attribute values, which hold plain strings: many
/// references to one long entity would otherwise need memory quadratic in the input.
const MAX_ATTRIBUTE_EXPANSION: usize = 1 << 24;

/// Limits the length of all entities' texts that are kept, for the same reason.
const MAX_REPLACEMENTS: usize = 1 << 24;

const MAX_DIAGNOSTICS: usize = 1000;

/// Why an entity isn't expanded: a diagnostic code and message.
type Refusal = (&'static str, &'static str);

const WITH_MARKUP: Refusal = (
    "tei::entity-with-markup",
    "the entity contains markup; its reference is kept",
);
const REFERS_TO_UNKNOWN: Refusal = (
    "tei::unexpanded-entity",
    "the entity refers to one whose text isn't known; its reference is kept",
);
const TOO_LARGE: Refusal = (
    "tei::unexpanded-entity",
    "the entities used stand for too much text; the reference is kept",
);

/// How the encoding is known before the XML declaration names one.
#[derive(Clone, Copy, PartialEq)]
enum Known {
    No,
    /// The caller has decoded the input to UTF-8.
    #[cfg(feature = "reader-ast")]
    ByCaller,
    /// By a byte order mark, or by the zero bytes of UTF-16.
    ByInput,
}

/// Offsets are into the whole input, as UTF-8 if it is UTF-16, unless noted otherwise.
pub(crate) struct Machine {
    encoding: Encoding,
    known: Known,
    /// Converts the input, if it is UTF-16.
    utf16: Option<Utf16>,
    /// Offset of the buffer's first byte.
    base: usize,
    /// Start of the next token in the buffer.
    pos: usize,
    /// How much of the next token has been scanned, and the state the scan was in.
    scanned: usize,
    scan: Scan,
    /// The internal subset of the doctype just scanned, relative to its start.
    subset: Option<(usize, usize)>,
    /// Kinds of construct, by [`Construct`], known not to be closed in the rest of the input, so
    /// that it isn't searched again for each one that is opened.
    unclosed: [bool; 4],
    pending: Pending,
    open: Vec<Open>,
    /// How many times each name is open, to recognize a stray end tag without searching `open`.
    open_count: HashMap<String, usize>,
    /// The doctype being scanned declares attributes.
    attribute_list: bool,
    doctype_seen: bool,
    /// The doctype refers to declarations that aren't in the document.
    external_declarations: bool,
    entities: EntityResolver,
    /// The texts of the entities referenced so far, and their total length.
    replacements: HashMap<String, Arc<str>>,
    replacements_len: usize,
    unexpandable: HashMap<String, Refusal>,
    expanded_in_attributes: usize,
    before_start: bool,
    /// Where the document starts: after the byte order mark, if there is one.
    document_start: usize,
    root_seen: bool,
    finished: bool,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

impl Default for Machine {
    fn default() -> Self {
        Machine {
            encoding: Encoding::Utf8,
            known: Known::No,
            utf16: None,
            base: 0,
            pos: 0,
            scanned: 0,
            scan: Scan::Start,
            subset: None,
            unclosed: [false; 4],
            pending: Pending::None,
            open: Vec::new(),
            open_count: HashMap::new(),
            attribute_list: false,
            doctype_seen: false,
            external_declarations: false,
            entities: EntityResolver::new(DtdEntities::empty()),
            replacements: HashMap::new(),
            replacements_len: 0,
            unexpandable: HashMap::new(),
            expanded_in_attributes: 0,
            before_start: true,
            document_start: 0,
            root_seen: false,
            finished: false,
            diagnostics: Vec::new(),
        }
    }
}

impl Machine {
    /// A machine for input that is UTF-8 whatever its XML declaration says.
    #[cfg(feature = "reader-ast")]
    pub(crate) fn for_decoded_input() -> Self {
        Machine {
            known: Known::ByCaller,
            ..Machine::default()
        }
    }

    /// A machine for UTF-16 input, and the start of that input, converted: its first bytes are
    /// `chunk`, and more follow.
    pub(crate) fn for_unfinished_utf16(converter: Utf16, chunk: &[u8]) -> (Self, Vec<u8>) {
        let mut machine = Machine {
            known: Known::ByInput,
            utf16: Some(converter),
            ..Machine::default()
        };
        let mut buf = Vec::with_capacity(chunk.len() / 2);
        machine.receive(chunk, &mut buf);
        (machine, buf)
    }

    /// A machine for UTF-16 input, and that input, converted.
    #[cfg(any(feature = "reader-ast", feature = "reader-streaming"))]
    pub(crate) fn for_utf16(converter: Utf16, input: &[u8]) -> (Self, Vec<u8>) {
        let (mut machine, mut buf) = Machine::for_unfinished_utf16(converter, input);
        machine.receive_end(&mut buf);
        (machine, buf)
    }

    /// Append more input to the buffer.
    pub(crate) fn receive(&mut self, chunk: &[u8], buf: &mut Vec<u8>) {
        match &mut self.utf16 {
            Some(converter) => converter.push(chunk, buf),
            None => buf.extend_from_slice(chunk),
        }
    }

    /// There is no more input.
    pub(crate) fn receive_end(&mut self, buf: &mut Vec<u8>) {
        if let Some(converter) = &mut self.utf16 {
            converter.finish(buf);
        }
    }

    /// Consume the next token of `buf`, or finish the document at the end of input. False if there
    /// is nothing more to do, or nothing until more input arrives.
    ///
    /// `buf` must be the same from call to call, except that it may grow, and lose the bytes given
    /// to [`Machine::discard`].
    pub(crate) fn step<'a>(&mut self, buf: &'a [u8], eof: bool, sink: &mut impl Sink<'a>) -> bool {
        if self.finished || (self.before_start && !self.byte_order_mark(buf, eof)) {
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
                if let Some(i) = rest[..len].windows(3).position(|w| w == b"]]>") {
                    let at = self.here() + i;
                    let message = "`]]>` isn't allowed in text";
                    self.diagnose(at, at + 3, "tei::cdata-end-in-text", message);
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
    /// [`Machine::consumed`].
    #[cfg(feature = "reader-batch")]
    pub(crate) fn discard(&mut self, len: usize) {
        self.base += len;
        self.pos -= len;
        if let Pending::Raw { start, end } = &mut self.pending {
            *start -= len;
            *end -= len;
        }
        if let Some(converter) = &mut self.utf16 {
            let start = match self.pending {
                Pending::Owned { start, .. } => start,
                _ => self.base,
            };
            converter.forget_before(start);
        }
    }

    fn source_offset(&self, offset: usize) -> usize {
        match &self.utf16 {
            Some(converter) => converter.source_offset(offset),
            None => offset,
        }
    }

    /// Where `span` is in the input as it was given.
    fn source(&self, span: Span) -> Span {
        Span::new(self.source_offset(span.start), self.source_offset(span.end))
    }

    fn here(&self) -> usize {
        self.base + self.pos
    }

    fn advance(&mut self, len: usize) {
        self.pos += len;
        self.scanned = 0;
        self.scan = Scan::Start;
    }

    fn diagnose(
        &mut self,
        start: usize,
        end: usize,
        code: &'static str,
        message: impl Into<String>,
    ) {
        let span = self.source(Span::new(start, end));
        self.diagnose_source(span, code, message);
    }

    /// Diagnose what is at `span` in the input as it was given.
    fn diagnose_source(&mut self, span: Span, code: &'static str, message: impl Into<String>) {
        let diagnostic = match self.diagnostics.len() {
            0..MAX_DIAGNOSTICS => Diagnostic::new(Severity::Warning, message).with_code(code),
            MAX_DIAGNOSTICS => Diagnostic::new(Severity::Warning, "more problems aren't reported")
                .with_code("tei::too-many-diagnostics"),
            _ => return,
        };
        self.diagnostics.push(diagnostic.with_span(span));
    }

    /// Diagnose content that can only be in an element, if it isn't in one.
    fn diagnose_outside_root(&mut self, start: usize, end: usize) {
        if self.open.is_empty() {
            let message = "content outside the root element";
            self.diagnose(start, end, "tei::misplaced-text", message);
        }
    }

    /// Diagnose the next `len` bytes.
    fn diagnose_next(&mut self, len: usize, code: &'static str, message: impl Into<String>) {
        let start = self.here();
        self.diagnose(start, start + len, code, message);
    }

    /// Decode `bytes`, which start at `offset` in the input, and normalize line ends as XML
    /// requires (section 2.11).
    fn decode<'a>(&mut self, bytes: &'a [u8], offset: usize) -> Cow<'a, str> {
        let (text, mut valid) = self.encoding.decode(bytes);
        let end = offset + bytes.len();
        if let Some(converter) = &self.utf16 {
            valid = converter.is_valid(offset, end);
        }
        if !valid {
            let message = "bytes that aren't valid in the document's encoding";
            self.diagnose(offset, end, "tei::invalid-encoding", message);
        }
        if !text.chars().all(is_char) {
            let message = "a character that XML forbids";
            self.diagnose(offset, end, "tei::forbidden-character", message);
        }
        normalize_line_ends(text)
    }

    /// Skip the byte order mark. False if more input is needed to recognize it.
    fn byte_order_mark(&mut self, buf: &[u8], eof: bool) -> bool {
        if buf.starts_with(BOM) {
            self.advance(BOM.len());
            self.document_start = BOM.len();
            if self.known == Known::No {
                self.known = Known::ByInput;
            }
        } else if !eof && BOM.starts_with(buf) {
            return false;
        }
        self.before_start = false;
        true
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
        let (mut all, start) = match std::mem::replace(&mut self.pending, Pending::None) {
            Pending::None => (String::new(), self.here()),
            Pending::Raw { start, end } => {
                let start_offset = self.base + start;
                let before = self.decode(&buf[start..end], start_offset).into_owned();
                (before, start_offset)
            }
            Pending::Owned { text, start, .. } => (text, start),
        };
        all.push_str(text);
        self.pending = Pending::Owned {
            text: all,
            start,
            end: self.here() + len,
        };
        self.advance(len);
    }

    /// Take the next `len` bytes, which look like markup but aren't well-formed, as text.
    fn not_markup(&mut self, buf: &[u8], len: usize, message: impl Into<String>) {
        self.diagnose_next(len, "tei::malformed-markup", message);
        self.push_raw(buf, len);
    }

    /// Report the pending character data.
    fn flush<'a>(&mut self, buf: &'a [u8], sink: &mut impl Sink<'a>) {
        let (text, span) = match std::mem::replace(&mut self.pending, Pending::None) {
            Pending::None => return,
            Pending::Raw { start, end } => {
                let span = Span::new(self.base + start, self.base + end);
                (self.decode(&buf[start..end], span.start), span)
            }
            Pending::Owned { text, start, end } => (Cow::Owned(text), Span::new(start, end)),
        };
        if !text.bytes().all(is_space) {
            self.diagnose_outside_root(span.start, span.end);
        }
        sink.text(text, self.source(span));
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
        if rest.get(len) == Some(&b';') {
            let diagnosed = self.diagnostics.len();
            let name = self.decode(&rest[1..len], start + 1);
            if let Some(c) = predefined(&name) {
                self.push_text(buf, c.encode_utf8(&mut [0; 4]), len + 1);
                return true;
            }
            if is_name(&name) {
                self.flush(buf, sink);
                let span = Span::new(start, start + len + 1);
                self.diagnose_outside_root(span.start, span.end);
                let replacement = self.replacement(&name, span);
                sink.entity_ref(name, replacement, self.source(span));
                self.advance(len + 1);
                return true;
            }
            // It is decoded again as text.
            self.diagnostics.truncate(diagnosed);
        }
        self.diagnose_next(
            len,
            "tei::malformed-reference",
            "`&` doesn't start a reference; kept as text",
        );
        self.push_raw(buf, len);
        true
    }

    /// The text that entity `name`, referenced at `span`, stands for.
    fn replacement(&mut self, name: &str, span: Span) -> Option<Arc<str>> {
        if let Some(known) = self.replacements.get(name) {
            return Some(known.clone());
        }
        let (code, message) = match self.unexpandable.get(name) {
            Some(&refusal) => refusal,
            None => match self.expand(name) {
                Ok((text, source)) => {
                    if source == Source::Standard && !self.external_declarations {
                        let message =
                            format!("entity `{name}` isn't declared; given its meaning in HTML");
                        self.diagnose(span.start, span.end, "tei::undeclared-entity", message);
                    }
                    return Some(text);
                }
                Err(refusal) => refusal,
            },
        };
        self.diagnose(span.start, span.end, code, format!("`&{name};`: {message}"));
        None
    }

    /// Look up an entity and keep its text.
    fn expand(&mut self, name: &str) -> Result<(Arc<str>, Source), Refusal> {
        let (text, source) = match self.entities.try_resolve(name) {
            Ok(Resolution::Resolved { text, source }) => (text, source),
            // The unknown names aren't remembered: a document can use any number of them.
            Ok(Resolution::Unknown) => {
                return Err((
                    "tei::undeclared-entity",
                    "the entity isn't declared in the document; its reference is kept",
                ));
            }
            Ok(Resolution::ExternalUnresolved { .. }) => {
                return Err((
                    "tei::external-entity",
                    "the entity is in another file, which isn't read; its reference is kept",
                ));
            }
            Err(ResolveError::Recursive) => {
                return Err((
                    "tei::recursive-entity",
                    "the entity refers to itself; its reference is kept",
                ));
            }
            Err(_) => return Err(TOO_LARGE),
        };
        if self.replacements_len + text.len() > MAX_REPLACEMENTS {
            self.unexpandable.insert(name.to_string(), TOO_LARGE);
            return Err(TOO_LARGE);
        }
        self.replacements_len += text.len();
        let text: Arc<str> = Arc::from(text);
        self.replacements.insert(name.to_string(), text.clone());
        Ok((text, source))
    }

    // ── Markup ──────────────────────────────────────────────────────────────

    fn markup<'a>(&mut self, buf: &'a [u8], eof: bool, sink: &mut impl Sink<'a>) -> bool {
        let rest = &buf[self.pos..];
        match rest.get(1) {
            None if !eof => return false,
            Some(b'/') => return self.end_tag(buf, eof, sink),
            Some(b'?') => return self.construct(buf, eof, Construct::Instruction, sink),
            Some(b'!') => {
                for kind in [Construct::Comment, Construct::Cdata, Construct::Doctype] {
                    let (open, _) = kind.delimiters();
                    if rest.starts_with(open) {
                        return self.construct(buf, eof, kind, sink);
                    }
                    if !eof && open.starts_with(rest) {
                        return false;
                    }
                }
            }
            Some(&b) if b.is_ascii_alphabetic() || matches!(b, b'_' | b':') || b >= 0x80 => {
                return self.start_tag(buf, eof, sink);
            }
            _ => {}
        }
        self.not_markup(buf, 1, "`<` doesn't start any markup; kept as text");
        true
    }

    /// Extent of a token that runs from its `open` bytes long start to `close`.
    fn delimited(&mut self, rest: &[u8], open: usize, close: &[u8], eof: bool) -> Extent {
        let from = self.scanned.max(open);
        let found = rest
            .get(from..)
            .and_then(|tail| tail.windows(close.len()).position(|w| w == close));
        match found {
            Some(i) => Extent::Closed(from + i + close.len()),
            None if eof => Extent::Text(1),
            None => {
                self.scanned = (rest.len() + 1).saturating_sub(close.len()).max(open);
                Extent::Unknown
            }
        }
    }

    fn doctype_extent(&mut self, rest: &[u8], open: usize, eof: bool) -> Extent {
        for (i, &b) in rest.iter().enumerate().skip(self.scanned.max(open)) {
            let after = |delimiter: &[u8]| rest[..=i].ends_with(delimiter);
            self.scan = match (self.scan, b) {
                (Scan::Quoted(quote), _) if b == quote => Scan::Start,
                (Scan::Start, b'"' | b'\'') => Scan::Quoted(b),
                (Scan::Start, b'[') => Scan::Subset { subset: i + 1 },
                (Scan::Start, b'>') => return Extent::Closed(i + 1),
                (Scan::Subset { .. }, b'T') if after(b"<!ATTLIST") => {
                    self.attribute_list = true;
                    self.scan
                }
                (Scan::Subset { subset }, b']') => {
                    self.subset = Some((subset, i));
                    Scan::Start
                }
                (Scan::Subset { subset }, b'"' | b'\'') => Scan::SubsetQuoted { subset, quote: b },
                (Scan::Subset { subset }, b'-') if after(b"<!--") => Scan::SubsetComment {
                    subset,
                    open: i + 1,
                },
                (Scan::Subset { subset }, b'?') if after(b"<?") => Scan::SubsetInstruction {
                    subset,
                    open: i + 1,
                },
                (Scan::SubsetQuoted { subset, quote }, _) if b == quote => Scan::Subset { subset },
                (Scan::SubsetComment { subset, open }, b'>') if i >= open + 2 && after(b"-->") => {
                    Scan::Subset { subset }
                }
                (Scan::SubsetInstruction { subset, open }, b'>') if i > open && after(b"?>") => {
                    Scan::Subset { subset }
                }
                (scan, _) => scan,
            };
        }
        self.scanned = rest.len();
        if eof {
            Extent::Text(1)
        } else {
            Extent::Unknown
        }
    }

    /// Take a comment, CDATA section, processing instruction or doctype.
    fn construct<'a>(
        &mut self,
        buf: &'a [u8],
        eof: bool,
        kind: Construct,
        sink: &mut impl Sink<'a>,
    ) -> bool {
        let rest = &buf[self.pos..];
        let (open, close) = kind.delimiters();
        let extent = if self.unclosed[kind as usize] {
            Extent::Text(1)
        } else if matches!(kind, Construct::Doctype) {
            match rest.get(open.len()) {
                None if !eof => return false,
                Some(&b) if is_space(b) => self.doctype_extent(rest, open.len(), eof),
                _ => {
                    self.not_markup(buf, 1, "malformed doctype; kept as text");
                    return true;
                }
            }
        } else {
            self.delimited(rest, open.len(), close, eof)
        };
        let len = match extent {
            Extent::Unknown => return false,
            Extent::Closed(len) => len,
            Extent::Text(len) => {
                self.unclosed[kind as usize] = true;
                let message = format!(
                    "`{}` without `{}`; kept as text",
                    String::from_utf8_lossy(open),
                    String::from_utf8_lossy(close)
                );
                self.not_markup(buf, len, message);
                return true;
            }
        };
        let span = Span::new(self.here(), self.here() + len);
        self.flush(buf, sink);
        let raw = &rest[open.len()..len - close.len()];
        let content_start = span.start + open.len();
        match kind {
            Construct::Comment => {
                let content = self.decode(raw, content_start);
                if content.contains("--") || content.ends_with('-') {
                    self.diagnose(
                        span.start,
                        span.end,
                        "tei::malformed-comment",
                        "`--` isn't allowed in a comment",
                    );
                }
                sink.comment(content, self.source(span));
            }
            Construct::Cdata => {
                self.diagnose_outside_root(span.start, span.end);
                let content = self.decode(raw, content_start);
                sink.cdata(content, self.source(span));
            }
            Construct::Doctype => {
                let content = trim_start(self.decode(raw, content_start));
                let subset = self.subset.take().map(|(from, to)| &rest[from..to]);
                if self.doctype_seen || self.root_seen {
                    let message = "a doctype can only come once, before the root element; ignored";
                    self.diagnose(span.start, span.end, "tei::misplaced-doctype", message);
                } else {
                    self.doctype_seen = true;
                    self.declarations(&content, subset, span);
                }
                sink.doctype(content, self.source(span));
            }
            Construct::Instruction => self.instruction(raw, span, sink),
        }
        self.advance(len);
        true
    }

    /// Take in what a doctype declares.
    fn declarations(&mut self, content: &str, subset: Option<&[u8]>, doctype: Span) {
        let after_name = content
            .split_once(|c| matches!(c, ' ' | '\t' | '\n'))
            .map_or("", |(_, rest)| rest.trim_ascii_start());
        self.external_declarations =
            after_name.starts_with("SYSTEM") || after_name.starts_with("PUBLIC");
        let Some(subset) = subset else { return };
        // The doctype's content has been decoded with diagnostics already.
        let subset = normalize_line_ends(self.encoding.decode(subset).0);
        self.external_declarations |= subset
            .split('%')
            .skip(1)
            .any(|rest| rest.starts_with(crate::chars::is_name_start));
        if self.attribute_list {
            self.diagnose(
                doctype.start,
                doctype.end,
                "tei::attribute-declarations",
                "the doctype declares attributes; their default values aren't added, and white \
                 space in their values isn't collapsed",
            );
        }
        let (declared, diagnostics) = DtdEntities::parse_subset(&subset);
        for d in diagnostics {
            self.diagnose(
                doctype.start,
                doctype.end,
                "tei::malformed-subset",
                format!("DOCTYPE internal subset: {d}"),
            );
        }
        self.entities = EntityResolver::new(declared);
        self.unexpandable = unexpandable(&self.entities);
    }

    /// Take a processing instruction, whose content is `raw`, or an XML declaration.
    fn instruction<'a>(&mut self, raw: &'a [u8], span: Span, sink: &mut impl Sink<'a>) {
        let start = span.start + 2;
        let content = self.decode(raw, start);
        let target_len = content.bytes().position(is_space).unwrap_or(content.len());
        if span.start == self.document_start
            && &content[..target_len] == "xml"
            && let Some(decl) = self.declaration(&raw[target_len..], start + target_len)
        {
            let (version, encoding, standalone) = decl;
            let version_is_valid = version
                .strip_prefix("1.")
                .is_some_and(|minor| minor.bytes().all(|b| b.is_ascii_digit()));
            let encoding_is_valid = encoding
                .as_ref()
                .is_none_or(|name| name.starts_with(|c: char| c.is_ascii_alphabetic()));
            if !version_is_valid
                || !encoding_is_valid
                || !matches!(standalone.as_deref(), None | Some("yes" | "no"))
            {
                let message = "the XML declaration has an invalid value";
                self.diagnose(span.start, span.end, "tei::malformed-declaration", message);
            }
            if let Some(name) = &encoding {
                self.declared_encoding(name, span);
            }
            sink.declaration(version, encoding, standalone, self.source(span));
            return;
        }
        let (target, data) = match content {
            Cow::Borrowed(content) => {
                let (target, data) = content.split_at(target_len);
                (Cow::Borrowed(target), Cow::Borrowed(data))
            }
            Cow::Owned(mut target) => {
                let data = target.split_off(target_len);
                (Cow::Owned(target), Cow::Owned(data))
            }
        };
        if target.eq_ignore_ascii_case("xml") {
            self.diagnose(
                span.start,
                span.end,
                "tei::malformed-declaration",
                "misplaced or malformed XML declaration; kept as a processing instruction",
            );
        } else if !is_name(&target) {
            self.diagnose(
                span.start,
                span.end,
                "tei::malformed-instruction",
                "processing instruction without a valid target",
            );
        }
        sink.instruction(target, trim_start(data), self.source(span));
    }

    /// Use the encoding that the XML declaration names for the rest of the input.
    fn declared_encoding(&mut self, name: &str, declaration: Span) {
        let is_utf16 = self.utf16.is_some();
        let problem = match (self.known, Encoding::from_name(name)) {
            #[cfg(feature = "reader-ast")]
            (Known::ByCaller, _) => return,
            (Known::ByInput, Some(Encoding::Utf16 { .. })) if is_utf16 => return,
            (Known::ByInput, Some(Encoding::Utf8 | Encoding::Ascii)) if !is_utf16 => return,
            (Known::ByInput, _) => {
                let found = if is_utf16 { "UTF-16" } else { "UTF-8" };
                format!("the document is {found}, not `{name}`")
            }
            (Known::No, Some(Encoding::Utf16 { .. })) => {
                format!("the document isn't `{name}`; read as UTF-8")
            }
            (Known::No, Some(encoding)) => {
                self.encoding = encoding;
                return;
            }
            (Known::No, None) => format!("encoding `{name}` isn't supported; read as UTF-8"),
        };
        self.diagnose(
            declaration.start,
            declaration.end,
            "tei::unsupported-encoding",
            problem,
        );
    }

    /// Parse an XML declaration's pseudo-attributes: version, encoding and standalone. `None`
    /// unless they are the right ones in the right order.
    #[allow(clippy::type_complexity)]
    fn declaration<'a>(
        &mut self,
        bytes: &'a [u8],
        offset: usize,
    ) -> Option<(Cow<'a, str>, Option<Cow<'a, str>>, Option<Cow<'a, str>>)> {
        if !bytes.is_ascii() || bytes.contains(&b'&') {
            return None;
        }
        let is_value = |v: &str| {
            !v.is_empty()
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        };
        let mut attrs = self.attributes(bytes, offset)?.into_iter().peekable();
        let mut take = |name: &str| {
            attrs
                .next_if(|(n, v)| n == name && is_value(v.as_str()))
                .map(|(_, v)| v.into_text())
        };
        let version = take("version")?;
        let encoding = take("encoding");
        let standalone = take("standalone");
        attrs
            .next()
            .is_none()
            .then_some((version, encoding, standalone))
    }

    // ── Elements ────────────────────────────────────────────────────────────

    fn start_tag<'a>(&mut self, buf: &'a [u8], eof: bool, sink: &mut impl Sink<'a>) -> bool {
        let rest = &buf[self.pos..];
        let len = match self.start_tag_extent(rest, eof) {
            Extent::Unknown => return false,
            Extent::Closed(len) => len,
            Extent::Text(len) => {
                self.not_markup(buf, len, "start tag without `>`; kept as text");
                return true;
            }
        };
        let content = &rest[1..len - 1];
        let (content, empty) = match content.strip_suffix(b"/") {
            Some(content) => (content, true),
            None => (content, false),
        };
        let name_len = content
            .iter()
            .position(|&b| is_space(b))
            .unwrap_or(content.len());
        let span = Span::new(self.here(), self.here() + len);
        let diagnosed = self.diagnostics.len();
        let name = self.decode(&content[..name_len], span.start + 1);
        let attrs = if is_name(&name) {
            self.attributes(&content[name_len..], span.start + 1 + name_len)
        } else {
            None
        };
        let Some(attrs) = attrs else {
            // It is decoded again as text.
            self.diagnostics.truncate(diagnosed);
            self.not_markup(buf, len, "malformed start tag; kept as text");
            return true;
        };
        self.flush(buf, sink);
        if self.open.is_empty() && std::mem::replace(&mut self.root_seen, true) {
            self.diagnose_next(len, "tei::second-root", "more than one root element");
        }
        if empty {
            sink.empty(name, attrs, self.source(span));
        } else {
            *self.open_count.entry(name.to_string()).or_insert(0) += 1;
            self.open.push(Open {
                name: name.to_string(),
                tag: self.source(span),
            });
            sink.start(name, attrs, self.source_offset(span.start));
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

    /// Parse the attributes of a tag; `offset` is where `bytes` start in the input. `None` if one
    /// has no valid name. Must agree with [`Machine::start_tag_extent`] on what is quoted.
    fn attributes<'a>(&mut self, bytes: &'a [u8], offset: usize) -> Option<Attrs<'a>> {
        let find = |from: usize, end: &dyn Fn(u8) -> bool| {
            bytes[from..]
                .iter()
                .position(|&b| end(b))
                .map_or(bytes.len(), |i| from + i)
        };
        let not_space = |b| !is_space(b);
        let mut attrs: Attrs<'a> = Vec::new();
        let mut at = 0;
        loop {
            let name_start = find(at, &not_space);
            if name_start == bytes.len() {
                break;
            }
            let mut well_formed = name_start > at;
            at = find(name_start, &|b| is_space(b) || b == b'=');
            let name = self.decode(&bytes[name_start..at], offset + name_start);
            if !is_name(&name) {
                return None;
            }
            let equals = find(at, &not_space);
            let mut value = AttrValue::default();
            if bytes.get(equals) == Some(&b'=') {
                let value_start = find(equals + 1, &not_space);
                match bytes.get(value_start) {
                    Some(&quote @ (b'"' | b'\'')) => {
                        let end = find(value_start + 1, &|b| b == quote);
                        value = self.attribute_value(
                            &bytes[value_start + 1..end],
                            offset + value_start + 1,
                        );
                        at = (end + 1).min(bytes.len());
                        well_formed &= end < bytes.len();
                    }
                    _ => {
                        at = find(value_start, &is_space);
                        value = self.attribute_value(&bytes[value_start..at], offset + value_start);
                        well_formed = false;
                    }
                }
            } else {
                well_formed = false;
            }
            if !well_formed {
                self.diagnose(
                    offset + name_start,
                    offset + at,
                    "tei::malformed-attribute",
                    format!("attribute `{name}` lacks a quoted value or a space before it"),
                );
            }
            attrs.push((name, value));
        }
        if attrs.len() > 1 {
            let mut seen = HashSet::with_capacity(attrs.len());
            for (name, _) in &attrs {
                if !seen.insert(name) {
                    self.diagnose(
                        offset,
                        offset + bytes.len(),
                        "tei::duplicate-attribute",
                        format!("attribute `{name}` is given more than once"),
                    );
                }
            }
        }
        Some(attrs)
    }

    /// Normalize an attribute value as XML requires (section 3.3.3): references are replaced, and
    /// literal white space, in entities too, becomes spaces.
    fn attribute_value<'a>(&mut self, bytes: &'a [u8], offset: usize) -> AttrValue<'a> {
        let raw = self.decode(bytes, offset);
        if !raw.contains(['&', '\t', '\n']) {
            return raw.into();
        }
        let span = Span::new(offset, offset + bytes.len());
        let mut value = AttrValue::default();
        let mut rest = &*raw;
        while let Some(i) = rest.find(['&', '\t', '\n']) {
            value.push_str(&rest[..i]);
            let after = &rest[i + 1..];
            if !rest[i..].starts_with('&') {
                value.push_str(" ");
                rest = after;
                continue;
            }
            let len = after
                .bytes()
                .position(|b| !is_reference_byte(b))
                .unwrap_or(after.len());
            let name = &after[..len];
            rest = after;
            if after[len..].starts_with(';') {
                if let Some(c) = predefined(name) {
                    value.push_str(c.encode_utf8(&mut [0; 4]));
                    rest = &after[len + 1..];
                    continue;
                }
                if is_name(name) {
                    let replacement = self.replacement_in_attribute(name, span);
                    value.push_entity_ref(name, replacement.as_deref());
                    rest = &after[len + 1..];
                    continue;
                }
            }
            self.diagnose(
                span.start,
                span.end,
                "tei::malformed-reference",
                "`&` that doesn't start a reference in an attribute value; kept as text",
            );
            value.push_str("&");
        }
        value.push_str(rest);
        value
    }

    fn replacement_in_attribute(&mut self, name: &str, span: Span) -> Option<String> {
        let text = self.replacement(name, span)?;
        if self.expanded_in_attributes + text.len() > MAX_ATTRIBUTE_EXPANSION {
            let (code, message) = TOO_LARGE;
            self.diagnose(span.start, span.end, code, format!("`&{name};`: {message}"));
            return None;
        }
        self.expanded_in_attributes += text.len();
        Some(text.replace(['\t', '\n', '\r'], " "))
    }

    fn end_tag<'a>(&mut self, buf: &'a [u8], eof: bool, sink: &mut impl Sink<'a>) -> bool {
        let rest = &buf[self.pos..];
        let from = self.scanned.max(2);
        let found = rest
            .get(from..)
            .and_then(|tail| tail.iter().position(|b| matches!(b, b'<' | b'>')));
        let content_end = match found {
            Some(i) => from + i,
            None if eof => rest.len(),
            None => {
                self.scanned = rest.len();
                return false;
            }
        };
        if rest.get(content_end) != Some(&b'>') {
            self.not_markup(buf, content_end, "end tag without `>`; kept as text");
            return true;
        }
        let len = content_end + 1;
        let span = Span::new(self.here(), self.here() + len);
        let diagnosed = self.diagnostics.len();
        let name = self.decode(rest[2..content_end].trim_ascii_end(), span.start + 2);
        if !self.open_count.contains_key(&*name) {
            // It is decoded again as text.
            self.diagnostics.truncate(diagnosed);
            let message = format!("`</{name}>` closes nothing; kept as text");
            self.not_markup(buf, len, message);
            return true;
        }
        self.flush(buf, sink);
        while let Some(open) = self.pop_open() {
            if open.name == *name {
                sink.end(open.name.into(), self.source_offset(span.end));
                break;
            }
            let message = format!("`<{}>` isn't closed before `</{name}>`", open.name);
            self.diagnose_source(open.tag, "tei::unclosed-element", message);
            sink.end(open.name.into(), self.source_offset(span.start));
        }
        self.advance(len);
        true
    }

    fn pop_open(&mut self) -> Option<Open> {
        let open = self.open.pop()?;
        if let Some(count) = self.open_count.get_mut(&open.name) {
            *count -= 1;
            if *count == 0 {
                self.open_count.remove(&open.name);
            }
        }
        Some(open)
    }

    fn finish<'a>(&mut self, buf: &'a [u8], sink: &mut impl Sink<'a>) {
        self.flush(buf, sink);
        let end = self.here();
        if !self.root_seen {
            self.diagnose(end, end, "tei::no-root", "the document has no root element");
        }
        let end = self.source_offset(end);
        while let Some(open) = self.pop_open() {
            let message = format!("`<{}>` is never closed", open.name);
            self.diagnose_source(open.tag, "tei::unclosed-element", message);
            sink.end(open.name.into(), end);
        }
        self.finished = true;
    }
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

fn trim_start(text: Cow<'_, str>) -> Cow<'_, str> {
    let is_space = |c| matches!(c, ' ' | '\t' | '\n' | '\r');
    match text {
        Cow::Borrowed(text) => Cow::Borrowed(text.trim_start_matches(is_space)),
        Cow::Owned(text) => Cow::Owned(text.trim_start_matches(is_space).to_string()),
    }
}

fn is_reference_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'#' | b'.' | b'-' | b'_' | b':') || b >= 0x80
}

/// Line ends as XML has them read (section 2.11).
fn normalize_line_ends(text: Cow<'_, str>) -> Cow<'_, str> {
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        text
    }
}

/// The declared entities with no text of their own to put in the place of a reference: those that
/// contain markup or refer to an unknown entity, or to another such entity.
fn unexpandable(entities: &EntityResolver) -> HashMap<String, Refusal> {
    let declared = entities.declared();
    let mut users: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut with_markup = Vec::new();
    let mut refer_to_unknown = Vec::new();
    for decl in declared.iter() {
        let EntityDeclKind::Internal(value) = &decl.kind else {
            continue;
        };
        // Character references to `<` have been replaced already: this one is markup, unlike
        // `&lt;`.
        if value.contains('<') {
            with_markup.push(&*decl.name);
        }
        let names = value.split('&').skip(1).filter_map(|rest| {
            let (name, _) = rest.split_once(';')?;
            (is_name(name) && predefined(name).is_none()).then_some(name)
        });
        for name in names {
            match declared.get(name).map(|decl| &decl.kind) {
                Some(EntityDeclKind::Internal(_)) => {
                    users.entry(name).or_default().push(&decl.name);
                }
                None if entities.resolve(name).text().is_some() => {}
                _ => refer_to_unknown.push(&*decl.name),
            }
        }
    }
    let mut found = HashMap::new();
    for (mut pending, refusal) in [
        (with_markup, WITH_MARKUP),
        (refer_to_unknown, REFERS_TO_UNKNOWN),
    ] {
        while let Some(name) = pending.pop() {
            if !found.contains_key(name) {
                found.insert(name.to_string(), refusal);
                pending.extend(users.get(name).into_iter().flatten());
            }
        }
    }
    found
}

/// The character a character reference (`#233`, `#xE9`) or predefined entity stands for.
fn predefined(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "apos" => Some('\''),
        "quot" => Some('"'),
        _ => {
            let digits = name.strip_prefix('#')?;
            let (digits, radix) = match digits.strip_prefix('x') {
                Some(hex) => (hex, 16),
                None => (digits, 10),
            };
            u32::from_str_radix(digits, radix)
                .ok()
                .and_then(char::from_u32)
                .filter(|&c| is_char(c))
        }
    }
}
