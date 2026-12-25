//! Events, and the pull iterator that parses as it is advanced.

use std::borrow::Cow;
#[cfg(feature = "reader-streaming")]
use std::collections::VecDeque;

use crate::ast::{CheckboxState, LinkForm, ListKind, MathDelimiter};
#[cfg(feature = "reader-streaming")]
use crate::{
    ast::{Diagnostic, Span},
    block::{Machine, Window},
    decode::{Log, decode},
    sink::{AsEvents, Receive},
};

/// One step through an Org document. The payloads match the [`crate::ast`]
/// node of the same name.
///
/// A list item opens with its [`StartItemTag`](Event::StartItemTag) run, if it
/// has one, and then holds blocks. An affiliated group opens with its captions
/// and [`AffiliatedKeyword`](Event::AffiliatedKeyword)s and then holds one
/// block. `TableFormula`s come after the table's rows.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    StartParagraph,
    EndParagraph,
    StartHeading {
        level: usize,
        todo: Option<Cow<'a, str>>,
        priority: Option<Cow<'a, str>>,
        commented: bool,
        tags: Vec<Cow<'a, str>>,
    },
    EndHeading,
    Planning {
        entries: Vec<(Cow<'a, str>, Cow<'a, str>)>,
    },
    PropertyDrawer {
        properties: Vec<(Cow<'a, str>, Cow<'a, str>)>,
    },
    StartDrawer {
        name: Cow<'a, str>,
    },
    EndDrawer,
    StartGreaterBlock {
        name: Cow<'a, str>,
        parameters: Option<Cow<'a, str>>,
    },
    EndGreaterBlock,
    StartDynamicBlock {
        arguments: Cow<'a, str>,
    },
    EndDynamicBlock,
    CodeBlock {
        language: Option<Cow<'a, str>>,
        header_args: Option<Cow<'a, str>>,
        content: Cow<'a, str>,
    },
    Example {
        parameters: Option<Cow<'a, str>>,
        content: Cow<'a, str>,
    },
    RawBlock {
        format: Cow<'a, str>,
        parameters: Option<Cow<'a, str>>,
        content: Cow<'a, str>,
    },
    CommentBlock {
        parameters: Option<Cow<'a, str>>,
        content: Cow<'a, str>,
    },
    StartVerse {
        parameters: Option<Cow<'a, str>>,
    },
    EndVerse,
    FixedWidth(Cow<'a, str>),
    Comment(Cow<'a, str>),
    LatexEnvironment(Cow<'a, str>),
    HorizontalRule,
    Keyword {
        key: Cow<'a, str>,
        value: Cow<'a, str>,
    },
    CallLine(Cow<'a, str>),
    Clock(Cow<'a, str>),
    DiarySexp(Cow<'a, str>),
    TableEl(Cow<'a, str>),
    StartList {
        kind: ListKind,
        indent: usize,
    },
    EndList,
    StartListItem {
        bullet: Cow<'a, str>,
        counter: Option<Cow<'a, str>>,
        checkbox: Option<CheckboxState>,
    },
    EndListItem,
    StartItemTag,
    EndItemTag,
    StartTable,
    EndTable,
    StartTableRow,
    EndTableRow,
    StartTableCell,
    EndTableCell,
    TableRule {
        text: Option<Cow<'a, str>>,
    },
    TableFormula {
        value: Cow<'a, str>,
    },
    StartBlockFootnoteDef {
        label: Cow<'a, str>,
    },
    EndBlockFootnoteDef,
    StartAffiliated,
    EndAffiliated,
    StartCaption {
        short: Option<Cow<'a, str>>,
    },
    EndCaption,
    AffiliatedKeyword {
        key: Cow<'a, str>,
        option: Option<Cow<'a, str>>,
        value: Cow<'a, str>,
    },

    Text(Cow<'a, str>),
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
    StartSuperscript {
        braced: bool,
    },
    EndSuperscript,
    StartSubscript {
        braced: bool,
    },
    EndSubscript,
    InlineCode {
        content: Cow<'a, str>,
        verbatim: bool,
    },
    StartLink {
        url: Cow<'a, str>,
        form: LinkForm,
    },
    EndLink,
    FootnoteRef {
        label: Cow<'a, str>,
    },
    StartFootnoteDefinition {
        label: Cow<'a, str>,
    },
    EndFootnoteDefinition,
    MathInline {
        source: Cow<'a, str>,
        delimiter: MathDelimiter,
    },
    LatexMacro(Cow<'a, str>),
    Entity {
        name: Cow<'a, str>,
        braces: bool,
    },
    Timestamp {
        active: bool,
        value: Cow<'a, str>,
        end: Option<Cow<'a, str>>,
    },
    ExportSnippet {
        backend: Cow<'a, str>,
        value: Cow<'a, str>,
    },
    Macro {
        name: Cow<'a, str>,
        arguments: Option<Cow<'a, str>>,
    },
    StatisticsCookie(Cow<'a, str>),
    Target(Cow<'a, str>),
    StartRadioTarget,
    EndRadioTarget,
    Citation {
        style: Option<Cow<'a, str>>,
        body: Cow<'a, str>,
    },
    SourceInline {
        language: Cow<'a, str>,
        header_args: Option<Cow<'a, str>>,
        source: Cow<'a, str>,
    },
    BabelCall(Cow<'a, str>),
}

/// An event that borrows nothing.
pub type OwnedEvent = Event<'static>;

fn own(s: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(s.into_owned())
}

fn own_opt(s: Option<Cow<'_, str>>) -> Option<Cow<'static, str>> {
    s.map(own)
}

fn own_pairs(
    pairs: Vec<(Cow<'_, str>, Cow<'_, str>)>,
) -> Vec<(Cow<'static, str>, Cow<'static, str>)> {
    pairs.into_iter().map(|(k, v)| (own(k), own(v))).collect()
}

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        match self {
            Event::StartParagraph => Event::StartParagraph,
            Event::EndParagraph => Event::EndParagraph,
            Event::StartHeading {
                level,
                todo,
                priority,
                commented,
                tags,
            } => Event::StartHeading {
                level,
                todo: own_opt(todo),
                priority: own_opt(priority),
                commented,
                tags: tags.into_iter().map(own).collect(),
            },
            Event::EndHeading => Event::EndHeading,
            Event::Planning { entries } => Event::Planning {
                entries: own_pairs(entries),
            },
            Event::PropertyDrawer { properties } => Event::PropertyDrawer {
                properties: own_pairs(properties),
            },
            Event::StartDrawer { name } => Event::StartDrawer { name: own(name) },
            Event::EndDrawer => Event::EndDrawer,
            Event::StartGreaterBlock { name, parameters } => Event::StartGreaterBlock {
                name: own(name),
                parameters: own_opt(parameters),
            },
            Event::EndGreaterBlock => Event::EndGreaterBlock,
            Event::StartDynamicBlock { arguments } => Event::StartDynamicBlock {
                arguments: own(arguments),
            },
            Event::EndDynamicBlock => Event::EndDynamicBlock,
            Event::CodeBlock {
                language,
                header_args,
                content,
            } => Event::CodeBlock {
                language: own_opt(language),
                header_args: own_opt(header_args),
                content: own(content),
            },
            Event::Example {
                parameters,
                content,
            } => Event::Example {
                parameters: own_opt(parameters),
                content: own(content),
            },
            Event::RawBlock {
                format,
                parameters,
                content,
            } => Event::RawBlock {
                format: own(format),
                parameters: own_opt(parameters),
                content: own(content),
            },
            Event::CommentBlock {
                parameters,
                content,
            } => Event::CommentBlock {
                parameters: own_opt(parameters),
                content: own(content),
            },
            Event::StartVerse { parameters } => Event::StartVerse {
                parameters: own_opt(parameters),
            },
            Event::EndVerse => Event::EndVerse,
            Event::FixedWidth(s) => Event::FixedWidth(own(s)),
            Event::Comment(s) => Event::Comment(own(s)),
            Event::LatexEnvironment(s) => Event::LatexEnvironment(own(s)),
            Event::HorizontalRule => Event::HorizontalRule,
            Event::Keyword { key, value } => Event::Keyword {
                key: own(key),
                value: own(value),
            },
            Event::CallLine(s) => Event::CallLine(own(s)),
            Event::Clock(s) => Event::Clock(own(s)),
            Event::DiarySexp(s) => Event::DiarySexp(own(s)),
            Event::TableEl(s) => Event::TableEl(own(s)),
            Event::StartList { kind, indent } => Event::StartList { kind, indent },
            Event::EndList => Event::EndList,
            Event::StartListItem {
                bullet,
                counter,
                checkbox,
            } => Event::StartListItem {
                bullet: own(bullet),
                counter: own_opt(counter),
                checkbox,
            },
            Event::EndListItem => Event::EndListItem,
            Event::StartItemTag => Event::StartItemTag,
            Event::EndItemTag => Event::EndItemTag,
            Event::StartTable => Event::StartTable,
            Event::EndTable => Event::EndTable,
            Event::StartTableRow => Event::StartTableRow,
            Event::EndTableRow => Event::EndTableRow,
            Event::StartTableCell => Event::StartTableCell,
            Event::EndTableCell => Event::EndTableCell,
            Event::TableRule { text } => Event::TableRule {
                text: own_opt(text),
            },
            Event::TableFormula { value } => Event::TableFormula { value: own(value) },
            Event::StartBlockFootnoteDef { label } => {
                Event::StartBlockFootnoteDef { label: own(label) }
            }
            Event::EndBlockFootnoteDef => Event::EndBlockFootnoteDef,
            Event::StartAffiliated => Event::StartAffiliated,
            Event::EndAffiliated => Event::EndAffiliated,
            Event::StartCaption { short } => Event::StartCaption {
                short: own_opt(short),
            },
            Event::EndCaption => Event::EndCaption,
            Event::AffiliatedKeyword { key, option, value } => Event::AffiliatedKeyword {
                key: own(key),
                option: own_opt(option),
                value: own(value),
            },
            Event::Text(s) => Event::Text(own(s)),
            Event::SoftBreak => Event::SoftBreak,
            Event::LineBreak => Event::LineBreak,
            Event::StartBold => Event::StartBold,
            Event::EndBold => Event::EndBold,
            Event::StartItalic => Event::StartItalic,
            Event::EndItalic => Event::EndItalic,
            Event::StartUnderline => Event::StartUnderline,
            Event::EndUnderline => Event::EndUnderline,
            Event::StartStrikethrough => Event::StartStrikethrough,
            Event::EndStrikethrough => Event::EndStrikethrough,
            Event::StartSuperscript { braced } => Event::StartSuperscript { braced },
            Event::EndSuperscript => Event::EndSuperscript,
            Event::StartSubscript { braced } => Event::StartSubscript { braced },
            Event::EndSubscript => Event::EndSubscript,
            Event::InlineCode { content, verbatim } => Event::InlineCode {
                content: own(content),
                verbatim,
            },
            Event::StartLink { url, form } => Event::StartLink {
                url: own(url),
                form,
            },
            Event::EndLink => Event::EndLink,
            Event::FootnoteRef { label } => Event::FootnoteRef { label: own(label) },
            Event::StartFootnoteDefinition { label } => {
                Event::StartFootnoteDefinition { label: own(label) }
            }
            Event::EndFootnoteDefinition => Event::EndFootnoteDefinition,
            Event::MathInline { source, delimiter } => Event::MathInline {
                source: own(source),
                delimiter,
            },
            Event::LatexMacro(s) => Event::LatexMacro(own(s)),
            Event::Entity { name, braces } => Event::Entity {
                name: own(name),
                braces,
            },
            Event::Timestamp { active, value, end } => Event::Timestamp {
                active,
                value: own(value),
                end: own_opt(end),
            },
            Event::ExportSnippet { backend, value } => Event::ExportSnippet {
                backend: own(backend),
                value: own(value),
            },
            Event::Macro { name, arguments } => Event::Macro {
                name: own(name),
                arguments: own_opt(arguments),
            },
            Event::StatisticsCookie(s) => Event::StatisticsCookie(own(s)),
            Event::Target(s) => Event::Target(own(s)),
            Event::StartRadioTarget => Event::StartRadioTarget,
            Event::EndRadioTarget => Event::EndRadioTarget,
            Event::Citation { style, body } => Event::Citation {
                style: own_opt(style),
                body: own(body),
            },
            Event::SourceInline {
                language,
                header_args,
                source,
            } => Event::SourceInline {
                language: own(language),
                header_args: own_opt(header_args),
                source: own(source),
            },
            Event::BabelCall(s) => Event::BabelCall(own(s)),
        }
    }
}

/// Pull parser over an in-memory document.
///
/// Parses one line, or one verbatim block, whenever its queue runs dry, so it
/// never holds more events than one paragraph, table row or item line makes.
#[cfg(feature = "reader-streaming")]
pub struct EventIter<'a> {
    input: Cow<'a, str>,
    machine: Machine,
    queue: VecDeque<Event<'a>>,
    finished: bool,
    log: Log,
}

#[cfg(feature = "reader-streaming")]
impl<'a> EventIter<'a> {
    pub fn new(input: &'a str) -> Self {
        Self::with_log(Cow::Borrowed(input), Log::default())
    }

    /// Invalid UTF-8 sequences become U+FFFD.
    pub(crate) fn from_bytes(input: &'a [u8]) -> Self {
        let mut log = Log::default();
        Self::with_log(decode(input, &mut log), log)
    }

    fn with_log(input: Cow<'a, str>, log: Log) -> Self {
        EventIter {
            input,
            machine: Machine::new(),
            queue: VecDeque::new(),
            finished: false,
            log,
        }
    }

    /// Diagnostics for the part parsed so far.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.log.diagnostics
    }
}

#[cfg(feature = "reader-streaming")]
struct Queue<'q, 'a> {
    events: &'q mut VecDeque<Event<'a>>,
    log: &'q mut Log,
}

#[cfg(feature = "reader-streaming")]
impl<'a> Receive<'a> for Queue<'_, 'a> {
    fn event(&mut self, event: Event<'a>, _span: Span) {
        self.events.push_back(event);
    }
    fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.log.diagnostic(diagnostic);
    }
}

/// Used when the input had to be decoded into a buffer the iterator owns.
#[cfg(feature = "reader-streaming")]
struct OwningQueue<'q, 'a>(Queue<'q, 'a>);

#[cfg(feature = "reader-streaming")]
impl<'s> Receive<'s> for OwningQueue<'_, '_> {
    fn event(&mut self, event: Event<'s>, _span: Span) {
        self.0.events.push_back(event.into_owned());
    }
    fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.0.log.diagnostic(diagnostic);
    }
}

#[cfg(feature = "reader-streaming")]
impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        loop {
            if let Some(event) = self.queue.pop_front() {
                return Some(event);
            }
            if self.finished {
                return None;
            }
            let queue = Queue {
                events: &mut self.queue,
                log: &mut self.log,
            };
            let more = match &self.input {
                Cow::Borrowed(text) => self
                    .machine
                    .advance(&Window::whole(text), &mut AsEvents(queue)),
                Cow::Owned(text) => self
                    .machine
                    .advance(&Window::whole(text), &mut AsEvents(OwningQueue(queue))),
            };
            self.finished = !more;
        }
    }
}

/// Parse `input` lazily into events.
#[cfg(feature = "reader-streaming")]
pub fn events(input: &str) -> EventIter<'_> {
    EventIter::new(input)
}

#[cfg(all(test, feature = "read", feature = "write"))]
mod tests {
    use super::*;

    #[test]
    fn events_agree_with_the_tree() {
        let input = "#+TITLE: t\n* TODO [#A] H *b*  :x:\nSCHEDULED: <2024-01-01 Mon>\n\n- a :: b\n  - c\n\n| 1 | 2 |\n|---+---|\n\n#+CAPTION: cap\n[[file:x.png]]\n\n[fn:1] note\n";
        let (doc, _) = crate::parse_str(input);
        let from_tree: Vec<_> = doc.ast_events().collect();
        assert_eq!(events(input).collect::<Vec<_>>(), from_tree);
    }

    #[test]
    fn paragraph_text_is_borrowed() {
        let text = events("plain words\n").find_map(|e| match e {
            Event::Text(t) => Some(t),
            _ => None,
        });
        assert!(matches!(text, Some(Cow::Borrowed("plain words"))));
    }

    #[test]
    fn first_event_needs_only_the_first_paragraph() {
        let input = format!("first\n\n{}", "more text\n\n".repeat(1000));
        let mut iter = events(&input);
        assert_eq!(iter.next(), Some(Event::StartParagraph));
        assert!(iter.machine.position() < 10);
    }
}
