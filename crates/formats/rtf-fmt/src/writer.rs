//! Writing RTF token by token.
//!
//! Writing what [`token_events`](crate::token_events) gives for some input
//! reproduces that input, except for the case of the digits in `\'hh`, and that
//! bytes above 0x7F come out as `\'hh`.

use crate::codepage::char_to_windows1252;
use crate::events::TokenEvent;
use std::io::Write;

/// Writes tokens to a sink.
///
/// ```
/// use rtf_fmt::{token_events, writer::Writer};
///
/// let input = br"{\rtf1\b Hello\par}";
/// let mut w = Writer::new(Vec::new());
/// for event in token_events(input) {
///     w.write_event(event);
/// }
/// assert_eq!(w.finish(), input);
/// ```
pub struct Writer<W: Write> {
    sink: W,
    error: Option<std::io::Error>,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer { sink, error: None }
    }

    /// Write one token. After the sink fails, further tokens are ignored; see
    /// [`try_finish`](Self::try_finish).
    pub fn write_event(&mut self, event: TokenEvent) {
        if self.error.is_none() {
            self.error = self.write(event).err();
        }
    }

    fn write(&mut self, event: TokenEvent) -> std::io::Result<()> {
        let sink = &mut self.sink;
        match event {
            TokenEvent::GroupStart { .. } => sink.write_all(b"{"),
            TokenEvent::GroupEnd { .. } => sink.write_all(b"}"),
            TokenEvent::ControlWord {
                name,
                param,
                had_delimiter_space,
                ..
            } => {
                write!(sink, "\\{name}")?;
                if let Some(n) = param {
                    write!(sink, "{n}")?;
                }
                if had_delimiter_space {
                    sink.write_all(b" ")?;
                }
                Ok(())
            }
            TokenEvent::ControlSymbol {
                hex_byte: Some(b), ..
            } => write!(sink, "\\'{b:02x}"),
            TokenEvent::ControlSymbol { ch, .. } => match char_to_windows1252(ch) {
                Some(b) => sink.write_all(&[b'\\', b]),
                None => write!(sink, "\\{ch}"),
            },
            TokenEvent::Text { text, .. } => write_text(sink, &text),
            TokenEvent::LineEnd { text, .. } => sink.write_all(text.as_bytes()),
            TokenEvent::Binary { data, .. } => {
                write!(sink, "\\bin{} ", data.len())?;
                sink.write_all(&data)
            }
        }
    }

    /// Return the sink, ignoring errors.
    pub fn finish(self) -> W {
        self.sink
    }

    /// Return the sink, or the first error it gave.
    pub fn try_finish(self) -> std::io::Result<W> {
        match self.error {
            Some(e) => Err(e),
            None => Ok(self.sink),
        }
    }
}

fn write_text(sink: &mut impl Write, text: &str) -> std::io::Result<()> {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '{' | '}' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            c if c.is_ascii() => out.push(c),
            c => match char_to_windows1252(c) {
                Some(b) => out.push_str(&format!("\\'{b:02x}")),
                None => crate::sem_writer::escape_into(&mut out, c.encode_utf8(&mut [0; 4])),
            },
        }
    }
    sink.write_all(out.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token_events;

    #[test]
    fn reproduces_its_input() {
        for input in [
            &b"{\\rtf1\\ansi \\b1 x\\b0\ny\\~\\{\\'e9}"[..],
            b"\\bin4 {\x00}\\\\li-5\r\n",
        ] {
            let mut w = Writer::new(Vec::new());
            token_events(input).for_each(|e| w.write_event(e));
            assert_eq!(w.finish(), input);
        }
    }
}
