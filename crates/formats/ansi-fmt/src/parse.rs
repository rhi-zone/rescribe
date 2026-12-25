//! ANSI parser — infallible, returns `(AnsiDoc, Vec<Diagnostic>)`.

use crate::ast::{
    AnsiDoc, AnsiNode, CursorDirection, CursorSaveForm, Diagnostic, EraseMode, LineEnding,
    PositionForm, Span, StringKind, StringPart, StringTerminator,
};
use crate::events::{Event, events};
use crate::scan::{Issue, Scanner, Sink, is_c1};
use crate::style::Style;

/// Parse ANSI bytes into an [`AnsiDoc`].
pub(crate) fn parse(input: &[u8]) -> (AnsiDoc, Vec<Diagnostic>) {
    let mut builder = AstBuilder::default();
    builder.advance(input, true);
    builder.finish()
}

/// Convenience wrapper that accepts `&str`.
pub fn parse_str(input: &str) -> (AnsiDoc, Vec<Diagnostic>) {
    parse(input.as_bytes())
}

/// Remove every escape sequence and control character, C1 controls included,
/// except line endings and tabs. The URLs of hyperlinks go too.
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for event in events(text.as_bytes()) {
        match event {
            Event::Text { text, .. } => out.extend(text.chars().filter(|c| !is_c1(*c))),
            Event::Newline(ending) => out.push_str(ending.as_str()),
            _ => {}
        }
    }
    out
}

/// Builds the AST from input that may arrive in pieces.
#[derive(Debug, Default)]
pub(crate) struct AstBuilder {
    scanner: Scanner,
    sink: NodeSink,
}

impl AstBuilder {
    /// Parse what can be parsed of `input` and return how much that was. The
    /// next call's input must start with the rest.
    pub(crate) fn advance(&mut self, input: &[u8], eof: bool) -> usize {
        let mut consumed = 0;
        while let Some(len) = self.scanner.step(&input[consumed..], eof, &mut self.sink) {
            consumed += len;
        }
        consumed
    }

    pub(crate) fn finish(self) -> (AnsiDoc, Vec<Diagnostic>) {
        let doc = AnsiDoc {
            nodes: self.sink.nodes,
            span: Span::new(0, self.sink.span.end),
        };
        (doc, self.sink.diagnostics)
    }
}

#[derive(Debug, Default)]
struct NodeSink {
    nodes: Vec<AnsiNode>,
    diagnostics: Vec<Diagnostic>,
    /// Of the construct being reported.
    span: Span,
}

impl<'a> Sink<'a> for NodeSink {
    fn begin(&mut self, len: usize) {
        self.span = Span::new(self.span.end, self.span.end + len);
    }
    fn issue(&mut self, issue: Issue) {
        let (severity, code, message) = issue.describe();
        self.diagnostics.push(
            Diagnostic::new(severity, message)
                .with_span(self.span)
                .with_code(code),
        );
    }

    fn text(&mut self, text: &'a str, style: Style) {
        let (text, span) = (text.to_owned(), self.span);
        self.nodes.push(AnsiNode::Text { text, style, span });
    }
    fn newline(&mut self, ending: LineEnding) {
        let span = self.span;
        self.nodes.push(AnsiNode::Newline { ending, span });
    }
    fn control(&mut self, byte: u8) {
        let span = self.span;
        self.nodes.push(AnsiNode::Control { byte, span });
    }
    fn set_style(&mut self, params: &'a str, style: Style) {
        self.nodes.push(AnsiNode::SetStyle {
            params: params.to_owned(),
            style,
            span: self.span,
        });
    }
    fn cursor_move(&mut self, direction: CursorDirection, count: u32) {
        self.nodes.push(AnsiNode::CursorMove {
            direction,
            count,
            span: self.span,
        });
    }
    fn cursor_position(&mut self, row: u32, col: u32, form: PositionForm) {
        self.nodes.push(AnsiNode::CursorPosition {
            row,
            col,
            form,
            span: self.span,
        });
    }
    fn erase_display(&mut self, mode: EraseMode) {
        let span = self.span;
        self.nodes.push(AnsiNode::EraseDisplay { mode, span });
    }
    fn erase_line(&mut self, mode: EraseMode) {
        let span = self.span;
        self.nodes.push(AnsiNode::EraseLine { mode, span });
    }
    fn cursor_visibility(&mut self, visible: bool) {
        let span = self.span;
        self.nodes
            .push(AnsiNode::CursorVisibility { visible, span });
    }
    fn save_cursor(&mut self, form: CursorSaveForm) {
        let span = self.span;
        self.nodes.push(AnsiNode::SaveCursor { form, span });
    }
    fn restore_cursor(&mut self, form: CursorSaveForm) {
        let span = self.span;
        self.nodes.push(AnsiNode::RestoreCursor { form, span });
    }
    fn scroll_region(&mut self, top: u32, bottom: Option<u32>) {
        let span = self.span;
        self.nodes
            .push(AnsiNode::ScrollRegion { top, bottom, span });
    }
    fn hyperlink(&mut self, params: &'a str, url: &'a str, terminator: StringTerminator) {
        self.nodes.push(AnsiNode::Hyperlink {
            params: params.to_owned(),
            url: url.to_owned(),
            terminator,
            span: self.span,
        });
    }
    fn control_string(&mut self, kind: StringKind, data: &'a [u8], part: StringPart) {
        let (data, span) = (data.to_vec(), self.span);
        self.nodes.push(AnsiNode::ControlString {
            kind,
            data,
            part,
            span,
        });
    }
    fn raw_escape(&mut self, content: &'a str) {
        let (content, span) = (content.to_owned(), self.span);
        self.nodes.push(AnsiNode::RawEscape { content, span });
    }
    fn raw_bytes(&mut self, bytes: &'a [u8]) {
        let (bytes, span) = (bytes.to_vec(), self.span);
        self.nodes.push(AnsiNode::RawBytes { bytes, span });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{CursorSaveForm, LineEnding, StringTerminator};
    use crate::style::Style;

    fn events_of(input: &[u8]) -> Vec<Event<'_>> {
        events(input).collect()
    }

    fn text(s: &str) -> Event<'_> {
        Event::Text {
            text: s.into(),
            style: Style::default(),
        }
    }

    fn codes(input: &[u8]) -> Vec<&'static str> {
        parse(input).1.iter().map(|d| d.code).collect()
    }

    #[test]
    fn spans_tile_the_input() {
        let input = "a\x1b[1;31mé\r\n\x1b]8;;http://x\x07l\x1b]8;;\x1b\\\x1b[?2004h\x1b(B\x08";
        let (doc, _) = parse(input.as_bytes());
        let mut end = 0;
        for node in &doc.nodes {
            assert_eq!(node.span().start, end);
            assert!(node.span().end > end);
            end = node.span().end;
        }
        assert_eq!(end, input.len());
    }

    #[test]
    fn hyperlink_leaves_its_text_to_be_parsed() {
        let evs = events_of(b"\x1b]8;id=1;http://x/;y\x07a\x1b[1mb\x1b]8;;\x1b\\");
        assert_eq!(
            evs[0],
            Event::Hyperlink {
                params: "id=1".into(),
                url: "http://x/;y".into(),
                terminator: StringTerminator::Bel,
            }
        );
        assert_eq!(evs[1], text("a"));
        assert!(matches!(&evs[3], Event::Text { text, style } if text == "b" && style.bold));
        assert!(matches!(&evs[4], Event::Hyperlink { url, .. } if url.is_empty()));
    }

    #[test]
    fn a_malformed_sequence_does_not_swallow_what_follows() {
        assert_eq!(
            events_of("\x1b[1é".as_bytes()),
            [Event::RawEscape("\x1b[1".into()), text("é")]
        );
        assert_eq!(
            events_of(b"\x1b[1\nx"),
            [
                Event::RawEscape("\x1b[1".into()),
                Event::Newline(LineEnding::Lf),
                text("x"),
            ]
        );
        assert_eq!(codes(b"\x1b[1\nx"), ["ansi::malformed-escape"]);
    }

    #[test]
    fn an_unterminated_string_keeps_its_content_as_text() {
        assert_eq!(
            events_of(b"\x1b]0;title"),
            [Event::RawEscape("\x1b]".into()), text("0;title")]
        );
        assert_eq!(codes(b"\x1b]0;title"), ["ansi::unterminated-string"]);
    }

    #[test]
    fn invalid_utf8_is_kept() {
        assert_eq!(
            events_of(b"a\xffb\xe6\x97"),
            [
                text("a"),
                Event::RawBytes(b"\xff".as_slice().into()),
                text("b"),
                Event::RawBytes(b"\xe6\x97".as_slice().into()),
            ]
        );
    }

    #[test]
    fn decrc_restores_the_rendition() {
        let evs = events_of(b"\x1b7\x1b[1m\x1b8x");
        assert_eq!(evs[2], Event::RestoreCursor(CursorSaveForm::Dec));
        assert_eq!(evs[3], text("x"));
    }

    #[test]
    fn strip_ansi_leaves_text() {
        assert_eq!(strip_ansi("\x1b[1mBold\x1b[0m\r\na\tb"), "Bold\r\na\tb");
        assert_eq!(strip_ansi("\x1b]8;;http://x\x07link\x1b]8;;\x07"), "link");
        assert_eq!(strip_ansi("a\u{9b}2J\u{85}b"), "a2Jb");
    }

    #[test]
    fn a_long_image_is_not_text() {
        for (start, end) in [
            ("\x1b]1337;File=inline=1:", "\x07"),
            ("\x1b]52;c;", "\x1b\\"),
            ("\x1b_Gf=100;", "\x1b\\"),
            ("\x1bPq", "\x1b\\"),
        ] {
            for len in [60_000, 100_000, 1_000_000] {
                let input = format!("before {start}{}{end} after", "A".repeat(len));
                assert_eq!(strip_ansi(&input), "before  after", "{start:?}, {len}");
            }
        }
    }
}
