//! The streaming writer.

use std::borrow::Cow;
use std::collections::HashSet;
use std::io::{self, Write};

use crate::ast::AttrPart;
use crate::chars::{is_char, is_name, is_name_char, is_name_start};
use crate::encoding::Encoding;
use crate::events::{Attrs, Event};

/// What to do with an event that can't be written as it is.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Accept no malformed content at all.
    Strict,
    /// Accept malformed content if a reader gets the same back.
    Tolerant,
    /// Change the event.
    Repair,
}

/// Writes events to `sink` as they come; nothing is held back.
///
/// The output is in the encoding named by the [`Event::Decl`], if that
/// is [supported](crate::XmlDecl::encoding), and in UTF-8 otherwise.
pub struct Writer<W: Write> {
    sink: W,
    encoding: Encoding,
    mode: Mode,
    /// Write UTF-8, and declare that, whatever encoding is asked for.
    only_utf8: bool,
    started: bool,
}

impl<W: Write> Writer<W> {
    /// A writer that takes every event the readers give.
    ///
    /// Malformed content that the readers accept with a diagnostic, such as `--` in a comment or
    /// a control character, is written as it is and reads back the same. Use [`Writer::strict`]
    /// to have it refused.
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            encoding: Encoding::Utf8,
            mode: Mode::Tolerant,
            only_utf8: false,
            started: false,
        }
    }

    /// A writer that refuses everything XML doesn't allow in an event. It doesn't check doctypes,
    /// [`Event::Raw`], or that the events together make up a document.
    pub fn strict(sink: W) -> Self {
        Writer {
            mode: Mode::Strict,
            ..Writer::new(sink)
        }
    }

    /// A writer that changes what it can't write instead of refusing it. Only a character that
    /// the declared encoding lacks, where no reference can stand for it, is still an error.
    #[cfg(feature = "writer-builder")]
    pub(crate) fn repairing(sink: W, only_utf8: bool) -> Self {
        Writer {
            mode: Mode::Repair,
            only_utf8,
            ..Writer::new(sink)
        }
    }

    /// Write one event.
    ///
    /// Besides the sink's errors, there is one of kind [`io::ErrorKind::InvalidInput`] if the
    /// event can't be written so that it reads back the same: a name that isn't an XML name, a
    /// comment or processing instruction that contains its own end, a declaration after other
    /// content, or a character that the encoding lacks in a place where no reference can stand
    /// for it. Part of the event may have been written then.
    pub fn write_event(&mut self, event: Event<'_>) -> io::Result<()> {
        let first = !std::mem::replace(&mut self.started, true);
        match event {
            Event::Decl {
                version,
                encoding,
                standalone,
            } => self.declaration(first, version, encoding, standalone),
            Event::Doctype(content) => {
                self.raw("<!DOCTYPE ")?;
                self.raw(&content)?;
                self.raw(">")
            }
            Event::ProcessingInstruction { target, data } => {
                let is_target = |t: &str| {
                    !t.contains("?>")
                        && !t.contains([' ', '\t', '\r', '\n'])
                        && (self.mode != Mode::Strict || is_name(t))
                };
                let target = self.name(target, is_target, "processing instruction target")?;
                let data = self.without_end(data, "?>", "?&gt;", "processing instruction")?;
                self.check_chars(&data)?;
                self.raw("<?")?;
                self.raw(&target)?;
                if !data.is_empty() {
                    self.raw(" ")?;
                    self.raw(&data)?;
                }
                self.raw("?>")
            }
            Event::StartElement { name, attrs } => {
                self.tag(name, attrs)?;
                self.raw(">")
            }
            Event::EmptyElement { name, attrs } => {
                self.tag(name, attrs)?;
                self.raw("/>")
            }
            Event::EndElement { name } => {
                let name = self.name(name, is_name, "element name")?;
                self.raw("</")?;
                self.raw(&name)?;
                self.raw(">")
            }
            Event::Text(content) => self.escaped(&content, false),
            Event::Cdata(content) => {
                self.check_chars(&content)?;
                self.raw("<![CDATA[")?;
                self.raw(&content.replace("]]>", "]]]]><![CDATA[>"))?;
                self.raw("]]>")
            }
            Event::Comment(content) => {
                let content = self.without_end(content, "-->", "--&gt;", "comment")?;
                self.check_chars(&content)?;
                if self.mode == Mode::Strict && (content.contains("--") || content.ends_with('-')) {
                    return Err(invalid(format!("`--` in a comment: {content:?}")));
                }
                self.raw("<!--")?;
                self.raw(&content)?;
                self.raw("-->")
            }
            Event::EntityRef { name, .. } => self.entity_ref(&name),
            Event::Raw(content) => self.raw(&content),
        }
    }

    /// Return the sink. Everything has been written to it, but it hasn't been flushed.
    pub fn finish(self) -> W {
        self.sink
    }

    fn declaration(
        &mut self,
        first: bool,
        version: Cow<'_, str>,
        encoding: Option<Cow<'_, str>>,
        standalone: Option<Cow<'_, str>>,
    ) -> io::Result<()> {
        if !first {
            return Err(invalid("an XML declaration after other content".into()));
        }
        let is_value = |value: &str| {
            !value.is_empty()
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        };
        let is_version = |v: &str| {
            v.strip_prefix("1.")
                .is_some_and(|minor| minor.bytes().all(|b| b.is_ascii_digit()))
        };
        let strict = self.mode == Mode::Strict;
        let mut version = version;
        if !is_value(&version) || strict && !is_version(&version) {
            if self.mode != Mode::Repair {
                return Err(invalid(format!("XML version {version:?}")));
            }
            version = "1.0".into();
        }
        let mut standalone = standalone;
        if let Some(value) = &standalone
            && (!is_value(value) || strict && !matches!(&**value, "yes" | "no"))
        {
            if self.mode != Mode::Repair {
                return Err(invalid(format!("standalone {value:?}")));
            }
            standalone = None;
        }
        let encoding = encoding.map(|name| {
            let supported = Encoding::from_name(&name).filter(|_| !self.only_utf8);
            match supported {
                Some(encoding) => {
                    self.encoding = encoding;
                    name
                }
                None => Cow::Borrowed("UTF-8"),
            }
        });
        if let Encoding::Utf16 { marked: true, .. } = self.encoding {
            self.raw("\u{FEFF}")?;
        }
        self.raw("<?xml version=\"")?;
        self.raw(&version)?;
        if let Some(encoding) = encoding {
            self.raw("\" encoding=\"")?;
            self.raw(&encoding)?;
        }
        if let Some(standalone) = standalone {
            self.raw("\" standalone=\"")?;
            self.raw(&standalone)?;
        }
        self.raw("\"?>")
    }

    fn tag(&mut self, name: Cow<'_, str>, attrs: Attrs<'_>) -> io::Result<()> {
        let name = self.name(name, is_name, "element name")?;
        if self.mode == Mode::Strict {
            let mut seen = HashSet::new();
            if let Some((name, _)) = attrs.iter().find(|(name, _)| !seen.insert(name)) {
                return Err(invalid(format!("attribute {name:?} twice")));
            }
        }
        self.raw("<")?;
        self.raw(&name)?;
        for (name, value) in attrs {
            let name = self.name(name, is_name, "attribute name")?;
            self.raw(" ")?;
            self.raw(&name)?;
            self.raw("=\"")?;
            for part in value.parts() {
                match part {
                    AttrPart::Text(text) => self.escaped(text, true)?,
                    AttrPart::EntityRef { name, .. } => self.entity_ref(name)?,
                }
            }
            self.raw("\"")?;
        }
        Ok(())
    }

    fn entity_ref(&mut self, name: &str) -> io::Result<()> {
        let name = self.name(Cow::Borrowed(name), is_name, "entity name")?;
        self.raw("&")?;
        self.raw(&name)?;
        self.raw(";")
    }

    /// `name` if it `is_valid`, or a valid name in its place.
    fn name<'n>(
        &self,
        name: Cow<'n, str>,
        is_valid: impl Fn(&str) -> bool,
        what: &str,
    ) -> io::Result<Cow<'n, str>> {
        if is_valid(&name) {
            return Ok(name);
        }
        if self.mode != Mode::Repair {
            return Err(invalid(format!("{what} {name:?}")));
        }
        let mut repaired: String = name
            .chars()
            .map(|c| if is_name_char(c) { c } else { '_' })
            .collect();
        if !repaired.starts_with(is_name_start) {
            repaired.insert(0, '_');
        }
        Ok(Cow::Owned(repaired))
    }

    /// Content of a construct that runs up to `end`, which can't be escaped in it.
    fn without_end<'c>(
        &self,
        content: Cow<'c, str>,
        end: &str,
        instead: &str,
        what: &str,
    ) -> io::Result<Cow<'c, str>> {
        if !content.contains(end) {
            Ok(content)
        } else if self.mode == Mode::Repair {
            Ok(Cow::Owned(content.replace(end, instead)))
        } else {
            Err(invalid(format!("`{end}` in a {what}: {content:?}")))
        }
    }

    fn check_chars(&self, text: &str) -> io::Result<()> {
        match text.chars().find(|&c| !is_char(c)) {
            Some(c) if self.mode == Mode::Strict => {
                Err(invalid(format!("character {c:?}, which XML forbids")))
            }
            _ => Ok(()),
        }
    }

    /// Write markup, where no reference can stand for a character.
    fn raw(&mut self, text: &str) -> io::Result<()> {
        match self.encoding.encode(text, false) {
            Some(bytes) => self.sink.write_all(&bytes),
            None => Err(invalid(format!(
                "a character in {text:?} that the document's encoding lacks"
            ))),
        }
    }

    fn text(&mut self, text: &str) -> io::Result<()> {
        let bytes = self.encoding.encode(text, true).unwrap_or_default();
        self.sink.write_all(&bytes)
    }

    fn escaped(&mut self, text: &str, in_attribute: bool) -> io::Result<()> {
        self.check_chars(text)?;
        let mut written = 0;
        for (i, c) in text.char_indices() {
            let escape = match c {
                '&' => "&amp;",
                '<' => "&lt;",
                '>' => "&gt;",
                // A reader turns these into other white space unless they are references.
                '\r' => "&#13;",
                '\n' if in_attribute => "&#10;",
                '\t' if in_attribute => "&#9;",
                '"' if in_attribute => "&quot;",
                // It would be a byte order mark at the start of the document.
                '\u{FEFF}' => "&#65279;",
                _ => continue,
            };
            self.text(&text[written..i])?;
            self.raw(escape)?;
            written = i + c.len_utf8();
        }
        self.text(&text[written..])
    }
}

fn invalid(what: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, format!("can't write {what}"))
}
