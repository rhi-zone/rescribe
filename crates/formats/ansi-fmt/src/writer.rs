//! Streaming ANSI writer: each event becomes bytes in the sink at once.
//!
//! ```
//! use ansi_fmt::{Event, Style, Writer};
//!
//! let bold = Style { bold: true, ..Style::default() };
//! let mut w = Writer::new(Vec::<u8>::new());
//! w.write_event(Event::Text { text: "Hello".into(), style: bold });
//! assert_eq!(w.finish(), b"\x1b[1mHello\x1b[0m");
//! ```

use std::io::Write;

use crate::ast::{CursorDirection, CursorSaveForm, EraseMode, PositionForm};
use crate::events::Event;
use crate::style::{Style, StyleState};

/// Streaming ANSI writer.
///
/// Text whose style differs from what the preceding [`Event::SetStyle`]s add
/// up to gets the SGR sequences it needs, which are undone before the next
/// event that isn't such text. A parsed stream never needs any, so it is
/// written with exactly its own.
///
/// Strings are written verbatim, which is what makes a parsed stream come out
/// unchanged. A caller that puts control characters in text or URLs, C1 controls
/// (U+0080-U+009F) included, is writing control functions; untrusted strings
/// must be cleaned first. [`crate::rescribe`] does that for documents.
pub struct Writer<W: Write> {
    sink: W,
    /// The rendition set by the events themselves.
    explicit: StyleState,
    /// The rendition in effect in the output.
    active: Style,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            explicit: StyleState::default(),
            active: Style::default(),
        }
    }

    pub fn write_event(&mut self, event: Event<'_>) {
        let style = match &event {
            Event::Text { style, .. } => *style,
            _ => self.explicit.current,
        };
        self.activate(style);
        let _ = write_event(&mut self.sink, &event);
        if !matches!(event, Event::Text { .. }) {
            self.explicit.observe(&event);
            self.active = self.explicit.current;
        }
    }

    /// Undo any style added for the last text and return the sink.
    pub fn finish(mut self) -> W {
        self.activate(self.explicit.current);
        let _ = self.sink.flush();
        self.sink
    }

    fn activate(&mut self, style: Style) {
        if let Some(params) = self.active.transition(&style) {
            let _ = write!(self.sink, "\x1b[{params}m");
        }
        self.active = style;
    }
}

fn write_event(sink: &mut impl Write, event: &Event<'_>) -> std::io::Result<()> {
    match event {
        Event::Text { text, .. } => sink.write_all(text.as_bytes()),
        Event::Newline(ending) => sink.write_all(ending.as_str().as_bytes()),
        Event::Control(byte) => sink.write_all(&[*byte]),
        Event::SetStyle { params, .. } => write!(sink, "\x1b[{params}m"),
        Event::CursorMove { direction, count } => {
            let last = match direction {
                CursorDirection::Up => 'A',
                CursorDirection::Down => 'B',
                CursorDirection::Forward => 'C',
                CursorDirection::Back => 'D',
            };
            write!(sink, "\x1b[{count}{last}")
        }
        Event::CursorPosition { row, col, form } => {
            let last = match form {
                PositionForm::Cup => 'H',
                PositionForm::Hvp => 'f',
            };
            write!(sink, "\x1b[{row};{col}{last}")
        }
        Event::EraseDisplay(mode) => write!(sink, "\x1b[{}J", erase_param(*mode)),
        Event::EraseLine(mode) => write!(sink, "\x1b[{}K", erase_param(*mode)),
        Event::CursorVisibility(true) => sink.write_all(b"\x1b[?25h"),
        Event::CursorVisibility(false) => sink.write_all(b"\x1b[?25l"),
        Event::SaveCursor(CursorSaveForm::Csi) => sink.write_all(b"\x1b[s"),
        Event::SaveCursor(CursorSaveForm::Dec) => sink.write_all(b"\x1b7"),
        Event::RestoreCursor(CursorSaveForm::Csi) => sink.write_all(b"\x1b[u"),
        Event::RestoreCursor(CursorSaveForm::Dec) => sink.write_all(b"\x1b8"),
        Event::ScrollRegion { top, bottom: None } => write!(sink, "\x1b[{top}r"),
        Event::ScrollRegion {
            top,
            bottom: Some(bottom),
        } => write!(sink, "\x1b[{top};{bottom}r"),
        Event::Hyperlink {
            params,
            url,
            terminator,
        } => write!(sink, "\x1b]8;{params};{url}{}", terminator.as_str()),
        Event::ControlString { data, .. } => sink.write_all(data),
        Event::RawEscape(raw) => sink.write_all(raw.as_bytes()),
        Event::RawBytes(bytes) => sink.write_all(bytes),
    }
}

fn erase_param(mode: EraseMode) -> u8 {
    match mode {
        EraseMode::ToEnd => 0,
        EraseMode::ToBeginning => 1,
        EraseMode::All => 2,
        EraseMode::Scrollback => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::LineEnding;

    #[test]
    fn added_style_does_not_leak_past_the_text() {
        let style = Style {
            italic: true,
            ..Style::default()
        };
        let mut w = Writer::new(Vec::new());
        w.write_event(Event::Text {
            text: "a".into(),
            style,
        });
        w.write_event(Event::Newline(LineEnding::Lf));
        assert_eq!(w.sink, b"\x1b[3ma\x1b[0m\n");
    }
}
