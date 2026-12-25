//! `Writer`: writes each event's source as it arrives.

use crate::ast::is_control_word;
use crate::events::Event;
use std::io::{self, Write};

/// What was written last, if it affects how the next characters are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tail {
    Other,
    ControlWord,
    Comment,
}

/// Events from `events()` or `StreamingParser` reproduce their input. For
/// events made by hand, the writer adds what keeps a control word or comment
/// from absorbing the text after it.
pub struct Writer<W: Write> {
    sink: W,
    tail: Tail,
    error: Option<io::Error>,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            tail: Tail::Other,
            error: None,
        }
    }

    /// After an I/O error, further events are ignored; see [`Self::try_finish`].
    pub fn write_event(&mut self, event: Event<'_>) {
        match event {
            Event::StartDocument | Event::EndDocument | Event::CommandEnd | Event::Unclosed => {}
            Event::Text(s) => {
                if self.tail == Tail::ControlWord && s.starts_with([' ', '\t', '\n', '\r']) {
                    self.put("{}");
                }
                self.put(&s);
            }
            Event::IgnoredSpace(s) | Event::ParBreak(s) | Event::VerbatimEnvBody(s) => {
                self.put(&s);
            }
            Event::Comment(s) => {
                self.put("%");
                self.put(&s);
                self.tail = Tail::Comment;
            }
            Event::ControlSequence(name) | Event::CommandStart(name) => {
                self.put("\\");
                self.put(&name);
                if is_control_word(&name) {
                    self.tail = Tail::ControlWord;
                }
            }
            Event::ArgumentStart(kind) => self.put(kind.delimiters().0),
            Event::ArgumentEnd(kind) => self.put(kind.delimiters().1),
            Event::GroupOpen => self.put("{"),
            Event::GroupClose => self.put("}"),
            Event::MathInline(s) => {
                self.put("$");
                self.put(&s);
                self.put("$");
            }
            Event::MathDisplay(s) => {
                self.put("$$");
                self.put(&s);
                self.put("$$");
            }
            Event::AlignTab => self.put("&"),
            Event::Tie => self.put("~"),
            Event::Verb {
                space,
                star,
                delim,
                content,
            } => {
                let mut buf = [0; 4];
                let delim = delim.encode_utf8(&mut buf);
                self.put("\\verb");
                self.put(&space);
                self.put(if star { "*" } else { "" });
                self.put(delim);
                self.put(&content);
                self.put(delim);
            }
            Event::EnvironmentBegin { name, space, .. } => {
                self.environment_marker("\\begin", &space, &name);
            }
            Event::EnvironmentEnd { name, space } => {
                self.environment_marker("\\end", &space, &name);
            }
        }
    }

    fn environment_marker(&mut self, marker: &str, space: &str, name: &str) {
        self.put(marker);
        self.put(space);
        self.put("{");
        self.put(name);
        self.put("}");
    }

    /// Writes LaTeX source that is already complete in itself.
    #[cfg(feature = "rescribe")]
    pub(crate) fn write_source(&mut self, source: &str) {
        self.put(source);
        let word = source.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        let backslashes = word.len() - word.trim_end_matches('\\').len();
        let last_line = source.rsplit(['\n', '\r']).next().unwrap_or("");
        if last_line.starts_with('%') {
            self.tail = Tail::Comment;
        } else if word.len() < source.len() && backslashes % 2 == 1 {
            self.tail = Tail::ControlWord;
        }
    }

    fn put(&mut self, s: &str) {
        let Some(&first) = s.as_bytes().first() else {
            return;
        };
        match self.tail {
            Tail::ControlWord if first.is_ascii_alphabetic() => self.write(" "),
            Tail::Comment if first != b'\n' && first != b'\r' => self.write("\n"),
            _ => {}
        }
        self.tail = Tail::Other;
        self.write(s);
    }

    fn write(&mut self, s: &str) {
        if self.error.is_none() {
            self.error = self.sink.write_all(s.as_bytes()).err();
        }
    }

    pub fn finish(self) -> W {
        self.sink
    }

    /// Like `finish()`, but returns the first I/O error if there was one.
    pub fn try_finish(self) -> io::Result<W> {
        match self.error {
            Some(error) => Err(error),
            None => Ok(self.sink),
        }
    }
}

#[cfg(all(test, feature = "reader-streaming"))]
mod tests {
    use super::*;

    fn write(events: Vec<Event<'_>>) -> String {
        let mut writer = Writer::new(Vec::new());
        for event in events {
            writer.write_event(event);
        }
        String::from_utf8(writer.try_finish().unwrap()).unwrap()
    }

    #[test]
    fn reproduces_the_input() {
        let src = "\\textbf {hi}% c\n $x$ \\begin {a}\\item a\\verb |b|\\end{a} {\\foo";
        assert_eq!(write(crate::events::events_str(src).collect()), src);
    }

    #[test]
    fn separates_handmade_events() {
        let control = || Event::ControlSequence("a".into());
        assert_eq!(write(vec![control(), Event::Text("b".into())]), "\\a b");
        assert_eq!(write(vec![control(), Event::Text(" b".into())]), "\\a{} b");
        assert_eq!(
            write(vec![
                Event::GroupOpen,
                Event::Comment("c".into()),
                Event::GroupClose
            ]),
            "{%c\n}"
        );
    }
}
