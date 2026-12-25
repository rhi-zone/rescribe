//! The event vocabulary and the pull reader.

use std::borrow::Cow;

use crate::ast::{AttrValue, Diagnostic, EndNoteDoc, LeafKind, OwnedAttrs, Span};
use crate::encoding::{Utf16, Window};
use crate::node::{Visitor, walk};
use crate::structure::Structure;
use crate::xml::{Cursor, Token, warn_unclosed};

/// A piece of an EndNote XML document. Every start event is followed by its end
/// event, also for a self-closing tag and for an element the input never closes.
#[derive(Clone, Debug, PartialEq)]
pub enum Event<'a> {
    Decl {
        version: Cow<'a, str>,
        encoding: Option<Cow<'a, str>>,
        standalone: Option<Cow<'a, str>>,
    },
    StartElement {
        name: Cow<'a, str>,
        attrs: Attributes<'a>,
        self_closing: bool,
    },
    EndElement,
    Text(Cow<'a, str>),
    CData(Cow<'a, str>),
    Comment(Cow<'a, str>),
    /// The inside of `<?...?>`, starting with the target.
    Pi(Cow<'a, str>),
    /// What follows `<!DOCTYPE`.
    Doctype(Cow<'a, str>),
    /// A reference to an entity whose text isn't known: the name in `&name;`.
    EntityRef(Cow<'a, str>),
}

/// Names and values in source order.
pub type Attributes<'a> = Vec<(Cow<'a, str>, AttrValue<'a>)>;

pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        fn own(s: Cow<'_, str>) -> Cow<'static, str> {
            Cow::Owned(s.into_owned())
        }
        match self {
            Event::Decl {
                version,
                encoding,
                standalone,
            } => Event::Decl {
                version: own(version),
                encoding: encoding.map(own),
                standalone: standalone.map(own),
            },
            Event::StartElement {
                name,
                attrs,
                self_closing,
            } => Event::StartElement {
                name: own(name),
                attrs: attrs
                    .into_iter()
                    .map(|(k, v)| (own(k), v.into_owned()))
                    .collect(),
                self_closing,
            },
            Event::EndElement => Event::EndElement,
            Event::Text(s) => Event::Text(own(s)),
            Event::CData(s) => Event::CData(own(s)),
            Event::Comment(s) => Event::Comment(own(s)),
            Event::Pi(s) => Event::Pi(own(s)),
            Event::Doctype(s) => Event::Doctype(own(s)),
            Event::EntityRef(s) => Event::EntityRef(own(s)),
        }
    }
}

fn leaf(kind: LeafKind, content: Cow<'_, str>) -> Event<'_> {
    match kind {
        LeafKind::Text => Event::Text(content),
        LeafKind::CData => Event::CData(content),
        LeafKind::Comment => Event::Comment(content),
        LeafKind::Pi => Event::Pi(content),
        LeafKind::Doctype => Event::Doctype(content),
        LeafKind::EntityRef => Event::EntityRef(content),
    }
}

/// The state behind both event readers.
#[derive(Debug, Default)]
pub(crate) struct EventReader {
    pub(crate) cursor: Cursor,
    structure: Structure,
    /// How many elements are still to be closed before reading on.
    closing: usize,
    complete: bool,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

impl EventReader {
    /// The next event, or `None` if `window` doesn't hold all of it. See
    /// [`Cursor::next`].
    pub(crate) fn next<'a>(&mut self, window: Window<'a>) -> Option<Event<'a>> {
        if self.closing > 0 {
            self.closing -= 1;
            self.structure.nesting.pop();
            return Some(Event::EndElement);
        }
        let next = self.cursor.next(
            window,
            self.structure.in_layout(),
            &self.structure.nesting,
            &mut self.diagnostics,
        );
        match next {
            Some((token, span)) => Some(self.event(token, span)),
            None if window.eof && !self.complete => {
                self.complete = true;
                self.close(self.structure.nesting.depth(), self.cursor.pos());
                self.structure
                    .check_complete(self.cursor.pos(), &mut self.diagnostics);
                self.next(window)
            }
            None => None,
        }
    }

    fn event<'a>(&mut self, token: Token<'a>, span: Span) -> Event<'a> {
        match token {
            Token::Decl {
                version,
                encoding,
                standalone,
            } => Event::Decl {
                version,
                encoding,
                standalone,
            },
            Token::Start {
                raw_name,
                name,
                attrs,
                self_closing,
            } => {
                self.closing = usize::from(self_closing);
                self.structure.open(raw_name, &name);
                Event::StartElement {
                    name,
                    attrs,
                    self_closing,
                }
            }
            Token::End { raw_name } => {
                // The end tag itself closes the last of these properly.
                let count = self.structure.nesting.closed_by(raw_name) - 1;
                self.structure.nesting.pop();
                self.close(count, span.start);
                Event::EndElement
            }
            Token::Leaf(kind, content) => leaf(kind, content),
        }
    }

    /// Have the next `count` events close elements that have no end tag.
    fn close(&mut self, count: usize, at: usize) {
        self.closing = count;
        for _ in 0..count {
            warn_unclosed(&mut self.diagnostics, at);
        }
    }
}

/// Pull iterator over the events of an input that is all in memory. Text and
/// attributes borrow from the input unless they contain references, or the input
/// isn't in UTF-8.
pub struct EventIter<'a> {
    source: Source<'a>,
    reader: EventReader,
}

enum Source<'a> {
    Bytes(&'a [u8]),
    Utf16 {
        rest: &'a [u8],
        decoder: Utf16,
        /// Converted, but not read yet.
        window: Vec<u8>,
        eof: bool,
    },
}

impl<'a> EventIter<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        EventIter {
            source: match Utf16::detect(input) {
                Some(decoder) => Source::Utf16 {
                    rest: input,
                    decoder,
                    window: Vec::new(),
                    eof: false,
                },
                None => Source::Bytes(input),
            },
            reader: EventReader::default(),
        }
    }

    /// Problems found so far.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.reader.diagnostics
    }
}

impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        let (rest, decoder, window, eof) = match &mut self.source {
            Source::Bytes(bytes) => {
                return self.reader.next(Window::whole(bytes));
            }
            Source::Utf16 {
                rest,
                decoder,
                window,
                eof,
            } => (rest, decoder, window, eof),
        };
        loop {
            let event = self.reader.next(Window {
                bytes: window,
                eof: *eof,
                utf16: true,
            });
            if let Some(event) = event {
                return Some(event.into_owned());
            }
            if *eof {
                return None;
            }
            window.drain(..self.reader.cursor.advance_window());
            let (piece, after) = rest.split_at(rest.len().min(4096));
            decoder.push(piece, window);
            *rest = after;
            if rest.is_empty() {
                decoder.finish(window);
                *eof = true;
            }
        }
    }
}

/// The events that reading `doc.emit()` would produce.
pub fn events_from_doc(doc: &EndNoteDoc) -> Vec<OwnedEvent> {
    struct Collector(Vec<OwnedEvent>);

    impl Visitor for Collector {
        fn start(&mut self, name: &str, attrs: &OwnedAttrs, self_closing: bool) {
            self.0.push(Event::StartElement {
                name: Cow::Owned(name.to_string()),
                attrs: attrs
                    .iter()
                    .map(|(k, v)| (Cow::Owned(k.clone()), v.clone()))
                    .collect(),
                self_closing,
            });
        }

        fn end(&mut self) {
            self.0.push(Event::EndElement);
        }

        fn leaf(&mut self, kind: LeafKind, content: &str) {
            self.0.push(leaf(kind, Cow::Owned(content.to_string())));
        }
    }

    let mut collector = Collector(Vec::new());
    if let Some(decl) = &doc.xml_decl {
        collector.0.push(Event::Decl {
            version: Cow::Owned(decl.version.clone()),
            encoding: decl.encoding.clone().map(Cow::Owned),
            standalone: decl.standalone.clone().map(Cow::Owned),
        });
    }
    walk(&doc.nodes, &mut collector);
    collector.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_match_the_tree() {
        let input = b"<!--a--><xml><records><record><url>x <author>y</author> z</url>\
                      <keywords/> stray <titles><title>t</record></records></xml>";
        let events: Vec<_> = EventIter::new(input).collect();
        let (doc, _) = crate::parse::parse(input);
        assert_eq!(events, events_from_doc(&doc));
    }

    #[test]
    fn first_event_reads_only_the_first_token() {
        let mut input = b"<xml>".to_vec();
        input.resize(1 << 20, b' ');
        let mut events = EventIter::new(&input);
        assert!(matches!(events.next(), Some(Event::StartElement { .. })));
        assert_eq!(events.reader.cursor.pos(), 5);
    }
}
