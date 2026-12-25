//! The event writer.

use std::io::{self, Write};

use crate::ast::LeafKind;
use crate::emit::INDENT;
use crate::events::Event;
use crate::structure::is_layout;
use crate::xml::Printer;

/// Writes events to a sink as they arrive. The bytes are those of
/// [`Emit`](rescribe_format_api::Emit) for the same document.
pub struct Writer<W: Write> {
    printer: Printer<W>,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            printer: Printer::new(sink, INDENT),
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
            Event::StartElement {
                name,
                attrs,
                self_closing,
            } => {
                let attrs = attrs.iter().map(|(k, v)| (k.as_ref(), v));
                let layout = is_layout(&name, self.printer.in_layout());
                self.printer.start(&name, attrs, self_closing, layout);
            }
            Event::EndElement => self.printer.end(),
            Event::Text(s) => self.printer.leaf(LeafKind::Text, &s),
            Event::CData(s) => self.printer.leaf(LeafKind::CData, &s),
            Event::Comment(s) => self.printer.leaf(LeafKind::Comment, &s),
            Event::Pi(s) => self.printer.leaf(LeafKind::Pi, &s),
            Event::Doctype(s) => self.printer.leaf(LeafKind::Doctype, &s),
            Event::EntityRef(s) => self.printer.leaf(LeafKind::EntityRef, &s),
        }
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
    fn writes_what_emit_writes() {
        let input = b"<?xml version=\"1.0\"?><xml>\n<records><record><url>x <url>y</url> z</url>\
                      <!--c--><titles/>stray</record></records></xml>";
        let mut writer = Writer::new(Vec::new());
        for event in EventIter::new(input) {
            writer.write_event(event);
        }
        let (doc, _) = crate::parse::parse(input);
        assert_eq!(writer.finish(), crate::emit::emit(&doc));
    }
}
