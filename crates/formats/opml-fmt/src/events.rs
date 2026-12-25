//! The event vocabulary and the pull reader.

use std::borrow::Cow;

use crate::ast::{AttrValue, Diagnostic, LeafKind, OpmlDoc, OwnedAttrs, Span};
use crate::emit::{DocVisitor, walk_doc};
use crate::encoding::{Utf16, Window};
use crate::node::Visitor;
use crate::structure::{Kind, Structure};
use crate::xml::{Attrs, Cursor, Token, warn_unclosed};

/// A piece of an OPML document. Every start event is followed by its end event,
/// also for a self-closing tag and for an element the input never closes.
#[derive(Clone, Debug, PartialEq)]
pub enum Event<'a> {
    Decl {
        version: Cow<'a, str>,
        encoding: Option<Cow<'a, str>>,
        standalone: Option<Cow<'a, str>>,
    },
    StartOpml {
        attrs: Attributes<'a>,
        self_closing: bool,
    },
    EndOpml,
    StartHead {
        attrs: Attributes<'a>,
        self_closing: bool,
    },
    EndHead,
    StartBody {
        attrs: Attributes<'a>,
        self_closing: bool,
    },
    EndBody,
    StartOutline {
        attrs: Attributes<'a>,
        self_closing: bool,
    },
    EndOutline,
    /// Any other element, such as a field in `<head>`.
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
        fn own_attrs(attrs: Attrs<'_>) -> Attrs<'static> {
            attrs
                .into_iter()
                .map(|(k, v)| (own(k), v.into_owned()))
                .collect()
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
            Event::StartOpml {
                attrs,
                self_closing,
            } => start(Kind::Opml, "".into(), own_attrs(attrs), self_closing),
            Event::StartHead {
                attrs,
                self_closing,
            } => start(Kind::Head, "".into(), own_attrs(attrs), self_closing),
            Event::StartBody {
                attrs,
                self_closing,
            } => start(Kind::Body, "".into(), own_attrs(attrs), self_closing),
            Event::StartOutline {
                attrs,
                self_closing,
            } => start(Kind::Outline, "".into(), own_attrs(attrs), self_closing),
            Event::StartElement {
                name,
                attrs,
                self_closing,
            } => start(Kind::Other, own(name), own_attrs(attrs), self_closing),
            Event::EndOpml => Event::EndOpml,
            Event::EndHead => Event::EndHead,
            Event::EndBody => Event::EndBody,
            Event::EndOutline => Event::EndOutline,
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

fn start<'a>(kind: Kind, name: Cow<'a, str>, attrs: Attrs<'a>, self_closing: bool) -> Event<'a> {
    match kind {
        Kind::Opml => Event::StartOpml {
            attrs,
            self_closing,
        },
        Kind::Head => Event::StartHead {
            attrs,
            self_closing,
        },
        Kind::Body => Event::StartBody {
            attrs,
            self_closing,
        },
        Kind::Outline => Event::StartOutline {
            attrs,
            self_closing,
        },
        Kind::Other => Event::StartElement {
            name,
            attrs,
            self_closing,
        },
    }
}

fn end(kind: Kind) -> Event<'static> {
    match kind {
        Kind::Opml => Event::EndOpml,
        Kind::Head => Event::EndHead,
        Kind::Body => Event::EndBody,
        Kind::Outline => Event::EndOutline,
        Kind::Other => Event::EndElement,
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
            return self.structure.nesting.pop().map(end);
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
                let kind = self
                    .structure
                    .open(raw_name, &attrs, span, &mut self.diagnostics);
                start(kind, name, attrs, self_closing)
            }
            Token::End { raw_name } => {
                // The end tag itself closes the last of these properly.
                let count = self.structure.nesting.closed_by(raw_name) - 1;
                let kind = self.structure.nesting.pop();
                self.close(count, span.start);
                end(kind.unwrap_or(Kind::Other))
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
pub fn events_from_doc(doc: &OpmlDoc) -> Vec<OwnedEvent> {
    #[derive(Default)]
    struct Collector {
        events: Vec<OwnedEvent>,
        open: Vec<Kind>,
    }

    impl Collector {
        fn push_start(&mut self, kind: Kind, name: &str, attrs: &OwnedAttrs, sc: bool) {
            let attrs = attrs
                .iter()
                .map(|(k, v)| (Cow::Owned(k.clone()), v.clone()))
                .collect();
            self.events
                .push(start(kind, Cow::Owned(name.to_string()), attrs, sc));
            self.open.push(kind);
        }
    }

    impl Visitor for Collector {
        fn start(&mut self, name: &str, attrs: &OwnedAttrs, self_closing: bool) {
            self.push_start(Kind::Other, name, attrs, self_closing);
        }

        fn end(&mut self) {
            self.events.extend(self.open.pop().map(end));
        }

        fn leaf(&mut self, kind: LeafKind, content: &str) {
            self.events
                .push(leaf(kind, Cow::Owned(content.to_string())));
        }
    }

    impl DocVisitor for Collector {
        fn decl(&mut self, decl: &crate::ast::XmlDecl) {
            self.events.push(Event::Decl {
                version: Cow::Owned(decl.version.clone()),
                encoding: decl.encoding.clone().map(Cow::Owned),
                standalone: decl.standalone.clone().map(Cow::Owned),
            });
        }

        fn start_typed(&mut self, kind: Kind, attrs: &OwnedAttrs, self_closing: bool) {
            self.push_start(kind, "", attrs, self_closing);
        }
    }

    let mut collector = Collector::default();
    walk_doc(doc, &mut collector);
    collector.events
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_match_the_tree() {
        let input = b"<!--a--><opml version=\"2.0\"><head><title>x <b>y</b></title></head>\
                      stray<body><outline text=\"1\"><outline text=\"2\"/></body></opml><!--z-->";
        let events: Vec<_> = EventIter::new(input).collect();
        let (doc, _) = crate::parse::parse(input);
        assert_eq!(events, events_from_doc(&doc));
    }

    #[test]
    fn plain_text_is_borrowed() {
        let input = b"<opml><body><outline text=\"plain\"/></body></opml>";
        let outline = EventIter::new(input).find_map(|e| match e {
            Event::StartOutline { attrs, .. } => Some(attrs),
            _ => None,
        });
        assert!(
            input
                .as_ptr_range()
                .contains(&outline.unwrap()[0].1.as_ptr())
        );
    }

    #[test]
    fn first_event_reads_only_the_first_token() {
        let mut input = b"<opml version=\"2.0\">".to_vec();
        input.resize(1 << 20, b' ');
        let mut events = EventIter::new(&input);
        assert!(matches!(events.next(), Some(Event::StartOpml { .. })));
        assert_eq!(events.reader.cursor.pos(), 20);
    }
}
