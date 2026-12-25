//! Streaming writer: turns events into bytes as they arrive.

use std::io::Write;

use crate::ast::{AttrStyle, Attribute, XmlDecl};
use crate::chars::{is_char, is_name};
use crate::charset::Charset;
use crate::events::Event;

/// Streaming DocBook/XML writer.
///
/// Every event is written to the sink at once, so wrap a sink that is slow
/// for small writes in a `BufWriter`. The output is in the encoding that an
/// `Event::Decl` declares, with character references for what it lacks, and
/// in UTF-8 by default. A declared encoding that isn't supported is replaced
/// by UTF-8.
///
/// XML can't express every event: a comment can't contain `-->`, and a name
/// can't contain a space. See [`problems`](Writer::problems).
///
/// After the sink fails, nothing more is written; see
/// [`take_error`](Writer::take_error).
pub struct Writer<W: Write> {
    sink: W,
    charset: Charset,
    error: Option<std::io::Error>,
    problems: Vec<String>,
}

const MAX_PROBLEMS: usize = 1000;

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            charset: Charset::Utf8,
            error: None,
            problems: Vec::new(),
        }
    }

    /// Write one event to the sink.
    pub fn write_event(&mut self, event: Event<'_>) {
        match event {
            Event::Decl(decl) => self.decl(&decl),
            Event::Doctype(content) => self.doctype(&content),
            Event::ProcessingInstruction { target, data } => self.pi(&target, &data),
            Event::StartElement { name, attrs } => self.start(&name, &attrs, false),
            Event::EmptyElement { name, attrs } => self.start(&name, &attrs, true),
            Event::EndElement { name } => self.end(&name),
            Event::Text(content) => self.text(&content),
            Event::Cdata(content) => self.cdata(&content),
            Event::Comment(content) => self.comment(&content),
            Event::EntityRef { name, .. } => self.entity(&name),
            Event::Raw(content) => self.put(&content),
        }
    }

    /// The error that stopped the writer, if the sink returned one.
    pub fn take_error(&mut self) -> Option<std::io::Error> {
        self.error.take()
    }

    /// Where the output isn't well-formed XML, or doesn't say what the
    /// events did, because XML has no way to write it. The content of
    /// `Event::Raw` isn't checked.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    pub(crate) fn into_parts(self) -> (W, Vec<String>) {
        (self.sink, self.problems)
    }

    /// Return the sink.
    pub fn finish(self) -> W {
        self.sink
    }

    fn problem(&mut self, message: impl Into<String>) {
        if self.problems.len() < MAX_PROBLEMS {
            self.problems.push(message.into());
        }
    }

    fn check_chars(&mut self, text: &str) {
        if let Some(c) = text.chars().find(|&c| !is_char(c)) {
            self.problem(format!(
                "XML can't contain the character U+{:04X}",
                u32::from(c)
            ));
        }
    }

    /// Report characters in a place where references aren't recognized.
    fn check_encodable(&mut self, text: &str, place: &str) {
        if let Some(c) = text.chars().find(|&c| !self.charset.has(c)) {
            self.problem(format!(
                "the document's encoding lacks `{c}`, and {place} can't have character references"
            ));
        }
    }

    fn name(&mut self, name: &str) {
        if !is_name(name) {
            self.problem(format!("`{name}` isn't an XML name"));
        }
        self.check_encodable(name, "a name");
        self.put(name);
    }

    fn put(&mut self, text: &str) {
        if self.error.is_none()
            && let Err(error) = self.sink.write_all(&self.charset.encode(text))
        {
            self.error = Some(error);
        }
    }

    /// Write `text` with the characters that `escape` maps replaced.
    fn put_escaped(&mut self, text: &str, escape: impl Fn(u8) -> Option<&'static str>) {
        let mut done = 0;
        for (i, b) in text.bytes().enumerate() {
            if let Some(replacement) = escape(b) {
                self.put(&text[done..i]);
                self.put(replacement);
                done = i + 1;
            }
        }
        self.put(&text[done..]);
    }

    pub(crate) fn decl(&mut self, decl: &XmlDecl) {
        let label = decl.encoding.as_deref();
        let charset = label.map_or(Some(Charset::Utf8), Charset::from_label);
        if let (None, Some(label)) = (&charset, label) {
            self.problem(format!(
                "encoding `{label}` is not supported; the document is written as UTF-8"
            ));
        }
        self.charset = charset.clone().unwrap_or(Charset::Utf8);
        if let Charset::Utf16 { mark: true, .. } = self.charset {
            self.put("\u{feff}");
        }
        self.put("<?xml");
        for (name, value) in [
            ("version", Some(&*decl.version).filter(|v| !v.is_empty())),
            ("encoding", label.map(|l| charset.map_or("UTF-8", |_| l))),
            ("standalone", decl.standalone.as_deref()),
        ] {
            if let Some(value) = value {
                self.put(" ");
                self.attribute(&Attribute::new(name, value));
            }
        }
        for attr in &decl.other {
            self.put(" ");
            self.attribute(attr);
        }
        self.put("?>");
    }

    pub(crate) fn doctype(&mut self, content: &str) {
        self.check_chars(content);
        self.check_encodable(content, "a DOCTYPE outside entity values");
        self.put("<!DOCTYPE ");
        self.put(content);
        self.put(">");
    }

    pub(crate) fn pi(&mut self, target: &str, data: &str) {
        self.put("<?");
        self.name(target);
        if !data.is_empty() {
            self.check_chars(data);
            self.check_encodable(data, "a processing instruction");
            if data.contains("?>") {
                self.problem("a processing instruction can't contain `?>`");
            }
            self.put(" ");
            self.put(&data.replace("?>", "? >"));
        }
        self.put("?>");
    }

    pub(crate) fn start(&mut self, name: &str, attrs: &[Attribute], empty: bool) {
        self.put("<");
        self.name(name);
        for attr in attrs {
            self.put(" ");
            self.attribute(attr);
        }
        self.put(if empty { "/>" } else { ">" });
    }

    fn attribute(&mut self, attr: &Attribute) {
        self.name(&attr.name);
        self.check_chars(&attr.value);
        let quote = match attr.style {
            AttrStyle::Missing if attr.value.is_empty() => return,
            AttrStyle::Unquoted if !attr.value.is_empty() => "",
            AttrStyle::Single => "'",
            _ => "\"",
        };
        self.put("=");
        self.put(quote);
        if let Some(source) = &attr.source {
            self.put(source);
        } else {
            self.put_escaped(&attr.value, |b| match b {
                b'&' => Some("&amp;"),
                b'<' => Some("&lt;"),
                b'>' => Some("&gt;"),
                b'\t' => Some("&#9;"),
                b'\n' => Some("&#10;"),
                b'\r' => Some("&#13;"),
                b'"' if quote != "'" => Some("&quot;"),
                b'\'' if quote != "\"" => Some("&apos;"),
                b' ' if quote.is_empty() => Some("&#32;"),
                b'/' if quote.is_empty() => Some("&#47;"),
                _ => None,
            });
        }
        self.put(quote);
    }

    pub(crate) fn end(&mut self, name: &str) {
        self.put("</");
        self.put(name);
        self.put(">");
    }

    pub(crate) fn text(&mut self, content: &str) {
        self.check_chars(content);
        // At the start of the output it would be a byte order mark.
        let content = match content.strip_prefix('\u{feff}') {
            Some(rest) => {
                self.put("&#xFEFF;");
                rest
            }
            None => content,
        };
        self.put_escaped(content, |b| match b {
            b'&' => Some("&amp;"),
            b'<' => Some("&lt;"),
            // Only `]]>` needs this one.
            b'>' => Some("&gt;"),
            b'\r' => Some("&#13;"),
            _ => None,
        });
    }

    pub(crate) fn cdata(&mut self, content: &str) {
        self.check_chars(content);
        self.put("<![CDATA[");
        let mut done = 0;
        for (i, c) in content.char_indices() {
            if !self.charset.has(c) {
                self.put(&content[done..i].replace("]]>", "]]]]><![CDATA[>"));
                self.put("]]>");
                self.put(c.encode_utf8(&mut [0; 4]));
                self.put("<![CDATA[");
                done = i + c.len_utf8();
            }
        }
        self.put(&content[done..].replace("]]>", "]]]]><![CDATA[>"));
        self.put("]]>");
    }

    pub(crate) fn comment(&mut self, content: &str) {
        self.check_chars(content);
        self.check_encodable(content, "a comment");
        if content.contains("--") || content.ends_with('-') {
            self.problem("a comment can't contain `--` or end with `-`");
        }
        self.put("<!--");
        self.put(&content.replace("-->", "-- >"));
        self.put("-->");
    }

    pub(crate) fn entity(&mut self, name: &str) {
        self.put("&");
        self.name(name);
        self.put(";");
    }

    pub(crate) fn raw(&mut self, content: &str) {
        self.put(content);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_as_it_goes() {
        let mut w = Writer::new(Vec::<u8>::new());
        w.write_event(Event::StartElement {
            name: "para".into(),
            attrs: vec![Attribute::new("role", "a\"b\n")],
        });
        assert_eq!(w.sink, b"<para role=\"a&quot;b&#10;\">");
        w.write_event(Event::Text("x < y".into()));
        w.write_event(Event::EmptyElement {
            name: "sbr".into(),
            attrs: vec![],
        });
        w.write_event(Event::EndElement {
            name: "para".into(),
        });
        assert_eq!(
            w.finish(),
            b"<para role=\"a&quot;b&#10;\">x &lt; y<sbr/></para>"
        );
    }

    #[test]
    fn content_cannot_end_its_delimiters() {
        let mut w = Writer::new(Vec::<u8>::new());
        w.write_event(Event::Cdata("a]]>b".into()));
        w.write_event(Event::Comment("a-->b".into()));
        assert_eq!(w.finish(), b"<![CDATA[a]]]]><![CDATA[>b]]><!--a-- >b-->");
    }

    #[test]
    fn reports_what_xml_cannot_say() {
        let element = |name: &str| Event::EmptyElement {
            name: name.to_string().into(),
            attrs: vec![],
        };
        for (event, count) in [
            (element("ok"), 0),
            (element("not ok"), 1),
            (element("1"), 1),
            (Event::Text("a\u{1}".into()), 1),
            (Event::Comment("a-->b".into()), 1),
            (Event::Comment("a-".into()), 1),
            (
                Event::ProcessingInstruction {
                    target: "t".into(),
                    data: "?>".into(),
                },
                1,
            ),
        ] {
            let mut w = Writer::new(Vec::<u8>::new());
            w.write_event(event.clone());
            assert_eq!(w.problems().len(), count, "{event:?}");
        }
    }

    #[test]
    fn characters_the_encoding_lacks() {
        let mut w = Writer::new(Vec::<u8>::new());
        w.write_event(Event::Decl(XmlDecl {
            version: "1.0".into(),
            encoding: Some("US-ASCII".into()),
            ..XmlDecl::default()
        }));
        let start = w.sink.len();
        w.write_event(Event::Text("\u{e9}".into()));
        w.write_event(Event::Cdata("<\u{e9}>".into()));
        assert_eq!(w.problems(), <[String; 0]>::default());
        w.write_event(Event::Comment("\u{e9}".into()));
        assert_eq!(w.problems().len(), 1);
        assert_eq!(
            &w.finish()[start..],
            b"&#xE9;<![CDATA[<]]>&#xE9;<![CDATA[>]]><!--&#xE9;-->"
        );
    }

    #[test]
    fn unsupported_encodings_are_not_claimed() {
        let mut w = Writer::new(Vec::<u8>::new());
        w.write_event(Event::Decl(XmlDecl {
            version: "1.0".into(),
            encoding: Some("EBCDIC-CP-US".into()),
            ..XmlDecl::default()
        }));
        assert_eq!(w.problems().len(), 1);
        assert_eq!(w.finish(), b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    }

    #[test]
    fn reports_a_failing_sink() {
        let mut storage = [0u8; 4];
        let mut w = Writer::new(&mut storage[..]);
        w.write_event(Event::Text("too long".into()));
        assert!(w.take_error().is_some());
    }
}
