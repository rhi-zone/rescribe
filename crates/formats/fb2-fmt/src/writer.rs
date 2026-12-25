//! The streaming writer.
//!
//! ```
//! use fb2_fmt::{Event, Tag, Writer};
//!
//! let mut w = Writer::new(Vec::new());
//! w.write_event(Event::StartElement { tag: Tag::FictionBook, attributes: vec![] })?;
//! w.write_event(Event::EndElement { tag: Tag::FictionBook })?;
//! let bytes = w.finish()?;
//! # assert!(bytes.ends_with(b"/>"));
//! # Ok::<(), std::io::Error>(())
//! ```

use std::borrow::Cow;
use std::collections::HashSet;
use std::io::{self, Write};

use crate::ast::{Attribute, FB2_NAMESPACE, Tag, XLINK_NAMESPACE};
use crate::events::Event;
use crate::xml;

/// Writes events to `sink` as they come, as UTF-8.
///
/// An element without content is written as an empty-element tag, so the `>` of a start tag waits
/// for the next event. Nothing else is held back.
///
/// What would make the output malformed is an error of kind [`io::ErrorKind::InvalidData`]: names
/// that aren't XML names, repeated attributes, characters XML doesn't allow, and comments,
/// processing instructions and doctypes that would end early or stand where they can't. The readers give no such events. That
/// elements are closed in order, inside a single root, is up to the caller.
pub struct Writer<W: Write> {
    sink: W,
    declaration_written: bool,
    root_written: bool,
    /// A doctype can only come before the root, once.
    doctype_allowed: bool,
    /// The last start tag still lacks its `>`.
    tag_open: bool,
    /// Replace what would make the output malformed, instead of failing.
    lenient: bool,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            declaration_written: false,
            root_written: false,
            doctype_allowed: true,
            tag_open: false,
            lenient: false,
        }
    }

    /// A writer that fails only if `sink` does.
    #[cfg(feature = "writer-builder")]
    pub(crate) fn lenient(sink: W) -> Self {
        Writer {
            lenient: true,
            ..Writer::new(sink)
        }
    }

    /// A writer for part of a document: no XML declaration, no namespace declarations.
    #[cfg(feature = "writer-builder")]
    pub(crate) fn fragment(sink: W) -> Self {
        Writer {
            declaration_written: true,
            root_written: true,
            ..Writer::lenient(sink)
        }
    }

    pub fn write_event(&mut self, event: Event<'_>) -> io::Result<()> {
        if !self.declaration_written {
            self.sink
                .write_all(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>")?;
            self.declaration_written = true;
        }
        if let Event::EndElement { tag } = &event {
            return if std::mem::take(&mut self.tag_open) {
                self.sink.write_all(b"/>")
            } else {
                let name = self.legal(tag.name(), xml::legal_name)?;
                write!(self.sink, "</{name}>")
            };
        }
        self.close_tag()?;
        match event {
            Event::StartElement { tag, attributes } => self.start(&tag, &attributes),
            Event::EndElement { .. } => Ok(()),
            Event::Text(text) => self.escaped(&text, false),
            Event::Comment(text) => {
                let text = self.legal(&text, |t| xml::legal_comment(xml::legal_text(t)))?;
                write!(self.sink, "<!--{text}-->")
            }
            Event::ProcessingInstruction(text) => {
                let text = self.legal(&text, |t| {
                    let text = xml::legal_text(t);
                    if xml::is_instruction(&text) {
                        return text;
                    }
                    let text = text.replace("?>", "? >");
                    if xml::is_instruction(&text) {
                        text.into()
                    } else {
                        format!("_ {text}").into()
                    }
                })?;
                write!(self.sink, "<?{text}?>")
            }
            Event::Doctype(text) => {
                if !std::mem::take(&mut self.doctype_allowed) {
                    return self.reject(|| "misplaced doctype".to_string());
                }
                let text = self.legal(&text, |t| {
                    let text = xml::legal_text(t);
                    if xml::is_doctype(&text) {
                        text
                    } else {
                        " FictionBook".to_string().into()
                    }
                })?;
                write!(self.sink, "<!DOCTYPE{text}>")
            }
        }
    }

    /// `text` as `repair` leaves it, borrowed if there is nothing to repair; an error if there is
    /// and this writer isn't lenient.
    fn legal<'t>(
        &self,
        text: &'t str,
        repair: impl Fn(Cow<'t, str>) -> Cow<'t, str>,
    ) -> io::Result<Cow<'t, str>> {
        let repaired = repair(Cow::Borrowed(text));
        if self.lenient || matches!(repaired, Cow::Borrowed(_)) {
            return Ok(repaired);
        }
        Err(invalid(format!("can't be written as XML: {text:?}")))
    }

    /// Leave something out if this writer is lenient, or else fail.
    fn reject(&self, message: impl FnOnce() -> String) -> io::Result<()> {
        if self.lenient {
            Ok(())
        } else {
            Err(invalid(message()))
        }
    }

    /// Flush and return the sink.
    pub fn finish(mut self) -> io::Result<W> {
        self.close_tag()?;
        self.sink.flush()?;
        Ok(self.sink)
    }

    fn close_tag(&mut self) -> io::Result<()> {
        if std::mem::take(&mut self.tag_open) {
            self.sink.write_all(b">")?;
        }
        Ok(())
    }

    fn start(&mut self, tag: &Tag, attributes: &[Attribute<'_>]) -> io::Result<()> {
        let name = self.legal(tag.name(), xml::legal_name)?;
        write!(self.sink, "<{name}")?;
        self.doctype_allowed = false;
        if !std::mem::replace(&mut self.root_written, true) {
            for (name, value) in [("xmlns", FB2_NAMESPACE), ("xmlns:l", XLINK_NAMESPACE)] {
                if attributes.iter().all(|a| a.name != name) {
                    write!(self.sink, " {name}=\"{value}\"")?;
                }
            }
        }
        let mut names = HashSet::new();
        for attribute in attributes {
            let name = self.legal(&attribute.name, xml::legal_name)?;
            if attributes.len() > 1 && !names.insert(name.clone()) {
                self.reject(|| format!("repeated attribute {name:?}"))?;
                continue;
            }
            write!(self.sink, " {name}=\"")?;
            self.escaped(&attribute.value, true)?;
            self.sink.write_all(b"\"")?;
        }
        self.tag_open = true;
        Ok(())
    }

    fn escaped(&mut self, text: &str, in_attribute: bool) -> io::Result<()> {
        let text = self.legal(text, xml::legal_text)?;
        let bytes = text.as_bytes();
        let mut written = 0;
        for (i, b) in bytes.iter().enumerate() {
            let escape: &[u8] = match b {
                b'&' => b"&amp;",
                b'<' => b"&lt;",
                b'>' => b"&gt;",
                // A reader turns these into other whitespace unless they are references.
                b'\r' => b"&#13;",
                b'\n' if in_attribute => b"&#10;",
                b'\t' if in_attribute => b"&#9;",
                b'"' if in_attribute => b"&quot;",
                _ => continue,
            };
            self.sink.write_all(&bytes[written..i])?;
            self.sink.write_all(escape)?;
            written = i + 1;
        }
        self.sink.write_all(&bytes[written..])
    }
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
