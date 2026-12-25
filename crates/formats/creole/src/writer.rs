//! Streaming writer: turns events into Creole text as they arrive.
//!
//! Text is escaped so that it parses back as the same text. What a construct
//! can't hold is reduced to what it can:
//!
//! - Markup in headings and link descriptions becomes plain text.
//! - Blocks a list item or blockquote can't contain are written after it.
//! - Brackets have to close on their line, so a newline in a link description,
//!   image text or inline nowiki becomes a space.
//! - Inline nowiki can end in `}}}` but not hold it earlier, so such content is
//!   split over adjacent nowikis.
//! - In link and image targets, `|`, newlines and the bracket pairs that would
//!   end or restart the construct are percent-encoded. For a page name, as
//!   opposed to a URL, that is a different target.
//!
//! ```
//! use creole::OwnedEvent;
//! use creole::writer::Writer;
//!
//! let mut w = Writer::new(Vec::new());
//! w.write_event(OwnedEvent::StartHeading { level: 1 });
//! w.write_event(OwnedEvent::Text("Hello".into()));
//! w.write_event(OwnedEvent::EndHeading);
//! assert_eq!(w.finish(), b"= Hello =\n\n");
//! ```

use std::borrow::Cow;
use std::io::{self, Write};

use crate::ast::{LinkSyntax, QuoteMarker};
use crate::events::Event;
use crate::inline::{
    after_scheme, ends_url_escaped, innermost, is_word, split_arrow, trimmed_punctuation, url_len,
};
use crate::machine::{MAX_NESTING, Mark, is_blank, is_spaced_closer};

/// Output is handed to the sink at least this often, and after every
/// top-level block.
const FLUSH_AT: usize = 8 * 1024;

pub struct Writer<W: Write> {
    sink: W,
    error: Option<io::Error>,
    out: String,
    /// Last character written, across flushes.
    last: char,
    /// Bytes written, across flushes.
    written: usize,
    /// A trailing character that needs escaping only if the next output
    /// would combine with it, as in text `*` before bold.
    held: Option<char>,
    /// A soft break not written yet; dropped if the block ends here.
    pending_break: bool,
    /// At a position where the next character could start a block.
    line_start: bool,
    /// At the start of a table cell, where `=` would make it a header.
    cell_start: bool,
    context: Context,
    stack: Vec<Frame>,
    /// Inline marks actually written.
    marks: Vec<Mark>,
    /// A free-standing URL that later output could still run into.
    free_url: Option<FreeUrl>,
    /// Stack index of the open link.
    link: Option<usize>,
    list_depth: usize,
    /// List levels cut off by a block that ended the list in the source.
    list_base: usize,
    /// Start of a preformatted line whose end hasn't arrived.
    code_line: String,
}

struct FreeUrl {
    /// Where it starts in `out`.
    at: usize,
    len: usize,
    /// The marks that can close there.
    marks: Vec<Mark>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    Flow,
    Heading,
    Cell,
    Term,
}

/// The previous child of a list item or blockquote.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Child {
    None,
    Paragraph,
    List,
    Quote,
    Other,
}

enum Frame {
    Paragraph,
    Heading(usize),
    Quote(QuoteMarker, Child),
    List {
        ordered: bool,
    },
    Item(Child),
    Table,
    Row,
    Cell,
    Definitions {
        after_term: bool,
    },
    Term,
    Desc,
    CodeBlock,
    /// An inline mark, and whether its delimiters are written.
    Mark(bool),
    Link {
        url: String,
        syntax: LinkSyntax,
        started: bool,
        /// Where the description starts in `out`, for an arrow link.
        at: usize,
    },
    /// A link inside another link: written as its text, or its URL if nothing
    /// was written since `at`.
    NestedLink {
        url: String,
        at: usize,
    },
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Self::with_capacity(sink, 0)
    }

    /// Like [`Writer::new`], reserving `capacity` bytes of output buffer.
    pub fn with_capacity(sink: W, capacity: usize) -> Self {
        Writer {
            sink,
            error: None,
            out: String::with_capacity(capacity),
            last: '\n',
            written: 0,
            held: None,
            pending_break: false,
            line_start: false,
            cell_start: false,
            context: Context::Flow,
            stack: Vec::new(),
            marks: Vec::new(),
            free_url: None,
            link: None,
            list_depth: 0,
            list_base: 0,
            code_line: String::new(),
        }
    }

    pub fn write_event(&mut self, event: Event<'_>) {
        self.process(event);
        // An open link and a free-standing URL can still be amended.
        let settled = self.link.is_none() && self.free_url.is_none();
        if self.stack.is_empty() || (self.out.len() >= FLUSH_AT && settled) {
            self.flush();
        }
    }

    /// Write what is still buffered and return the sink. Sink errors are
    /// dropped; use [`Writer::try_finish`] to see them.
    pub fn finish(mut self) -> W {
        self.settle("");
        self.flush();
        self.sink
    }

    /// Like [`Writer::finish`], reporting the first error the sink returned.
    /// Nothing is written after an error.
    pub fn try_finish(mut self) -> io::Result<W> {
        self.settle("");
        self.flush();
        match self.error {
            Some(error) => Err(error),
            None => Ok(self.sink),
        }
    }

    fn flush(&mut self) {
        self.settle_url();
        if self.error.is_none() && !self.out.is_empty() {
            self.error = self.sink.write_all(self.out.as_bytes()).err();
        }
        self.out.clear();
    }

    // ── Output ────────────────────────────────────────────────────────────

    fn raw(&mut self, s: &str) {
        if let Some(c) = s.chars().next_back() {
            self.out.push_str(s);
            self.written += s.len();
            self.last = c;
            let settled = self
                .free_url
                .as_ref()
                .is_some_and(|url| !s.chars().all(|c| may_trail_url(c, &url.marks)));
            if settled {
                self.settle_url();
            }
        }
    }

    fn raw_char(&mut self, c: char) {
        self.raw(c.encode_utf8(&mut [0; 4]));
    }

    /// If what was written after the last free-standing URL would be read as
    /// part of it, escape that, or else bracket the URL.
    fn settle_url(&mut self) {
        let Some(FreeUrl { at, len, marks }) = &self.free_url else {
            return;
        };
        let (at, len) = (*at, *len);
        let end = at + len;
        let ends = |out: &str| url_len(&out[at..], marks) == Some(len);
        if ends(&self.out) {
            self.free_url = None;
            return;
        }
        let tail = &self.out[end..];
        if let Some(i) = tail.find(|c| ends_url_escaped(c, marks)) {
            let first = tail.as_bytes()[i];
            let run = tail.bytes().skip(i).take_while(|&b| b == first).count();
            // Pairs are markup, as text has its pairs escaped already.
            if run % 2 == 1 {
                let text = end + i + run - 1;
                self.out.insert(text, '~');
                if ends(&self.out) {
                    self.free_url = None;
                    return;
                }
                self.out.remove(text);
            }
        }
        self.bracket_url();
    }

    fn bracket_url(&mut self) {
        if let Some(FreeUrl { at, len, .. }) = self.free_url.take() {
            let bracketed = bracketed(&self.out[at..at + len]);
            self.out.replace_range(at..at + len, &bracketed);
        }
    }

    /// Write the held character, given what comes after it.
    fn settle(&mut self, next: &str) {
        if let Some(c) = self.held.take() {
            // `http:` directly before `//` would keep it from being italics.
            if next.starts_with(c) || (c == ':' && next.starts_with('/')) {
                self.raw_char('~');
            }
            self.raw_char(c);
        }
    }

    fn single_line(&self) -> bool {
        self.link.is_some() || matches!(self.context, Context::Heading | Context::Cell)
    }

    /// Write inline output, preceded by anything still pending.
    fn put(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        self.settle(s);
        if std::mem::take(&mut self.pending_break) {
            // These at the start of a line in a list would be an item.
            let item = matches!(s, "**" | "##") && self.list_depth > 0;
            self.raw_char(if item || self.single_line() {
                ' '
            } else {
                '\n'
            });
        }
        self.raw(s);
        self.line_start = false;
        self.cell_start = false;
    }

    fn end_line(&mut self) {
        self.settle("");
        self.pending_break = false;
        if self.last != '\n' {
            self.raw_char('\n');
        }
    }

    fn end_inlines(&mut self) {
        self.settle("");
        self.pending_break = false;
        self.line_start = false;
        self.cell_start = false;
        self.context = Context::Flow;
    }

    fn soft_break(&mut self) {
        self.settle("");
        self.pending_break = true;
    }

    // ── Blocks ────────────────────────────────────────────────────────────

    /// Separate a new block from what precedes it in its parent.
    fn start_block(&mut self, kind: Child) {
        self.settle("");
        self.pending_break = false;
        let paragraph = kind == Child::Paragraph;
        match self.stack.last_mut() {
            Some(Frame::Item(last)) => {
                let previous = std::mem::replace(last, kind);
                match (previous, kind) {
                    (Child::None, Child::Paragraph) => self.raw_char(' '),
                    (Child::Paragraph, Child::Paragraph) => {
                        self.raw("\\\\");
                    }
                    (Child::Other, Child::Paragraph) => {
                        self.end_line();
                        self.line_start = true;
                    }
                    (_, Child::List) => self.end_line(),
                    _ => {
                        self.end_line();
                        self.raw_char('\n');
                        self.list_base = self.list_depth;
                        self.line_start = paragraph;
                    }
                }
            }
            Some(Frame::Quote(_, last)) => {
                let previous = std::mem::replace(last, kind);
                match kind {
                    Child::Paragraph => {
                        self.end_line();
                        self.quote_markers();
                        self.raw_char(' ');
                    }
                    Child::Quote => {
                        self.end_line();
                        // Without this line the two quotes would merge.
                        if previous == Child::Quote {
                            self.quote_markers();
                            self.raw_char('\n');
                        }
                    }
                    _ => {
                        if previous != Child::None {
                            self.end_line();
                            self.raw_char('\n');
                        }
                    }
                }
            }
            _ => self.line_start = paragraph,
        }
    }

    fn quote_markers(&mut self) {
        let mut marker = None;
        let mut depth = 0;
        for frame in self.stack.iter().rev() {
            let Frame::Quote(m, _) = frame else { break };
            marker.get_or_insert(*m);
            depth += 1;
        }
        for _ in 0..depth {
            self.raw_char(marker.unwrap_or_default().as_char());
        }
    }

    fn start_item(&mut self) {
        let ordered = matches!(self.stack.last(), Some(Frame::List { ordered: true }));
        self.end_line();
        self.list_base = self.list_base.min(self.list_depth.saturating_sub(1));
        for _ in self.list_base..self.list_depth {
            self.raw_char(if ordered { '#' } else { '*' });
        }
        self.stack.push(Frame::Item(Child::None));
    }

    fn code_block_text(&mut self, text: &str) {
        for piece in text.split_inclusive('\n') {
            if !piece.ends_with('\n') {
                self.code_line.push_str(piece);
            } else if self.code_line.is_empty() {
                self.code_block_line(piece);
            } else {
                let mut line = std::mem::take(&mut self.code_line);
                line.push_str(piece);
                self.code_block_line(&line);
            }
        }
    }

    fn code_block_line(&mut self, line: &str) {
        if is_spaced_closer(line.trim_end_matches('\n')) {
            self.raw_char(' ');
        }
        self.raw(line);
    }

    fn process(&mut self, event: Event<'_>) {
        match event {
            Event::StartParagraph => {
                self.start_block(Child::Paragraph);
                self.stack.push(Frame::Paragraph);
            }
            Event::EndParagraph => {
                self.end_inlines();
                self.stack.pop();
                if !matches!(self.stack.last(), Some(Frame::Item(_) | Frame::Quote(..))) {
                    self.raw("\n\n");
                }
            }
            Event::StartHeading { level } => {
                self.start_block(Child::Other);
                let level = usize::from(level.clamp(1, 6));
                self.raw(&"======"[..level]);
                self.raw_char(' ');
                self.context = Context::Heading;
                self.stack.push(Frame::Heading(level));
            }
            Event::EndHeading => {
                self.end_inlines();
                if let Some(Frame::Heading(level)) = self.stack.pop() {
                    self.raw_char(' ');
                    self.raw(&"======"[..level]);
                    self.raw("\n\n");
                }
            }
            Event::StartBlockquote { marker } => {
                self.start_block(Child::Quote);
                self.stack.push(Frame::Quote(marker, Child::None));
            }
            Event::EndBlockquote => {
                if matches!(self.stack.last(), Some(Frame::Quote(_, Child::None))) {
                    self.quote_markers();
                }
                self.end_line();
                self.stack.pop();
                if !matches!(self.stack.last(), Some(Frame::Quote(..))) {
                    self.raw_char('\n');
                }
            }
            Event::StartList { ordered } => {
                self.start_block(Child::List);
                self.list_depth += 1;
                self.stack.push(Frame::List { ordered });
            }
            Event::EndList => {
                self.stack.pop();
                self.list_depth = self.list_depth.saturating_sub(1);
                if self.list_depth == 0 {
                    self.list_base = 0;
                    self.end_line();
                    self.raw_char('\n');
                }
            }
            Event::StartListItem => self.start_item(),
            Event::EndListItem => {
                self.end_line();
                self.stack.pop();
            }
            Event::StartCodeBlock => {
                self.start_block(Child::Other);
                self.raw("{{{\n");
                self.stack.push(Frame::CodeBlock);
            }
            Event::EndCodeBlock => {
                let line = std::mem::take(&mut self.code_line);
                if !line.is_empty() {
                    self.code_block_line(&line);
                    self.raw_char('\n');
                }
                self.stack.pop();
                self.raw("}}}\n\n");
            }
            Event::HorizontalRule => {
                self.start_block(Child::Other);
                self.raw("----\n\n");
            }
            Event::StartTable => {
                self.start_block(Child::Other);
                self.stack.push(Frame::Table);
            }
            Event::EndTable => {
                self.stack.pop();
                self.raw_char('\n');
            }
            Event::StartTableRow => self.stack.push(Frame::Row),
            Event::EndTableRow => {
                self.stack.pop();
                self.raw("|\n");
            }
            Event::StartTableCell { is_header } => {
                self.raw(if is_header { "|=" } else { "|" });
                self.context = Context::Cell;
                self.cell_start = !is_header;
                self.stack.push(Frame::Cell);
            }
            Event::StartDefinitionList => {
                self.start_block(Child::Other);
                self.stack.push(Frame::Definitions { after_term: false });
            }
            Event::EndDefinitionList => {
                self.end_line();
                self.stack.pop();
                self.raw_char('\n');
            }
            Event::StartDefinitionTerm => {
                self.end_line();
                self.raw("; ");
                self.context = Context::Term;
                self.stack.push(Frame::Term);
            }
            Event::StartDefinitionDesc { same_line } => {
                if let Some(Frame::Definitions { after_term }) = self.stack.last_mut()
                    && !(std::mem::take(after_term) && same_line)
                {
                    self.end_line();
                }
                self.raw(": ");
                self.stack.push(Frame::Desc);
            }
            Event::EndTableCell | Event::EndDefinitionDesc => {
                self.end_inlines();
                self.stack.pop();
            }
            Event::EndDefinitionTerm => {
                self.end_inlines();
                self.stack.pop();
                if let Some(Frame::Definitions { after_term }) = self.stack.last_mut() {
                    *after_term = true;
                }
            }

            Event::Text(s) if matches!(self.stack.last(), Some(Frame::CodeBlock)) => {
                self.code_block_text(&s)
            }
            Event::Text(s) => self.plain(&s),
            Event::LineBreak if !self.accepts_markup() => self.soft_break(),
            Event::LineBreak => self.put("\\\\"),
            Event::SoftBreak => self.soft_break(),
            Event::StartBold => self.start_mark(Mark::Bold),
            Event::StartItalic => self.start_mark(Mark::Italic),
            Event::StartMonospace => self.start_mark(Mark::Monospace),
            Event::StartSuperscript => self.start_mark(Mark::Superscript),
            Event::StartSubscript => self.start_mark(Mark::Subscript),
            Event::StartUnderline => self.start_mark(Mark::Underline),
            Event::EndBold => self.end_mark(Mark::Bold),
            Event::EndItalic => self.end_mark(Mark::Italic),
            Event::EndMonospace => self.end_mark(Mark::Monospace),
            Event::EndSuperscript => self.end_mark(Mark::Superscript),
            Event::EndSubscript => self.end_mark(Mark::Subscript),
            Event::EndUnderline => self.end_mark(Mark::Underline),
            Event::InlineCode(s) => self.code(&s),
            Event::Placeholder(s) => self.verbatim("<<<", &s, ">>>"),
            Event::Plugin(s) => self.verbatim("<<", &s, ">>"),
            Event::StartLink { url, syntax } => {
                let frame = if self.link.is_some() {
                    Frame::NestedLink {
                        url: url.into_owned(),
                        at: self.written,
                    }
                } else {
                    self.link = Some(self.stack.len());
                    Frame::Link {
                        url: url.into_owned(),
                        syntax,
                        started: false,
                        at: 0,
                    }
                };
                self.stack.push(frame);
            }
            Event::EndLink => self.end_link(),
            Event::InlineImage { url, alt } => self.image(&url, alt.as_deref()),
        }
    }

    // ── Inlines ───────────────────────────────────────────────────────────

    /// Whether markup other than images is recognized here.
    fn accepts_markup(&self) -> bool {
        self.link.is_none() && self.context != Context::Heading
    }

    fn start_mark(&mut self, mark: Mark) {
        // Directly nested equal markers would close instead of nesting.
        let write = self.accepts_markup()
            && self.marks.last() != Some(&mark)
            && self.marks.len() < MAX_NESTING;
        if write {
            self.settle(mark.delimiter());
            // Directly after a URL and punctuation, `,,` would be text.
            if mark == Mark::Subscript
                && let Some(url) = &self.free_url
                && !self.pending_break
                && url.marks.last() != Some(&mark)
                && let tail = &self.out[url.at + url.len..]
                && trimmed_punctuation(tail) == tail.len()
            {
                // An escaped comma ends the URL there; otherwise only brackets do.
                match tail.find(',') {
                    Some(i) => self.out.insert(url.at + url.len + i, '~'),
                    None => self.bracket_url(),
                }
            }
            self.put(mark.delimiter());
            self.marks.push(mark);
        }
        self.stack.push(Frame::Mark(write));
    }

    fn end_mark(&mut self, mark: Mark) {
        if let Some(Frame::Mark(true)) = self.stack.pop() {
            self.put(mark.delimiter());
            self.marks.pop();
        }
    }

    /// Angle brackets, whose content isn't interpreted.
    fn verbatim(&mut self, open: &str, content: &str, close: &str) {
        if self.accepts_markup() && fits_verbatim(open, content) {
            self.put(open);
            self.raw(content);
            self.raw(close);
        } else {
            self.plain(&format!("{open}{content}{close}"));
        }
    }

    fn code(&mut self, content: &str) {
        if !self.accepts_markup() {
            return self.plain(content);
        }
        let content = one_line(content);
        self.put("{{{");
        let mut rest: &str = &content;
        // Only a run of braces at the end can be part of the content, so
        // longer content continues in another nowiki.
        while let Some(at) = rest.find("}}}") {
            let run = rest[at..].bytes().take_while(|&b| b == b'}').count();
            if at + run == rest.len() {
                break;
            }
            self.raw(&rest[..at + run]);
            self.raw("}}}{{{");
            rest = &rest[at + run..];
        }
        self.raw(rest);
        self.raw("}}}");
    }

    /// Write the opening of the current link before its first child.
    fn start_description(&mut self) {
        let Some(at) = self.link else { return };
        let Some(Frame::Link {
            url,
            syntax,
            started,
            ..
        }) = self.stack.get_mut(at)
        else {
            return;
        };
        if std::mem::replace(started, true) || self.context == Context::Heading {
            return;
        }
        let target = (*syntax != LinkSyntax::Arrow).then(|| encode_url(url, LINK).into_owned());
        // A soft break before the link isn't inside it.
        let link = self.link.take();
        self.put("[[");
        self.link = link;
        if let Some(target) = target {
            self.raw(&target);
            self.raw_char('|');
        }
        let start = self.out.len();
        if let Some(Frame::Link { at, .. }) = self.stack.get_mut(at) {
            *at = start;
        }
    }

    fn end_link(&mut self) {
        let (url, syntax, started, at) = match self.stack.pop() {
            Some(Frame::Link {
                url,
                syntax,
                started,
                at,
            }) => (url, syntax, started, at),
            Some(Frame::NestedLink { url, at }) => {
                if at == self.written {
                    self.plain(&url);
                }
                return;
            }
            _ => return,
        };
        if self.context == Context::Heading {
            self.link = None;
            if !started {
                self.plain(&url);
            }
            return;
        }
        if started {
            if std::mem::take(&mut self.pending_break) {
                self.raw_char(' ');
            }
            self.link = None;
            if syntax == LinkSyntax::Arrow {
                self.end_arrow(&url, at);
            }
            self.raw("]]");
            return;
        }
        self.link = None;
        if syntax == LinkSyntax::Free
            && !url.is_empty()
            && matches!(encode_url(&url, LINK), Cow::Borrowed(_))
            && (self.pending_break || !is_word(self.held.unwrap_or(self.last)))
        {
            self.put(&url);
            self.free_url = Some(FreeUrl {
                at: self.out.len() - url.len(),
                len: url.len(),
                marks: innermost(&self.marks).to_vec(),
            });
            return;
        }
        self.put(&bracketed(&url));
    }

    /// Finish an arrow link whose description starts at `at`, falling back to
    /// `[[url|description]]` where the arrow form would read differently.
    fn end_arrow(&mut self, url: &str, at: usize) {
        let description = self.out.len() - at;
        let whole = format!("{} -> {url}", &self.out[at..]);
        let reads_back = !whole.contains(['|', '\n'])
            && !whole.contains("[[")
            && !whole.contains("]]")
            && split_arrow(&whole) == Some((0, description, url));
        if reads_back {
            self.raw(" -> ");
            self.raw(url);
            if url.ends_with(']') {
                self.raw_char(' ');
            }
        } else {
            let target = encode_url(url, LINK);
            self.out.insert_str(at, &format!("{target}|"));
        }
    }

    fn image(&mut self, url: &str, alt: Option<&str>) {
        if self.context == Context::Heading {
            return self.plain(alt.unwrap_or(url));
        }
        self.start_description();
        self.put("{{");
        let encoded = encode_url(url, IMAGE);
        if self.link.is_some() && encoded.contains("]]") {
            self.raw(&encoded.replace("]]", "]%5D"));
        } else {
            self.raw(&encoded);
        }
        // A brace at the end of the target would close the image early.
        let alt = alt.or(encoded.ends_with('}').then_some(""));
        if let Some(alt) = alt {
            self.raw_char('|');
            self.label(alt);
        }
        self.raw("}}");
    }

    fn plain(&mut self, text: &str) {
        if self.link.is_some() {
            self.start_description();
        }
        if self.context == Context::Heading {
            self.put(&one_line(text));
        } else if self.link.is_some() {
            if !text.is_empty() {
                if std::mem::take(&mut self.pending_break) {
                    self.raw_char(' ');
                }
                self.label(text);
            }
        } else {
            self.text(text);
        }
    }

    /// Escape text for a link description or image text.
    fn label(&mut self, text: &str) {
        let mut i = 0;
        while let Some(c) = text[i..].chars().next() {
            if matches!(c, 'h' | 'H' | 'f' | 'F')
                && !is_word(self.last)
                && let Some(len) = url_len(&text[i..], &[])
            {
                self.raw(&text[i..i + len]);
                i += len;
                continue;
            }
            i += c.len_utf8();
            let next = text[i..].chars().next();
            match c {
                '\n' => self.raw_char(' '),
                '~' => self.raw("~~"),
                ']' | '}' | '[' | '{'
                    if next.is_none_or(|n| n == c) || (c == '[' && self.last == c) =>
                {
                    self.raw_char('~');
                    self.raw_char(c);
                }
                _ => self.raw_char(c),
            }
        }
    }

    /// Escape text for everywhere markup is parsed.
    fn text(&mut self, text: &str) {
        let mut i = 0;
        // Start of what is known to need no escape but isn't written yet.
        let mut from = 0;
        while let Some(c) = text[i..].chars().next() {
            let first = from == i;
            let at_line = first && (self.line_start || (self.pending_break && !self.single_line()));
            if c == '\n' {
                self.put(&text[from..i]);
                self.soft_break();
                i += 1;
                from = i;
                continue;
            }
            if at_line && c.is_ascii() && is_blank(c as u8) {
                i += 1;
                from = i;
                continue;
            }
            let after = i + c.len_utf8();
            let next = text[after..].chars().next();
            let doubles = "*/\\{[<#^,_".contains(c);
            let previous = match text[from..i].chars().next_back() {
                Some(p) => p,
                None => self.held.unwrap_or(self.last),
            };

            // A URL that stays text: `~` escapes all of it if it ends in a
            // way that can't be affected by later output.
            if matches!(c, 'h' | 'H' | 'f' | 'F')
                && !is_word(previous)
                && let Some(len) = url_len(&text[i..], &Mark::ALL)
                && text[i + len..].starts_with(' ')
            {
                self.put(&text[from..i]);
                self.put("~");
                self.put(&text[i..i + len]);
                i += len;
                from = i;
                continue;
            }

            let escape = match c {
                '~' => true,
                _ if doubles && next == Some(c) => true,
                // Would extend the nowiki, placeholder or plug-in before it.
                '}' | '>' if first && previous == c => true,
                '|' => self.context == Context::Cell || at_line,
                ':' => at_line || (self.context == Context::Term && self.marks.is_empty()),
                '=' => at_line || (first && self.cell_start),
                '*' | '#' | '>' | ';' => at_line,
                '-' => {
                    at_line && {
                        let line = text[i..].split('\n').next().unwrap_or_default();
                        line.trim_end().bytes().all(|b| b == b'-')
                    }
                }
                _ => false,
            };
            if escape {
                self.put(&text[from..i]);
                self.put("~");
                // Written verbatim with what follows, and no longer first.
                self.put(&text[i..after]);
                from = after;
            } else if next.is_none() && (doubles || (c == ':' && after_scheme(text))) {
                // The held character must follow any pending soft break.
                self.put(&text[from..i]);
                if std::mem::take(&mut self.pending_break) {
                    self.raw_char(if self.single_line() { ' ' } else { '\n' });
                }
                self.settle(&text[i..]);
                self.held = Some(c);
                self.line_start = false;
                self.cell_start = false;
                from = after;
            }
            i = after;
        }
        self.put(&text[from..]);
    }
}

/// Whether a URL followed by `c` may or may not go on, depending on what
/// comes next.
fn may_trail_url(c: char, open: &[Mark]) -> bool {
    ",.?!:;'~)".contains(c) || ends_url_escaped(c, open)
}

/// A link without description.
fn bracketed(url: &str) -> String {
    let target = encode_url(url, LINK);
    // An empty description keeps the target from being read as an arrow link or
    // ending early.
    let pipe = if target.ends_with(']') || split_arrow(&target).is_some() {
        "|"
    } else {
        ""
    };
    format!("[[{target}{pipe}]]")
}

fn one_line(s: &str) -> Cow<'_, str> {
    if s.contains('\n') {
        Cow::Owned(s.replace('\n', " "))
    } else {
        Cow::Borrowed(s)
    }
}

/// The brackets around link targets.
pub(crate) const LINK: (char, char) = ('[', ']');
/// The brackets around image targets.
pub(crate) const IMAGE: (char, char) = ('{', '}');

/// Whether inline nowiki `content` has to be split over several.
#[cfg_attr(not(feature = "rescribe"), allow(dead_code))]
pub(crate) fn splits_code(content: &str) -> bool {
    content.trim_end_matches('}').contains("}}}")
}

/// Whether `content` can stand between `open` (`<<` or `<<<`) and its closer.
pub(crate) fn fits_verbatim(open: &str, content: &str) -> bool {
    !(open == "<<" && content.starts_with('<'))
        && !content.contains('\n')
        && !content.trim_end_matches('>').contains(&">>>"[..open.len()])
}

/// Percent-encode what would end or restart a construct with doubled `brackets`
/// inside its target. Borrowed if nothing had to change.
pub(crate) fn encode_url(url: &str, brackets: (char, char)) -> Cow<'_, str> {
    let (open, close) = brackets;
    if !url.contains(['|', '\n', open, close]) {
        return Cow::Borrowed(url);
    }
    let mut out = String::with_capacity(url.len() + 8);
    let mut chars = url.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        let encode = match c {
            '|' | '\n' => true,
            _ if c == close => next == Some(c),
            _ if c == open => out.is_empty() || next == Some(c),
            _ => false,
        };
        if encode {
            out.push_str(&format!("%{:02X}", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}
