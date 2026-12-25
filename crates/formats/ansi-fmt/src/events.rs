//! Pull iterator over ANSI input.

use std::borrow::Cow;

use crate::ast::{
    CursorDirection, CursorSaveForm, EraseMode, LineEnding, PositionForm, StringKind, StringPart,
    StringTerminator,
};
use crate::scan::{Scanner, Sink};
use crate::style::Style;

/// One text run or control function. Each variant is the [`AnsiNode`] of the
/// same name, whose documentation describes the fields.
///
/// [`AnsiNode`]: crate::AnsiNode
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event<'a> {
    Text {
        text: Cow<'a, str>,
        style: Style,
    },
    Newline(LineEnding),
    Control(u8),
    SetStyle {
        params: Cow<'a, str>,
        style: Style,
    },
    CursorMove {
        direction: CursorDirection,
        count: u32,
    },
    CursorPosition {
        row: u32,
        col: u32,
        form: PositionForm,
    },
    EraseDisplay(EraseMode),
    EraseLine(EraseMode),
    CursorVisibility(bool),
    SaveCursor(CursorSaveForm),
    RestoreCursor(CursorSaveForm),
    ScrollRegion {
        top: u32,
        bottom: Option<u32>,
    },
    Hyperlink {
        params: Cow<'a, str>,
        url: Cow<'a, str>,
        terminator: StringTerminator,
    },
    ControlString {
        kind: StringKind,
        data: Cow<'a, [u8]>,
        part: StringPart,
    },
    RawEscape(Cow<'a, str>),
    RawBytes(Cow<'a, [u8]>),
}

/// Owned version of [`Event`] (no lifetime parameter).
pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    /// The SGR sequence that establishes `style` whatever came before it.
    pub fn set_style(style: Style) -> OwnedEvent {
        Event::SetStyle {
            params: Cow::Owned(style.sgr_params()),
            style,
        }
    }

    pub fn into_owned(self) -> OwnedEvent {
        fn own(s: Cow<'_, str>) -> Cow<'static, str> {
            Cow::Owned(s.into_owned())
        }
        match self {
            Event::Text { text, style } => Event::Text {
                text: own(text),
                style,
            },
            Event::Newline(ending) => Event::Newline(ending),
            Event::Control(byte) => Event::Control(byte),
            Event::SetStyle { params, style } => Event::SetStyle {
                params: own(params),
                style,
            },
            Event::CursorMove { direction, count } => Event::CursorMove { direction, count },
            Event::CursorPosition { row, col, form } => Event::CursorPosition { row, col, form },
            Event::EraseDisplay(mode) => Event::EraseDisplay(mode),
            Event::EraseLine(mode) => Event::EraseLine(mode),
            Event::CursorVisibility(visible) => Event::CursorVisibility(visible),
            Event::SaveCursor(form) => Event::SaveCursor(form),
            Event::RestoreCursor(form) => Event::RestoreCursor(form),
            Event::ScrollRegion { top, bottom } => Event::ScrollRegion { top, bottom },
            Event::Hyperlink {
                params,
                url,
                terminator,
            } => Event::Hyperlink {
                params: own(params),
                url: own(url),
                terminator,
            },
            Event::ControlString { kind, data, part } => Event::ControlString {
                kind,
                data: Cow::Owned(data.into_owned()),
                part,
            },
            Event::RawEscape(raw) => Event::RawEscape(own(raw)),
            Event::RawBytes(bytes) => Event::RawBytes(Cow::Owned(bytes.into_owned())),
        }
    }
}

/// Holds the event of the construct just scanned.
#[derive(Default)]
pub(crate) struct EventSink<'a>(Option<Event<'a>>);

impl<'a> EventSink<'a> {
    /// Scan one event from the start of `input` and return it with its length.
    pub(crate) fn scan(
        scanner: &mut Scanner,
        input: &'a [u8],
        eof: bool,
    ) -> Option<(Event<'a>, usize)> {
        let mut sink = EventSink::default();
        let len = scanner.step(input, eof, &mut sink)?;
        Some((sink.0?, len))
    }
}

impl<'a> Sink<'a> for EventSink<'a> {
    fn text(&mut self, text: &'a str, style: Style) {
        self.0 = Some(Event::Text {
            text: Cow::Borrowed(text),
            style,
        });
    }
    fn newline(&mut self, ending: LineEnding) {
        self.0 = Some(Event::Newline(ending));
    }
    fn control(&mut self, byte: u8) {
        self.0 = Some(Event::Control(byte));
    }
    fn set_style(&mut self, params: &'a str, style: Style) {
        self.0 = Some(Event::SetStyle {
            params: Cow::Borrowed(params),
            style,
        });
    }
    fn cursor_move(&mut self, direction: CursorDirection, count: u32) {
        self.0 = Some(Event::CursorMove { direction, count });
    }
    fn cursor_position(&mut self, row: u32, col: u32, form: PositionForm) {
        self.0 = Some(Event::CursorPosition { row, col, form });
    }
    fn erase_display(&mut self, mode: EraseMode) {
        self.0 = Some(Event::EraseDisplay(mode));
    }
    fn erase_line(&mut self, mode: EraseMode) {
        self.0 = Some(Event::EraseLine(mode));
    }
    fn cursor_visibility(&mut self, visible: bool) {
        self.0 = Some(Event::CursorVisibility(visible));
    }
    fn save_cursor(&mut self, form: CursorSaveForm) {
        self.0 = Some(Event::SaveCursor(form));
    }
    fn restore_cursor(&mut self, form: CursorSaveForm) {
        self.0 = Some(Event::RestoreCursor(form));
    }
    fn scroll_region(&mut self, top: u32, bottom: Option<u32>) {
        self.0 = Some(Event::ScrollRegion { top, bottom });
    }
    fn hyperlink(&mut self, params: &'a str, url: &'a str, terminator: StringTerminator) {
        self.0 = Some(Event::Hyperlink {
            params: Cow::Borrowed(params),
            url: Cow::Borrowed(url),
            terminator,
        });
    }
    fn control_string(&mut self, kind: StringKind, data: &'a [u8], part: StringPart) {
        self.0 = Some(Event::ControlString {
            kind,
            data: Cow::Borrowed(data),
            part,
        });
    }
    fn raw_escape(&mut self, content: &'a str) {
        self.0 = Some(Event::RawEscape(Cow::Borrowed(content)));
    }
    fn raw_bytes(&mut self, bytes: &'a [u8]) {
        self.0 = Some(Event::RawBytes(Cow::Borrowed(bytes)));
    }
}

/// The parser as an iterator: each `next()` scans one event. Strings borrow
/// from the input.
pub struct EventIter<'a> {
    rest: &'a [u8],
    scanner: Scanner,
}

impl<'a> EventIter<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        EventIter {
            rest: input,
            scanner: Scanner::default(),
        }
    }
}

impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        let (event, len) = EventSink::scan(&mut self.scanner, self.rest, true)?;
        self.rest = &self.rest[len..];
        Some(event)
    }
}

/// Parse `input` and return a streaming iterator of events.
pub(crate) fn events(input: &[u8]) -> EventIter<'_> {
    EventIter::new(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_borrows_from_the_input() {
        let evs: Vec<_> = events("日本語\n".as_bytes()).collect();
        assert!(matches!(
            &evs[..],
            [
                Event::Text {
                    text: Cow::Borrowed("日本語"),
                    ..
                },
                Event::Newline(LineEnding::Lf),
            ]
        ));
    }

    #[test]
    fn style_follows_sgr() {
        let evs: Vec<_> = events(b"\x1b[1mBold\x1b[mplain").collect();
        let bold = Style {
            bold: true,
            ..Style::default()
        };
        assert_eq!(
            evs,
            [
                Event::SetStyle {
                    params: "1".into(),
                    style: bold
                },
                Event::Text {
                    text: "Bold".into(),
                    style: bold
                },
                Event::SetStyle {
                    params: "".into(),
                    style: Style::default()
                },
                Event::Text {
                    text: "plain".into(),
                    style: Style::default()
                },
            ]
        );
    }
}
