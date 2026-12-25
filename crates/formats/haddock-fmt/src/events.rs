//! Events, and the pull iterator over them, which runs the scanners as events are
//! requested.

use std::borrow::Cow;

use crate::ast::{ImageSyntax, LinkSyntax, ListMarker};

#[cfg(feature = "reader-streaming")]
pub use iter::{EventIter, events};

/// The fields correspond to those of [`Block`](crate::Block) and
/// [`Inline`](crate::Inline).
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    // ── Blocks ────────────────────────────────────────────────────────────
    StartParagraph,
    EndParagraph,
    StartHeading {
        level: u8,
    },
    EndHeading,
    CodeBlock {
        content: Cow<'a, str>,
    },
    StartAtCodeBlock {
        fenced: bool,
    },
    EndAtCodeBlock,
    StartUnorderedList,
    EndUnorderedList,
    StartOrderedList,
    EndOrderedList,
    StartListItem {
        marker: ListMarker,
    },
    EndListItem,
    StartDefinitionList,
    EndDefinitionList,
    StartDefinitionTerm {
        colon: bool,
    },
    EndDefinitionTerm,
    StartDefinitionDesc,
    EndDefinitionDesc,
    DocTest {
        expression: Cow<'a, str>,
        result: Option<Cow<'a, str>>,
    },
    Property {
        content: Cow<'a, str>,
    },
    Since {
        version: Cow<'a, str>,
    },
    StartTable,
    EndTable,
    StartTableRow {
        header: bool,
    },
    EndTableRow,
    StartTableCell {
        colspan: usize,
        rowspan: usize,
    },
    EndTableCell,

    // ── Inlines ───────────────────────────────────────────────────────────
    Text(Cow<'a, str>),
    StartCode,
    EndCode,
    StartStrong,
    EndStrong,
    StartEmphasis,
    EndEmphasis,
    Identifier {
        namespace: Option<char>,
        open: char,
        name: Cow<'a, str>,
        close: char,
    },
    /// Without `labeled` there is nothing between start and end.
    StartModuleLink {
        module: Cow<'a, str>,
        labeled: bool,
    },
    EndModuleLink,
    /// Encloses the label, if there is one.
    StartLink {
        url: Cow<'a, str>,
        syntax: LinkSyntax,
    },
    EndLink,
    /// Encloses the alternative text, if there is one.
    StartImage {
        url: Cow<'a, str>,
        syntax: ImageSyntax,
    },
    EndImage,
    Anchor(Cow<'a, str>),
    MathInline(Cow<'a, str>),
    MathDisplay(Cow<'a, str>),
}

/// An event that borrows nothing.
pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        fn own(s: Cow<'_, str>) -> Cow<'static, str> {
            Cow::Owned(s.into_owned())
        }
        match self {
            Event::StartParagraph => Event::StartParagraph,
            Event::EndParagraph => Event::EndParagraph,
            Event::StartHeading { level } => Event::StartHeading { level },
            Event::EndHeading => Event::EndHeading,
            Event::CodeBlock { content } => Event::CodeBlock {
                content: own(content),
            },
            Event::StartAtCodeBlock { fenced } => Event::StartAtCodeBlock { fenced },
            Event::EndAtCodeBlock => Event::EndAtCodeBlock,
            Event::StartUnorderedList => Event::StartUnorderedList,
            Event::EndUnorderedList => Event::EndUnorderedList,
            Event::StartOrderedList => Event::StartOrderedList,
            Event::EndOrderedList => Event::EndOrderedList,
            Event::StartListItem { marker } => Event::StartListItem { marker },
            Event::EndListItem => Event::EndListItem,
            Event::StartDefinitionList => Event::StartDefinitionList,
            Event::EndDefinitionList => Event::EndDefinitionList,
            Event::StartDefinitionTerm { colon } => Event::StartDefinitionTerm { colon },
            Event::EndDefinitionTerm => Event::EndDefinitionTerm,
            Event::StartDefinitionDesc => Event::StartDefinitionDesc,
            Event::EndDefinitionDesc => Event::EndDefinitionDesc,
            Event::DocTest { expression, result } => Event::DocTest {
                expression: own(expression),
                result: result.map(own),
            },
            Event::Property { content } => Event::Property {
                content: own(content),
            },
            Event::Since { version } => Event::Since {
                version: own(version),
            },
            Event::StartTable => Event::StartTable,
            Event::EndTable => Event::EndTable,
            Event::StartTableRow { header } => Event::StartTableRow { header },
            Event::EndTableRow => Event::EndTableRow,
            Event::StartTableCell { colspan, rowspan } => {
                Event::StartTableCell { colspan, rowspan }
            }
            Event::EndTableCell => Event::EndTableCell,
            Event::Text(text) => Event::Text(own(text)),
            Event::StartCode => Event::StartCode,
            Event::EndCode => Event::EndCode,
            Event::StartStrong => Event::StartStrong,
            Event::EndStrong => Event::EndStrong,
            Event::StartEmphasis => Event::StartEmphasis,
            Event::EndEmphasis => Event::EndEmphasis,
            Event::Identifier {
                namespace,
                open,
                name,
                close,
            } => Event::Identifier {
                namespace,
                open,
                name: own(name),
                close,
            },
            Event::StartModuleLink { module, labeled } => Event::StartModuleLink {
                module: own(module),
                labeled,
            },
            Event::EndModuleLink => Event::EndModuleLink,
            Event::StartLink { url, syntax } => Event::StartLink {
                url: own(url),
                syntax,
            },
            Event::EndLink => Event::EndLink,
            Event::StartImage { url, syntax } => Event::StartImage {
                url: own(url),
                syntax,
            },
            Event::EndImage => Event::EndImage,
            Event::Anchor(name) => Event::Anchor(own(name)),
            Event::MathInline(tex) => Event::MathInline(own(tex)),
            Event::MathDisplay(tex) => Event::MathDisplay(own(tex)),
        }
    }
}

#[cfg(feature = "reader-streaming")]
mod iter {
    use std::borrow::Cow;

    use super::Event;
    use crate::ast::Diagnostic;
    use crate::block::Machine;
    use crate::expand::Expander;
    use crate::source::{Lines, Src};

    /// Iterator over the events of a document that is fully in memory.
    pub struct EventIter<'a> {
        text: Cow<'a, str>,
        /// Start of the next line.
        at: usize,
        finished: bool,
        machine: Machine,
        expander: Expander<'a>,
    }

    /// Iterate over the events of `input`.
    pub fn events(input: &str) -> EventIter<'_> {
        EventIter::new(Cow::Borrowed(input))
    }

    impl<'a> EventIter<'a> {
        /// Events only borrow from the input if `text` does.
        pub(crate) fn new(text: Cow<'a, str>) -> Self {
            EventIter {
                text,
                at: 0,
                finished: false,
                machine: Machine::new(),
                expander: Expander::default(),
            }
        }

        /// Diagnostics of the part read so far. Their spans refer to the input
        /// after invalid UTF-8 was replaced.
        pub fn diagnostics(&self) -> &[Diagnostic] {
            &self.machine.diagnostics
        }
    }

    impl<'a> Iterator for EventIter<'a> {
        type Item = Event<'a>;

        fn next(&mut self) -> Option<Event<'a>> {
            loop {
                if let Some(event) = self.expander.next() {
                    return Some(event);
                }
                if let Some(tok) = self.machine.out.pop_front() {
                    match &self.text {
                        Cow::Borrowed(text) => self.expander.push(Src { text, base: 0 }, tok),
                        Cow::Owned(text) => self.expander.push_owned(Src { text, base: 0 }, tok),
                    }
                    continue;
                }
                if self.finished {
                    return None;
                }
                let src = Src {
                    text: &self.text,
                    base: 0,
                };
                let mut lines = Lines::starting_at(&self.text, self.at);
                match lines.next() {
                    Some(line) => {
                        self.at = lines.offset();
                        self.machine.line(src, line);
                    }
                    None => {
                        self.finished = true;
                        self.machine.finish(src);
                    }
                }
            }
        }
    }
}
