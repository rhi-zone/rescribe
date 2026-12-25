//! The state machine behind all three reader APIs.
//!
//! The grammar is ECMA-48 5.4 (control sequences) and 5.6 (control strings)
//! and ECMA-35 13.2 (other escape sequences), over UTF-8. C1 controls are only
//! recognized in their 7-bit `ESC Fe` form: the 8-bit bytes aren't valid
//! UTF-8, and U+0080-U+009F stay in text.

use crate::ast::{
    CursorDirection, CursorSaveForm, EraseMode, LineEnding, PositionForm, Severity, StringKind,
    StringPart, StringTerminator,
};
use crate::style::{Style, StyleState};

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;

/// The most bytes held back while waiting for the end of a construct, give or
/// take the last character or terminator.
///
/// It is a count of bytes from the start of the construct, so where a long one
/// is cut depends only on the input, not on how it was chunked. The value is
/// this crate's choice: far above the 2083 bytes that terminals allow an OSC 8
/// URL, which is the only control string that has to be seen whole, and small
/// enough that a stray `ESC ]` doesn't withhold much text.
pub(crate) const MAX_PENDING: usize = 64 * 1024;

/// Something noteworthy about the construct being reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Issue {
    Truncated,
    Malformed,
    UnterminatedString,
    Unrecognized,
    UnknownSgr,
    InvalidUtf8,
}

impl Issue {
    pub(crate) fn describe(self) -> (Severity, &'static str, &'static str) {
        use Severity::{Info, Warning};
        match self {
            Issue::Truncated => (
                Warning,
                "ansi::truncated-escape",
                "input ends inside an escape sequence",
            ),
            Issue::Malformed => (
                Warning,
                "ansi::malformed-escape",
                "malformed or overlong escape sequence",
            ),
            Issue::UnterminatedString => (
                Warning,
                "ansi::unterminated-string",
                "control string is interrupted or never terminated",
            ),
            Issue::Unrecognized => (
                Info,
                "ansi::unrecognized-escape",
                "unrecognized escape sequence kept verbatim",
            ),
            Issue::UnknownSgr => (
                Info,
                "ansi::unknown-sgr",
                "undefined or malformed SGR parameter",
            ),
            Issue::InvalidUtf8 => (Warning, "ansi::invalid-utf8", "invalid UTF-8"),
        }
    }
}

/// Receives each construct the scanner finds.
pub(crate) trait Sink<'a> {
    /// The next construct, and the issues with it, cover the next `len` bytes.
    fn begin(&mut self, _len: usize) {}
    fn issue(&mut self, _issue: Issue) {}

    fn text(&mut self, text: &'a str, style: Style);
    fn newline(&mut self, ending: LineEnding);
    fn control(&mut self, byte: u8);
    fn set_style(&mut self, params: &'a str, style: Style);
    fn cursor_move(&mut self, direction: CursorDirection, count: u32);
    fn cursor_position(&mut self, row: u32, col: u32, form: PositionForm);
    fn erase_display(&mut self, mode: EraseMode);
    fn erase_line(&mut self, mode: EraseMode);
    fn cursor_visibility(&mut self, visible: bool);
    fn save_cursor(&mut self, form: CursorSaveForm);
    fn restore_cursor(&mut self, form: CursorSaveForm);
    fn scroll_region(&mut self, top: u32, bottom: Option<u32>);
    fn hyperlink(&mut self, params: &'a str, url: &'a str, terminator: StringTerminator);
    fn control_string(&mut self, kind: StringKind, data: &'a [u8], part: StringPart);
    fn raw_escape(&mut self, content: &'a str);
    fn raw_bytes(&mut self, bytes: &'a [u8]);
}

#[derive(Debug, Default)]
pub(crate) struct Scanner {
    style: StyleState,
    /// How much of the unfinished construct at the start of the input earlier
    /// calls already examined, so that input arriving in small chunks isn't
    /// rescanned.
    examined: usize,
    /// The input continues a control string whose earlier parts have been
    /// reported.
    in_string: Option<StringKind>,
}

/// How the data of a control string ends.
enum StringEnd {
    Terminated(StringTerminator),
    /// By a byte that can't be in it, or by the end of the input.
    Interrupted,
    /// Not within [`MAX_PENDING`]; more data follows.
    Overlong,
}

impl Scanner {
    /// Report the construct at the start of `input` to `sink` and return its
    /// length, which is never 0.
    ///
    /// Returns `None` if `input` is empty or, unless `eof`, ends before the
    /// construct certainly does. The caller must then pass the same bytes again
    /// with more after them.
    pub(crate) fn step<'a>(
        &mut self,
        input: &'a [u8],
        eof: bool,
        sink: &mut impl Sink<'a>,
    ) -> Option<usize> {
        let first = *input.first()?;
        let len = if let Some(kind) = self.in_string {
            self.more_string(kind, input, eof, sink)?
        } else {
            match first {
                ESC => self.escape(input, eof, sink)?,
                b'\n' => {
                    sink.begin(1);
                    sink.newline(LineEnding::Lf);
                    1
                }
                b'\r' if input.get(1) == Some(&b'\n') => {
                    sink.begin(2);
                    sink.newline(LineEnding::CrLf);
                    2
                }
                b'\r' if input.len() == 1 && !eof => return None,
                b if is_control(b) => {
                    sink.begin(1);
                    sink.control(b);
                    1
                }
                _ => self.text(input, eof, sink)?,
            }
        };
        self.examined = 0;
        Some(len)
    }

    fn need_more<T>(&mut self, examined: usize) -> Option<T> {
        self.examined = examined;
        None
    }

    /// Text up to a control character or invalid UTF-8, or the first
    /// [`MAX_PENDING`] bytes of it.
    fn text<'a>(&mut self, input: &'a [u8], eof: bool, sink: &mut impl Sink<'a>) -> Option<usize> {
        let mut i = self.examined;
        let mut invalid = 0;
        while i < MAX_PENDING {
            match input.get(i) {
                None if !eof => return self.need_more(i),
                None => break,
                Some(&b) if is_control(b) => break,
                Some(&b) if b.is_ascii() => i += 1,
                Some(_) => match decode(&input[i..]) {
                    Decoded::Char(len) => i += len,
                    Decoded::Incomplete if !eof => return self.need_more(i),
                    Decoded::Incomplete => {
                        invalid = input.len() - i;
                        break;
                    }
                    Decoded::Invalid(len) => {
                        invalid = len;
                        break;
                    }
                },
            }
        }
        if i == 0 {
            sink.begin(invalid);
            sink.issue(Issue::InvalidUtf8);
            sink.raw_bytes(&input[..invalid]);
            return Some(invalid);
        }
        sink.begin(i);
        sink.text(utf8(&input[..i]), self.style.current);
        Some(i)
    }

    fn escape<'a>(
        &mut self,
        input: &'a [u8],
        eof: bool,
        sink: &mut impl Sink<'a>,
    ) -> Option<usize> {
        match input.get(1) {
            None if !eof => None,
            None => Some(self.raw(input, 1, Issue::Truncated, sink)),
            Some(b'[') => self.control_sequence(input, eof, sink),
            Some(b']') => self.control_string(StringKind::Osc, input, eof, sink),
            Some(b'P') => self.control_string(StringKind::Dcs, input, eof, sink),
            Some(b'X') => self.control_string(StringKind::Sos, input, eof, sink),
            Some(b'^') => self.control_string(StringKind::Pm, input, eof, sink),
            Some(b'_') => self.control_string(StringKind::Apc, input, eof, sink),
            Some(b'7') => {
                self.style.save();
                sink.begin(2);
                sink.save_cursor(CursorSaveForm::Dec);
                Some(2)
            }
            Some(b'8') => {
                self.style.restore();
                sink.begin(2);
                sink.restore_cursor(CursorSaveForm::Dec);
                Some(2)
            }
            Some(_) => {
                let i = skip(input, self.examined.max(1), is_intermediate);
                match input.get(i) {
                    _ if i == MAX_PENDING => Some(self.raw(input, i, Issue::Malformed, sink)),
                    None if !eof => self.need_more(i),
                    None => Some(self.raw(input, i, Issue::Truncated, sink)),
                    Some(0x30..=0x7e) => Some(self.raw(input, i + 1, Issue::Unrecognized, sink)),
                    Some(_) => Some(self.raw(input, i, Issue::Malformed, sink)),
                }
            }
        }
    }

    fn raw<'a>(
        &mut self,
        input: &'a [u8],
        len: usize,
        issue: Issue,
        sink: &mut impl Sink<'a>,
    ) -> usize {
        let content = utf8(&input[..len]);
        self.style.raw_escape(content);
        sink.begin(len);
        sink.issue(issue);
        sink.raw_escape(content);
        len
    }

    /// `CSI`, parameter bytes, intermediate bytes, a final byte.
    ///
    /// Any other byte ends the sequence as malformed. Terminals differ for C0
    /// controls: xterm runs one inside a sequence and carries on with the
    /// sequence, so that `ESC [ 1 LF m` is a line feed and then bold, where here
    /// it is a raw `ESC [ 1`, a newline and the text `m`. Doing the same would
    /// mean reporting the control ahead of the sequence it is inside, and then
    /// the flat list of nodes no longer has the bytes in order to write back.
    /// It would also let a stray `ESC [` at the end of a line swallow the start
    /// of the next. The diagnostic tells the caller.
    fn control_sequence<'a>(
        &mut self,
        input: &'a [u8],
        eof: bool,
        sink: &mut impl Sink<'a>,
    ) -> Option<usize> {
        let mut i = self.examined.max(2);
        if i == 2 || !is_intermediate(input[i - 1]) {
            i = skip(input, i, |b| matches!(b, 0x30..=0x3f));
        }
        i = skip(input, i, is_intermediate);
        match input.get(i) {
            _ if i == MAX_PENDING => Some(self.raw(input, i, Issue::Malformed, sink)),
            None if !eof => self.need_more(i),
            None => Some(self.raw(input, i, Issue::Truncated, sink)),
            Some(&last @ 0x40..=0x7e) => {
                if self.interpret(utf8(&input[2..i]), last, sink).is_none() {
                    self.raw(input, i + 1, Issue::Unrecognized, sink);
                }
                Some(i + 1)
            }
            Some(_) => Some(self.raw(input, i, Issue::Malformed, sink)),
        }
    }

    /// Report a complete control sequence, or return `None` without having
    /// touched `sink` if it isn't modeled. `params` includes any intermediate
    /// bytes.
    fn interpret<'a>(&mut self, params: &'a str, last: u8, sink: &mut impl Sink<'a>) -> Option<()> {
        let len = params.len() + 3;
        match last {
            b'm' if params
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b';' | b':')) =>
            {
                sink.begin(len);
                self.style
                    .current
                    .apply(params, || sink.issue(Issue::UnknownSgr));
                sink.set_style(params, self.style.current);
            }
            b'A'..=b'D' => {
                let [count] = numbers(params)?;
                let direction = match last {
                    b'A' => CursorDirection::Up,
                    b'B' => CursorDirection::Down,
                    b'C' => CursorDirection::Forward,
                    _ => CursorDirection::Back,
                };
                sink.begin(len);
                sink.cursor_move(direction, count.unwrap_or(1));
            }
            b'H' | b'f' => {
                let [row, col] = numbers(params)?;
                let form = match last {
                    b'H' => PositionForm::Cup,
                    _ => PositionForm::Hvp,
                };
                sink.begin(len);
                sink.cursor_position(row.unwrap_or(1), col.unwrap_or(1), form);
            }
            b'J' | b'K' => {
                let [mode] = numbers(params)?;
                let mode = match mode.unwrap_or(0) {
                    0 => EraseMode::ToEnd,
                    1 => EraseMode::ToBeginning,
                    2 => EraseMode::All,
                    3 if last == b'J' => EraseMode::Scrollback,
                    _ => return None,
                };
                sink.begin(len);
                if last == b'J' {
                    sink.erase_display(mode);
                } else {
                    sink.erase_line(mode);
                }
            }
            b'h' | b'l' if params == "?25" => {
                sink.begin(len);
                sink.cursor_visibility(last == b'h');
            }
            // With parameters these are DECSLRM and the kitty keyboard protocol.
            // Without, `CSI s` is DECSLRM too if margins are enabled.
            b's' if params.is_empty() => {
                self.style.save_csi();
                sink.begin(len);
                sink.save_cursor(CursorSaveForm::Csi);
            }
            b'u' if params.is_empty() => {
                self.style.restore();
                sink.begin(len);
                sink.restore_cursor(CursorSaveForm::Csi);
            }
            b'r' => {
                let [top, bottom] = numbers(params)?;
                sink.begin(len);
                sink.scroll_region(top.unwrap_or(1), bottom);
            }
            _ => return None,
        }
        Some(())
    }

    /// OSC, DCS, SOS, PM or APC, ended by ST, or for OSC also by BEL.
    ///
    /// One longer than [`MAX_PENDING`] is reported in parts: images can be
    /// megabytes. A shorter one that ends any other way gives up only its
    /// introducer as an escape, so that what follows isn't swallowed.
    fn control_string<'a>(
        &mut self,
        kind: StringKind,
        input: &'a [u8],
        eof: bool,
        sink: &mut impl Sink<'a>,
    ) -> Option<usize> {
        let (end, i) = self.string_data(kind, input, 2, eof)?;
        let terminator = match end {
            StringEnd::Terminated(terminator) => terminator,
            StringEnd::Overlong => {
                self.in_string = Some(kind);
                sink.begin(i);
                sink.issue(Issue::Unrecognized);
                sink.control_string(kind, &input[..i], StringPart::First);
                return Some(i);
            }
            StringEnd::Interrupted => {
                return Some(self.raw(input, 2, Issue::UnterminatedString, sink));
            }
        };
        let len = i + terminator.as_str().len();
        sink.begin(len);
        let content = std::str::from_utf8(&input[2..i]);
        if kind == StringKind::Osc
            && let Ok(content) = content
            && let Some((params, url)) = content
                .strip_prefix("8;")
                .and_then(|rest| rest.split_once(';'))
        {
            sink.hyperlink(params, url, terminator);
        } else {
            sink.issue(match content {
                Ok(_) => Issue::Unrecognized,
                Err(_) => Issue::InvalidUtf8,
            });
            sink.control_string(kind, &input[..len], StringPart::Whole);
        }
        Some(len)
    }

    /// The next part of a control string whose first part was overlong. There is
    /// at least one byte of data left, or that part would have included the end.
    fn more_string<'a>(
        &mut self,
        kind: StringKind,
        input: &'a [u8],
        eof: bool,
        sink: &mut impl Sink<'a>,
    ) -> Option<usize> {
        let (end, i) = self.string_data(kind, input, 0, eof)?;
        let (len, part) = match end {
            StringEnd::Overlong => (i, StringPart::Middle),
            StringEnd::Interrupted => (i, StringPart::Last),
            StringEnd::Terminated(terminator) => (i + terminator.as_str().len(), StringPart::Last),
        };
        if part == StringPart::Last {
            self.in_string = None;
        }
        sink.begin(len);
        if matches!(end, StringEnd::Interrupted) {
            sink.issue(Issue::UnterminatedString);
        }
        sink.control_string(kind, &input[..len], part);
        Some(len)
    }

    /// Find the end of the string data that begins at `start`.
    fn string_data(
        &mut self,
        kind: StringKind,
        input: &[u8],
        start: usize,
        eof: bool,
    ) -> Option<(StringEnd, usize)> {
        let mut i = self.examined.max(start);
        let end = loop {
            match input.get(i) {
                None if !eof => return self.need_more(i),
                Some(&BEL) if kind == StringKind::Osc => {
                    break StringEnd::Terminated(StringTerminator::Bel);
                }
                Some(&ESC) => match input.get(i + 1) {
                    None if !eof => return self.need_more(i),
                    Some(b'\\') => break StringEnd::Terminated(StringTerminator::St),
                    _ => break StringEnd::Interrupted,
                },
                Some(0x08..=0x0d | 0x20..=0x7e | 0x80..) if i >= MAX_PENDING => {
                    break StringEnd::Overlong;
                }
                Some(0x08..=0x0d | 0x20..=0x7e | 0x80..) => i += 1,
                _ => break StringEnd::Interrupted,
            }
        };
        Some((end, i))
    }
}

/// The C1 controls as characters. Terminals that decode UTF-8 first may act on
/// them: U+009B is CSI and U+009C is ST.
pub(crate) fn is_c1(c: char) -> bool {
    matches!(c, '\u{80}'..='\u{9f}')
}

/// Tabs count as text; every other C0 control, and DEL, is an event of its own.
fn is_control(b: u8) -> bool {
    b.is_ascii_control() && b != b'\t'
}

fn is_intermediate(b: u8) -> bool {
    matches!(b, 0x20..=0x2f)
}

/// The end of the run of matching bytes at `from`, or [`MAX_PENDING`] if that
/// comes first.
fn skip(input: &[u8], from: usize, matches: impl Fn(u8) -> bool) -> usize {
    let end = input.len().min(MAX_PENDING);
    from + input[from..end].iter().take_while(|b| matches(**b)).count()
}

/// For bytes the scanner has already found to be UTF-8.
fn utf8(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).expect("scanned bytes are UTF-8")
}

/// Up to `N` numeric parameters, `None` for each omitted one. Fails on extra
/// parameters, anything but digits, and numbers that don't fit.
fn numbers<const N: usize>(params: &str) -> Option<[Option<u32>; N]> {
    let mut out = [None; N];
    for (i, field) in params.split(';').enumerate() {
        let slot = out.get_mut(i)?;
        if !field.is_empty() {
            *slot = Some(field.parse().ok()?);
        }
    }
    Some(out)
}

enum Decoded {
    /// A well-formed character of this many bytes.
    Char(usize),
    /// An ill-formed sequence of this many bytes.
    Invalid(usize),
    /// The start of a character, cut off by the end of the input.
    Incomplete,
}

/// Classify the non-ASCII sequence at the start of `bytes`.
fn decode(bytes: &[u8]) -> Decoded {
    let width = match bytes[0] {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return Decoded::Invalid(1),
    };
    match std::str::from_utf8(&bytes[..width.min(bytes.len())]) {
        Ok(_) => Decoded::Char(width),
        Err(e) => match e.error_len() {
            Some(len) => Decoded::Invalid(len),
            None => Decoded::Incomplete,
        },
    }
}
