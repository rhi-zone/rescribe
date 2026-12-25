//! Streaming MultiMarkdown writer.
//!
//! ```
//! use multimarkdown_fmt::{Writer, events_str};
//!
//! let input = "See[p. 3][#Doe], x^2^\n";
//! let mut writer = Writer::new(Vec::new());
//! for event in events_str(input) {
//!     writer.write_event(event);
//! }
//! assert_eq!(writer.finish().unwrap(), input.as_bytes());
//! ```

use std::borrow::Cow;
use std::io::{self, Write};

use commonmark_fmt::StrikethroughMarker;

use crate::events::{CmEvent, Event};
use crate::metadata;
use crate::options::{MetadataStyle, ScriptStyle};

/// Streaming MultiMarkdown writer.
///
/// It writes MultiMarkdown's own syntax as raw inlines of a
/// [`commonmark_fmt::Writer`], which does the rest. Blocks go to the sink as soon
/// as they end.
pub struct Writer<W: Write> {
    state: State<W>,
    /// The label of the open heading.
    anchor: Option<String>,
    /// Labels of open citations.
    citations: Vec<String>,
    collapsed: bool,
    /// Styles of open superscripts and subscripts.
    scripts: Vec<ScriptStyle>,
    /// A definition's label was written, but not the space after it, which
    /// would be an escaped one if nothing followed.
    label_space: bool,
    /// The last thing written was a closing bracket, which a following `(` or
    /// `:` would turn into something else.
    after_bracket: bool,
    /// The last thing written was an opening bracket, in which a first `#`, `?`,
    /// `>` or `%` has meaning.
    after_open: bool,
    /// Text not yet written. Adjacent pieces are joined, since `1` and `.` need no
    /// escaping on their own, and `1.` does.
    run: String,
    /// The last thing written was a letter or digit.
    after_word: bool,
    /// A subscript was started but not written. If it only holds a word, it is
    /// written as raw tildes: to `commonmark-fmt`, a tilde in `H~2~O` is no
    /// delimiter, so it would write the letters around it as entities.
    subscript: bool,
    /// In an autolink, whose text can't be escaped.
    autolink: bool,
}

enum State<W: Write> {
    /// Only metadata so far.
    Head {
        sink: Option<W>,
        text: String,
        style: MetadataStyle,
    },
    Body(commonmark_fmt::Writer<Sink<W>>),
}

/// Writes the metadata before the first block.
struct Sink<W: Write> {
    inner: W,
    /// `None` once written.
    head: Option<String>,
}

impl<W: Write> Write for Sink<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Some(head) = &self.head
            && !buf.is_empty()
        {
            self.inner.write_all(head.as_bytes())?;
            if !head.is_empty() || metadata::looks_like_metadata(buf) {
                self.inner.write_all(b"\n")?;
            }
            self.head = None;
        }
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            state: State::Head {
                sink: Some(sink),
                text: String::new(),
                style: MetadataStyle::None,
            },
            anchor: None,
            citations: Vec::new(),
            collapsed: false,
            scripts: Vec::new(),
            label_space: false,
            after_bracket: false,
            after_open: false,
            run: String::new(),
            after_word: false,
            subscript: false,
            autolink: false,
        }
    }

    /// Flush and return the sink, or the first error it gave.
    pub fn finish(mut self) -> io::Result<W> {
        self.flush(None);
        let (mut sink, head) = match self.state {
            State::Head {
                sink: Some(sink),
                text,
                ..
            } => (sink, Some(text)),
            State::Head { sink: None, .. } => {
                return Err(io::Error::other("the sink is gone after a panic"));
            }
            State::Body(writer) => {
                let sink = writer.finish()?;
                (sink.inner, sink.head)
            }
        };
        if let Some(head) = head {
            sink.write_all(head.as_bytes())?;
        }
        Ok(sink)
    }

    fn cm(&mut self, event: CmEvent<'_>) {
        if let State::Head { sink, text, .. } = &mut self.state
            && let Some(inner) = sink.take()
        {
            self.state = State::Body(commonmark_fmt::Writer::new(Sink {
                inner,
                head: Some(std::mem::take(text)),
            }));
        }
        if let State::Body(writer) = &mut self.state {
            writer.write_event(event);
        }
    }

    fn raw(&mut self, text: &str) {
        self.cm(CmEvent::HtmlInline(text.into()));
    }

    fn text(&mut self, text: &str) {
        if self.autolink {
            return self.cm(CmEvent::Text(text.into()));
        }
        let mut rest = text;
        if self.after_bracket
            && let Some(c) = text.chars().next().filter(|c| matches!(c, '(' | ':'))
        {
            self.raw(&format!("\\{c}"));
            rest = &text[1..];
        }
        if self.after_open
            && let Some(c) = text
                .chars()
                .next()
                .filter(|c| matches!(c, '#' | '?' | '>' | '%'))
        {
            self.raw(&format!("\\{c}"));
            rest = &text[1..];
        }
        // Like `\\[`, `\\(` starts math.
        let special = |at: usize| match rest.as_bytes()[at..] {
            [b'^', ..] => Some((1, r"\^")),
            [b'\\', b'(', ..] => Some((2, r"\\\(")),
            [b'\\', b')', ..] => Some((2, r"\\\)")),
            _ => None,
        };
        let mut start = 0;
        for (i, _) in rest.match_indices(['^', '\\']) {
            if let Some((len, escaped)) = special(i) {
                if i > start {
                    self.cm(CmEvent::Text(rest[start..i].into()));
                }
                self.raw(escaped);
                start = i + len;
            }
        }
        if start < rest.len() {
            self.cm(CmEvent::Text(rest[start..].into()));
        }
    }

    /// Write the pending text and start of a subscript, before `next`.
    fn flush(&mut self, next: Option<&Event<'_>>) {
        let run = std::mem::take(&mut self.run);
        if std::mem::take(&mut self.subscript) {
            self.cm(CmEvent::StartStrikethrough {
                marker: StrikethroughMarker::Single,
            });
        }
        let Some(last) = run.chars().next_back() else {
            return;
        };
        let before_bracket = matches!(
            next,
            Some(
                Event::StartCitation { .. }
                    | Event::StartNote { .. }
                    | Event::StartCrossReference { .. }
                    | Event::Cm(CmEvent::StartLink { .. } | CmEvent::FootnoteReference { .. })
            )
        );
        match run.strip_suffix('\\') {
            // `\\[` starts math.
            Some(rest) if before_bracket && !self.autolink => {
                self.text(rest);
                self.raw("&#92;");
            }
            _ => self.text(&run),
        }
        self.after_bracket = false;
        self.after_open = false;
        self.after_word = last.is_alphanumeric();
    }

    /// Whether the pending text can be a subscript between raw tildes. A tilde
    /// after punctuation could open a strikethrough.
    fn is_plain_subscript(&self) -> bool {
        self.subscript
            && self.run.ends_with(char::is_alphanumeric)
            && !self.run.contains(char::is_whitespace)
    }

    /// Feed one event to the writer.
    pub fn write_event(&mut self, event: Event<'_>) {
        if self.label_space {
            self.label_space = false;
            if !matches!(
                event,
                Event::EndNoteDefinition
                    | Event::Cm(CmEvent::SoftBreak | CmEvent::HardBreak { .. })
            ) {
                self.raw(" ");
            }
        }
        if let Event::Cm(CmEvent::Text(text)) = &event {
            self.run.push_str(text);
            return;
        }
        if event == Event::EndSubscript && self.is_plain_subscript() {
            self.subscript = false;
            self.scripts.pop();
            self.raw("~");
            self.flush(None);
            self.raw("~");
            self.after_word = false;
            return;
        }
        self.flush(Some(&event));
        let mut after_word = false;
        let mut after_bracket = false;
        let mut after_open = false;
        match event {
            Event::StartDocument | Event::EndDocument => {}
            Event::StartMetadata { style: found } => {
                if let State::Head { text, style, .. } = &mut self.state {
                    *style = found;
                    if found == MetadataStyle::Delimited {
                        text.push_str("---\n");
                    }
                }
            }
            Event::Metadata { key, value } => {
                if let State::Head { text, style, .. } = &mut self.state {
                    if text.is_empty() && value.split('\n').next() == Some("") {
                        *style = MetadataStyle::Delimited;
                        text.push_str("---\n");
                    }
                    metadata::write_entry(&key, &value, text);
                }
            }
            Event::EndMetadata => {
                if let State::Head {
                    text,
                    style: MetadataStyle::Delimited,
                    ..
                } = &mut self.state
                {
                    text.push_str("---\n");
                }
            }

            Event::StartHeading {
                level,
                style,
                anchor,
            } => {
                self.anchor = anchor.map(Cow::into_owned);
                self.cm(CmEvent::StartHeading { level, style });
            }
            Event::Cm(CmEvent::EndHeading { level }) => {
                if let Some(anchor) = self.anchor.take() {
                    self.raw(&format!(" [{}]", escape_label(&anchor)));
                }
                self.cm(CmEvent::EndHeading { level });
            }

            Event::StartCitation { label } => {
                self.citations.push(escape_label(&label));
                self.raw("[");
                after_open = true;
            }
            Event::EndCitation => {
                let label = self.citations.pop().unwrap_or_default();
                self.raw(&format!("][#{label}]"));
                after_bracket = true;
            }
            Event::StartNote { kind } => self.raw(&format!("[{}", kind.sigil())),
            Event::EndNote => {
                self.raw("]");
                after_bracket = true;
            }
            Event::StartCrossReference { collapsed } => {
                self.collapsed = collapsed;
                self.raw("[");
                after_open = true;
            }
            Event::EndCrossReference => {
                self.raw(if self.collapsed { "][]" } else { "]" });
                after_bracket = true;
            }
            Event::StartNoteDefinition { kind, label } => {
                self.cm(CmEvent::StartParagraph);
                self.raw(&format!("[{}{}]:", kind.sigil(), escape_label(&label)));
                self.label_space = true;
            }
            Event::EndNoteDefinition => self.cm(CmEvent::EndParagraph),

            Event::StartSuperscript { style } => {
                self.scripts.push(style);
                self.raw("^");
            }
            Event::EndSuperscript => {
                if self.scripts.pop() == Some(ScriptStyle::Delimited) {
                    self.raw("^");
                } else {
                    after_word = true;
                }
            }
            Event::StartSubscript { style } => {
                let in_script = !self.scripts.is_empty();
                self.scripts.push(style);
                match style {
                    ScriptStyle::Delimited if self.after_word && !in_script => {
                        self.subscript = true;
                    }
                    ScriptStyle::Delimited => self.cm(CmEvent::StartStrikethrough {
                        marker: StrikethroughMarker::Single,
                    }),
                    ScriptStyle::Bare => self.raw("~"),
                }
            }
            Event::EndSubscript => {
                if self.scripts.pop() == Some(ScriptStyle::Delimited) {
                    self.cm(CmEvent::EndStrikethrough);
                }
            }

            Event::Math { display, source } => {
                let (open, close) = if display { ('[', ']') } else { ('(', ')') };
                self.raw(&format!(r"\\{open}{source}\\{close}"));
            }

            // `~x~` would be a subscript.
            Event::Cm(CmEvent::StartStrikethrough { .. }) => {
                self.cm(CmEvent::StartStrikethrough {
                    marker: StrikethroughMarker::Double,
                });
            }
            Event::Cm(event) => {
                match &event {
                    CmEvent::StartLink { kind, .. } => {
                        self.autolink = *kind == crate::options::LinkKind::Autolink;
                    }
                    CmEvent::EndLink => self.autolink = false,
                    _ => {}
                }
                self.cm(event);
            }
        }
        self.after_bracket = after_bracket;
        self.after_open = after_open;
        self.after_word = after_word;
    }
}

/// Write a label so that it is parsed as plain text.
fn escape_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    let mut after_word = false;
    while let Some(c) = chars.next() {
        let in_word = after_word && chars.peek().is_some_and(|n| n.is_alphanumeric());
        if matches!(
            c,
            '\\' | '[' | ']' | '*' | '`' | '<' | '&' | '~' | '^' | '$'
        ) || (c == '_' && !in_word)
        {
            out.push('\\');
        }
        out.push(if matches!(c, '\n' | '\r') { ' ' } else { c });
        after_word = c.is_alphanumeric();
    }
    // `\\]` ends math.
    if label.ends_with('\\') {
        out.truncate(out.len() - 2);
        out.push_str("&#92;");
    }
    out
}

#[cfg(all(test, feature = "writer-builder", feature = "reader-streaming"))]
mod tests {
    use super::*;
    use crate::{events_str, parse_str};
    use rescribe_format_api::Emit as _;

    fn write(input: &str) -> String {
        let mut writer = Writer::new(Vec::new());
        for event in events_str(input) {
            writer.write_event(event);
        }
        String::from_utf8(writer.finish().unwrap()).unwrap()
    }

    #[test]
    fn subscripts() {
        for input in ["H~2~O CH~3~CH~2~\n", "e~f~ x^2~1~\n", "a ~b c~ d\n"] {
            assert_eq!(write(input), input);
        }
        // Only some of these can be written with raw tildes.
        for content in ["b c", "2+", "~", "b"] {
            for (before, after) in [("a", "d"), ("a ", " d"), ("(", ")")] {
                let text = |text: &str| Event::Cm(CmEvent::Text(text.to_string().into()));
                let events = [
                    Event::Cm(CmEvent::StartParagraph),
                    text(before),
                    Event::StartSubscript {
                        style: ScriptStyle::Delimited,
                    },
                    text(content),
                    Event::EndSubscript,
                    text(after),
                    Event::Cm(CmEvent::EndParagraph),
                ];
                let mut writer = Writer::new(Vec::new());
                for event in events.clone() {
                    writer.write_event(event);
                }
                let output = String::from_utf8(writer.finish().unwrap()).unwrap();
                let found: Vec<_> = events_str(&output).collect();
                assert_eq!(found[1..found.len() - 1], events, "{output:?}");
            }
        }
    }

    #[test]
    fn split_text() {
        for pieces in [
            &["-", " ", "a"][..],
            &["1", ".", " a"],
            &["1", ")"],
            &["&", "amp", ";"],
            &["a&l", "t;b"],
            &["\\", "(", "a\\", ")"],
            &["a", "", "^", "2"],
        ] {
            let mut writer = Writer::new(Vec::new());
            writer.write_event(Event::Cm(CmEvent::StartParagraph));
            for &piece in pieces {
                writer.write_event(Event::Cm(CmEvent::Text(piece.into())));
            }
            writer.write_event(Event::Cm(CmEvent::EndParagraph));
            let output = String::from_utf8(writer.finish().unwrap()).unwrap();
            let events: Vec<_> = events_str(&output).collect();
            assert_eq!(
                events[2],
                Event::Cm(CmEvent::Text(pieces.concat().into())),
                "{output:?}"
            );
        }
    }

    #[test]
    fn unchanged() {
        for input in [
            "Title: Doc\nNote: a\n    b\n\nText\n",
            "---\nTitle: Doc\n---\n\nText\n",
            "Title: Doc\n",
            "\nNot: metadata\n",
            "See[p. *2*][#Doe:2006], [][#a_b], [Metadata][] and [that].\n",
            "[#an inline *citation*.] [?term] [>abbr] [%title]\n",
            "[#a]: b\n\n[?c]: *d* e\nf\n\n[>g]:\n",
            "[a]\\(b) [c]\\: d [e][]\\(f)\n",
            "x^2^ y^2 H~2~O z~1, ~~gone~~\n",
            "# Heading [label]\n\nTwo *b* [c_d]\n===\n",
            "> - [a][#b]\n>\n> [#b]: c\n",
            "[a]: </b c>\n",
            "a\n\n[b]: /c\n\nd\n",
            "> a\n>\n> [b]: /c\n\nd\n",
            "\\\\[ a^2 \\\\] \\\\({b}\\\\)\n",
            "[\\#a] [\\?b][#c]\n",
            "^a^ b\n",
        ] {
            assert_eq!(write(input), input);
        }
    }

    #[test]
    fn round_trips() {
        for input in [
            "\\[a\\] \\[#b]: c\n",
            "a\\^b\\^ c^d e ^f^\n",
            "[a [b] c] [d][e][#f]\n",
            "[^1] [#] [] [ ] ![x] ![y [z]](u)\n",
            "a\n[#b]: c\n[#d]: e (2006)\n[#b]: c again\n",
            "| a[#b] | c^2 |\n|---|---|\n| [d\\|e] | f |\n",
            "Title: x\n\n---\n\na\n\n---\n",
            "---\na:\n- b\n---\n\nc\n",
            "- [a]\n- [x] [b]\n",
            "[a\nb] and `\\[c` $\\[d$ <http://e.f/\\[g>\n",
            "&#91;a&#93; &#94;b^c\n",
            "a\n\n[b]: /c\n\n- d\n\n  [e]: /f\n- g\n\nh\n",
            "Term\n:   a\n\n    [b]: /c\n\nd\n",
            "\\\\\\[a] \\\\\\\\[a] b\\\\(c) \\\\ [d\\\\](e) \\\\\\(f\\\\\\)\n",
            "&#92;[a] &#92;[b](c) &#92;[p][#d&#92;] &#92;&#91;\n",
            "\\\\[ $a \\\\] {~~b~>c~~}\n",
            "[#a]:_T_ x\n[?b]:*\"U\"*\n",
            "a: b\nc\n- d\ne.f:\n\ng\n",
            "---\na:\nb: c\n\nd\n",
            "&#x70d; \u{70c} \\[ &#1;\n",
            "Term [a]\n:   [#b]: c\n",
        ] {
            let (doc, _) = parse_str(input);
            let emitted = String::from_utf8(doc.emit()).unwrap();
            assert_eq!(
                write(input),
                emitted,
                "writer and emit differ for {input:?}"
            );
            assert_eq!(
                parse_str(&emitted).0.strip_spans(),
                doc.strip_spans(),
                "{input:?} was emitted as {emitted:?}"
            );
        }
    }
}
