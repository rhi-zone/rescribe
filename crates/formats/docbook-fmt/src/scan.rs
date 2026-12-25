//! The tokenizer behind all three reader APIs.
//!
//! [`Scanner::next`] takes a window of the document and gives the next part
//! of it to a [`Sink`], unless the window ends inside a construct and more
//! input may come. `parse()` and `events()` pass the whole input; the chunked
//! readers pass what they have buffered and drop the part that
//! [`Scanner::compact`] says is done. Progress inside an unfinished construct is kept in a [`Probe`], so
//! feeding byte by byte doesn't rescan it.
//!
//! XML makes every malformed document a fatal error. This reader recovers:
//! a `<` or `&` that doesn't start a complete construct is text, and so is an
//! end tag that matches no open element. An end tag that matches an outer
//! element closes the ones inside it. Each recovery has a [`Diagnostic`], and
//! so has what XML forbids but does no harm, such as `--` in a comment.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use xml_entities::DtdEntities;

use crate::ast::{AttrStyle, Attribute, Diagnostic, Severity, Span, XmlDecl};
use crate::chars::{is_char, is_name as is_xml_name};
use crate::charset::Charset;
use crate::entities::{Entities, Expansion};
use crate::sink::Sink;
use crate::utf16::Utf16;

const MAX_DIAGNOSTICS: usize = 1000;
const BOM: &[u8] = b"\xEF\xBB\xBF";

/// What is known about the input before its XML declaration.
#[derive(Clone, Copy, PartialEq)]
enum Encoding {
    Unknown,
    /// By a byte order mark, or by the zero bytes of UTF-16.
    Detected,
    /// The caller has decoded it to UTF-8, whatever the declaration says.
    Decoded,
}

/// All offsets are relative to the window, except `base` and `doc_start`. If
/// the input is UTF-16, the window has it as UTF-8.
pub(crate) struct Scanner {
    /// Document offset of the window's first byte.
    base: usize,
    /// Start of the current text run or markup.
    pos: usize,
    /// Where scanning the text run continues.
    scan: usize,
    /// The run up to here is in `owned`, if that is set.
    copied: usize,
    /// The run's text so far, once it differs from the source.
    owned: Option<String>,
    probe: Option<Probe>,
    /// What ends the text run before `scan`, found but not yet delivered.
    stop: Option<Stop>,
    open: OpenElements,
    charset: Charset,
    encoding: Encoding,
    /// Converts the input, if it is UTF-16.
    utf16: Option<Utf16>,
    entities: Entities,
    /// The input is an entity's text, which needs no root element.
    fragment: bool,
    root_seen: bool,
    doctype_seen: bool,
    started: bool,
    ended: bool,
    /// Document offset after the byte order mark, where `<?xml` may stand.
    doc_start: usize,
    /// Kinds of construct that were found to have no terminator. Looking for
    /// one again each time would take quadratic time.
    unclosed: Unclosed,
    diagnostics: Vec<Diagnostic>,
}

#[derive(Default)]
struct Unclosed {
    comment: bool,
    cdata: bool,
    pi: bool,
    doctype: bool,
}

/// Where scanning an unfinished construct continues.
#[derive(Clone, Copy)]
enum Probe {
    Reference(usize),
    Comment(usize),
    Cdata(usize),
    Pi(usize),
    EndTag(usize),
    StartTag(usize, TagState),
    Doctype {
        at: usize,
        state: DoctypeState,
        /// Start of the declaration, or of the comment's or PI's content.
        mark: usize,
        /// The internal subset has an attribute-list declaration.
        attlist: bool,
    },
}

#[derive(Clone, Copy)]
enum TagState {
    Between,
    AfterEquals,
    Quoted(u8),
    Unquoted,
}

#[derive(Clone, Copy)]
enum DoctypeState {
    /// Before the internal subset.
    Outer,
    /// After it.
    Closed,
    OuterQuote(u8),
    Subset,
    Decl,
    DeclQuote(u8),
    Comment,
    Pi,
}

enum Stop {
    Entity {
        name_end: usize,
    },
    Comment {
        end: usize,
    },
    Cdata {
        end: usize,
    },
    Pi {
        end: usize,
    },
    Doctype {
        end: usize,
        attlist: bool,
    },
    Start {
        name_end: usize,
        attrs: Vec<Attribute>,
        empty: bool,
        end: usize,
    },
    End {
        name_end: usize,
        end: usize,
    },
    Eof,
}

enum Markup {
    /// The window ends before this can be decided.
    Wait,
    /// Not markup: the first byte is text.
    Literal(&'static str, &'static str),
    Found(Stop),
}

pub(crate) enum Reference {
    /// The window ends inside the reference; continue at this offset.
    More(usize),
    Literal,
    Char(char, usize),
    /// The offset of the `;`.
    Named(usize),
}

impl Scanner {
    pub fn new() -> Self {
        Scanner {
            base: 0,
            pos: 0,
            scan: 0,
            copied: 0,
            owned: None,
            probe: None,
            stop: None,
            open: OpenElements::default(),
            charset: Charset::Utf8,
            encoding: Encoding::Unknown,
            utf16: None,
            entities: Entities::new(DtdEntities::empty()),
            fragment: false,
            root_seen: false,
            doctype_seen: false,
            started: false,
            ended: false,
            doc_start: 0,
            unclosed: Unclosed::default(),
            diagnostics: Vec::new(),
        }
    }

    /// A scanner for input that is UTF-8 whatever its XML declaration says.
    pub fn for_decoded_input() -> Self {
        Scanner {
            encoding: Encoding::Decoded,
            ..Scanner::new()
        }
    }

    /// A scanner for the replacement text of an entity.
    pub fn for_fragment() -> Self {
        Scanner {
            fragment: true,
            started: true,
            ..Scanner::for_decoded_input()
        }
    }

    /// A scanner for UTF-16 input. The byte order mark, if there was one,
    /// isn't in the window.
    pub fn for_utf16(converter: Utf16) -> Self {
        Scanner {
            encoding: Encoding::Detected,
            utf16: Some(converter),
            started: true,
            ..Scanner::new()
        }
    }

    /// Append input to a window.
    pub fn receive(&mut self, chunk: &[u8], window: &mut Vec<u8>) {
        match &mut self.utf16 {
            Some(converter) => converter.push(chunk, window),
            None => window.extend_from_slice(chunk),
        }
    }

    /// There is no more input for the window.
    pub fn receive_end(&mut self, window: &mut Vec<u8>) {
        if let Some(converter) = &mut self.utf16 {
            converter.finish(window);
        }
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    pub fn into_diagnostics(self) -> Vec<Diagnostic> {
        self.diagnostics
    }

    /// Call after `next` returned `None`: the number of bytes at the start of
    /// the window that are done with. The next window must begin after them.
    pub fn compact(&mut self) -> usize {
        let done = self.pos;
        self.base += done;
        self.pos = 0;
        self.scan -= done;
        self.copied -= done;
        match &mut self.probe {
            None => {}
            Some(
                Probe::Reference(at)
                | Probe::Comment(at)
                | Probe::Cdata(at)
                | Probe::Pi(at)
                | Probe::EndTag(at)
                | Probe::StartTag(at, _),
            ) => *at -= done,
            Some(Probe::Doctype { at, mark, .. }) => {
                *at -= done;
                *mark = mark.saturating_sub(done);
            }
        }
        if let Some(converter) = &mut self.utf16 {
            converter.forget_before(self.base);
        }
        done
    }

    /// Give `sink` the next part of the document; false if there is none, or
    /// none in this window. `last` says that the window reaches the end of the
    /// document.
    pub fn next<'a>(&mut self, src: &'a [u8], last: bool, sink: &mut impl Sink<'a>) -> bool {
        if !self.started && !self.start(src, last) {
            return false;
        }
        let stop = match self.stop.take() {
            Some(stop) => stop,
            None => {
                let Some(stop) = self.find_stop(src, last) else {
                    return false;
                };
                if self.scan > self.pos {
                    self.stop = Some(stop);
                    self.check_text(src);
                    let text = self.take_text(src);
                    let span = self.span(self.pos, self.scan);
                    self.pos = self.scan;
                    sink.text(text, span);
                    return true;
                }
                stop
            }
        };
        self.dispatch(src, stop, sink)
    }

    fn start(&mut self, src: &[u8], last: bool) -> bool {
        if src.len() < BOM.len() && !last {
            return false;
        }
        self.started = true;
        if src.starts_with(BOM) {
            self.doc_start = BOM.len();
            self.advance(BOM.len());
            if self.encoding == Encoding::Unknown {
                self.encoding = Encoding::Detected;
            }
        }
        true
    }

    fn span(&self, start: usize, end: usize) -> Span {
        let (start, end) = (self.base + start, self.base + end);
        match &self.utf16 {
            Some(converter) => {
                Span::new(converter.source_offset(start), converter.source_offset(end))
            }
            None => Span::new(start, end),
        }
    }

    fn warn(&mut self, code: &'static str, message: impl Into<String>, start: usize, end: usize) {
        let (code, message) = match self.diagnostics.len() {
            0..MAX_DIAGNOSTICS => (code, message.into()),
            MAX_DIAGNOSTICS => (
                "docbook::too-many-diagnostics",
                "further problems are not reported".to_string(),
            ),
            _ => return,
        };
        self.diagnostics.push(Diagnostic {
            span: self.span(start, end),
            severity: Severity::Warning,
            message,
            code,
        });
    }

    /// Diagnose bytes that aren't valid in the encoding, and characters that
    /// XML forbids.
    fn check(&mut self, src: &[u8], start: usize, end: usize) {
        let bytes = &src[start..end];
        if bytes
            .iter()
            .all(|b| matches!(b, b' '..=b'~' | b'\t' | b'\n' | b'\r' | 0x7F))
        {
            return;
        }
        let (text, mut valid) = self.charset.decode(bytes);
        let forbidden = !text.chars().all(is_char);
        if let Some(converter) = &self.utf16 {
            valid = converter.is_valid(self.base + start, self.base + end);
        }
        if !valid {
            self.warn(
                "docbook::encoding",
                "bytes that aren't valid in the document's encoding",
                start,
                end,
            );
        }
        if forbidden {
            self.warn(
                "docbook::character",
                "a character that XML forbids",
                start,
                end,
            );
        }
    }

    /// Diagnose problems in the text run up to `scan`.
    fn check_text(&mut self, src: &[u8]) {
        let (start, end) = (self.pos, self.scan);
        self.check(src, start, end);
        let raw = &src[start..end];
        if let Ok(at) = find(raw, 0, b"]]>") {
            let at = start + at;
            self.warn(
                "docbook::cdata-end",
                "`]]>` in text must be escaped",
                at - 3,
                at,
            );
        }
        if !raw.iter().all(u8::is_ascii_whitespace) {
            self.check_inside_root(start, end);
        }
    }

    fn check_inside_root(&mut self, start: usize, end: usize) {
        if self.open.top().is_none() && !self.fragment {
            self.warn(
                "docbook::outside-root",
                "content outside the root element",
                start,
                end,
            );
        }
    }

    fn check_name(&mut self, name: &str, start: usize, end: usize) {
        if !is_xml_name(name) {
            self.warn(
                "docbook::name",
                format!("`{name}` isn't a valid name"),
                start,
                end,
            );
        }
    }

    fn advance(&mut self, end: usize) {
        self.pos = end;
        self.scan = end;
        self.copied = end;
    }

    // ── Text ────────────────────────────────────────────────────────────────

    /// Extend the text run up to the next construct, leaving `scan` there.
    fn find_stop(&mut self, src: &[u8], last: bool) -> Option<Stop> {
        loop {
            let special = src[self.scan..]
                .iter()
                .position(|b| matches!(b, b'<' | b'&' | b'\r'));
            let Some(offset) = special else {
                self.scan = src.len();
                return last.then_some(Stop::Eof);
            };
            self.scan += offset;
            let at = self.scan;
            match src[at] {
                b'\r' => {
                    if at + 1 == src.len() && !last {
                        return None;
                    }
                    let crlf = src.get(at + 1) == Some(&b'\n');
                    self.replace(src, at + 1 + usize::from(crlf), '\n');
                }
                b'&' => {
                    let from = match self.probe.take() {
                        Some(Probe::Reference(from)) => from,
                        _ => at + 1,
                    };
                    match scan_reference(src, at, from) {
                        Reference::More(from) if !last => {
                            self.probe = Some(Probe::Reference(from));
                            return None;
                        }
                        Reference::More(_) | Reference::Literal => {
                            self.warn(
                                "docbook::stray-ampersand",
                                "`&` doesn't start a reference; read as text",
                                at,
                                at + 1,
                            );
                            self.scan = at + 1;
                        }
                        Reference::Char(c, end) => self.replace(src, end, c),
                        Reference::Named(name_end) => return Some(Stop::Entity { name_end }),
                    }
                }
                _ => match self.markup(src, at, last) {
                    Markup::Wait => return None,
                    Markup::Literal(code, message) => {
                        self.warn(code, format!("{message}; read as text"), at, at + 1);
                        self.scan = at + 1;
                    }
                    Markup::Found(stop) => return Some(stop),
                },
            }
        }
    }

    /// Put `c` into the text run in place of the source from `scan` to `end`.
    fn replace(&mut self, src: &[u8], end: usize, c: char) {
        let piece = self.charset.decode(&src[self.copied..self.scan]).0;
        let owned = self.owned.get_or_insert_default();
        owned.push_str(&piece);
        owned.push(c);
        self.scan = end;
        self.copied = end;
    }

    fn take_text<'a>(&mut self, src: &'a [u8]) -> Cow<'a, str> {
        let tail = self.charset.decode(&src[self.copied..self.scan]).0;
        self.copied = self.scan;
        match self.owned.take() {
            None => tail,
            Some(mut text) => {
                text.push_str(&tail);
                Cow::Owned(text)
            }
        }
    }

    /// What an entity stands for. `at..end` is the reference.
    fn expand(&mut self, name: &str, at: usize, end: usize) -> Option<Arc<Expansion>> {
        match self.entities.expand(name) {
            Ok(expansion) => Some(expansion),
            Err(reason) => {
                self.warn(
                    "docbook::unresolved-entity",
                    format!("`&{name};` is kept as a reference: {reason}"),
                    at,
                    end,
                );
                None
            }
        }
    }

    // ── Markup ──────────────────────────────────────────────────────────────

    /// Decide what the `<` at `at` starts.
    fn markup(&mut self, src: &[u8], at: usize, last: bool) -> Markup {
        let probe = match self.probe.take() {
            Some(probe) => probe,
            None => match start_probe(&src[at..], at, last) {
                Ok(probe) => probe,
                Err(markup) => return markup,
            },
        };
        match probe {
            Probe::Comment(from) => {
                const LITERAL: Markup =
                    Markup::Literal("docbook::unclosed-comment", "comment without `-->`");
                if self.unclosed.comment {
                    return LITERAL;
                }
                match find(src, from, b"-->") {
                    Ok(end) => Markup::Found(Stop::Comment { end }),
                    Err(from) if !last => self.wait(Probe::Comment(from)),
                    Err(_) => {
                        self.unclosed.comment = true;
                        LITERAL
                    }
                }
            }
            Probe::Cdata(from) => {
                const LITERAL: Markup =
                    Markup::Literal("docbook::unclosed-cdata", "CDATA section without `]]>`");
                if self.unclosed.cdata {
                    return LITERAL;
                }
                match find(src, from, b"]]>") {
                    Ok(end) => Markup::Found(Stop::Cdata { end }),
                    Err(from) if !last => self.wait(Probe::Cdata(from)),
                    Err(_) => {
                        self.unclosed.cdata = true;
                        LITERAL
                    }
                }
            }
            Probe::Pi(from) => {
                const LITERAL: Markup = Markup::Literal(
                    "docbook::unclosed-pi",
                    "processing instruction without `?>`",
                );
                if self.unclosed.pi {
                    return LITERAL;
                }
                match find(src, from, b"?>") {
                    Ok(end) => Markup::Found(Stop::Pi { end }),
                    Err(from) if !last => self.wait(Probe::Pi(from)),
                    Err(_) => {
                        self.unclosed.pi = true;
                        LITERAL
                    }
                }
            }
            Probe::EndTag(from) => self.end_tag(src, at, from, last),
            Probe::StartTag(from, state) => self.start_tag(src, at, from, state, last),
            Probe::Doctype { .. } => self.doctype(src, probe, last),
            // References start with `&`, and their probe is taken there.
            Probe::Reference(_) => Markup::Wait,
        }
    }

    fn wait(&mut self, probe: Probe) -> Markup {
        self.probe = Some(probe);
        Markup::Wait
    }

    fn end_tag(&mut self, src: &[u8], at: usize, from: usize, last: bool) -> Markup {
        const MALFORMED: Markup =
            Markup::Literal("docbook::malformed-end-tag", "malformed end tag");
        let Some(offset) = src[from..].iter().position(|b| matches!(b, b'<' | b'>')) else {
            return if last {
                MALFORMED
            } else {
                self.wait(Probe::EndTag(src.len()))
            };
        };
        let close = from + offset;
        let name = src[at + 2..close].trim_ascii_end();
        if src[close] == b'<' || !is_name(name) {
            return MALFORMED;
        }
        if !self.open.contains(name) {
            return Markup::Literal(
                "docbook::unmatched-end-tag",
                "end tag doesn't match any open element",
            );
        }
        Markup::Found(Stop::End {
            name_end: at + 2 + name.len(),
            end: close + 1,
        })
    }

    fn start_tag(
        &mut self,
        src: &[u8],
        at: usize,
        from: usize,
        mut state: TagState,
        last: bool,
    ) -> Markup {
        const CODE: &str = "docbook::malformed-start-tag";
        let mut close = from;
        loop {
            let Some(&b) = src.get(close) else {
                return if last {
                    Markup::Literal(CODE, "start tag without `>`")
                } else {
                    self.wait(Probe::StartTag(close, state))
                };
            };
            if b == b'<' {
                return Markup::Literal(CODE, "`<` inside a start tag");
            }
            state = match (state, b) {
                (TagState::Quoted(q), b) if b == q => TagState::Between,
                (TagState::Quoted(q), _) => TagState::Quoted(q),
                (_, b'>') => break,
                (TagState::Between, b'=') => TagState::AfterEquals,
                (TagState::Between, _) => TagState::Between,
                (TagState::AfterEquals, b'"' | b'\'') => TagState::Quoted(b),
                (TagState::AfterEquals, b) if b.is_ascii_whitespace() => TagState::AfterEquals,
                (TagState::Unquoted, b) if b.is_ascii_whitespace() => TagState::Between,
                (TagState::AfterEquals | TagState::Unquoted, _) => TagState::Unquoted,
            };
            close += 1;
        }
        let name_len = src[at + 1..close]
            .iter()
            .position(|&b| !is_name_byte(b))
            .unwrap_or(close - at - 1);
        let name_end = at + 1 + name_len;
        let mut body = &src[name_end..close];
        let empty = body.last() == Some(&b'/');
        if empty {
            body = &body[..body.len() - 1];
        }
        if body.first().is_some_and(|b| !b.is_ascii_whitespace()) {
            return Markup::Literal(CODE, "malformed element name");
        }
        match self.attributes(body, name_end) {
            Ok(attrs) => Markup::Found(Stop::Start {
                name_end,
                attrs,
                empty,
                end: close + 1,
            }),
            Err(message) => Markup::Literal(CODE, message),
        }
    }

    /// Parse the part of a start tag after the element name. `at` is its
    /// offset. The tag's end was found by the same quoting rules.
    fn attributes(&mut self, body: &[u8], at: usize) -> Result<Vec<Attribute>, &'static str> {
        const CODE: &str = "docbook::attribute-syntax";
        let mut attrs: Vec<Attribute> = Vec::new();
        let mut i = 0;
        loop {
            i = skip_space(body, i);
            if i == body.len() {
                break;
            }
            let start = i;
            while i < body.len()
                && !body[i].is_ascii_whitespace()
                && !matches!(body[i], b'=' | b'"' | b'\'')
            {
                i += 1;
            }
            let name = &body[start..i];
            if !is_name(name) {
                return Err("malformed attribute in start tag");
            }
            let name = self.charset.decode(name).0.into_owned();
            let equals = skip_space(body, i);
            let mut style = AttrStyle::Missing;
            let mut raw = &body[..0];
            let mut raw_at = i;
            if body.get(equals) == Some(&b'=') {
                raw_at = skip_space(body, equals + 1);
                i = raw_at;
                match body.get(raw_at) {
                    None => {}
                    Some(&quote @ (b'"' | b'\'')) => {
                        style = if quote == b'"' {
                            AttrStyle::Double
                        } else {
                            AttrStyle::Single
                        };
                        raw_at += 1;
                        let len = body[raw_at..]
                            .iter()
                            .position(|&b| b == quote)
                            .ok_or("unclosed attribute value in start tag")?;
                        raw = &body[raw_at..raw_at + len];
                        i = raw_at + len + 1;
                    }
                    Some(_) => {
                        style = AttrStyle::Unquoted;
                        while i < body.len() && !body[i].is_ascii_whitespace() {
                            i += 1;
                        }
                        raw = &body[raw_at..i];
                    }
                }
            }
            let message = match style {
                AttrStyle::Missing => "has no value",
                AttrStyle::Unquoted => "has an unquoted value",
                _ if body.get(i).is_some_and(|b| !b.is_ascii_whitespace()) => {
                    "isn't separated from the next one"
                }
                _ => "",
            };
            if !message.is_empty() {
                self.warn(
                    CODE,
                    format!("attribute `{name}` {message}"),
                    at + start,
                    at + i,
                );
            }
            self.check_name(&name, at + start, at + start + name.len());
            let mut attr = self.attribute_value(raw, at + raw_at);
            attr.name = name;
            attr.style = style;
            attrs.push(attr);
        }
        if let Some(name) = duplicate_name(&attrs) {
            let message = format!("attribute `{name}` is given more than once");
            self.warn("docbook::duplicate-attribute", message, at, at + body.len());
        }
        Ok(attrs)
    }

    /// An attribute with this value. `source` is only set if it is needed to
    /// reproduce the spelling.
    fn attribute_value(&mut self, raw: &[u8], at: usize) -> Attribute {
        let mut attr = Attribute::default();
        let mut keep_source = false;
        let mut copied = 0;
        let mut i = 0;
        while let Some(offset) = raw[i..]
            .iter()
            .position(|b| matches!(b, b'&' | b'\r' | b'\n' | b'\t'))
        {
            let special = i + offset;
            i = special + 1;
            let before = self.charset.decode(&raw[copied..special]).0;
            if raw[special] != b'&' {
                if raw[special..].starts_with(b"\r\n") {
                    i += 1;
                }
                attr.value.push_str(&before);
                attr.value.push(' ');
                copied = i;
                keep_source = true;
                continue;
            }
            match scan_reference(raw, special, special + 1) {
                Reference::More(_) | Reference::Literal => self.warn(
                    "docbook::stray-ampersand",
                    "`&` doesn't start a reference; read as text",
                    at + special,
                    at + special + 1,
                ),
                Reference::Char(c, end) => {
                    attr.value.push_str(&before);
                    attr.value.push(c);
                    i = end;
                    copied = end;
                }
                Reference::Named(name_end) => {
                    keep_source = true;
                    i = name_end + 1;
                    let name = self.charset.decode(&raw[special + 1..name_end]).0;
                    match self.expand(&name, at + special, at + i) {
                        Some(expansion) => {
                            attr.value.push_str(&before);
                            attr.value.push_str(&expansion.attribute);
                            attr.unresolved |= expansion.unresolved;
                            copied = i;
                        }
                        None => attr.unresolved = true,
                    }
                }
            }
        }
        attr.value.push_str(&self.charset.decode(&raw[copied..]).0);
        if keep_source {
            attr.source = Some(self.charset.decode(raw).0.into_owned());
        }
        attr
    }

    fn doctype(&mut self, src: &[u8], probe: Probe, last: bool) -> Markup {
        const LITERAL: Markup =
            Markup::Literal("docbook::unclosed-doctype", "DOCTYPE without its `>`");
        let Probe::Doctype {
            mut at,
            mut state,
            mut mark,
            mut attlist,
        } = probe
        else {
            return Markup::Wait;
        };
        if self.unclosed.doctype {
            return LITERAL;
        }
        while let Some(&b) = src.get(at) {
            state = match (state, b) {
                (DoctypeState::Outer | DoctypeState::Closed, b'>') => {
                    return Markup::Found(Stop::Doctype {
                        end: at + 1,
                        attlist,
                    });
                }
                (DoctypeState::Outer | DoctypeState::Closed, b'<') => {
                    self.unclosed.doctype = true;
                    return LITERAL;
                }
                (DoctypeState::Outer, b'"' | b'\'') => DoctypeState::OuterQuote(b),
                (DoctypeState::Outer, b'[') => DoctypeState::Subset,
                (DoctypeState::OuterQuote(q), b) if b == q => DoctypeState::Outer,
                (DoctypeState::Subset, b']') => DoctypeState::Closed,
                (DoctypeState::Subset, b'<') => {
                    mark = at;
                    DoctypeState::Decl
                }
                (DoctypeState::Decl, b'?') if at == mark + 1 => {
                    mark = at + 1;
                    DoctypeState::Pi
                }
                (DoctypeState::Decl, b'-') if src[mark..=at] == *b"<!--" => {
                    mark = at + 1;
                    DoctypeState::Comment
                }
                (DoctypeState::Decl, b'T') if src[mark..=at] == *b"<!ATTLIST" => {
                    attlist = true;
                    DoctypeState::Decl
                }
                (DoctypeState::Decl, b'"' | b'\'') => DoctypeState::DeclQuote(b),
                (DoctypeState::Decl, b'>') => DoctypeState::Subset,
                (DoctypeState::DeclQuote(q), b) if b == q => DoctypeState::Decl,
                (DoctypeState::Comment, b'>') if src[mark..at].ends_with(b"--") => {
                    DoctypeState::Subset
                }
                (DoctypeState::Pi, b'>') if src[mark..at].ends_with(b"?") => DoctypeState::Subset,
                (state, _) => state,
            };
            at += 1;
        }
        if last {
            self.unclosed.doctype = true;
            return LITERAL;
        }
        self.wait(Probe::Doctype {
            at,
            state,
            mark,
            attlist,
        })
    }

    // ── Delivery ────────────────────────────────────────────────────────────

    fn source_text<'a>(&self, src: &'a [u8], start: usize, end: usize) -> Cow<'a, str> {
        normalize_breaks(self.charset.decode(&src[start..end]).0)
    }

    /// Give `sink` the construct at `pos`; false at the end of the document.
    fn dispatch<'a>(&mut self, src: &'a [u8], stop: Stop, sink: &mut impl Sink<'a>) -> bool {
        let start = self.pos;
        let end = match &stop {
            Stop::Eof => {
                match self.open.pop() {
                    Some(name) => self.implied_end(name, stop, sink),
                    None => {
                        self.finish();
                        self.stop = Some(stop);
                        return false;
                    }
                }
                return true;
            }
            Stop::End { name_end, .. } if self.open.top() != Some(&src[start + 2..*name_end]) => {
                let name = self.open.pop().unwrap_or_default();
                self.implied_end(name, stop, sink);
                return true;
            }
            Stop::Entity { name_end } => name_end + 1,
            Stop::Comment { end }
            | Stop::Cdata { end }
            | Stop::Pi { end }
            | Stop::Doctype { end, .. }
            | Stop::Start { end, .. }
            | Stop::End { end, .. } => *end,
        };
        self.check(src, start, end);
        let span = self.span(start, end);
        match stop {
            Stop::Eof => {}
            Stop::End { name_end, .. } => {
                self.open.pop();
                sink.end(self.charset.decode(&src[start + 2..name_end]).0, span);
            }
            Stop::Start {
                name_end,
                attrs,
                empty,
                ..
            } => {
                let raw = &src[start + 1..name_end];
                let name = self.charset.decode(raw).0;
                self.check_name(&name, start + 1, name_end);
                if self.root_seen {
                    self.check_inside_root(start, end);
                }
                self.root_seen = true;
                if empty {
                    sink.empty(name, attrs, span);
                } else {
                    self.open.push(raw);
                    sink.start(name, attrs, span);
                }
            }
            Stop::Entity { name_end } => {
                self.check_inside_root(start, end);
                let name = self.charset.decode(&src[start + 1..name_end]).0;
                let expansion = self
                    .expand(&name, start, end)
                    .map(|e| Cow::Owned(e.xml.clone()));
                sink.entity(name, expansion, span);
            }
            Stop::Comment { .. } => {
                let content = self.source_text(src, start + 4, end - 3);
                if content.contains("--") || content.ends_with('-') {
                    self.warn("docbook::comment", "`--` inside a comment", start, end);
                }
                sink.comment(content, span);
            }
            Stop::Cdata { .. } => {
                self.check_inside_root(start, end);
                sink.cdata(self.source_text(src, start + 9, end - 3), span);
            }
            Stop::Pi { .. } => {
                if self.base + start == self.doc_start
                    && !self.fragment
                    && let Some(decl) = self.xml_decl(src, start, end)
                {
                    sink.decl(decl, span);
                } else {
                    let (target, data) = split_pi(self.source_text(src, start + 2, end - 2));
                    if target.eq_ignore_ascii_case("xml") {
                        self.warn(
                            "docbook::declaration",
                            "misplaced or malformed XML declaration",
                            start,
                            end,
                        );
                    } else {
                        self.check_name(&target, start, end);
                    }
                    sink.instruction(target, data, span);
                }
            }
            Stop::Doctype { attlist, .. } => {
                const CODE: &str = "docbook::doctype";
                let from = skip_space(src, start + 9).min(end - 1);
                let content = self.source_text(src, from, end - 1);
                if self.doctype_seen || self.root_seen {
                    self.warn(
                        CODE,
                        "a DOCTYPE must be before the root element, and the only one",
                        start,
                        end,
                    );
                }
                if attlist {
                    self.warn(
                        CODE,
                        "attribute types and default values declared in the DOCTYPE are ignored",
                        start,
                        end,
                    );
                }
                if !self.doctype_seen {
                    let (declared, problems) = DtdEntities::parse_doctype(&content);
                    self.entities = Entities::new(declared);
                    for problem in problems {
                        self.warn(CODE, format!("DOCTYPE: {problem}"), start, end);
                    }
                }
                self.doctype_seen = true;
                sink.doctype(content, span);
            }
        }
        self.advance(end);
        true
    }

    /// The input has ended, and all elements are closed.
    fn finish(&mut self) {
        if !self.ended && !self.root_seen && !self.fragment {
            self.warn(
                "docbook::no-root",
                "the document has no element",
                self.pos,
                self.pos,
            );
        }
        self.ended = true;
    }

    /// Deliver the end of an element without an end tag, before `next`.
    fn implied_end<'a>(&mut self, name: Vec<u8>, next: Stop, sink: &mut impl Sink<'a>) {
        self.stop = Some(next);
        let name = self.charset.decode(&name).0.into_owned();
        self.warn(
            "docbook::unclosed-element",
            format!("element `{name}` has no end tag"),
            self.pos,
            self.pos,
        );
        sink.end(Cow::Owned(name), self.span(self.pos, self.pos));
    }

    /// Read the processing instruction at `start` as an XML declaration.
    fn xml_decl(&mut self, src: &[u8], start: usize, end: usize) -> Option<XmlDecl> {
        const NAMES: [&str; 3] = ["version", "encoding", "standalone"];
        let body = src[start + 2..end - 2].strip_prefix(b"xml")?;
        if body.first().is_some_and(|b| !b.is_ascii_whitespace()) {
            return None;
        }
        let mut other = self.attributes(body, start + 5).ok()?;
        let order: Vec<_> = other
            .iter()
            .map(|a| NAMES.iter().position(|name| *name == a.name))
            .collect();
        let mut take = |name: &str| {
            let at = other.iter().position(|a| a.name == name)?;
            Some(other.remove(at).value)
        };
        let version = take("version").unwrap_or_default();
        let encoding = take("encoding");
        let standalone = take("standalone");
        let is_version = version
            .strip_prefix("1.")
            .is_some_and(|minor| !minor.is_empty() && minor.bytes().all(|b| b.is_ascii_digit()));
        let is_ordered = order.is_sorted() && !order.contains(&None);
        if !is_version
            || !is_ordered
            || !other.is_empty()
            || standalone.as_ref().is_some_and(|s| s != "yes" && s != "no")
        {
            self.warn(
                "docbook::declaration",
                "invalid XML declaration",
                start,
                end,
            );
        }
        if let Some(label) = &encoding
            && let Err(problem) = self.set_encoding(label)
        {
            self.warn("docbook::encoding", problem, start, end);
        }
        Some(XmlDecl {
            version,
            encoding,
            standalone,
            other,
        })
    }

    fn set_encoding(&mut self, label: &str) -> Result<(), String> {
        let charset = Charset::from_label(label);
        let is_utf16 = matches!(charset, Some(Charset::Utf16 { .. }));
        let actual = if self.utf16.is_some() {
            "UTF-16"
        } else {
            "UTF-8"
        };
        match (self.encoding, charset) {
            (Encoding::Decoded, _) => Ok(()),
            (Encoding::Unknown, Some(charset)) if !is_utf16 => {
                self.charset = charset;
                Ok(())
            }
            (Encoding::Detected, Some(_)) if is_utf16 && self.utf16.is_some() => Ok(()),
            (Encoding::Detected, Some(Charset::Utf8)) if self.utf16.is_none() => Ok(()),
            (_, None) => Err(format!(
                "encoding `{label}` is not supported; the input is read as {actual}"
            )),
            (_, Some(_)) => Err(format!(
                "the input isn't in the declared encoding `{label}`; it is read as {actual}"
            )),
        }
    }
}

/// Names of the open elements, as source bytes in one buffer.
#[derive(Default)]
struct OpenElements {
    names: Vec<u8>,
    starts: Vec<usize>,
    /// How many elements of each name are open. Only kept from the first end
    /// tag that isn't for the innermost element.
    counts: Option<HashMap<Vec<u8>, usize>>,
}

impl OpenElements {
    fn push(&mut self, name: &[u8]) {
        self.starts.push(self.names.len());
        self.names.extend_from_slice(name);
        if let Some(counts) = &mut self.counts {
            *counts.entry(name.to_vec()).or_default() += 1;
        }
    }

    fn top(&self) -> Option<&[u8]> {
        self.starts.last().map(|&start| &self.names[start..])
    }

    fn pop(&mut self) -> Option<Vec<u8>> {
        let name = self.names.split_off(self.starts.pop()?);
        if let Some(count) = self.counts.as_mut().and_then(|c| c.get_mut(&name)) {
            *count -= 1;
        }
        Some(name)
    }

    fn contains(&mut self, name: &[u8]) -> bool {
        if self.top() == Some(name) {
            return true;
        }
        let counts = self.counts.get_or_insert_with(|| {
            let mut counts = HashMap::new();
            let len = self.names.len();
            let ends = self.starts.iter().skip(1).chain([&len]);
            for (&start, &end) in self.starts.iter().zip(ends) {
                *counts.entry(self.names[start..end].to_vec()).or_default() += 1;
            }
            counts
        });
        counts.get(name).is_some_and(|&n| n > 0)
    }
}

/// Classify the `<` that `rest` begins with. `at` is its offset.
fn start_probe(rest: &[u8], at: usize, last: bool) -> Result<Probe, Markup> {
    const CODE: &str = "docbook::stray-less-than";
    match rest.get(1) {
        None if !last => Err(Markup::Wait),
        Some(b'?') => Ok(Probe::Pi(at + 2)),
        Some(b'/') => Ok(Probe::EndTag(at + 2)),
        Some(&b) if is_name_start(b) => Ok(Probe::StartTag(at + 1, TagState::Between)),
        Some(b'!') => {
            let candidates: [(&[u8], Probe); 3] = [
                (b"<!--", Probe::Comment(at + 4)),
                (b"<![CDATA[", Probe::Cdata(at + 9)),
                (
                    b"<!DOCTYPE",
                    Probe::Doctype {
                        at: at + 9,
                        state: DoctypeState::Outer,
                        mark: at,
                        attlist: false,
                    },
                ),
            ];
            for (prefix, probe) in candidates {
                if rest.starts_with(prefix) {
                    return Ok(probe);
                }
                if !last && prefix.starts_with(rest) {
                    return Err(Markup::Wait);
                }
            }
            Err(Markup::Literal(CODE, "unknown markup declaration"))
        }
        _ => Err(Markup::Literal(CODE, "`<` doesn't start markup")),
    }
}

/// Scan the reference whose `&` is at `at`, continuing at `from`.
pub(crate) fn scan_reference(src: &[u8], at: usize, from: usize) -> Reference {
    let mut i = from;
    loop {
        match src.get(i) {
            None => return Reference::More(i),
            Some(b';') => break,
            Some(&b) if is_name_byte(b) || (b == b'#' && i == at + 1) => i += 1,
            Some(_) => return Reference::Literal,
        }
    }
    let body = &src[at + 1..i];
    if let Some(number) = body.strip_prefix(b"#") {
        let (digits, radix) = match number.strip_prefix(b"x") {
            Some(hex) => (hex, 16),
            None => (number, 10),
        };
        return std::str::from_utf8(digits)
            .ok()
            .and_then(|digits| u32::from_str_radix(digits, radix).ok())
            .and_then(char::from_u32)
            .filter(|&c| is_char(c))
            .map_or(Reference::Literal, |c| Reference::Char(c, i + 1));
    }
    let c = match body {
        b"amp" => '&',
        b"lt" => '<',
        b"gt" => '>',
        b"quot" => '"',
        b"apos" => '\'',
        _ if is_name(body) => return Reference::Named(i),
        _ => return Reference::Literal,
    };
    Reference::Char(c, i + 1)
}

/// The end of the first `pattern` at or after `from`, or where to continue.
fn find(src: &[u8], from: usize, pattern: &[u8]) -> Result<usize, usize> {
    src[from..]
        .windows(pattern.len())
        .position(|w| w == pattern)
        .map(|offset| from + offset + pattern.len())
        .ok_or_else(|| from.max((src.len() + 1).saturating_sub(pattern.len())))
}

fn duplicate_name(attrs: &[Attribute]) -> Option<String> {
    if attrs.len() < 2 {
        return None;
    }
    let mut names: Vec<&str> = attrs.iter().map(|a| a.name.as_str()).collect();
    names.sort_unstable();
    names
        .windows(2)
        .find(|w| w[0] == w[1])
        .map(|w| w[0].to_string())
}

fn split_pi(raw: Cow<'_, str>) -> (Cow<'_, str>, Cow<'_, str>) {
    fn split(raw: &str) -> (&str, &str) {
        match raw.find(|c: char| c.is_ascii_whitespace()) {
            Some(i) => (&raw[..i], raw[i..].trim_ascii_start()),
            None => (raw, ""),
        }
    }
    match raw {
        Cow::Borrowed(raw) => {
            let (target, data) = split(raw);
            (Cow::Borrowed(target), Cow::Borrowed(data))
        }
        Cow::Owned(raw) => {
            let (target, data) = split(&raw);
            (Cow::Owned(target.to_string()), Cow::Owned(data.to_string()))
        }
    }
}

fn normalize_breaks(text: Cow<'_, str>) -> Cow<'_, str> {
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        text
    }
}

fn skip_space(src: &[u8], mut i: usize) -> usize {
    while src.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    i
}

/// Bytes of non-ASCII characters all count as name characters.
fn is_name_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || matches!(b, b'_' | b':') || b >= 0x80
}

fn is_name_byte(b: u8) -> bool {
    is_name_start(b) || b.is_ascii_digit() || matches!(b, b'-' | b'.')
}

fn is_name(name: &[u8]) -> bool {
    name.first().is_some_and(|&b| is_name_start(b)) && name.iter().all(|&b| is_name_byte(b))
}
