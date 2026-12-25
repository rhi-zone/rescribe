//! ANSI AST types.
//!
//! An ANSI stream is flat: text interleaved with control functions that change
//! terminal state. The AST keeps that shape, one [`AnsiNode`] per text run or
//! control function, in source order. State the terminal would accumulate (the
//! SGR rendition) is resolved onto each text run's [`Style`].

use crate::events::Event;
pub use crate::style::{Color, Frame, Script, Style, UnderlineShape};
pub use rescribe_format_api::{Diagnostic, Severity, Span};
use std::borrow::Cow;

/// Direction for cursor movement (CUU, CUD, CUF, CUB).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorDirection {
    Up,
    Down,
    Forward,
    Back,
}

/// Which part of the display (ED) or line (EL) to erase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EraseMode {
    /// Parameter 0 or absent.
    ToEnd,
    /// Parameter 1.
    ToBeginning,
    /// Parameter 2.
    All,
    /// Parameter 3: the scrollback buffer, an xterm extension to ED only.
    Scrollback,
}

/// How a line ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
        }
    }
}

/// The two control functions that set an absolute cursor position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PositionForm {
    /// CUP, `CSI H`.
    Cup,
    /// HVP, `CSI f`.
    Hvp,
}

/// The two spellings of saving or restoring the cursor.
///
/// Both cover the position and the SGR rendition and share one saved cursor, as
/// in xterm. (ANSI.SYS, where the first comes from, saved only the position.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorSaveForm {
    /// `CSI s` / `CSI u`.
    Csi,
    /// DECSC / DECRC, `ESC 7` / `ESC 8`.
    Dec,
}

/// What ends an OSC string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringTerminator {
    /// BEL, the xterm form.
    Bel,
    /// ST (`ESC \`), the ECMA-48 form.
    St,
}

impl StringTerminator {
    pub fn as_str(self) -> &'static str {
        match self {
            StringTerminator::Bel => "\x07",
            StringTerminator::St => "\x1b\\",
        }
    }
}

/// The kinds of control string, by the character after ESC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringKind {
    /// Operating system command, `ESC ]`.
    Osc,
    /// Device control string, `ESC P`.
    Dcs,
    /// Start of string, `ESC X`.
    Sos,
    /// Privacy message, `ESC ^`.
    Pm,
    /// Application program command, `ESC _`.
    Apc,
}

/// Which part of a control string a node or event holds.
///
/// Whether a string has an end isn't known when its first part is reported. So
/// one that never ends is a control string if it is longer than 64 KiB, but if
/// it is shorter, only its introducer is an escape and the rest is text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringPart {
    /// All of it.
    Whole,
    First,
    Middle,
    /// The end. The terminator is missing if the string was cut short.
    Last,
}

/// One text run or control function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnsiNode {
    /// Printable text and tabs, up to the next control character or for at most
    /// about 64 KiB; the rest of a longer run follows as more text.
    ///
    /// The only control characters it can contain besides tabs are C1 controls
    /// encoded as UTF-8, U+0080-U+009F. Some terminals act on those, so they
    /// need the same care as escape sequences if the text isn't trusted.
    Text {
        text: String,
        style: Style,
        span: Span,
    },
    Newline {
        ending: LineEnding,
        span: Span,
    },
    /// A C0 control other than tab, newline and ESC, or DEL.
    Control {
        byte: u8,
        span: Span,
    },
    /// SGR (`CSI params m`), including resets.
    SetStyle {
        /// The parameters as written, e.g. `01;34`. Empty means reset.
        params: String,
        /// The rendition in effect after applying `params`.
        style: Style,
        span: Span,
    },
    CursorMove {
        direction: CursorDirection,
        count: u32,
        span: Span,
    },
    CursorPosition {
        row: u32,
        col: u32,
        form: PositionForm,
        span: Span,
    },
    EraseDisplay {
        mode: EraseMode,
        span: Span,
    },
    EraseLine {
        mode: EraseMode,
        span: Span,
    },
    /// DECTCEM (`CSI ? 25 h` / `CSI ? 25 l`).
    CursorVisibility {
        visible: bool,
        span: Span,
    },
    SaveCursor {
        form: CursorSaveForm,
        span: Span,
    },
    RestoreCursor {
        form: CursorSaveForm,
        span: Span,
    },
    /// DECSTBM (`CSI r`).
    ScrollRegion {
        top: u32,
        /// `None` is the last line of the screen.
        bottom: Option<u32>,
        span: Span,
    },
    /// An OSC 8 sequence. It applies to the text after it until the next one;
    /// an empty `url` ends the current link.
    Hyperlink {
        /// `key=value` pairs separated by `:`, e.g. `id=1`.
        params: String,
        url: String,
        terminator: StringTerminator,
        span: Span,
    },
    /// A control string other than a [`Hyperlink`](Self::Hyperlink), verbatim, introducer and
    /// terminator included. One longer than 64 KiB, as images often are, is
    /// split into consecutive nodes: a first, any number of middles and a last.
    ControlString {
        kind: StringKind,
        data: Vec<u8>,
        part: StringPart,
        span: Span,
    },
    /// Any other escape sequence, or a malformed one, verbatim.
    RawEscape {
        content: String,
        span: Span,
    },
    /// One ill-formed UTF-8 sequence in text.
    RawBytes {
        bytes: Vec<u8>,
        span: Span,
    },
}

impl AnsiNode {
    pub fn span(&self) -> Span {
        match self {
            AnsiNode::Text { span, .. }
            | AnsiNode::Newline { span, .. }
            | AnsiNode::Control { span, .. }
            | AnsiNode::SetStyle { span, .. }
            | AnsiNode::CursorMove { span, .. }
            | AnsiNode::CursorPosition { span, .. }
            | AnsiNode::EraseDisplay { span, .. }
            | AnsiNode::EraseLine { span, .. }
            | AnsiNode::CursorVisibility { span, .. }
            | AnsiNode::SaveCursor { span, .. }
            | AnsiNode::RestoreCursor { span, .. }
            | AnsiNode::ScrollRegion { span, .. }
            | AnsiNode::Hyperlink { span, .. }
            | AnsiNode::ControlString { span, .. }
            | AnsiNode::RawEscape { span, .. }
            | AnsiNode::RawBytes { span, .. } => *span,
        }
    }

    /// Return a copy with its span zeroed.
    pub fn strip_spans(&self) -> Self {
        AnsiNode::from_event(self.as_event(), Span::NONE)
    }

    pub fn from_event(event: Event<'_>, span: Span) -> Self {
        match event {
            Event::Text { text, style } => AnsiNode::Text {
                text: text.into_owned(),
                style,
                span,
            },
            Event::Newline(ending) => AnsiNode::Newline { ending, span },
            Event::Control(byte) => AnsiNode::Control { byte, span },
            Event::SetStyle { params, style } => AnsiNode::SetStyle {
                params: params.into_owned(),
                style,
                span,
            },
            Event::CursorMove { direction, count } => AnsiNode::CursorMove {
                direction,
                count,
                span,
            },
            Event::CursorPosition { row, col, form } => AnsiNode::CursorPosition {
                row,
                col,
                form,
                span,
            },
            Event::EraseDisplay(mode) => AnsiNode::EraseDisplay { mode, span },
            Event::EraseLine(mode) => AnsiNode::EraseLine { mode, span },
            Event::CursorVisibility(visible) => AnsiNode::CursorVisibility { visible, span },
            Event::SaveCursor(form) => AnsiNode::SaveCursor { form, span },
            Event::RestoreCursor(form) => AnsiNode::RestoreCursor { form, span },
            Event::ScrollRegion { top, bottom } => AnsiNode::ScrollRegion { top, bottom, span },
            Event::Hyperlink {
                params,
                url,
                terminator,
            } => AnsiNode::Hyperlink {
                params: params.into_owned(),
                url: url.into_owned(),
                terminator,
                span,
            },
            Event::ControlString { kind, data, part } => AnsiNode::ControlString {
                kind,
                data: data.into_owned(),
                part,
                span,
            },
            Event::RawEscape(content) => AnsiNode::RawEscape {
                content: content.into_owned(),
                span,
            },
            Event::RawBytes(bytes) => AnsiNode::RawBytes {
                bytes: bytes.into_owned(),
                span,
            },
        }
    }

    /// The event for this node, borrowing its strings.
    pub fn as_event(&self) -> Event<'_> {
        match self {
            AnsiNode::Text { text, style, .. } => Event::Text {
                text: Cow::Borrowed(text),
                style: *style,
            },
            AnsiNode::Newline { ending, .. } => Event::Newline(*ending),
            AnsiNode::Control { byte, .. } => Event::Control(*byte),
            AnsiNode::SetStyle { params, style, .. } => Event::SetStyle {
                params: Cow::Borrowed(params),
                style: *style,
            },
            AnsiNode::CursorMove {
                direction, count, ..
            } => Event::CursorMove {
                direction: *direction,
                count: *count,
            },
            AnsiNode::CursorPosition { row, col, form, .. } => Event::CursorPosition {
                row: *row,
                col: *col,
                form: *form,
            },
            AnsiNode::EraseDisplay { mode, .. } => Event::EraseDisplay(*mode),
            AnsiNode::EraseLine { mode, .. } => Event::EraseLine(*mode),
            AnsiNode::CursorVisibility { visible, .. } => Event::CursorVisibility(*visible),
            AnsiNode::SaveCursor { form, .. } => Event::SaveCursor(*form),
            AnsiNode::RestoreCursor { form, .. } => Event::RestoreCursor(*form),
            AnsiNode::ScrollRegion { top, bottom, .. } => Event::ScrollRegion {
                top: *top,
                bottom: *bottom,
            },
            AnsiNode::Hyperlink {
                params,
                url,
                terminator,
                ..
            } => Event::Hyperlink {
                params: Cow::Borrowed(params),
                url: Cow::Borrowed(url),
                terminator: *terminator,
            },
            AnsiNode::ControlString {
                kind, data, part, ..
            } => Event::ControlString {
                kind: *kind,
                data: Cow::Borrowed(data),
                part: *part,
            },
            AnsiNode::RawEscape { content, .. } => Event::RawEscape(Cow::Borrowed(content)),
            AnsiNode::RawBytes { bytes, .. } => Event::RawBytes(Cow::Borrowed(bytes)),
        }
    }
}

/// A parsed ANSI stream.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnsiDoc {
    pub nodes: Vec<AnsiNode>,
    pub span: Span,
}

impl AnsiDoc {
    /// Return a copy with all spans zeroed.
    pub fn strip_spans(&self) -> Self {
        AnsiDoc {
            nodes: self.nodes.iter().map(AnsiNode::strip_spans).collect(),
            span: Span::NONE,
        }
    }
}
