//! The block parser: a state machine over lines, used by all three readers.
//!
//! It works on offsets into a buffer that may still be growing, and tells a
//! [`Sink`] about each construct as soon as its lines settle what it is. At
//! most one line has to wait for the line after it.

use std::ops::Range;

use crate::ast::Span;
use crate::inline::{self, Piece};
use crate::scan::{self, Closed, Line, LineScan, Marker, Shape};

/// A block with inline content.
#[derive(Clone, Copy)]
pub(crate) enum Element {
    Scene { forced: bool },
    Action { forced: bool },
    Character { forced: bool, dual: bool },
    Dialogue,
    Parenthetical,
    Transition { forced: bool },
    Centered,
    Lyric,
    Synopsis,
    Section { level: usize },
}

/// Receives the constructs of a document in source order. `blank_lines` counts
/// the empty lines before a construct.
pub(crate) trait Sink<'a> {
    /// Precedes the title fields, if there are any.
    fn start_title_page(&mut self, blank_lines: usize);
    /// `lines` are the ranges of `buf` that make up the value.
    fn title_field(&mut self, buf: &'a str, key: &'a str, lines: &[Range<usize>], span: Span);

    fn start(&mut self, element: Element, blank_lines: usize, start: usize);
    /// Balanced inline content on one line.
    fn inlines(&mut self, pieces: Vec<Piece<'a>>);
    fn line_break(&mut self, span: Span);
    /// The content up to the end of the element follows its closer.
    fn trailing(&mut self);
    fn end(&mut self, element: Element, scene_number: Option<&'a str>, end: usize);

    fn note(&mut self, text: &'a str, blank_lines: usize, span: Span);
    fn boneyard(&mut self, text: &'a str, same_line: bool, blank_lines: usize, span: Span);
    fn page_break(&mut self, equals: usize, blank_lines: usize, span: Span);
    fn end_document(&mut self, blank_lines: usize);

    /// `opener` has no closer and is kept as text.
    fn unclosed(&mut self, _opener: &'static str, _span: Span) {}
    /// The line has emphasis deeper than [`inline::MAX_NESTING`].
    fn too_deep(&mut self, _line: Span) {}
}

struct TitleEntry {
    key: Range<usize>,
    lines: Vec<Range<usize>>,
    end: usize,
}

struct TitleScan {
    /// Start of the first line that isn't empty.
    start: usize,
    line: usize,
    pos: usize,
    /// Empty lines before `start`.
    blank_lines: usize,
    /// A recognized key has been seen, so this is a title page.
    confirmed: bool,
    entries: Vec<TitleEntry>,
}

/// An element that the next line may continue: action or dialogue.
struct Open {
    element: Element,
    end: usize,
}

/// A line that is a scene heading or transition if an empty line follows, a
/// character cue if dialogue follows, and otherwise action.
struct Cue {
    line: Line,
    shape: Shape,
    scene: bool,
    transition: bool,
    character: bool,
}

pub(crate) struct BlockParser {
    title: Option<TitleScan>,
    scan: LineScan,
    open: Option<Open>,
    cue: Option<Cue>,
    /// Whether text on the next line is dialogue.
    in_dialogue: bool,
    /// Whether the next line has an empty line, or equivalent, before it.
    separated: bool,
    blank_lines: usize,
    after_title: bool,
    started: bool,
    finished: bool,
}

impl BlockParser {
    pub(crate) fn new() -> Self {
        BlockParser {
            title: Some(TitleScan {
                start: 0,
                line: 0,
                pos: 0,
                blank_lines: 0,
                confirmed: false,
                entries: Vec::new(),
            }),
            scan: LineScan::new(0),
            open: None,
            cue: None,
            in_dialogue: false,
            separated: true,
            blank_lines: 0,
            after_title: false,
            started: false,
            finished: false,
        }
    }

    /// Consume one line, passing the constructs it settles to `sink`. Returns
    /// `false` when `buf` has no further complete line, or after the end of the
    /// document.
    pub(crate) fn step<'a>(&mut self, buf: &'a str, eof: bool, sink: &mut impl Sink<'a>) -> bool {
        if self.finished {
            return false;
        }
        if self.title.is_some() {
            return self.step_title(buf, eof, sink);
        }
        let line = self.scan.next_line(buf.as_bytes(), eof);
        for (at, opener) in self.scan.unclosed.drain(..) {
            sink.unclosed(opener, Span::new(at, at + opener.len()));
        }
        if let Some(line) = line {
            self.push_line(buf, line, sink);
            return true;
        }
        if eof {
            if let Some(cue) = self.cue.take() {
                self.settle_cue(buf, cue, true, sink);
            }
            self.close(sink);
            sink.end_document(self.blank_lines);
            self.finished = true;
        }
        eof
    }

    /// The offset before which the buffer is no longer needed.
    pub(crate) fn needed_from(&self) -> usize {
        if let Some(title) = &self.title {
            return title.entries.first().map_or(title.line, |e| e.key.start);
        }
        let line = self.scan.line_start();
        self.cue
            .as_ref()
            .map_or(line, |cue| cue.line.range.start.min(line))
    }

    /// Account for `n` bytes having been removed from the front of the buffer.
    pub(crate) fn rebase(&mut self, n: usize) {
        if let Some(title) = &mut self.title {
            title.start = title.start.saturating_sub(n);
            title.line -= n;
            title.pos -= n;
            for entry in &mut title.entries {
                scan::shift(&mut entry.key, n);
                for line in &mut entry.lines {
                    scan::shift(line, n);
                }
                entry.end -= n;
            }
            return;
        }
        self.scan.rebase(n);
        if let Some(open) = &mut self.open {
            // The line it is on may be gone already.
            open.end = open.end.saturating_sub(n);
        }
        if let Some(cue) = &mut self.cue {
            scan::shift(&mut cue.line.range, n);
            for mark in &mut cue.line.marks {
                scan::shift(&mut mark.range, n);
            }
            cue.shape.start -= n;
            cue.shape.end -= n;
        }
    }

    fn step_title<'a>(&mut self, buf: &'a str, eof: bool, sink: &mut impl Sink<'a>) -> bool {
        let Some(title) = &mut self.title else {
            return false;
        };
        if !self.started {
            if buf.is_empty() && !eof {
                return false;
            }
            self.started = true;
            if buf.starts_with('\u{feff}') {
                title.start = '\u{feff}'.len_utf8();
                title.line = title.start;
                title.pos = title.start;
            }
        }

        let bytes = buf.as_bytes();
        while title.pos < bytes.len() && !matches!(bytes[title.pos], b'\n' | b'\r') {
            title.pos += 1;
        }
        let next = if title.pos < bytes.len() {
            match scan::newline_len(bytes, title.pos, eof) {
                Some(len) => title.pos + len,
                None => return false,
            }
        } else if eof {
            title.pos
        } else {
            return false;
        };
        let line = title.line..title.pos;
        let text = &buf[line.clone()];

        if title.entries.is_empty() && title.line < next && scan::is_ws_only(text.as_bytes()) {
            title.blank_lines += 1;
            title.start = next;
            title.line = next;
            title.pos = next;
            return true;
        }

        let continues = if scan::is_title_continuation(text) {
            match title.entries.last_mut() {
                Some(entry) => {
                    let value = scan::trim_range(buf, line);
                    entry.end = value.end;
                    entry.lines.push(value);
                    true
                }
                None => false,
            }
        } else if let Some((key_end, value_start)) = scan::title_key(text) {
            if !title.confirmed && scan::is_title_line(text) {
                title.confirmed = true;
                sink.start_title_page(title.blank_lines);
            }
            if title.confirmed {
                flush_title(buf, &mut title.entries, sink);
            }
            let value = scan::trim_range(buf, line.start + value_start..line.end);
            title.entries.push(TitleEntry {
                key: line.start..line.start + key_end,
                end: value.end.max(line.start + value_start),
                lines: vec![value],
            });
            true
        } else {
            false
        };

        if continues {
            title.line = next;
            title.pos = next;
            return true;
        }
        let body = if title.confirmed {
            flush_title(buf, &mut title.entries, sink);
            self.after_title = true;
            title.line
        } else {
            self.blank_lines = title.blank_lines;
            title.start
        };
        self.scan = LineScan::new(body);
        self.title = None;
        true
    }

    fn push_line<'a>(&mut self, buf: &'a str, line: Line, sink: &mut impl Sink<'a>) {
        let text = &buf[line.range.clone()];

        if scan::is_ws_only(text.as_bytes()) {
            if self.in_dialogue && scan::is_connecting(text.as_bytes()) {
                self.speak(buf, &line, sink);
                return;
            }
            if let Some(cue) = self.cue.take() {
                self.settle_cue(buf, cue, true, sink);
            }
            self.close(sink);
            self.in_dialogue = false;
            self.separated = true;
            self.blank_lines += 1;
            return;
        }

        let shape = line.shape(buf);
        let marker = shape.marker;
        let is_text = matches!(marker, Marker::Plain | Marker::NoteOnly);

        if let Some(cue) = self.cue.take() {
            let separated = marker.separates();
            let set_off = separated && (cue.scene || cue.transition);
            if cue.character && !set_off && (is_text || marker == Marker::Lyric) {
                self.push_boneyards(buf, &cue.line, &cue.shape, sink);
                let range = cue.shape.start..cue.shape.end;
                self.push_character(buf, &cue.line, range.clone(), range, false, sink);
            } else {
                self.settle_cue(buf, cue, separated, sink);
            }
        }

        if self.in_dialogue {
            let span = shape.start..shape.end;
            let parenthetical =
                is_text && buf[span.clone()].starts_with('(') && line.ends_with(buf, span.end, ')');
            if parenthetical || marker == Marker::Lyric {
                self.close(sink);
                self.push_boneyards(buf, &line, &shape, sink);
                let (element, content) = if parenthetical {
                    (Element::Parenthetical, span.clone())
                } else {
                    (
                        Element::Lyric,
                        scan::trim_range(buf, span.start + 1..span.end),
                    )
                };
                self.push(buf, &line, element, content, span, sink);
                return;
            }
            if is_text {
                self.speak(buf, &line, sink);
                return;
            }
            self.in_dialogue = false;
            self.separated = false;
        } else if is_text && let Some(open) = &mut self.open {
            sink.line_break(Span::new(open.end, line.range.start));
            open.end = line.range.end;
            push_inlines(buf, &line, line.range.clone(), false, sink);
            return;
        }
        self.close(sink);
        self.start_block(buf, line, shape, sink);
    }

    /// Handle a line that doesn't continue the block before it.
    fn start_block<'a>(
        &mut self,
        buf: &'a str,
        line: Line,
        shape: Shape,
        sink: &mut impl Sink<'a>,
    ) {
        let span = shape.start..shape.end;
        if shape.marker != Marker::Plain {
            self.push_boneyards(buf, &line, &shape, sink);
        }
        // Content after a one-byte marker.
        let marked = || scan::trim_range(buf, span.start + 1..span.end);
        match shape.marker {
            Marker::BoneyardOnly => {}
            Marker::NoteOnly => {
                let blank_lines = self.take_blank_lines();
                let text = &buf[span.start + 2..span.end - 2];
                sink.note(text, blank_lines, Span::new(span.start, span.end));
            }
            Marker::Section => {
                let level = buf[span.clone()].bytes().take_while(|&b| b == b'#').count();
                let content = scan::trim_range(buf, span.start + level..span.end);
                self.push(buf, &line, Element::Section { level }, content, span, sink);
            }
            Marker::Synopsis => self.push(buf, &line, Element::Synopsis, marked(), span, sink),
            Marker::PageBreak => {
                let blank_lines = self.take_blank_lines();
                sink.page_break(span.len(), blank_lines, Span::new(span.start, span.end));
            }
            Marker::Lyric => self.push(buf, &line, Element::Lyric, marked(), span, sink),
            Marker::Transition => {
                let element = Element::Transition { forced: true };
                self.push(buf, &line, element, marked(), span, sink);
            }
            Marker::Centered => {
                let parts = line.centered(buf, span.clone());
                self.push_closed(buf, &line, Element::Centered, parts, None, span, sink);
            }
            Marker::Scene => self.push_scene(buf, &line, marked(), span, true, sink),
            Marker::Character => {
                self.push_character(buf, &line, span.start + 1..span.end, span, true, sink);
                return;
            }
            Marker::Action => {
                let content = span.start + 1..line.range.end;
                self.open_action(buf, &line, content, span.start, true, sink);
            }
            Marker::Plain => {
                if self.separated {
                    let scene = scan::scene_prefix(&buf[span]).is_some();
                    let transition = !scene && line.is_transition(buf, shape.start);
                    let character = !scene && line.is_character(buf, shape.start);
                    if scene || transition || character {
                        self.cue = Some(Cue {
                            line,
                            shape,
                            scene,
                            transition,
                            character,
                        });
                        return;
                    }
                }
                let content = line.range.clone();
                self.open_action(buf, &line, content.clone(), content.start, false, sink);
            }
        }
        self.separated = shape.marker.separates();
    }

    fn settle_cue<'a>(
        &mut self,
        buf: &'a str,
        cue: Cue,
        separated_after: bool,
        sink: &mut impl Sink<'a>,
    ) {
        let Cue { line, shape, .. } = cue;
        let span = shape.start..shape.end;
        if separated_after && cue.scene {
            self.push_boneyards(buf, &line, &shape, sink);
            self.push_scene(buf, &line, span.clone(), span, false, sink);
        } else if separated_after && cue.transition {
            self.push_boneyards(buf, &line, &shape, sink);
            let element = Element::Transition { forced: false };
            self.push(buf, &line, element, span.clone(), span, sink);
        } else {
            let content = line.range.clone();
            self.open_action(buf, &line, content.clone(), content.start, false, sink);
        }
        self.separated = false;
    }

    /// Push an element that is complete on its line.
    fn push<'a>(
        &mut self,
        buf: &'a str,
        line: &Line,
        element: Element,
        content: Range<usize>,
        span: Range<usize>,
        sink: &mut impl Sink<'a>,
    ) {
        let parts = Closed {
            content,
            closer: span.end..span.end,
            trailing: span.end..span.end,
        };
        self.push_closed(buf, line, element, parts, None, span, sink);
    }

    #[allow(clippy::too_many_arguments)]
    fn push_closed<'a>(
        &mut self,
        buf: &'a str,
        line: &Line,
        element: Element,
        parts: Closed,
        scene_number: Option<&'a str>,
        span: Range<usize>,
        sink: &mut impl Sink<'a>,
    ) {
        sink.start(element, self.take_blank_lines(), span.start);
        push_inlines(buf, line, parts.content, true, sink);
        if !parts.trailing.is_empty() {
            sink.trailing();
            push_inlines(buf, line, parts.trailing, false, sink);
        }
        sink.end(element, scene_number, span.end);
    }

    fn push_scene<'a>(
        &mut self,
        buf: &'a str,
        line: &Line,
        content: Range<usize>,
        span: Range<usize>,
        forced: bool,
        sink: &mut impl Sink<'a>,
    ) {
        let parts = line.scene(buf, content);
        let number =
            (!parts.closer.is_empty()).then(|| &buf[parts.closer.start + 1..parts.closer.end - 1]);
        let element = Element::Scene { forced };
        self.push_closed(buf, line, element, parts, number, span, sink);
    }

    fn push_character<'a>(
        &mut self,
        buf: &'a str,
        line: &Line,
        content: Range<usize>,
        span: Range<usize>,
        forced: bool,
        sink: &mut impl Sink<'a>,
    ) {
        let parts = line.character(buf, content);
        let dual = !parts.closer.is_empty();
        let element = Element::Character { forced, dual };
        self.push_closed(buf, line, element, parts, None, span, sink);
        self.in_dialogue = true;
        self.separated = false;
    }

    /// Push the boneyards that precede the element described by `shape`.
    fn push_boneyards<'a>(
        &mut self,
        buf: &'a str,
        line: &Line,
        shape: &Shape,
        sink: &mut impl Sink<'a>,
    ) {
        for (i, mark) in line.marks[..shape.boneyards].iter().enumerate() {
            let same_line = shape.marker != Marker::BoneyardOnly || i + 1 < shape.boneyards;
            let text = &buf[mark.range.start + 2..mark.range.end - 2];
            let span = Span::new(mark.range.start, mark.range.end);
            sink.boneyard(text, same_line, self.take_blank_lines(), span);
        }
    }

    fn open_action<'a>(
        &mut self,
        buf: &'a str,
        line: &Line,
        content: Range<usize>,
        start: usize,
        forced: bool,
        sink: &mut impl Sink<'a>,
    ) {
        let element = Element::Action { forced };
        sink.start(element, self.take_blank_lines(), start);
        let end = content.end;
        push_inlines(buf, line, content, false, sink);
        self.open = Some(Open { element, end });
    }

    /// Add a line of dialogue.
    fn speak<'a>(&mut self, buf: &'a str, line: &Line, sink: &mut impl Sink<'a>) {
        let end = line.range.end;
        match &mut self.open {
            Some(open) => {
                sink.line_break(Span::new(open.end, line.range.start));
                open.end = end;
            }
            None => {
                let element = Element::Dialogue;
                sink.start(element, 0, line.range.start);
                self.open = Some(Open { element, end });
            }
        }
        push_inlines(buf, line, line.range.clone(), true, sink);
    }

    fn close<'a>(&mut self, sink: &mut impl Sink<'a>) {
        if let Some(open) = self.open.take() {
            sink.end(open.element, None, open.end);
        }
    }

    fn take_blank_lines(&mut self) -> usize {
        let blank_lines = std::mem::take(&mut self.blank_lines);
        // The first body line can only follow the title page directly in
        // malformed input. An empty line there keeps it out of the title page.
        if std::mem::take(&mut self.after_title) {
            blank_lines.max(1)
        } else {
            blank_lines
        }
    }
}

fn push_inlines<'a>(
    buf: &'a str,
    line: &Line,
    range: Range<usize>,
    trim: bool,
    sink: &mut impl Sink<'a>,
) {
    let mut too_deep = false;
    let pieces = inline::parse(buf, range.clone(), &line.marks, trim, &mut too_deep);
    if too_deep {
        sink.too_deep(Span::new(range.start, range.end));
    }
    sink.inlines(pieces);
}

fn flush_title<'a>(buf: &'a str, entries: &mut Vec<TitleEntry>, sink: &mut impl Sink<'a>) {
    for entry in entries.drain(..) {
        let span = Span::new(entry.key.start, entry.end);
        sink.title_field(buf, &buf[entry.key], &entry.lines, span);
    }
}
