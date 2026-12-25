//! Events, and the pull parser: an iterator that reads the input as it is
//! advanced.

use std::borrow::Cow;

use crate::ast::{ContainerKind, Fold, HeadingNumbering, Params, RowDelimiter};
#[cfg(feature = "reader-streaming")]
pub use iter::{EventIter, events};

/// Declares [`Event`] and `into_owned`, given for each variant which fields
/// may borrow from the input.
macro_rules! events {
    ($(
        $(#[$meta:meta])*
        $name:ident
        $( ( $text:ident ) )?
        $( { $( $field:ident : $ty:ty $(= $own:ident)? ),* $(,)? } )?
    ),* $(,)?) => {
        /// A parsing event. The variants mirror [`Block`](crate::Block) and
        /// [`Inline`](crate::Inline), where the fields are described. Text
        /// borrows from the input unless it contains escapes.
        #[derive(Debug, Clone, PartialEq)]
        pub enum Event<'a> {
            $(
                $(#[$meta])*
                $name
                $( ( events!(@cow $text 'a) ) )?
                $( { $( $field: $ty ),* } )?,
            )*
        }

        impl Event<'_> {
            pub fn into_owned(self) -> OwnedEvent {
                match self {
                    $(
                        Event::$name $( ($text) )? $( { $( $field ),* } )? =>
                            Event::$name
                            $( (Cow::Owned($text.into_owned())) )?
                            $( { $( $field: events!(@own $field $($own)?) ),* } )?,
                    )*
                }
            }
        }
    };
    (@cow $text:ident $a:lifetime) => { Cow<$a, str> };
    (@own $field:ident) => { $field };
    (@own $field:ident cow) => { Cow::Owned($field.into_owned()) };
    (@own $field:ident opt) => { $field.map(|s| Cow::Owned(s.into_owned())) };
}

events! {
    StartParagraph,
    EndParagraph,
    StartHeading { level: u8, fold: Option<Fold>, numbering: HeadingNumbering },
    EndHeading,
    StartTitleBar,
    EndTitleBar,
    CodeBlock { params: Params, content: Cow<'a, str> = cow },
    Preformatted { wiki: bool, content: Cow<'a, str> = cow },
    StartBlockquote { params: Params },
    EndBlockquote,
    StartContainer { kind: ContainerKind, params: Params },
    EndContainer,
    StartList { ordered: bool },
    EndList,
    StartListItem { implicit: bool, fold: Option<Fold> },
    EndListItem,
    StartDefinitionList,
    EndDefinitionList,
    StartDefinitionItem,
    EndDefinitionItem,
    StartDefinitionTerm,
    EndDefinitionTerm,
    StartDefinitionDesc,
    EndDefinitionDesc,
    StartTable,
    EndTable,
    StartTableRow { delimiter: RowDelimiter },
    EndTableRow,
    StartTableCell,
    EndTableCell,
    HorizontalRule { width: usize },
    PageBreak,

    Text(text),
    SoftBreak,
    LineBreak,
    StartBold,
    EndBold,
    StartItalic,
    EndItalic,
    StartUnderline,
    EndUnderline,
    StartStrikethrough,
    EndStrikethrough,
    StartSuperscript,
    EndSuperscript,
    StartSubscript,
    EndSubscript,
    StartBox,
    EndBox,
    StartCenter,
    EndCenter,
    StartColor { foreground: Cow<'a, str> = cow, background: Option<Cow<'a, str>> = opt },
    EndColor,
    InlineCode(text),
    /// A link without a label has no events between start and end.
    StartLink { url: Cow<'a, str> = cow, relation: Option<Cow<'a, str>> = opt },
    EndLink,
    /// A link without a label has no events between start and end.
    StartWikiLink {
        page: Cow<'a, str> = cow,
        anchor: Option<Cow<'a, str>> = opt,
        relation: Option<Cow<'a, str>> = opt,
    },
    EndWikiLink,
    InlineImage { url: String, alt: String, params: Params },
    Nowiki(text),
    InlinePreformatted { wiki: bool, content: Cow<'a, str> = cow },
    Comment { html: bool, content: Cow<'a, str> = cow },
    CharRef { source: Cow<'a, str> = cow, ch: char },
    Plugin {
        name: Cow<'a, str> = cow,
        args: Cow<'a, str> = cow,
        body: Option<Cow<'a, str>> = opt,
    },
}

/// An event that owns its text.
pub type OwnedEvent = Event<'static>;

#[cfg(feature = "reader-streaming")]
mod iter {
    use std::borrow::Cow;
    use std::collections::VecDeque;

    use super::Event;
    use crate::block::Driver;
    use crate::scan::Window;
    use crate::sink::{EventSink, Receive};

    /// Iterator over the events of a TikiWiki document. It reads the input one
    /// line at a time and holds the events of at most one block.
    pub struct EventIter<'a> {
        input: Cow<'a, str>,
        driver: Driver,
        queue: VecDeque<Event<'a>>,
    }

    struct Borrowing<'q, 'a>(&'q mut VecDeque<Event<'a>>);

    impl<'a> Receive<'a> for Borrowing<'_, 'a> {
        fn receive(&mut self, event: Event<'a>) {
            self.0.push_back(event);
        }
    }

    struct Owning<'q, 'a>(&'q mut VecDeque<Event<'a>>);

    impl<'i> Receive<'i> for Owning<'_, '_> {
        fn receive(&mut self, event: Event<'i>) {
            self.0.push_back(event.into_owned());
        }
    }

    impl<'a> EventIter<'a> {
        pub fn new(input: &'a str) -> Self {
            Self::from_cow(Cow::Borrowed(input))
        }

        pub(crate) fn from_cow(input: Cow<'a, str>) -> Self {
            EventIter {
                input,
                driver: Driver::new(),
                queue: VecDeque::new(),
            }
        }
    }

    impl<'a> Iterator for EventIter<'a> {
        type Item = Event<'a>;

        fn next(&mut self) -> Option<Self::Item> {
            while self.queue.is_empty() {
                let queue = &mut self.queue;
                let more = match &self.input {
                    Cow::Borrowed(text) => {
                        let sink = &mut EventSink(Borrowing(queue));
                        self.driver.step(Window { text, base: 0 }, true, sink)
                    }
                    Cow::Owned(text) => {
                        let sink = &mut EventSink(Owning(queue));
                        self.driver.step(Window { text, base: 0 }, true, sink)
                    }
                };
                if !more {
                    break;
                }
            }
            self.queue.pop_front()
        }
    }

    /// Parse `input` incrementally.
    pub fn events(input: &str) -> EventIter<'_> {
        EventIter::new(input)
    }
}

#[cfg(all(test, feature = "reader-streaming"))]
mod tests {
    use super::*;

    #[test]
    fn text_borrows_from_the_input() {
        let first_text = events("! Hello")
            .find_map(|e| match e {
                Event::Text(t) => Some(t),
                _ => None,
            })
            .unwrap();
        assert!(matches!(first_text, Cow::Borrowed("Hello")));
    }

    #[test]
    fn structure_is_balanced() {
        let kinds: Vec<_> = events("* __a__\n** b\n\n||c|d||").collect();
        assert_eq!(
            kinds,
            vec![
                Event::StartList { ordered: false },
                Event::StartListItem {
                    implicit: false,
                    fold: None
                },
                Event::StartBold,
                Event::Text("a".into()),
                Event::EndBold,
                Event::StartList { ordered: false },
                Event::StartListItem {
                    implicit: false,
                    fold: None
                },
                Event::Text("b".into()),
                Event::EndListItem,
                Event::EndList,
                Event::EndListItem,
                Event::EndList,
                Event::StartTable,
                Event::StartTableRow {
                    delimiter: RowDelimiter::Pipes
                },
                Event::StartTableCell,
                Event::Text("c".into()),
                Event::EndTableCell,
                Event::StartTableCell,
                Event::Text("d".into()),
                Event::EndTableCell,
                Event::EndTableRow,
                Event::EndTable,
            ]
        );
    }
}
