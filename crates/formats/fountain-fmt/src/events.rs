//! Pull-mode event reader.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::Range;

use crate::ast::Span;
use crate::block::{BlockParser, Element, Sink};
use crate::inline::{Piece, Style};

/// An event in a Fountain document.
///
/// A block is a `Start*` event, its inline events, and the matching `End*`.
/// `forced` records that the source used the element's forcing prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event<'a> {
    StartDocument,
    EndDocument,

    /// A title page field. See [`TitleField`](crate::TitleField) for the form
    /// of `value`.
    Metadata {
        key: Cow<'a, str>,
        value: Cow<'a, str>,
    },

    /// Empty lines before the title page, the next block or the end of the
    /// document.
    /// Not sent when there are none.
    BlankLines {
        count: usize,
    },

    StartSceneHeading {
        forced: bool,
    },
    EndSceneHeading {
        number: Option<Cow<'a, str>>,
    },
    StartAction {
        forced: bool,
    },
    EndAction,
    /// Groups a character cue with the dialogue, parentheticals and lyrics
    /// below it.
    StartDialogueBlock,
    EndDialogueBlock,
    StartCharacter {
        forced: bool,
        dual: bool,
    },
    EndCharacter,
    StartDialogue,
    EndDialogue,
    StartParenthetical,
    EndParenthetical,
    StartTransition {
        forced: bool,
    },
    EndTransition,
    StartCentered,
    EndCentered,
    StartLyric,
    EndLyric,
    StartSynopsis,
    EndSynopsis,
    StartSection {
        level: usize,
    },
    EndSection,
    PageBreak {
        equals: usize,
    },
    /// A note on lines of its own.
    NoteBlock(Cow<'a, str>),
    /// A boneyard on lines of its own, or before a block on the same line.
    BoneyardBlock {
        text: Cow<'a, str>,
        same_line: bool,
    },

    /// Notes and boneyards that follow a scene heading's number, a character
    /// cue's `^` or the `<` of centered text come after this, up to the end of
    /// the element. Not sent when there are none.
    Trailing,

    Text(Cow<'a, str>),
    StartBold,
    EndBold,
    StartItalic,
    EndItalic,
    StartUnderline,
    EndUnderline,
    Note(Cow<'a, str>),
    Boneyard(Cow<'a, str>),
    LineBreak,
}

/// An event that doesn't borrow from the input.
pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        let own = |text: Cow<'_, str>| Cow::Owned(text.into_owned());
        match self {
            Event::StartDocument => Event::StartDocument,
            Event::EndDocument => Event::EndDocument,
            Event::Metadata { key, value } => Event::Metadata {
                key: own(key),
                value: own(value),
            },
            Event::BlankLines { count } => Event::BlankLines { count },
            Event::StartSceneHeading { forced } => Event::StartSceneHeading { forced },
            Event::EndSceneHeading { number } => Event::EndSceneHeading {
                number: number.map(own),
            },
            Event::StartAction { forced } => Event::StartAction { forced },
            Event::EndAction => Event::EndAction,
            Event::StartDialogueBlock => Event::StartDialogueBlock,
            Event::EndDialogueBlock => Event::EndDialogueBlock,
            Event::StartCharacter { forced, dual } => Event::StartCharacter { forced, dual },
            Event::EndCharacter => Event::EndCharacter,
            Event::StartDialogue => Event::StartDialogue,
            Event::EndDialogue => Event::EndDialogue,
            Event::StartParenthetical => Event::StartParenthetical,
            Event::EndParenthetical => Event::EndParenthetical,
            Event::StartTransition { forced } => Event::StartTransition { forced },
            Event::EndTransition => Event::EndTransition,
            Event::StartCentered => Event::StartCentered,
            Event::EndCentered => Event::EndCentered,
            Event::StartLyric => Event::StartLyric,
            Event::EndLyric => Event::EndLyric,
            Event::StartSynopsis => Event::StartSynopsis,
            Event::EndSynopsis => Event::EndSynopsis,
            Event::StartSection { level } => Event::StartSection { level },
            Event::EndSection => Event::EndSection,
            Event::PageBreak { equals } => Event::PageBreak { equals },
            Event::NoteBlock(text) => Event::NoteBlock(own(text)),
            Event::BoneyardBlock { text, same_line } => Event::BoneyardBlock {
                text: own(text),
                same_line,
            },
            Event::Trailing => Event::Trailing,
            Event::Text(text) => Event::Text(own(text)),
            Event::StartBold => Event::StartBold,
            Event::EndBold => Event::EndBold,
            Event::StartItalic => Event::StartItalic,
            Event::EndItalic => Event::EndItalic,
            Event::StartUnderline => Event::StartUnderline,
            Event::EndUnderline => Event::EndUnderline,
            Event::Note(text) => Event::Note(own(text)),
            Event::Boneyard(text) => Event::Boneyard(own(text)),
            Event::LineBreak => Event::LineBreak,
        }
    }
}

/// A block's part in a dialogue block.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DialogueRole {
    /// A character cue.
    Cue,
    /// Dialogue or a parenthetical.
    Speech,
    /// A lyric, or a boneyard before another block on its line. They can be
    /// anywhere, and are part of a dialogue block directly below its lines.
    Either,
    Outside,
}

/// Decides which blocks belong to a dialogue block.
#[derive(Default)]
pub(crate) struct DialogueGroup {
    open: bool,
}

impl DialogueGroup {
    /// Whether the block placed last is part of a dialogue block.
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    /// Place the next block. Returns whether the dialogue block before it ends.
    pub(crate) fn place(&mut self, role: DialogueRole, blank_lines: usize) -> bool {
        let was_open = self.open;
        self.open = match role {
            DialogueRole::Cue => true,
            DialogueRole::Speech => was_open,
            DialogueRole::Either => was_open && blank_lines == 0,
            DialogueRole::Outside => false,
        };
        was_open && (role == DialogueRole::Cue || !self.open)
    }

    /// Emit the events before a block. The end of the previous dialogue block
    /// comes before the empty lines, the start of a new one after them.
    pub(crate) fn before_block<'a>(
        &mut self,
        role: DialogueRole,
        blank_lines: usize,
        emit: &mut impl FnMut(Event<'a>),
    ) {
        if self.place(role, blank_lines) {
            emit(Event::EndDialogueBlock);
        }
        if blank_lines > 0 {
            emit(Event::BlankLines { count: blank_lines });
        }
        if role == DialogueRole::Cue {
            emit(Event::StartDialogueBlock);
        }
    }

    /// Emit the events after the last block.
    pub(crate) fn end_document<'a>(
        &mut self,
        blank_lines: usize,
        emit: &mut impl FnMut(Event<'a>),
    ) {
        self.before_block(DialogueRole::Outside, blank_lines, emit);
        emit(Event::EndDocument);
    }
}

/// Turns what the block parser finds into events, shared by [`EventIter`] and
/// [`StreamingParser`](crate::StreamingParser).
pub(crate) struct EventParser {
    pub(crate) blocks: BlockParser,
    group: DialogueGroup,
    started: bool,
}

impl EventParser {
    pub(crate) fn new() -> Self {
        EventParser {
            blocks: BlockParser::new(),
            group: DialogueGroup::default(),
            started: false,
        }
    }

    /// Advance by one line of `buf`. Returns `false` when more input is needed,
    /// or after the last event.
    pub(crate) fn step<'a>(
        &mut self,
        buf: &'a str,
        eof: bool,
        emit: &mut impl FnMut(Event<'a>),
    ) -> bool {
        if !self.started {
            self.started = true;
            emit(Event::StartDocument);
            return true;
        }
        let mut sink = EventSink {
            group: &mut self.group,
            emit,
        };
        self.blocks.step(buf, eof, &mut sink)
    }
}

struct EventSink<'s, F> {
    group: &'s mut DialogueGroup,
    emit: &'s mut F,
}

impl<'a, F: FnMut(Event<'a>)> Sink<'a> for EventSink<'_, F> {
    fn start_title_page(&mut self, blank_lines: usize) {
        if blank_lines > 0 {
            (self.emit)(Event::BlankLines { count: blank_lines });
        }
    }

    fn title_field(&mut self, buf: &'a str, key: &'a str, lines: &[Range<usize>], _span: Span) {
        let value = match lines {
            [line] => Cow::Borrowed(&buf[line.clone()]),
            _ => Cow::Owned(crate::parse::title_value(buf, lines)),
        };
        (self.emit)(Event::Metadata {
            key: Cow::Borrowed(key),
            value,
        });
    }

    fn start(&mut self, element: Element, blank_lines: usize, _start: usize) {
        let role = match element {
            Element::Character { .. } => DialogueRole::Cue,
            Element::Dialogue | Element::Parenthetical => DialogueRole::Speech,
            Element::Lyric => DialogueRole::Either,
            _ => DialogueRole::Outside,
        };
        self.group.before_block(role, blank_lines, self.emit);
        (self.emit)(match element {
            Element::Scene { forced } => Event::StartSceneHeading { forced },
            Element::Action { forced } => Event::StartAction { forced },
            Element::Character { forced, dual } => Event::StartCharacter { forced, dual },
            Element::Dialogue => Event::StartDialogue,
            Element::Parenthetical => Event::StartParenthetical,
            Element::Transition { forced } => Event::StartTransition { forced },
            Element::Centered => Event::StartCentered,
            Element::Lyric => Event::StartLyric,
            Element::Synopsis => Event::StartSynopsis,
            Element::Section { level } => Event::StartSection { level },
        });
    }

    fn inlines(&mut self, pieces: Vec<Piece<'a>>) {
        for piece in pieces {
            (self.emit)(match piece {
                Piece::Text(text, _) => Event::Text(text),
                Piece::Start(Style::Bold, _) => Event::StartBold,
                Piece::Start(Style::Italic, _) => Event::StartItalic,
                Piece::Start(Style::Underline, _) => Event::StartUnderline,
                Piece::End(Style::Bold) => Event::EndBold,
                Piece::End(Style::Italic) => Event::EndItalic,
                Piece::End(Style::Underline) => Event::EndUnderline,
                Piece::Note(text, _) => Event::Note(Cow::Borrowed(text)),
                Piece::Boneyard(text, _) => Event::Boneyard(Cow::Borrowed(text)),
            });
        }
    }

    fn line_break(&mut self, _span: Span) {
        (self.emit)(Event::LineBreak);
    }

    fn trailing(&mut self) {
        (self.emit)(Event::Trailing);
    }

    fn end(&mut self, element: Element, scene_number: Option<&'a str>, _end: usize) {
        (self.emit)(match element {
            Element::Scene { .. } => Event::EndSceneHeading {
                number: scene_number.map(Cow::Borrowed),
            },
            Element::Action { .. } => Event::EndAction,
            Element::Character { .. } => Event::EndCharacter,
            Element::Dialogue => Event::EndDialogue,
            Element::Parenthetical => Event::EndParenthetical,
            Element::Transition { .. } => Event::EndTransition,
            Element::Centered => Event::EndCentered,
            Element::Lyric => Event::EndLyric,
            Element::Synopsis => Event::EndSynopsis,
            Element::Section { .. } => Event::EndSection,
        });
    }

    fn note(&mut self, text: &'a str, blank_lines: usize, _span: Span) {
        self.group
            .before_block(DialogueRole::Outside, blank_lines, self.emit);
        (self.emit)(Event::NoteBlock(Cow::Borrowed(text)));
    }

    fn boneyard(&mut self, text: &'a str, same_line: bool, blank_lines: usize, _span: Span) {
        let role = if same_line {
            DialogueRole::Either
        } else {
            DialogueRole::Outside
        };
        self.group.before_block(role, blank_lines, self.emit);
        (self.emit)(Event::BoneyardBlock {
            text: Cow::Borrowed(text),
            same_line,
        });
    }

    fn page_break(&mut self, equals: usize, blank_lines: usize, _span: Span) {
        self.group
            .before_block(DialogueRole::Outside, blank_lines, self.emit);
        (self.emit)(Event::PageBreak { equals });
    }

    fn end_document(&mut self, blank_lines: usize) {
        self.group.end_document(blank_lines, self.emit);
    }
}

/// Iterator over the events of a Fountain document.
///
/// Parses a line at a time and holds the events of at most two lines. It
/// doesn't report diagnostics; [`parse`](crate::parse()) does.
pub struct EventIter<'a> {
    input: Cow<'a, str>,
    parser: EventParser,
    queue: VecDeque<Event<'a>>,
}

impl<'a> EventIter<'a> {
    pub(crate) fn new(input: Cow<'a, str>) -> Self {
        EventIter {
            input,
            parser: EventParser::new(),
            queue: VecDeque::new(),
        }
    }
}

impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        loop {
            if let Some(event) = self.queue.pop_front() {
                return Some(event);
            }
            let queue = &mut self.queue;
            let advanced = match &self.input {
                Cow::Borrowed(input) => {
                    let input: &'a str = input;
                    self.parser
                        .step(input, true, &mut |event| queue.push_back(event))
                }
                Cow::Owned(input) => self.parser.step(input, true, &mut |event: Event<'_>| {
                    queue.push_back(event.into_owned());
                }),
            };
            if !advanced {
                return None;
            }
        }
    }
}

/// Iterate over the events of `input`. Text borrows from `input` unless it
/// contained escapes. Unclosed notes and boneyards are kept as text; only
/// [`parse`](crate::parse()) also reports them.
pub fn events(input: &str) -> EventIter<'_> {
    EventIter::new(Cow::Borrowed(input))
}
