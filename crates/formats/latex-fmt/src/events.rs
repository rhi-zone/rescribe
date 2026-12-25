//! [`Event`], shared by the streaming APIs, and `events()`: a pull iterator
//! that advances the structural state machine only as far as the next event.

use crate::ast::ArgKind;
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
use crate::{
    ast::{Severity, Span},
    structure::{Sink, Verb},
};
use std::borrow::Cow;
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
use std::fmt;

#[cfg(feature = "reader-streaming")]
use {crate::structure::Machine, std::collections::VecDeque};

/// See [`crate::ast::Node`] for what each construct means. There are no
/// events for diagnostics; only `parse()` reports those.
///
/// `GroupOpen`, `ArgumentStart`, and `EnvironmentBegin` are each matched by
/// their closing event or, if the source has no closing delimiter, by
/// [`Event::Unclosed`].
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    StartDocument,
    EndDocument,
    /// Neighboring `Text` events belong to one run of text. They are split at
    /// line ends, not at chunk boundaries.
    Text(Cow<'a, str>),
    Comment(Cow<'a, str>),
    IgnoredSpace(Cow<'a, str>),
    ParBreak(Cow<'a, str>),
    /// A control sequence without arguments, normally one that nothing in
    /// scope defines.
    ControlSequence(Cow<'a, str>),
    /// A control sequence defined in scope, or a definition. Only
    /// `ArgumentStart`, `Comment`, and `IgnoredSpace` come directly inside.
    CommandStart(Cow<'a, str>),
    CommandEnd,
    ArgumentStart(ArgKind),
    ArgumentEnd(ArgKind),
    GroupOpen,
    GroupClose,
    MathInline(Cow<'a, str>),
    MathDisplay(Cow<'a, str>),
    AlignTab,
    Tie,
    Verb {
        space: Cow<'a, str>,
        star: bool,
        delim: char,
        content: Cow<'a, str>,
    },
    /// One line of a `verbatim` body, or the part of it on the last line.
    VerbatimEnvBody(Cow<'a, str>),
    /// Arguments of a defined environment follow immediately.
    EnvironmentBegin {
        name: Cow<'a, str>,
        /// Ignored whitespace between `\begin` and `{`.
        space: Cow<'a, str>,
        defined: bool,
    },
    EnvironmentEnd {
        name: Cow<'a, str>,
        space: Cow<'a, str>,
    },
    /// The innermost open group, argument, or environment ends here without
    /// its closing delimiter.
    Unclosed,
}

pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        fn own(s: Cow<'_, str>) -> Cow<'static, str> {
            Cow::Owned(s.into_owned())
        }
        match self {
            Event::StartDocument => Event::StartDocument,
            Event::EndDocument => Event::EndDocument,
            Event::Text(s) => Event::Text(own(s)),
            Event::Comment(s) => Event::Comment(own(s)),
            Event::IgnoredSpace(s) => Event::IgnoredSpace(own(s)),
            Event::ParBreak(s) => Event::ParBreak(own(s)),
            Event::ControlSequence(s) => Event::ControlSequence(own(s)),
            Event::CommandStart(s) => Event::CommandStart(own(s)),
            Event::CommandEnd => Event::CommandEnd,
            Event::ArgumentStart(kind) => Event::ArgumentStart(kind),
            Event::ArgumentEnd(kind) => Event::ArgumentEnd(kind),
            Event::GroupOpen => Event::GroupOpen,
            Event::GroupClose => Event::GroupClose,
            Event::MathInline(s) => Event::MathInline(own(s)),
            Event::MathDisplay(s) => Event::MathDisplay(own(s)),
            Event::AlignTab => Event::AlignTab,
            Event::Tie => Event::Tie,
            Event::Verb {
                space,
                star,
                delim,
                content,
            } => Event::Verb {
                space: own(space),
                star,
                delim,
                content: own(content),
            },
            Event::VerbatimEnvBody(s) => Event::VerbatimEnvBody(own(s)),
            Event::EnvironmentBegin {
                name,
                space,
                defined,
            } => Event::EnvironmentBegin {
                name: own(name),
                space: own(space),
                defined,
            },
            Event::EnvironmentEnd { name, space } => Event::EnvironmentEnd {
                name: own(name),
                space: own(space),
            },
            Event::Unclosed => Event::Unclosed,
        }
    }
}

/// Turns what the state machine reports into events, passed to `F`.
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
pub(crate) struct EventSink<F>(pub(crate) F);

#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
impl<'s, F: FnMut(Event<'s>)> Sink<'s> for EventSink<F> {
    fn text(&mut self, text: &'s str, _: Span) {
        (self.0)(Event::Text(text.into()));
    }

    fn comment(&mut self, text: &'s str, _: Span) {
        (self.0)(Event::Comment(text.into()));
    }

    fn ignored(&mut self, text: &'s str, _: Span) {
        (self.0)(Event::IgnoredSpace(text.into()));
    }

    fn par_break(&mut self, text: &'s str, _: Span) {
        (self.0)(Event::ParBreak(text.into()));
    }

    fn math(&mut self, display: bool, source: &'s str, _: Span) {
        (self.0)(if display {
            Event::MathDisplay(source.into())
        } else {
            Event::MathInline(source.into())
        });
    }

    fn align_tab(&mut self, _: Span) {
        (self.0)(Event::AlignTab);
    }

    fn tie(&mut self, _: Span) {
        (self.0)(Event::Tie);
    }

    fn control(&mut self, name: &'s str, _: Span) {
        (self.0)(Event::ControlSequence(name.into()));
    }

    fn verb(&mut self, verb: Verb<'s>, _: Span) {
        (self.0)(Event::Verb {
            space: verb.space.into(),
            star: verb.star,
            delim: verb.delim,
            content: verb.content.into(),
        });
    }

    fn verbatim(&mut self, text: &'s str, _: Span) {
        (self.0)(Event::VerbatimEnvBody(text.into()));
    }

    fn open_group(&mut self, _: usize) {
        (self.0)(Event::GroupOpen);
    }

    fn close_group(&mut self, closed: bool, _: usize) {
        (self.0)(if closed {
            Event::GroupClose
        } else {
            Event::Unclosed
        });
    }

    fn open_command(&mut self, name: &'s str, _: usize) {
        (self.0)(Event::CommandStart(name.into()));
    }

    fn close_command(&mut self, _: usize) {
        (self.0)(Event::CommandEnd);
    }

    fn open_argument(&mut self, kind: ArgKind, _: usize) {
        (self.0)(Event::ArgumentStart(kind));
    }

    fn close_argument(&mut self, kind: ArgKind, closed: bool, _: usize) {
        (self.0)(if closed {
            Event::ArgumentEnd(kind)
        } else {
            Event::Unclosed
        });
    }

    fn open_environment(&mut self, name: &'s str, space: &'s str, defined: bool, _: usize) {
        (self.0)(Event::EnvironmentBegin {
            name: name.into(),
            space: space.into(),
            defined,
        });
    }

    fn close_environment(&mut self, end: Option<(&'s str, &'s str)>, _: usize) {
        (self.0)(match end {
            Some((name, space)) => Event::EnvironmentEnd {
                name: name.into(),
                space: space.into(),
            },
            None => Event::Unclosed,
        });
    }

    fn diagnostic(&mut self, _: Severity, _: &'static str, _: fmt::Arguments<'_>, _: Span) {}
}

#[cfg(feature = "reader-streaming")]
pub struct EventIter<'a> {
    /// Owned only if the input isn't valid UTF-8.
    src: Cow<'a, str>,
    machine: Machine,
    /// Events of the last step; one token gives a bounded number of them,
    /// except that a closer can end every construct open inside it.
    queue: VecDeque<Event<'a>>,
    finished: bool,
}

/// Invalid UTF-8 becomes U+FFFD, as in `parse()`.
#[cfg(feature = "reader-streaming")]
pub fn events(input: &[u8]) -> EventIter<'_> {
    new_iter(String::from_utf8_lossy(input))
}

#[cfg(feature = "reader-streaming")]
pub fn events_str(input: &str) -> EventIter<'_> {
    new_iter(Cow::Borrowed(input))
}

#[cfg(feature = "reader-streaming")]
fn new_iter(src: Cow<'_, str>) -> EventIter<'_> {
    EventIter {
        src,
        machine: Machine::new(),
        queue: VecDeque::from([Event::StartDocument]),
        finished: false,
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
            let queue = &mut self.queue;
            let step = match &self.src {
                Cow::Borrowed(src) => {
                    self.machine
                        .step(src, true, &mut EventSink(|event| queue.push_back(event)))
                }
                Cow::Owned(src) => self.machine.step(
                    src,
                    true,
                    &mut EventSink(|event: Event<'_>| queue.push_back(event.into_owned())),
                ),
            };
            if step != Ok(true) {
                self.finished = true;
                self.queue.push_back(Event::EndDocument);
            }
        }
    }
}

#[cfg(all(test, feature = "reader-streaming"))]
mod tests {
    use super::*;

    #[test]
    fn empty_input() {
        let events: Vec<_> = events_str("").collect();
        assert_eq!(events, [Event::StartDocument, Event::EndDocument]);
    }

    #[test]
    fn definitions_and_uses() {
        let events: Vec<_> = events_str("\\def\\x#1{a}\\x b").collect();
        assert_eq!(
            events,
            [
                Event::StartDocument,
                Event::CommandStart("def".into()),
                Event::ArgumentStart(ArgKind::Token),
                Event::ControlSequence("x".into()),
                Event::ArgumentEnd(ArgKind::Token),
                Event::ArgumentStart(ArgKind::Parameters),
                Event::Text("#1".into()),
                Event::ArgumentEnd(ArgKind::Parameters),
                Event::ArgumentStart(ArgKind::Brace),
                Event::Text("a".into()),
                Event::ArgumentEnd(ArgKind::Brace),
                Event::CommandEnd,
                Event::CommandStart("x".into()),
                Event::IgnoredSpace(" ".into()),
                Event::ArgumentStart(ArgKind::Token),
                Event::Text("b".into()),
                Event::ArgumentEnd(ArgKind::Token),
                Event::CommandEnd,
                Event::EndDocument,
            ]
        );
    }

    #[test]
    fn invalid_utf8_is_replaced() {
        let events: Vec<_> = events(b"a\xffb").collect();
        assert_eq!(events[1], Event::Text("a\u{fffd}b".into()));
    }

    #[test]
    fn events_borrow_from_valid_input() {
        assert!(events_str("a $b$ \\c{d}").all(|event| match event {
            Event::Text(s) | Event::MathInline(s) | Event::ControlSequence(s) =>
                matches!(s, Cow::Borrowed(_)),
            _ => true,
        }));
    }
}
