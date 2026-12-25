//! The event writer.

use std::io::{self, Write};

use crate::ast::LeafKind;
use crate::events::{Attributes, Event};
use crate::structure::Kind;
use crate::xml::Printer;

/// Writes events to a sink as they arrive. The bytes are those of
/// [`Emit`](rescribe_format_api::Emit) for the same document.
pub struct Writer<W: Write> {
    printer: Printer<W>,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            printer: Printer::new(sink, true),
        }
    }

    pub fn write_event(&mut self, event: Event<'_>) {
        match event {
            Event::Decl {
                version,
                encoding,
                standalone,
            } => self
                .printer
                .decl(&version, encoding.as_deref(), standalone.as_deref()),
            Event::StartOpml {
                attrs,
                self_closing,
            } => self.start(Kind::Opml.name(), &attrs, self_closing, true),
            Event::StartHead {
                attrs,
                self_closing,
            } => self.start(Kind::Head.name(), &attrs, self_closing, true),
            Event::StartBody {
                attrs,
                self_closing,
            } => self.start(Kind::Body.name(), &attrs, self_closing, true),
            Event::StartOutline {
                attrs,
                self_closing,
            } => self.start(Kind::Outline.name(), &attrs, self_closing, true),
            Event::StartElement {
                name,
                attrs,
                self_closing,
            } => self.start(&name, &attrs, self_closing, false),
            Event::EndOpml
            | Event::EndHead
            | Event::EndBody
            | Event::EndOutline
            | Event::EndElement => self.printer.end(),
            Event::Text(s) => self.printer.leaf(LeafKind::Text, &s),
            Event::CData(s) => self.printer.leaf(LeafKind::CData, &s),
            Event::Comment(s) => self.printer.leaf(LeafKind::Comment, &s),
            Event::Pi(s) => self.printer.leaf(LeafKind::Pi, &s),
            Event::Doctype(s) => self.printer.leaf(LeafKind::Doctype, &s),
            Event::EntityRef(s) => self.printer.leaf(LeafKind::EntityRef, &s),
        }
    }

    fn start(&mut self, name: &str, attrs: &Attributes<'_>, self_closing: bool, layout: bool) {
        let attrs = attrs.iter().map(|(k, v)| (k.as_ref(), v));
        self.printer.start(name, attrs, self_closing, layout);
    }

    /// The first error from the sink, after which nothing more is written.
    /// Otherwise the first thing in the events that XML can't express, such as a
    /// name with a space, for which a replacement was written.
    pub fn error(&self) -> Option<&io::Error> {
        self.printer.error()
    }

    /// Close elements whose end events are missing, flush, and hand back the
    /// sink. Use [`Writer::try_finish`] to learn whether that worked.
    pub fn finish(self) -> W {
        self.printer.finish().0
    }

    /// Like [`Writer::finish`], but returns what [`Writer::error`] would report
    /// after flushing.
    pub fn try_finish(self) -> io::Result<W> {
        match self.printer.finish() {
            (sink, None) => Ok(sink),
            (_, Some(error)) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventIter;

    #[test]
    fn reports_what_xml_cannot_express() {
        let events: [fn() -> Event<'static>; 5] = [
            || Event::Text("\u{1}".into()),
            || Event::Comment("-->".into()),
            || Event::Pi("a ?>".into()),
            || Event::Doctype("[".into()),
            || Event::StartElement {
                name: "a b".into(),
                attrs: Vec::new(),
                self_closing: true,
            },
        ];
        for event in events {
            let mut writer = Writer::new(Vec::new());
            writer.write_event(event());
            assert!(writer.error().is_some(), "{:?}", event());
            let bytes = writer.finish();
            assert!(!bytes.contains(&1), "{}", bytes.escape_ascii());
        }
    }

    #[test]
    fn try_finish_reports_a_failed_flush() {
        struct Full;
        impl Write for Full {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(io::Error::other("full"))
            }
        }
        assert!(Writer::new(Full).try_finish().is_err());
    }

    #[test]
    fn writes_what_emit_writes() {
        let input = b"<?xml version=\"1.0\"?><opml version=\"2.0\"><head></head><!--c-->\
                      <body><outline text=\"a\">t<x>u</x></outline><outline/></body></opml>";
        let mut writer = Writer::new(Vec::new());
        for event in EventIter::new(input) {
            writer.write_event(event);
        }
        let (doc, _) = crate::parse::parse(input);
        assert_eq!(writer.finish(), crate::emit::emit(&doc));
    }
}
