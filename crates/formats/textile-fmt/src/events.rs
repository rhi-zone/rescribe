//! Pull-based event reader.
//!
//! # Example
//! ```no_run
//! use textile_fmt::events::events;
//!
//! for event in events("h1. Title\n\nHello *world*\n") {
//!     println!("{event:?}");
//! }
//! ```

use std::borrow::Cow;

use crate::ast::{BlockAttrs, DefinitionStyle, PhraseKind, RowGroup};
use crate::parse::{Lines, Machine};
use crate::sink::EventSink;

/// Fields mean what the [AST](crate::ast) fields of the same name mean.
#[derive(Debug, PartialEq, Clone)]
pub enum TextileEvent<'a> {
    StartParagraph {
        attrs: BlockAttrs,
        bare: bool,
    },
    EndParagraph,
    StartHeading {
        level: u8,
        attrs: BlockAttrs,
    },
    EndHeading,
    CodeBlock {
        content: Cow<'a, str>,
        preformatted: bool,
        attrs: BlockAttrs,
    },
    StartBlockquote {
        attrs: BlockAttrs,
        cite: Option<String>,
        extended: bool,
    },
    EndBlockquote,
    StartList {
        ordered: bool,
    },
    EndList,
    StartListItem {
        attrs: BlockAttrs,
        number: Option<String>,
    },
    EndListItem,
    StartTable {
        attrs: BlockAttrs,
        summary: Option<String>,
    },
    EndTable,
    StartTableCaption {
        attrs: BlockAttrs,
    },
    EndTableCaption,
    /// Column groups of the open table; before its rows.
    TableColumns {
        spec: String,
    },
    StartTableRow {
        attrs: BlockAttrs,
        group: Option<RowGroup>,
    },
    EndTableRow,
    StartTableCell {
        is_header: bool,
        attrs: BlockAttrs,
        colspan: Option<u32>,
        rowspan: Option<u32>,
    },
    EndTableCell,
    HorizontalRule,
    StartFootnoteDef {
        label: String,
        attrs: BlockAttrs,
    },
    EndFootnoteDef,
    StartNoteDef {
        label: String,
        backlinks: Option<char>,
        attrs: BlockAttrs,
    },
    EndNoteDef,
    NoteList {
        attrs: BlockAttrs,
        start: Option<char>,
        backlinks: Option<char>,
        unreferenced: bool,
    },
    StartDefinitionList {
        style: DefinitionStyle,
    },
    EndDefinitionList,
    StartDefinitionTerm {
        attrs: BlockAttrs,
    },
    EndDefinitionTerm,
    StartDefinitionDesc {
        attrs: BlockAttrs,
    },
    EndDefinitionDesc,
    /// Links whose URL is `name` point to `url`. This can come after the links
    /// that use it, so resolving them is up to the consumer.
    LinkAlias {
        name: String,
        url: String,
    },
    Comment {
        content: Cow<'a, str>,
    },
    RawBlock {
        content: Cow<'a, str>,
    },
    HtmlBlock {
        content: Cow<'a, str>,
    },

    Text(Cow<'a, str>),
    StartPhrase {
        kind: PhraseKind,
        attrs: BlockAttrs,
        cite: Option<String>,
        bracketed: bool,
    },
    EndPhrase,
    InlineCode(Cow<'a, str>),
    StartLink {
        url: String,
        title: Option<String>,
        attrs: BlockAttrs,
        bracketed: bool,
    },
    EndLink,
    InlineImage {
        url: String,
        alt: Option<String>,
        attrs: BlockAttrs,
        href: Option<String>,
        bracketed: bool,
    },
    FootnoteRef {
        label: String,
        linked: bool,
    },
    NoteRef {
        label: String,
        attrs: BlockAttrs,
        linked: bool,
    },
    LineBreak,
    SoftBreak,
    RawInline {
        content: Cow<'a, str>,
    },
    HtmlInline {
        content: Cow<'a, str>,
    },
    Acronym {
        text: String,
        title: String,
    },
}

/// The parser, advanced by `next()` one line at a time until it has events.
pub struct EventIter<'a> {
    lines: Lines<'a>,
    /// `None` once the input has ended.
    machine: Option<Machine<'a>>,
    sink: EventSink<'a>,
}

impl<'a> Iterator for EventIter<'a> {
    type Item = TextileEvent<'a>;

    fn next(&mut self) -> Option<TextileEvent<'a>> {
        loop {
            if let Some(event) = self.sink.queue.pop_front() {
                return Some(event);
            }
            let machine = self.machine.as_mut()?;
            match self.lines.next() {
                Some(line) => machine.line(line, &mut self.sink),
                None => {
                    machine.finish(&mut self.sink);
                    self.machine = None;
                }
            }
        }
    }
}

/// Read `input` as a stream of events.
pub fn events(input: &str) -> EventIter<'_> {
    events_bytes(input.as_bytes())
}

/// Like [`events`]; invalid UTF-8 is replaced by U+FFFD.
pub fn events_bytes(input: &[u8]) -> EventIter<'_> {
    EventIter {
        lines: Lines::new(input),
        machine: Some(Machine::new(Some(input))),
        sink: EventSink::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_borrowed() {
        let events: Vec<_> = events("one\ntwo *three*\n").collect();
        let texts: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                TextileEvent::Text(t) => Some(t),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["one", "two ", "three"]);
        assert!(texts.iter().all(|t| matches!(t, Cow::Borrowed(_))));
    }

    #[test]
    fn list_events() {
        let attrs = BlockAttrs::default;
        let events: Vec<_> = events("* a\n").collect();
        assert_eq!(
            events,
            [
                TextileEvent::StartList { ordered: false },
                TextileEvent::StartListItem {
                    attrs: attrs(),
                    number: None
                },
                TextileEvent::StartParagraph {
                    attrs: attrs(),
                    bare: false
                },
                TextileEvent::Text("a".into()),
                TextileEvent::EndParagraph,
                TextileEvent::EndListItem,
                TextileEvent::EndList,
            ]
        );
    }
}
