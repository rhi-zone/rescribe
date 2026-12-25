//! The streaming writer.

use std::borrow::Cow;
use std::io::{self, Write};

use crate::ast::{AttrPart, AttrValue};
use crate::events::{Attributes, Event};
use crate::names::{is_char, replace_invalid};

/// Writes each event to `sink` as it comes, as UTF-8.
///
/// Names, doctypes and [`Event::Raw`] are written as given; it is up to the caller that they are
/// well-formed. Where content can't be written as it is, it is changed so that the result is XML: a
/// comment gets a space after a `-` that another one or its end follows, a processing instruction
/// has `?>` escaped, and characters that XML doesn't allow become U+FFFD.
pub struct Writer<W: Write> {
    sink: W,
    error: Option<io::Error>,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer { sink, error: None }
    }

    /// Write one event. After the sink has failed, this does nothing; see [`Writer::error`].
    pub fn write_event(&mut self, event: Event<'_>) {
        if self.error.is_none() {
            self.error = self.write(event).err();
        }
    }

    /// The error that stopped the writer, if any.
    pub fn error(&self) -> Option<&io::Error> {
        self.error.as_ref()
    }

    /// Return the sink, whether or not everything could be written to it.
    pub fn finish(self) -> W {
        self.sink
    }

    /// Flush and return the sink, or the error that stopped the writer.
    pub fn try_finish(mut self) -> io::Result<W> {
        if let Some(error) = self.error {
            return Err(error);
        }
        self.sink.flush()?;
        Ok(self.sink)
    }

    fn write(&mut self, event: Event<'_>) -> io::Result<()> {
        match event {
            Event::Decl {
                version,
                encoding,
                standalone,
            } => {
                self.sink.write_all(b"<?xml")?;
                self.attribute("version", &AttrValue::Text(version))?;
                if let Some(encoding) = encoding {
                    let is_utf8 = encoding.eq_ignore_ascii_case("utf-8");
                    let encoding = if is_utf8 { encoding } else { "UTF-8".into() };
                    self.attribute("encoding", &AttrValue::Text(encoding))?;
                }
                if let Some(standalone) = standalone {
                    self.attribute("standalone", &AttrValue::Text(standalone))?;
                }
                self.sink.write_all(b"?>")
            }
            Event::Doctype(content) => write!(self.sink, "<!DOCTYPE {content}>"),
            Event::ProcessingInstruction { target, data } => {
                write!(self.sink, "<?{target}")?;
                if !data.is_empty() {
                    let data = allowed(&data);
                    write!(self.sink, " {}", data.replace("?>", "?&gt;"))?;
                }
                self.sink.write_all(b"?>")
            }
            Event::StartElement { name, attrs } => {
                self.tag(&name, &attrs)?;
                self.sink.write_all(b">")
            }
            Event::EmptyElement { name, attrs } => {
                self.tag(&name, &attrs)?;
                self.sink.write_all(b"/>")
            }
            Event::EndElement { name } => write!(self.sink, "</{name}>"),
            Event::Text(text) => self.escaped(&text, false),
            Event::Cdata(text) => write!(
                self.sink,
                "<![CDATA[{}]]>",
                allowed(&text)
                    .replace("]]>", "]]]]><![CDATA[>")
                    // A reader would turn it into `\n`.
                    .replace('\r', "]]>&#13;<![CDATA[")
            ),
            Event::Comment(text) => {
                self.sink.write_all(b"<!--")?;
                let text = allowed(&text);
                let mut rest = &*text;
                while let Some(at) = rest.find("--") {
                    write!(self.sink, "{} ", &rest[..=at])?;
                    rest = &rest[at + 1..];
                }
                let end = if rest.ends_with('-') { " -->" } else { "-->" };
                write!(self.sink, "{rest}{end}")
            }
            Event::EntityRef(name) => write!(self.sink, "&{name};"),
            Event::Raw(content) => self.sink.write_all(content.as_bytes()),
        }
    }

    fn tag(&mut self, name: &str, attrs: &Attributes<'_>) -> io::Result<()> {
        write!(self.sink, "<{name}")?;
        attrs
            .iter()
            .filter(|attribute| !attribute.is_default)
            .try_for_each(|attribute| self.attribute(&attribute.name, &attribute.value))
    }

    fn attribute(&mut self, name: &str, value: &AttrValue<'_>) -> io::Result<()> {
        write!(self.sink, " {name}=\"")?;
        match value {
            AttrValue::Text(text) => self.escaped(text, true)?,
            AttrValue::Mixed(parts) => {
                for part in parts {
                    match part {
                        AttrPart::Text(text) => self.escaped(text, true)?,
                        AttrPart::EntityRef(name) => write!(self.sink, "&{name};")?,
                    }
                }
            }
        }
        self.sink.write_all(b"\"")
    }

    fn escaped(&mut self, text: &str, in_attribute: bool) -> io::Result<()> {
        let text = &*allowed(text);
        let bytes = text.as_bytes();
        let mut written = 0;
        for (i, b) in bytes.iter().enumerate() {
            let mut len = 1;
            let escape: &[u8] = match b {
                b'&' => b"&amp;",
                b'<' => b"&lt;",
                b'>' => b"&gt;",
                // A reader turns these into other whitespace unless they are references.
                b'\r' => b"&#13;",
                b'\n' if in_attribute => b"&#10;",
                b'\t' if in_attribute => b"&#9;",
                b'"' if in_attribute => b"&quot;",
                // At the start of a document it would be a byte order mark.
                0xEF if text[i..].starts_with('\u{FEFF}') => {
                    len = 3;
                    b"&#xFEFF;"
                }
                _ => continue,
            };
            self.sink.write_all(&bytes[written..i])?;
            self.sink.write_all(escape)?;
            written = i + len;
        }
        self.sink.write_all(&bytes[written..])
    }
}

/// `text` with the characters that XML doesn't allow replaced.
fn allowed(text: &str) -> Cow<'_, str> {
    if text.chars().all(is_char) {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(replace_invalid(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_does_not_end_its_construct() {
        let mut w = Writer::new(Vec::new());
        w.write_event(Event::Cdata("a]]>b".into()));
        w.write_event(Event::Comment("a-->b".into()));
        assert_eq!(w.finish(), b"<![CDATA[a]]]]><![CDATA[>b]]><!--a- ->b-->");
    }

    #[test]
    fn what_xml_cannot_contain_is_changed() {
        let mut w = Writer::new(Vec::new());
        w.write_event(Event::Comment("--a-".into()));
        w.write_event(Event::Text("\u{1}".into()));
        w.write_event(Event::Cdata("a\rb".into()));
        assert_eq!(
            w.finish(),
            "<!--- -a- -->\u{FFFD}<![CDATA[a]]>&#13;<![CDATA[b]]>".as_bytes()
        );
    }

    #[test]
    fn reports_a_failing_sink() {
        let mut sink = [0u8; 2];
        let mut w = Writer::new(&mut sink[..]);
        w.write_event(Event::Text("abc".into()));
        assert!(w.error().is_some());
        assert!(w.try_finish().is_err());
    }
}
