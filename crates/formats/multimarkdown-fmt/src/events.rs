//! MultiMarkdown as a stream of events.

use std::borrow::Cow;
#[cfg(feature = "reader-streaming")]
use std::{collections::VecDeque, sync::Arc};

pub use commonmark_fmt::events::Event as CmEvent;
#[cfg(feature = "reader-streaming")]
use rescribe_format_api::Span;

use crate::options::*;
#[cfg(feature = "reader-streaming")]
use crate::{
    mask::{self, Mask},
    metadata,
    recognize::{Class, Recognizer, Sink},
};

/// An event produced while iterating over a MultiMarkdown document.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    StartDocument,
    EndDocument,
    StartMetadata {
        style: MetadataStyle,
    },
    Metadata {
        key: Cow<'a, str>,
        value: Cow<'a, str>,
    },
    EndMetadata,
    /// CommonMark, or an extension that `commonmark-fmt` has. Headings start
    /// with [`Event::StartHeading`] and end with `CmEvent::EndHeading`. `~x~` is
    /// a subscript, not strikethrough.
    Cm(CmEvent<'a>),
    StartHeading {
        level: u8,
        style: HeadingStyle,
        /// The label at the end of the heading: `# Text [label]`.
        anchor: Option<Cow<'a, str>>,
    },
    /// `[locator][#label]`. The locator follows as inline events.
    StartCitation {
        label: Cow<'a, str>,
    },
    EndCitation,
    /// `[#text]` and the like. The text, which may be a label, follows as inline
    /// events.
    StartNote {
        kind: NoteKind,
    },
    EndNote,
    /// `[target]`, or `[target][]` if `collapsed`. The target follows as inline
    /// events.
    StartCrossReference {
        collapsed: bool,
    },
    EndCrossReference,
    /// `[#label]: text`, with the text as inline events.
    StartNoteDefinition {
        kind: NoteKind,
        label: Cow<'a, str>,
    },
    EndNoteDefinition,
    StartSuperscript {
        style: ScriptStyle,
    },
    EndSuperscript,
    StartSubscript {
        style: ScriptStyle,
    },
    EndSubscript,
    /// `\\[source\\]` if `display`, or else `\\(source\\)`. Math between dollar
    /// signs is `CmEvent::InlineMath` or `CmEvent::DisplayMath`.
    Math {
        display: bool,
        source: Cow<'a, str>,
    },
}

/// An event that owns its text.
pub type OwnedEvent = Event<'static>;

impl<'a> Event<'a> {
    pub fn into_owned(self) -> OwnedEvent {
        match self {
            Event::Cm(event) => Event::Cm(event.into_owned()),
            Event::Metadata { key, value } => Event::Metadata {
                key: own(key),
                value: own(value),
            },
            Event::StartHeading {
                level,
                style,
                anchor,
            } => Event::StartHeading {
                level,
                style,
                anchor: anchor.map(own),
            },
            Event::StartCitation { label } => Event::StartCitation { label: own(label) },
            Event::StartNoteDefinition { kind, label } => Event::StartNoteDefinition {
                kind,
                label: own(label),
            },
            Event::Math { display, source } => Event::Math {
                display,
                source: own(source),
            },
            Event::StartDocument => Event::StartDocument,
            Event::EndDocument => Event::EndDocument,
            Event::StartMetadata { style } => Event::StartMetadata { style },
            Event::EndMetadata => Event::EndMetadata,
            Event::EndCitation => Event::EndCitation,
            Event::StartNote { kind } => Event::StartNote { kind },
            Event::EndNote => Event::EndNote,
            Event::StartCrossReference { collapsed } => Event::StartCrossReference { collapsed },
            Event::EndCrossReference => Event::EndCrossReference,
            Event::EndNoteDefinition => Event::EndNoteDefinition,
            Event::StartSuperscript { style } => Event::StartSuperscript { style },
            Event::EndSuperscript => Event::EndSuperscript,
            Event::StartSubscript { style } => Event::StartSubscript { style },
            Event::EndSubscript => Event::EndSubscript,
        }
    }
}

fn own(text: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(text.into_owned())
}

/// Iterator over the events of a MultiMarkdown document.
///
/// It holds at most one paragraph, heading, table cell or term, whose brackets
/// have to be matched. Creating it runs pulldown-cmark's block pass over the
/// whole input; see [`commonmark_fmt::events::EventIter`].
#[cfg(feature = "reader-streaming")]
pub struct EventIter<'a> {
    // Declared before `text`, which it may borrow from.
    inner: commonmark_fmt::events::EventIter<'a>,
    reader: Reader<'a>,
    metadata: VecDeque<Event<'a>>,
    text: Text<'a>,
}

/// The document after the metadata.
#[cfg(feature = "reader-streaming")]
enum Text<'a> {
    Input,
    /// The text being parsed differs from the input: characters are masked, or
    /// invalid UTF-8 was replaced.
    Changed {
        text: Arc<str>,
        /// The input, unless its length differs from that of `text`.
        input: Option<&'a str>,
    },
}

#[cfg(feature = "reader-streaming")]
impl<'a> EventIter<'a> {
    pub fn new(input: &'a str) -> Self {
        Self::build(Cow::Borrowed(input))
    }

    /// Invalid UTF-8 becomes U+FFFD.
    #[cfg(any(feature = "reader-ast", feature = "reader-batch"))]
    pub(crate) fn from_bytes(input: &'a [u8]) -> Self {
        Self::build(String::from_utf8_lossy(input))
    }

    fn build(input: Cow<'a, str>) -> Self {
        let found = metadata::extract(input.as_bytes());
        let mut metadata = VecDeque::from([Event::StartDocument]);
        if !found.entries.is_empty() {
            metadata.push_back(Event::StartMetadata { style: found.style });
            metadata.extend(found.entries.into_iter().map(|entry| Event::Metadata {
                key: entry.key.into(),
                value: entry.value.into(),
            }));
            metadata.push_back(Event::EndMetadata);
        }

        let body = match &input {
            Cow::Borrowed(input) => Some(&input[found.end..]),
            Cow::Owned(_) => None,
        };
        let (changed, mask) = match mask::mask(&input.as_bytes()[found.end..]) {
            Some(masked) => (
                Some(String::from_utf8_lossy(&masked.text).into()),
                masked.mask,
            ),
            None => (None, Mask::default()),
        };
        let (source, text): (&'a str, _) = match (changed, body) {
            (None, Some(body)) => (body, Text::Input),
            (changed, body) => {
                let text: Arc<str> = changed.unwrap_or_else(|| input[found.end..].into());
                // SAFETY: the string is on the heap, immutable, and kept alive by
                // `self.text`, which is never replaced and is dropped last. The
                // iterator only gives out events that `own_or_rebase` has made
                // independent of it.
                let source = unsafe { &*Arc::as_ptr(&text) };
                (source, Text::Changed { text, input: body })
            }
        };
        EventIter {
            inner: commonmark_fmt::events::events_str(source),
            reader: Reader {
                mask,
                recognizer: Recognizer::new(mask, None),
                sink: Events::default(),
                heading: HeadingStyle::Atx,
                in_leaf: false,
                strikes: Vec::new(),
            },
            metadata,
            text,
        }
    }
}

/// Passes the inlines of CommonMark's events through the recognizer.
#[cfg(feature = "reader-streaming")]
struct Reader<'a> {
    mask: Mask,
    recognizer: Recognizer<'a, Event<'a>>,
    sink: Events<'a>,
    /// Style of the open heading.
    heading: HeadingStyle,
    /// In a paragraph, heading, table cell or term.
    in_leaf: bool,
    /// For open strikethroughs, whether they are subscripts.
    strikes: Vec<bool>,
}

#[cfg(feature = "reader-streaming")]
impl<'a> Reader<'a> {
    fn push(&mut self, event: CmEvent<'a>) {
        let none = Span::NONE;
        match event {
            CmEvent::StartParagraph => self.in_leaf = true,
            CmEvent::StartHeading { style, .. } => {
                self.heading = style;
                self.in_leaf = true;
            }
            CmEvent::StartTableCell | CmEvent::StartDefinitionListTitle => {
                self.sink.0.push_back(Event::Cm(event));
                self.in_leaf = true;
            }
            CmEvent::EndParagraph => {
                self.recognizer.paragraph(none, &mut self.sink);
                self.in_leaf = false;
            }
            CmEvent::EndHeading { level } => {
                self.recognizer
                    .heading(level, self.heading, none, &mut self.sink);
                self.in_leaf = false;
            }
            CmEvent::EndTableCell | CmEvent::EndDefinitionListTitle => {
                self.recognizer.inlines(&mut self.sink);
                self.sink.0.push_back(Event::Cm(event));
                self.in_leaf = false;
            }
            _ if !self.in_leaf => {
                let event = self.mask.restore_event(event);
                self.sink.0.push_back(Event::Cm(event));
            }
            CmEvent::Text(text) => self.recognizer.text(text, none),
            _ => {
                let (event, class) = self.inline(event);
                self.recognizer.node(event, class, none);
            }
        }
    }

    fn inline(&mut self, event: CmEvent<'a>) -> (Event<'a>, Class) {
        let class = match &event {
            CmEvent::SoftBreak | CmEvent::HardBreak { .. } => Class::Break,
            CmEvent::FootnoteReference { .. } => Class::FootnoteReference,
            CmEvent::StartLink { kind, .. } => Class::StartLink {
                autolink: *kind == LinkKind::Autolink,
            },
            CmEvent::EndLink => Class::EndLink,
            CmEvent::StartImage { .. } => Class::StartImage,
            CmEvent::EndImage => Class::EndImage,
            CmEvent::StartEmphasis { .. } | CmEvent::StartStrong { .. } => Class::Start,
            CmEvent::EndEmphasis | CmEvent::EndStrong => Class::End,
            CmEvent::StartStrikethrough { marker } => {
                let subscript = *marker == commonmark_fmt::StrikethroughMarker::Single;
                self.strikes.push(subscript);
                if subscript {
                    let style = ScriptStyle::Delimited;
                    return (Event::StartSubscript { style }, Class::Start);
                }
                Class::Start
            }
            CmEvent::EndStrikethrough => {
                if self.strikes.pop() == Some(true) {
                    return (Event::EndSubscript, Class::End);
                }
                Class::End
            }
            CmEvent::DisplayMath(source) => {
                let found = self.mask.math(source);
                if let Some((display, content)) = found {
                    // The content is borrowed if possible.
                    let from = content.as_ptr() as usize - source.as_ptr() as usize;
                    let range = from..from + content.len();
                    let content = match source {
                        Cow::Borrowed(source) => Cow::Borrowed(&source[range]),
                        Cow::Owned(_) => Cow::Owned(content.to_string()),
                    };
                    let source = self.mask.restore(content, true);
                    return (Event::Math { display, source }, Class::Other);
                }
                Class::Other
            }
            _ => Class::Other,
        };
        (Event::Cm(self.mask.restore_event(event)), class)
    }
}

/// Queues events for `EventIter`.
#[cfg(feature = "reader-streaming")]
#[derive(Default)]
struct Events<'a>(VecDeque<Event<'a>>);

#[cfg(feature = "reader-streaming")]
impl<'a> Sink<'a> for Events<'a> {
    type Node = Event<'a>;

    fn node(&mut self, node: Event<'a>, _: Span) {
        self.0.push_back(node);
    }

    fn text(&mut self, text: Cow<'a, str>, _: Span) {
        self.0.push_back(Event::Cm(CmEvent::Text(text)));
    }

    fn start_paragraph(&mut self, _: Span) {
        self.0.push_back(Event::Cm(CmEvent::StartParagraph));
    }

    fn end_paragraph(&mut self) {
        self.0.push_back(Event::Cm(CmEvent::EndParagraph));
    }

    fn start_heading(&mut self, level: u8, style: HeadingStyle, anchor: Option<String>, _: Span) {
        self.0.push_back(Event::StartHeading {
            level,
            style,
            anchor: anchor.map(Cow::Owned),
        });
    }

    fn end_heading(&mut self, level: u8) {
        self.0.push_back(Event::Cm(CmEvent::EndHeading { level }));
    }

    fn start_note_definition(&mut self, kind: NoteKind, label: String, _: Span) {
        let label = label.into();
        self.0.push_back(Event::StartNoteDefinition { kind, label });
    }

    fn end_note_definition(&mut self) {
        self.0.push_back(Event::EndNoteDefinition);
    }

    fn start_citation(&mut self, label: String, _: Span) {
        let label = label.into();
        self.0.push_back(Event::StartCitation { label });
    }

    fn end_citation(&mut self) {
        self.0.push_back(Event::EndCitation);
    }

    fn start_note(&mut self, kind: NoteKind, _: Span) {
        self.0.push_back(Event::StartNote { kind });
    }

    fn end_note(&mut self) {
        self.0.push_back(Event::EndNote);
    }

    fn start_cross_reference(&mut self, collapsed: bool, _: Span) {
        self.0.push_back(Event::StartCrossReference { collapsed });
    }

    fn end_cross_reference(&mut self) {
        self.0.push_back(Event::EndCrossReference);
    }

    fn start_superscript(&mut self, style: ScriptStyle, _: Span) {
        self.0.push_back(Event::StartSuperscript { style });
    }

    fn end_superscript(&mut self) {
        self.0.push_back(Event::EndSuperscript);
    }

    fn start_subscript(&mut self, style: ScriptStyle, _: Span) {
        self.0.push_back(Event::StartSubscript { style });
    }

    fn end_subscript(&mut self) {
        self.0.push_back(Event::EndSubscript);
    }
}

/// Make an event borrow from `input` instead of `text`, or from nothing.
#[cfg(feature = "reader-streaming")]
fn own_or_rebase<'a>(event: Event<'_>, text: &str, input: Option<&'a str>) -> Event<'a> {
    let rebase = |part: &str| {
        let start = (part.as_ptr() as usize).checked_sub(text.as_ptr() as usize)?;
        // Neither masked characters nor anything else not in the input is in
        // `part` if it is the same there.
        input?
            .get(start..start.checked_add(part.len())?)
            .filter(|same| *same == part)
    };
    if let Event::Cm(CmEvent::Text(Cow::Borrowed(part))) = event
        && let Some(part) = rebase(part)
    {
        return Event::Cm(CmEvent::Text(Cow::Borrowed(part)));
    }
    event.into_owned()
}

#[cfg(feature = "reader-streaming")]
impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        if let Some(event) = self.metadata.pop_front() {
            return Some(event);
        }
        loop {
            if let Some(event) = self.reader.sink.0.pop_front() {
                return Some(match &self.text {
                    Text::Input => event,
                    Text::Changed { text, input } => own_or_rebase(event, text, *input),
                });
            }
            match self.inner.next()? {
                CmEvent::StartDocument => {}
                CmEvent::EndDocument => return Some(Event::EndDocument),
                event => self.reader.push(event),
            }
        }
    }
}

/// Iterate over the events of a MultiMarkdown byte slice, or return `None` if it
/// is not valid UTF-8. [`rescribe_format_api::Events::events`] replaces invalid
/// bytes instead.
#[cfg(feature = "reader-streaming")]
pub fn events(input: &[u8]) -> Option<EventIter<'_>> {
    std::str::from_utf8(input).ok().map(EventIter::new)
}

/// Iterate over the events of a MultiMarkdown `&str`.
#[cfg(feature = "reader-streaming")]
pub fn events_str(input: &str) -> EventIter<'_> {
    EventIter::new(input)
}

#[cfg(all(test, feature = "reader-streaming"))]
mod tests {
    use super::*;

    fn inlines(input: &str) -> Vec<Event<'_>> {
        let mut events: Vec<_> = events_str(input).collect();
        assert_eq!(events[0], Event::StartDocument);
        assert_eq!(events[1], Event::Cm(CmEvent::StartParagraph));
        assert_eq!(events.pop(), Some(Event::EndDocument));
        assert_eq!(events.pop(), Some(Event::Cm(CmEvent::EndParagraph)));
        events.split_off(2)
    }

    fn text(text: &str) -> Event<'_> {
        Event::Cm(CmEvent::Text(text.into()))
    }

    #[test]
    fn metadata() {
        let events: Vec<_> = events_str("---\nTitle: x\n---\n\na\n").collect();
        assert_eq!(
            events[..4],
            [
                Event::StartDocument,
                Event::StartMetadata {
                    style: MetadataStyle::Delimited
                },
                Event::Metadata {
                    key: "Title".into(),
                    value: "x".into()
                },
                Event::EndMetadata,
            ]
        );
    }

    #[test]
    fn references() {
        assert_eq!(
            inlines("a[p. *1*][#b], [][#c] [d] [e][] [#f]"),
            [
                text("a"),
                Event::StartCitation { label: "b".into() },
                text("p. "),
                Event::Cm(CmEvent::StartEmphasis {
                    marker: EmphasisMarker::Asterisk
                }),
                text("1"),
                Event::Cm(CmEvent::EndEmphasis),
                Event::EndCitation,
                text(", "),
                Event::StartCitation { label: "c".into() },
                Event::EndCitation,
                text(" "),
                Event::StartCrossReference { collapsed: false },
                text("d"),
                Event::EndCrossReference,
                text(" "),
                Event::StartCrossReference { collapsed: true },
                text("e"),
                Event::EndCrossReference,
                text(" "),
                Event::StartNote {
                    kind: NoteKind::Citation
                },
                text("f"),
                Event::EndNote,
            ]
        );
    }

    #[test]
    fn text_that_is_not_a_reference() {
        for (input, expected) in [
            (r"\[a\] b", "[a] b"),
            (r"\[a] [", "[a] ["),
            ("[] [ ] [^1] ]", "[] [ ] [^1] ]"),
            (r"a\^2 b^ c ~3 ^ d", "a^2 b^ c ~3 ^ d"),
            ("&#91;a&#93; x&#94;2 &lsqb;#b]", "[a] x^2 [#b]"),
            (r"\\[ $a \\] \\[b", r"\[ $a \] \[b"),
            ("{~~old~>new~~} ~/x", "{~~old~>new~~} ~/x"),
        ] {
            assert_eq!(inlines(input), [text(expected)], "{input:?}");
        }
    }

    #[test]
    fn escaped_sigils() {
        for input in [r"[\#a]", "[&num;a]"] {
            assert_eq!(
                inlines(input),
                [
                    Event::StartCrossReference { collapsed: false },
                    text("#a"),
                    Event::EndCrossReference,
                ]
            );
        }
        assert!(
            !inlines(r"[p][\#a]")
                .iter()
                .any(|e| matches!(e, Event::StartCitation { .. }))
        );
    }

    #[test]
    fn math() {
        let math = |display, source: &'static str| Event::Math {
            display,
            source: source.into(),
        };
        assert_eq!(
            inlines(r"\\[ e=mc^2 [a\]_b_ \\]\\({x}\\)"),
            [math(true, r" e=mc^2 [a\]_b_ "), math(false, "{x}")]
        );
        assert_eq!(
            inlines(r"`\\(a\\)`"),
            [Event::Cm(CmEvent::Code(r"\\(a\\)".into()))]
        );
    }

    /// What stands in for the brackets of a definition is punctuation too.
    #[test]
    fn emphasis_after_a_definition() {
        for (input, marker) in [
            ("[#a]:_T_ x", EmphasisMarker::Underscore),
            ("[#a]:*\"T\"*", EmphasisMarker::Asterisk),
        ] {
            let events: Vec<_> = events_str(input).collect();
            assert_eq!(
                events[2],
                Event::Cm(CmEvent::StartEmphasis { marker }),
                "{input:?}"
            );
        }
        // In an autolink, they are part of the address.
        assert!(inlines("[#<http://x]:y>").contains(&text("http://x]:y")));
    }

    #[test]
    fn characters_like_stand_ins_are_kept() {
        assert_eq!(
            inlines("&#x70d; \u{70c} \\[ &#1;"),
            [text("\u{70d} \u{70c} [ \u{1}")]
        );
    }

    #[test]
    fn link_definitions_come_where_they_are() {
        let events: Vec<_> = events_str("a\n\n[b]: /c\n\nd\n").collect();
        let at = events
            .iter()
            .position(|e| matches!(e, Event::Cm(CmEvent::LinkDef { .. })));
        assert_eq!(at, Some(4));
    }

    #[test]
    fn masking_does_not_show() {
        assert_eq!(
            inlines(r"`\[a\^` \[ <b c='\]'>"),
            [
                Event::Cm(CmEvent::Code(r"\[a\^".into())),
                text(" [ "),
                Event::Cm(CmEvent::HtmlInline(r"<b c='\]'>".into())),
            ]
        );
        let events: Vec<_> = events_str("a\n\n    [#b]: c\n").collect();
        assert!(events.iter().any(
            |e| matches!(e, Event::Cm(CmEvent::CodeBlock { content, .. }) if content == "[#b]: c\n")
        ));
    }

    #[test]
    fn scripts() {
        assert_eq!(
            inlines("^2")[0],
            Event::StartSuperscript {
                style: ScriptStyle::Bare
            }
        );
        let two = |style, end| [Event::StartSuperscript { style }, text("2"), end];
        for (input, style) in [("x^2^", ScriptStyle::Delimited), ("x^2", ScriptStyle::Bare)] {
            assert_eq!(
                inlines(input)[1..],
                two(style, Event::EndSuperscript),
                "{input:?}"
            );
        }
        assert_eq!(
            inlines("H~2~O"),
            [
                text("H"),
                Event::StartSubscript {
                    style: ScriptStyle::Delimited
                },
                text("2"),
                Event::EndSubscript,
                text("O"),
            ]
        );
    }

    #[test]
    fn definitions() {
        let label = |label: &'static str| Event::StartNoteDefinition {
            kind: NoteKind::Citation,
            label: label.into(),
        };
        let events: Vec<_> = events_str("a\n[#b]: c\nd\n[#e]: *f* g\n").collect();
        assert_eq!(
            events[1..10],
            [
                Event::Cm(CmEvent::StartParagraph),
                text("a"),
                Event::Cm(CmEvent::EndParagraph),
                label("b"),
                text("c"),
                Event::Cm(CmEvent::SoftBreak),
                text("d"),
                Event::EndNoteDefinition,
                label("e"),
            ]
        );
    }

    #[test]
    fn heading_labels() {
        let events: Vec<_> = events_str("# A *b* [c] #\n\n# [d]\n").collect();
        let anchors: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                Event::StartHeading { anchor, .. } => Some(anchor.as_deref()),
                _ => None,
            })
            .collect();
        assert_eq!(anchors, [Some("c"), None]);
    }

    #[test]
    fn text_borrows_from_the_input() {
        let input = "[#a]: b\n\nplain \\[ text\n\nmore\n";
        let range = input.as_bytes().as_ptr_range();
        let borrowed = events_str(input)
            .filter(|e| {
                matches!(e, Event::Cm(CmEvent::Text(Cow::Borrowed(t))) if range.contains(&t.as_ptr()))
            })
            .count();
        assert_eq!(borrowed, 2);
    }

    #[test]
    #[cfg(any(feature = "reader-ast", feature = "reader-batch"))]
    fn invalid_utf8() {
        assert!(events(b"\xff").is_none());
        let events: Vec<_> = EventIter::from_bytes(b"a\xff").collect();
        assert_eq!(events[2], text("a\u{fffd}"));
    }
}
