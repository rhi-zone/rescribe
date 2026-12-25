//! Streaming writer.
//!
//! Output that reparses to the same events needs four kinds of care, each
//! deferred until the next event decides it:
//!
//! - Text: whether a character needs escaping depends on what follows it, so
//!   consecutive text events are escaped as one string.
//! - Separators: a block asks for the line or blank line before it, written
//!   when its first content arrives, so an empty block leaves nothing behind.
//! - Apostrophes: `''` and `'''` next to each other merge into one run, so
//!   adjacent bold and italic delimiters are collected and spelled together.
//! - Links: whether `[[target` is followed by `|` depends on there being text.
//!
//! Text that would read as markup is escaped with character references, which
//! the parser turns back into the same text.

use std::io::{self, Write};

use crate::ast::{HtmlTag, LinkKind};
use crate::events::Event;
use crate::lex::{
    Src, bare_url, entity_at, image_name, is_image_option, magic_word, scheme_len, trim_url,
    url_end,
};

/// Output held back before it goes to the sink, at least until the top-level
/// block completes or this many bytes accumulate.
const BUFFER: usize = 4096;

#[derive(Clone, Copy, PartialEq)]
enum Op {
    OpenI,
    OpenB,
    CloseI,
    CloseB,
}

/// The parser's view of open apostrophe markup on the current line.
#[derive(Clone, Copy, PartialEq)]
enum Quotes {
    Plain,
    I,
    B,
    Ib,
    Bi,
    /// Opened by one run of five; named by what the tree has outside.
    BothIb,
    BothBi,
}

/// The longest prefix of `ops` one apostrophe run can express in `state`: its
/// length, the run, and the state after it. Mirrors the parser's transitions.
fn spell(state: Quotes, ops: &[Op]) -> (usize, &'static str, Quotes) {
    use Op::*;
    use Quotes::*;
    match (state, ops) {
        (Ib, [CloseB, CloseI, OpenB, ..]) => (3, "''", B),
        (Bi, [CloseI, CloseB, OpenI, ..]) => (3, "'''", I),
        (Plain, [OpenI, OpenB, ..]) => (2, "'''''", BothIb),
        (Plain, [OpenB, OpenI, ..]) => (2, "'''''", BothBi),
        (I, [CloseI, OpenB, ..]) => (2, "'''''", B),
        (B, [CloseB, OpenI, ..]) => (2, "'''''", I),
        (Ib | BothIb, [CloseB, CloseI, ..]) => (2, "'''''", Plain),
        (Bi, [CloseI, CloseB, ..]) => (2, "'''''", Plain),
        (Plain, [OpenI, ..]) => (1, "''", I),
        (Plain, [OpenB, ..]) => (1, "'''", B),
        (I, [CloseI, ..]) => (1, "''", Plain),
        (I, [OpenB, ..]) => (1, "'''", Ib),
        (B, [CloseB, ..]) => (1, "'''", Plain),
        (B, [OpenI, ..]) => (1, "''", Bi),
        (Ib | BothIb, [CloseB, ..]) => (1, "'''", I),
        (Bi | BothBi, [CloseI, ..]) => (1, "''", B),
        // Not reachable from a well-nested event stream.
        _ => (1, "", state),
    }
}

/// How a line ending inside a block may be written.
#[derive(Clone, Copy, PartialEq)]
enum Breaks {
    Newline,
    /// Only before a comment: any other new line ends a list item.
    BeforeComment,
    Never,
}

#[derive(Clone, Copy)]
struct Context {
    quotes: Quotes,
    /// Whether apostrophes have bold and italic open here, counting unwritten
    /// delimiters.
    bold: bool,
    italic: bool,
    /// Apostrophe markup ends with the line. Not so in the text of an internal
    /// link or image.
    quotes_by_line: bool,
    breaks: Breaks,
    /// A blank line ends nothing here.
    blank_lines: bool,
    in_table: bool,
    in_term: bool,
    in_link: bool,
    in_image: bool,
    in_ref: bool,
    /// `]` could close an enclosing link or image.
    bracketed: bool,
    preformatted: bool,
    /// The parser trims whitespace around the content.
    trimmed: bool,
}

const TOP: Context = Context {
    quotes: Quotes::Plain,
    bold: false,
    italic: false,
    quotes_by_line: true,
    breaks: Breaks::Newline,
    blank_lines: false,
    in_table: false,
    in_term: false,
    in_link: false,
    in_image: false,
    in_ref: false,
    bracketed: false,
    preformatted: false,
    trimmed: false,
};

/// What a block needs of the output position.
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Paragraph,
    /// Can start and end within a line, e.g. `<pre>`.
    Tag,
    /// Must have lines to itself.
    Lines,
    List,
    Comment,
    Table,
}

enum Frame {
    /// A paragraph, heading, preformatted text or caption.
    Leaf {
        close: String,
        saved: Context,
        wrapped: bool,
    },
    /// A block-level HTML element.
    Element {
        name: String,
        last: Option<Shape>,
        /// Inside a list item or cell, where line breaks matter.
        compact: bool,
    },
    List {
        marker: u8,
        items: usize,
    },
    Item {
        marker: u8,
        first: bool,
        opened: bool,
        last: Option<Shape>,
        saved: Context,
    },
    Table {
        rows: usize,
        /// A caption came last, so a row needs no `|-` before it.
        after_caption: bool,
        wrapped: bool,
    },
    Row {
        cells: usize,
        header: bool,
    },
    Cell {
        last: Option<Shape>,
        saved: Context,
    },
    /// Bold or italic written with apostrophes.
    Quote(Op),
    Inline {
        close: String,
        saved: Context,
    },
    Link {
        close: &'static str,
        saved: Context,
    },
}

/// A link opener whose spelling depends on whether text follows.
struct PendingLink {
    with_text: String,
    without: String,
}

/// Streaming MediaWiki writer.
///
/// Each block goes to the sink as it completes, and long ones in parts. Memory
/// is bounded by the longest run of consecutive text events, which count as one
/// text, plus the nesting depth.
///
/// ```
/// use mediawiki_fmt::{Event, Writer};
///
/// let mut w = Writer::new(Vec::new());
/// w.write_event(Event::StartHeading { level: 2 });
/// w.write_event(Event::Text("Hello".into()));
/// w.write_event(Event::EndHeading);
/// assert_eq!(w.finish(), b"== Hello ==\n");
/// ```
pub struct Writer<W: Write> {
    sink: W,
    error: Option<io::Error>,
    out: String,
    /// Consecutive text events not yet escaped.
    run: String,
    frames: Vec<Frame>,
    context: Context,
    /// Newlines wanted before the next output, and what to write after them.
    separator: usize,
    lead: &'static str,
    /// Newlines at the end of the output, at most 2. The start counts as 2.
    newlines: usize,
    /// The last byte written.
    last: u8,
    /// The last byte came from text and may still need escaping.
    tail_is_text: bool,
    /// Nothing was written yet in a context whose content gets trimmed.
    fresh: bool,
    /// Only the leading space of a preformatted line was written so far.
    pre_line: bool,
    pending_break: bool,
    pending_link: Option<PendingLink>,
    pending_ops: Vec<Op>,
    /// Bold containing italic ended the last block together. The end of the
    /// line closes both; if the line goes on, they need closing.
    open_line: bool,
    /// Just after `]]`, where letters would join the link.
    after_link: bool,
    /// Just after a bare URL; whether it contains a `(`.
    after_url: Option<bool>,
    /// The current table row has a line break since its last line began.
    broke: bool,
    /// The definition term just closed can take ` : description`.
    term_on_line: bool,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            error: None,
            out: String::new(),
            run: String::new(),
            frames: Vec::new(),
            context: TOP,
            separator: 0,
            lead: "",
            newlines: 2,
            last: b'\n',
            tail_is_text: false,
            fresh: false,
            pre_line: false,
            pending_break: false,
            pending_link: None,
            pending_ops: Vec::new(),
            open_line: false,
            after_link: false,
            after_url: None,
            broke: false,
            term_on_line: false,
        }
    }

    /// The first error the sink returned. Nothing is written after it.
    pub fn error(&self) -> Option<&io::Error> {
        self.error.as_ref()
    }

    /// Write whatever is still buffered and return the sink.
    pub fn finish(mut self) -> W {
        self.flush_text();
        self.flush_quotes();
        if self.newlines == 0 {
            self.out.push('\n');
        }
        self.drain();
        self.sink
    }

    fn drain(&mut self) {
        if self.error.is_none()
            && !self.out.is_empty()
            && let Err(e) = self.sink.write_all(self.out.as_bytes())
        {
            self.error = Some(e);
        }
        self.out.clear();
    }

    // ── Output primitives ───────────────────────────────────────────────────

    fn newline(&mut self) {
        self.out.push('\n');
        self.newlines = (self.newlines + 1).min(2);
        self.last = b'\n';
        self.tail_is_text = false;
        self.after_link = false;
        self.after_url = None;
        if !self.context.in_ref {
            self.broke = true;
        }
    }

    /// Write everything deferred until there is content.
    fn settle(&mut self) {
        if std::mem::take(&mut self.open_line) && self.separator == 0 {
            self.put("''<nowiki/>'''");
        }
        if std::mem::take(&mut self.pending_break) {
            self.put(" ");
        }
        while self.newlines < self.separator {
            self.newline();
        }
        self.separator = 0;
        let lead = std::mem::take(&mut self.lead);
        if !lead.is_empty() {
            let fresh = self.fresh;
            self.put(lead);
            self.fresh = fresh;
            self.pre_line = self.context.preformatted;
        }
        if let Some(link) = self.pending_link.take() {
            self.put(&link.with_text);
            self.fresh = !self.context.in_image;
        }
    }

    fn put(&mut self, s: &str) {
        let Some(&last) = s.as_bytes().last() else {
            return;
        };
        self.out.push_str(s);
        self.last = last;
        self.newlines = usize::from(last == b'\n');
        self.tail_is_text = false;
        self.fresh = false;
        self.pre_line = false;
        self.after_link = false;
        self.after_url = None;
    }

    /// Write markup.
    fn raw(&mut self, s: &str) {
        if !s.is_empty() {
            self.flush_quotes();
            self.settle();
            self.put(s);
        }
    }

    /// Escape the last text character if it is `c`, now that what follows
    /// would give it a meaning.
    fn escape_tail(&mut self, c: u8) {
        if self.tail_is_text && self.last == c && self.out.pop().is_some() {
            self.put(entity(c));
        }
    }

    fn flush_quotes(&mut self) {
        if self.pending_ops.is_empty() {
            return;
        }
        self.settle();
        self.escape_tail(b'\'');
        let ops = std::mem::take(&mut self.pending_ops);
        let mut rest = &ops[..];
        while !rest.is_empty() {
            // Adjacent runs would read as one.
            if self.last == b'\'' {
                self.put("<nowiki/>");
            }
            let (n, run, state) = spell(self.context.quotes, rest);
            self.put(run);
            self.context.quotes = state;
            rest = &rest[n..];
        }
    }

    /// Whether the end of the line can stand in for the pending closers.
    /// Apostrophes alone cannot close bold and the italic in it together: that
    /// run of five would nest them the other way.
    fn line_end_closes(&self) -> bool {
        self.context.quotes_by_line
            && self.context.quotes == Quotes::BothBi
            && self.pending_ops == [Op::CloseI, Op::CloseB]
    }

    fn open_tag(&mut self, name: &str, attrs: &str) {
        let space = if attrs.is_empty() { "" } else { " " };
        self.raw(&format!("<{name}{space}{attrs}>"));
    }

    // ── Text ────────────────────────────────────────────────────────────────

    fn flush_text(&mut self) {
        if !self.run.is_empty() {
            let run = std::mem::take(&mut self.run);
            self.text(&run);
        }
    }

    /// Write a whole run of text, which is not empty.
    fn text(&mut self, t: &str) {
        let b = t.as_bytes();
        let src = Src::new(b, 0);
        let caption_start = self.context.in_image && self.pending_link.is_some();
        self.flush_quotes();
        self.settle();
        if let Some(paren) = self.after_url {
            let ends = |c: &u8| b",;.:!?".contains(c) || (*c == b')' && !paren);
            let k = b.iter().take_while(|c| ends(c)).count();
            // A character reference would continue the URL.
            let escaped = match src.at(k) {
                b'|' => self.context.in_table || self.context.in_image,
                b']' => self.context.bracketed,
                _ => false,
            };
            if k < b.len() && (escaped || url_end(src, k, b.len()) > k) {
                self.put("<nowiki/>");
            }
        }
        let cx = self.context;
        let line = self.newlines > 0;
        let pre_line = self.pre_line;
        let fresh = self.fresh && cx.trimmed;
        let previous = self.last;
        let first_letter =
            (self.after_link && b[0].is_ascii_lowercase()) || (caption_start && is_image_option(t));
        let mut done = 0;
        for (i, &c) in b.iter().enumerate() {
            let next = src.at(i + 1);
            let before = if i > 0 { b[i - 1] } else { previous };
            let start = i == 0;
            let at_line = start && line;
            let escape = match c {
                b' ' | b'\t' => start && (line || fresh),
                b'*' | b'#' | b';' | b'=' => at_line,
                b':' => {
                    at_line || (!cx.in_link && bare_url(src, i, 0, b.len()).is_some()) || cx.in_term
                }
                b'-' => at_line && src.starts_with(i, b"----"),
                b'{' => {
                    next == b'{'
                        || before == b'{'
                        || (start && (line || fresh || pre_line) && next == b'|')
                }
                b'|' => cx.in_table || cx.in_image,
                b'!' => {
                    cx.in_table && (next == b'!' || before == b'!' || (start && (line || pre_line)))
                }
                b'\'' => next == b'\'' || before == b'\'',
                b'&' => entity_at(src, i, b.len()).is_some(),
                b'<' => next.is_ascii_alphabetic() || matches!(next, b'/' | b'!'),
                b'[' => before == b'[' || src.starts_with(i + 1, b"//"),
                b']' => cx.bracketed,
                b'_' => magic_word(src, i, b.len()).is_some(),
                b'\n' | b'\r' => true,
                _ => false,
            };
            if escape {
                self.put(&t[done..i]);
                self.put(entity(c));
                done = i + 1;
            } else if start && first_letter && c.is_ascii() {
                self.put(&format!("&#{c};"));
                done = 1;
            }
        }
        if done < b.len() {
            self.put(&t[done..]);
            self.tail_is_text = true;
        }
    }

    fn soft_break(&mut self) {
        let quoted = self.context.quotes_by_line && (self.context.bold || self.context.italic);
        if self.context.preformatted && quoted {
            // A new line would end the markup, and a space would join the lines.
            self.raw("<br/>");
        } else if self.context.preformatted {
            self.end_line();
            self.put(" ");
            self.pre_line = true;
        } else if self.context.breaks == Breaks::Newline && !quoted {
            if self.newlines == 0 || self.context.blank_lines {
                self.end_line();
            }
        } else {
            self.flush_quotes();
            self.settle();
            self.pending_break = true;
        }
    }

    fn end_line(&mut self) {
        if self.line_end_closes() {
            self.pending_ops.clear();
            self.context.quotes = Quotes::Plain;
        }
        self.flush_quotes();
        self.settle();
        self.newline();
    }

    // ── Blocks ──────────────────────────────────────────────────────────────

    /// The markers that start a line of the innermost open list.
    fn list_prefix(&self) -> String {
        let markers = self.frames.iter().rev().map_while(|f| match f {
            Frame::List { .. } => Some(None),
            Frame::Item { marker, .. } => Some(Some(*marker as char)),
            _ => None,
        });
        let mut prefix: Vec<char> = markers.flatten().collect();
        prefix.reverse();
        prefix.into_iter().collect()
    }

    /// Start the line of the list item on top of the stack.
    fn open_item(&mut self) {
        let Some(Frame::Item { opened, .. }) = self.frames.last_mut() else {
            return;
        };
        if std::mem::replace(opened, true) {
            return;
        }
        let prefix = self.list_prefix();
        self.separator = self.separator.max(1);
        self.lead = "";
        self.raw(&prefix);
        self.lead = " ";
    }

    /// Position the output for a block. Returns whether it was wrapped in a
    /// `<div>`, the only way to put it in a list item.
    fn begin(&mut self, shape: Shape) -> bool {
        use Shape::*;
        self.pending_break = false;
        let within_line = matches!(shape, Paragraph | Tag);
        let (separator, lead) = match self.frames.last_mut() {
            Some(Frame::Item {
                last,
                first,
                opened,
                ..
            }) => {
                // A comment can stand anywhere in the line.
                let comment = shape == Comment;
                let previous = last.replace(if comment { Tag } else { shape });
                if shape == List {
                    // The nested list's own prefix implies this item, unless
                    // that would continue the item before it.
                    if previous.is_none() && (!*first || *opened) {
                        self.open_item();
                    }
                    self.lead = "";
                    return false;
                }
                let prefix = self.list_prefix();
                self.open_item();
                let resumes = matches!(previous, Some(List | Lines | Table))
                    || (previous == Some(Paragraph) && shape == Paragraph);
                if resumes {
                    // The conventional way to add a paragraph to a list item.
                    self.separator = 1;
                    self.lead = "";
                    self.raw(&format!("{prefix}:"));
                    self.lead = " ";
                } else if previous.is_some() {
                    self.lead = "";
                }
                let fits = within_line
                    || comment
                    || (shape == Table && previous.is_none() && prefix.bytes().all(|c| c == b':'));
                if !fits {
                    self.open_tag("div", "");
                    self.frames.push(Frame::Element {
                        name: "div".into(),
                        last: Some(shape),
                        compact: true,
                    });
                    self.separator = 1;
                }
                return !fits;
            }
            Some(Frame::Cell { last, .. }) => {
                let previous = last.replace(shape);
                match previous {
                    None if within_line => (0, " "),
                    None => (1, ""),
                    Some(Paragraph | Tag) if within_line && previous != Some(shape) => (0, ""),
                    Some(Tag) if shape == Tag => (0, ""),
                    Some(_) => (2, ""),
                }
            }
            Some(Frame::Element { last, compact, .. }) => {
                let previous = last.replace(shape);
                match previous {
                    None if within_line && *compact => (0, ""),
                    None => (1, ""),
                    Some(Paragraph | Tag) if *compact && within_line && previous != Some(shape) => {
                        (0, "")
                    }
                    Some(Tag) if *compact && shape == Tag => (0, ""),
                    Some(_) => (2, ""),
                }
            }
            _ => (2, ""),
        };
        self.separator = separator;
        self.lead = lead;
        false
    }

    fn start_leaf(&mut self, close: String, wrapped: bool, change: impl FnOnce(&mut Context)) {
        self.frames.push(Frame::Leaf {
            close,
            saved: self.context,
            wrapped,
        });
        self.context.trimmed = true;
        change(&mut self.context);
        self.fresh = true;
    }

    fn start_element(&mut self, name: &str, attrs: &str) {
        self.begin(Shape::Tag);
        self.open_tag(name, attrs);
        let compact = self
            .frames
            .iter()
            .any(|f| matches!(f, Frame::Item { .. } | Frame::Cell { .. }));
        self.frames.push(Frame::Element {
            name: name.to_string(),
            last: None,
            compact,
        });
    }

    fn start_list(&mut self, marker: u8) {
        self.begin(Shape::List);
        self.frames.push(Frame::List { marker, items: 0 });
    }

    fn start_item(&mut self, marker: Option<u8>, same_line: bool) {
        let (list_marker, index) = match self.frames.last_mut() {
            Some(Frame::List { marker, items }) => {
                *items += 1;
                (*marker, *items - 1)
            }
            _ => (b'*', 0),
        };
        let marker = marker.unwrap_or(list_marker);
        let joined = same_line && std::mem::take(&mut self.term_on_line);
        self.term_on_line = false;
        if joined {
            self.lead = "";
            self.raw(" :");
        }
        self.frames.push(Frame::Item {
            marker,
            first: index == 0,
            opened: joined,
            last: None,
            saved: self.context,
        });
        if joined {
            self.lead = " ";
        }
        self.context.breaks = Breaks::BeforeComment;
        self.context.in_term = marker == b';';
    }

    /// A block that is a single tag or line.
    fn single(&mut self, shape: Shape, text: &str) {
        let wrapped = self.begin(shape);
        self.raw(text);
        if wrapped {
            self.close();
        }
    }

    fn verbatim(&mut self, name: &str, attrs: &str, content: &str) {
        self.begin(Shape::Tag);
        self.open_tag(name, attrs);
        self.put("\n");
        self.put(content);
        self.put(&format!("\n</{name}>"));
    }

    fn start_row(&mut self, marker: bool, attrs: &str) {
        let (index, after_caption) = match self.frames.last_mut() {
            Some(Frame::Table {
                rows,
                after_caption,
                ..
            }) => {
                *rows += 1;
                (*rows - 1, std::mem::take(after_caption))
            }
            _ => (0, false),
        };
        if marker || (index > 0 && !after_caption) || !attrs.is_empty() {
            self.separator = 1;
            let space = if attrs.is_empty() { "" } else { " " };
            self.raw(&format!("|-{space}{attrs}"));
        }
        self.frames.push(Frame::Row {
            cells: 0,
            header: false,
        });
    }

    fn start_cell(&mut self, is_header: bool, same_line: bool, attrs: &str) {
        let mut joined = false;
        // Cells are read separately, so one ends apostrophes like a line does.
        self.open_line = false;
        if let Some(Frame::Row { cells, header }) = self.frames.last_mut() {
            joined = same_line && *cells > 0 && *header == is_header && !self.broke;
            *cells += 1;
            *header = is_header;
        }
        self.lead = "";
        let mark = match (joined, is_header) {
            (true, true) => " !!",
            (true, false) => " ||",
            (false, true) => "!",
            (false, false) => "|",
        };
        self.separator = usize::from(!joined);
        self.raw(mark);
        self.broke = false;
        if !attrs.is_empty() {
            self.raw(&format!(" {attrs} |"));
        }
        self.frames.push(Frame::Cell {
            last: None,
            saved: self.context,
        });
        self.context.in_table = true;
        self.context.breaks = Breaks::Newline;
        self.context.in_term = false;
    }

    // ── Inlines ─────────────────────────────────────────────────────────────

    fn start_inline(&mut self, name: &str, attrs: &str) {
        self.open_tag(name, attrs);
        self.push_inline(format!("</{name}>"));
    }

    fn push_inline(&mut self, close: String) {
        self.frames.push(Frame::Inline {
            close,
            saved: self.context,
        });
    }

    /// Start text whose apostrophes MediaWiki pairs on their own. Those in tags
    /// and external links pair with the rest of the line.
    fn isolate_quotes(&mut self, quotes_by_line: bool) {
        self.context.quotes = Quotes::Plain;
        self.context.bold = false;
        self.context.italic = false;
        self.context.quotes_by_line = quotes_by_line;
    }

    fn start_quote(&mut self, tag: Option<HtmlTag<'_>>, bold: bool) {
        let open = if bold {
            &mut self.context.bold
        } else {
            &mut self.context.italic
        };
        match tag {
            Some(tag) => self.start_inline(&tag.name, &tag.attrs),
            // Apostrophes cannot nest bold in bold.
            None if *open => self.start_inline(if bold { "b" } else { "i" }, ""),
            None => {
                *open = true;
                let (open, close) = if bold {
                    (Op::OpenB, Op::CloseB)
                } else {
                    (Op::OpenI, Op::CloseI)
                };
                self.pending_ops.push(open);
                self.frames.push(Frame::Quote(close));
            }
        }
    }

    fn start_link(&mut self, kind: LinkKind, target: &str) {
        self.flush_quotes();
        self.settle();
        let saved = self.context;
        let whole = Src::new(target.as_bytes(), 0);
        let len = target.len();
        let has_scheme = scheme_len(whole, 0, len) > 0;
        let is_url = has_scheme || (kind != LinkKind::Internal && target.starts_with("//"));
        let mut close = "";
        // Links do not nest, and a link needs a target; the text remains.
        if !self.context.in_link && !target.is_empty() {
            let link = if is_url {
                let url = escape_target(target, true);
                let url_src = Src::new(url.as_bytes(), 0);
                let bare = kind == LinkKind::Bare
                    && has_scheme
                    && trim_url(url_src, 0, url.len()) == url.len();
                close = "]";
                let without = if bare {
                    self.escape_tail(b'[');
                    let joined =
                        self.last.is_ascii_alphanumeric() || self.last == b'_' || self.last >= 0x80;
                    let guard = if joined { "<nowiki/>" } else { "" };
                    format!("{guard}{url}")
                } else {
                    format!("[{url}]")
                };
                PendingLink {
                    with_text: format!("[{url} "),
                    without,
                }
            } else {
                close = "]]";
                let target = escape_target(target, false);
                let bytes = target.as_bytes();
                // A leading colon makes `[[File:...]]` a link, not an image.
                let image = image_name(Src::new(bytes, 0), (0, bytes.len())).is_some();
                let colon = if image { ":" } else { "" };
                PendingLink {
                    with_text: format!("[[{colon}{target}|"),
                    without: format!("[[{colon}{target}]]"),
                }
            };
            self.pending_link = Some(link);
            self.context.in_link = true;
            self.context.bracketed = true;
            self.context.trimmed = is_url;
            if is_url {
                self.context.breaks = Breaks::Never;
            } else {
                self.isolate_quotes(false);
            }
        }
        self.frames.push(Frame::Link { close, saved });
    }

    fn end_link(&mut self, trail: &str) {
        self.flush_quotes();
        if self.pending_link.is_none() {
            // Only the end of a block may drop a break.
            self.settle();
        }
        self.pending_break = false;
        let Some(Frame::Link { close, saved }) = self.frames.pop() else {
            return;
        };
        self.context = saved;
        if let Some(link) = self.pending_link.take() {
            self.put(&link.without);
            if !link.without.ends_with(']') {
                self.after_url = Some(link.without.contains('('));
            }
        } else {
            self.put(close);
        }
        if close == "]]" {
            if trail.bytes().all(|c| c.is_ascii_lowercase()) {
                self.put(trail);
                self.after_link = true;
            } else {
                self.after_link = true;
                if !trail.is_empty() {
                    self.text(trail);
                }
            }
        }
    }

    fn start_image(
        &mut self,
        namespace: &str,
        target: &str,
        options: &[std::borrow::Cow<'_, str>],
    ) {
        let mut open = format!("[[{namespace}:{}", escape_target(target, false));
        for option in options {
            open.push('|');
            open.push_str(option);
        }
        self.raw(&open);
        self.pending_link = Some(PendingLink {
            with_text: "|".into(),
            // Without a caption of its own, the last parameter that is not an
            // option would become it.
            without: if options.iter().all(|o| is_image_option(o)) {
                String::new()
            } else {
                "|".into()
            },
        });
        self.push_inline("]]".into());
        self.isolate_quotes(false);
        self.context.in_image = true;
        self.context.bracketed = true;
        self.context.trimmed = false;
    }

    // ── Events ──────────────────────────────────────────────────────────────

    /// Close the innermost open construct.
    fn close(&mut self) {
        match self.frames.pop() {
            Some(Frame::Leaf {
                close,
                saved,
                wrapped,
            }) => {
                if self.line_end_closes() {
                    self.pending_ops.clear();
                    self.open_line = close.is_empty();
                }
                self.flush_quotes();
                self.pending_break = false;
                if self.context.trimmed && !self.context.preformatted {
                    self.escape_tail(b' ');
                    self.escape_tail(b'\t');
                }
                if close.is_empty() {
                    self.separator = 0;
                    self.lead = "";
                } else {
                    self.raw(&close);
                }
                self.context = saved;
                self.fresh = false;
                if wrapped {
                    self.close();
                }
            }
            Some(Frame::Element {
                name,
                last,
                compact,
            }) => {
                let own_line = match last {
                    None => false,
                    Some(Shape::Paragraph | Shape::Tag) => !compact,
                    Some(_) => true,
                };
                self.separator = usize::from(own_line);
                self.lead = "";
                self.raw(&format!("</{name}>"));
            }
            Some(Frame::Item {
                marker,
                opened,
                last,
                saved,
                ..
            }) => {
                if last.is_none() {
                    let frame = Frame::Item {
                        marker,
                        first: false,
                        opened,
                        last,
                        saved,
                    };
                    self.frames.push(frame);
                    self.open_item();
                    self.frames.pop();
                }
                self.lead = "";
                self.context = saved;
                self.term_on_line =
                    marker == b';' && matches!(last, None | Some(Shape::Paragraph | Shape::Tag));
            }
            Some(Frame::Table { wrapped, .. }) => {
                self.separator = 1;
                self.lead = "";
                self.raw("|}");
                if wrapped {
                    self.close();
                }
            }
            Some(Frame::Cell { saved, .. }) => {
                self.lead = "";
                self.context = saved;
            }
            Some(Frame::Quote(op)) => {
                self.pending_ops.push(op);
                match op {
                    Op::CloseB => self.context.bold = false,
                    _ => self.context.italic = false,
                }
            }
            Some(Frame::Inline { close, saved }) => {
                self.flush_quotes();
                // Still pending only for an image without a caption.
                if let Some(link) = self.pending_link.take() {
                    self.pending_break = false;
                    self.put(&link.without);
                }
                self.settle();
                self.put(&close);
                self.context = saved;
            }
            Some(Frame::Link { close, saved }) => {
                self.frames.push(Frame::Link { close, saved });
                self.end_link("");
            }
            Some(Frame::List { .. } | Frame::Row { .. }) | None => {}
        }
    }

    /// Write one event. The first error of the sink is kept for
    /// [`error`](Writer::error).
    pub fn write_event(&mut self, event: Event<'_>) {
        if let Event::Text(text) = event {
            self.run.push_str(&text);
            return;
        }
        self.flush_text();
        self.dispatch(event);
        let settled = !self.tail_is_text && self.pending_ops.is_empty();
        if self.frames.is_empty() || (self.out.len() >= BUFFER && settled) {
            self.drain();
        }
    }

    fn dispatch(&mut self, event: Event<'_>) {
        match event {
            Event::StartParagraph => {
                self.begin(Shape::Paragraph);
                self.start_leaf(String::new(), false, |_| {});
            }
            Event::StartHeading { level } => {
                let marks = &"======"[..usize::from(level.clamp(1, 6))];
                let wrapped = self.begin(Shape::Lines);
                self.raw(marks);
                self.put(" ");
                self.start_leaf(format!(" {marks}"), wrapped, |c| c.breaks = Breaks::Never);
            }
            Event::StartPreformatted => {
                let wrapped = self.begin(Shape::Lines);
                self.lead = " ";
                self.start_leaf(String::new(), wrapped, |c| {
                    c.preformatted = true;
                    c.trimmed = false;
                });
            }
            Event::StartBlockquote { attrs } => self.start_element("blockquote", &attrs),
            Event::StartHtmlBlock { tag } => self.start_element(&tag.name, &tag.attrs),
            Event::StartList { ordered } => self.start_list(if ordered { b'#' } else { b'*' }),
            Event::StartDefinitionList => self.start_list(b':'),
            Event::StartListItem => self.start_item(None, false),
            Event::StartDefinitionTerm => self.start_item(Some(b';'), false),
            Event::StartDefinitionDesc { same_line } => self.start_item(Some(b':'), same_line),
            Event::CodeBlock {
                tag,
                language,
                attrs,
                content,
            } => {
                let mut all = String::new();
                if let Some(l) = &language {
                    all = format!("lang=\"{}\"", attr_value(l));
                }
                if !attrs.is_empty() {
                    if !all.is_empty() {
                        all.push(' ');
                    }
                    all.push_str(&attrs);
                }
                self.verbatim(&tag, &all, &content);
            }
            Event::PreBlock { attrs, content } => {
                self.verbatim("pre", &attrs, &escape_content(&content));
            }
            Event::BlockComment { content } => self.single(Shape::Comment, &comment(&content)),
            Event::Redirect { target } => {
                self.single(Shape::Lines, &format!("#REDIRECT [[{target}]]"));
            }
            Event::RawBlock { content } => self.single(Shape::Lines, &content),
            Event::HorizontalRule { tag: None } => {
                if matches!(self.frames.last(), Some(Frame::Item { .. })) {
                    self.single(Shape::Tag, "<hr>");
                } else {
                    self.single(Shape::Lines, "----");
                }
            }
            Event::HorizontalRule { tag: Some(tag) } => {
                self.begin(Shape::Tag);
                self.open_tag(&tag.name, &tag.attrs);
            }
            Event::StartTable { attrs } => {
                let wrapped = self.begin(Shape::Table);
                let space = if attrs.is_empty() { "" } else { " " };
                self.raw(&format!("{{|{space}{attrs}"));
                self.frames.push(Frame::Table {
                    rows: 0,
                    after_caption: false,
                    wrapped,
                });
            }
            Event::StartTableCaption { attrs } => {
                if let Some(Frame::Table { after_caption, .. }) = self.frames.last_mut() {
                    *after_caption = true;
                }
                self.separator = 1;
                self.raw("|+");
                if !attrs.is_empty() {
                    self.raw(&format!(" {attrs} |"));
                }
                self.lead = " ";
                self.start_leaf(String::new(), false, |c| {
                    c.in_table = true;
                    c.breaks = Breaks::Newline;
                    c.blank_lines = true;
                });
            }
            Event::StartTableRow { marker, attrs } => self.start_row(marker, &attrs),
            Event::StartTableCell {
                is_header,
                same_line,
                attrs,
            } => self.start_cell(is_header, same_line, &attrs),

            Event::Text(text) => self.run.push_str(&text),
            Event::SoftBreak => self.soft_break(),
            Event::LineBreak { attrs } => {
                let space = if attrs.is_empty() { "" } else { " " };
                self.raw(&format!("<br{space}{attrs}/>"));
            }
            Event::StartBold { tag } => self.start_quote(tag, true),
            Event::StartItalic { tag } => self.start_quote(tag, false),
            Event::StartStrikethrough { tag }
            | Event::StartCode { tag }
            | Event::StartHtml { tag } => self.start_inline(&tag.name, &tag.attrs),
            Event::StartUnderline { attrs } => self.start_inline("u", &attrs),
            Event::StartSubscript { attrs } => self.start_inline("sub", &attrs),
            Event::StartSuperscript { attrs } => self.start_inline("sup", &attrs),
            Event::StartLink { kind, target } => self.start_link(kind, &target),
            Event::EndLink { trail } => self.end_link(&trail),
            Event::StartImage {
                namespace,
                target,
                options,
            } => self.start_image(&namespace, &target, &options),
            Event::StartFootnote { label, attrs } => {
                self.start_inline("ref", &ref_attrs(&label, &attrs));
                self.isolate_quotes(true);
                self.context.blank_lines = true;
                self.context.in_ref = true;
                self.context.in_link = false;
                self.context.in_image = false;
                self.context.bracketed = false;
                self.context.breaks = Breaks::Newline;
            }
            Event::FootnoteRef { label, attrs } => {
                let attrs = ref_attrs(&label, &attrs);
                let space = if attrs.is_empty() { "" } else { " " };
                self.raw(&format!("<ref{space}{attrs} />"));
            }
            Event::MathInline { attrs, source } => {
                self.open_tag("math", &attrs);
                self.put(&source);
                self.put("</math>");
            }
            Event::Template { content } => {
                self.flush_quotes();
                self.settle();
                self.escape_tail(b'{');
                self.put(&format!("{{{{{content}}}}}"));
            }
            Event::Nowiki { content } => {
                if content.is_empty() {
                    self.raw("<nowiki/>");
                } else {
                    self.raw(&format!("<nowiki>{}</nowiki>", escape_content(&content)));
                }
            }
            Event::MagicWord { word } => self.raw(&word),
            Event::InlineComment { content } => {
                if self.pending_break
                    && self.pending_ops.is_empty()
                    && self.context.breaks == Breaks::BeforeComment
                {
                    self.pending_break = false;
                    self.newline();
                }
                self.raw(&comment(&content));
            }
            Event::Extension { tag, content } => {
                let (name, attrs) = (&tag.name, &tag.attrs);
                match content {
                    Some(content) => {
                        self.open_tag(name, attrs);
                        self.put(&content);
                        self.put(&format!("</{name}>"));
                    }
                    None => {
                        let space = if attrs.is_empty() { "" } else { " " };
                        self.raw(&format!("<{name}{space}{attrs} />"));
                    }
                }
            }
            Event::RawInline { content } => self.raw(&content),

            Event::EndParagraph
            | Event::EndHeading
            | Event::EndPreformatted
            | Event::EndBlockquote
            | Event::EndHtmlBlock
            | Event::EndList
            | Event::EndListItem
            | Event::EndDefinitionList
            | Event::EndDefinitionTerm
            | Event::EndDefinitionDesc
            | Event::EndTable
            | Event::EndTableCaption
            | Event::EndTableRow
            | Event::EndTableCell
            | Event::EndBold
            | Event::EndItalic
            | Event::EndStrikethrough
            | Event::EndUnderline
            | Event::EndSubscript
            | Event::EndSuperscript
            | Event::EndCode
            | Event::EndHtml
            | Event::EndImage
            | Event::EndFootnote => self.close(),
        }
    }
}

// ── Escaping ────────────────────────────────────────────────────────────────

fn entity(c: u8) -> &'static str {
    match c {
        b'\t' => "&#9;",
        b'\n' => "&#10;",
        b'\r' => "&#13;",
        b' ' => "&#32;",
        b'!' => "&#33;",
        b'#' => "&#35;",
        b'&' => "&amp;",
        b'\'' => "&#39;",
        b'*' => "&#42;",
        b'-' => "&#45;",
        b':' => "&#58;",
        b';' => "&#59;",
        b'<' => "&lt;",
        b'=' => "&#61;",
        b'[' => "&#91;",
        b']' => "&#93;",
        b'_' => "&#95;",
        b'{' => "&#123;",
        b'|' => "&#124;",
        _ => "",
    }
}

fn attr_value(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn ref_attrs(label: &str, attrs: &str) -> String {
    match (label, attrs) {
        ("", attrs) => attrs.to_string(),
        (label, "") => format!("name=\"{}\"", attr_value(label)),
        (label, attrs) => format!("name=\"{}\" {attrs}", attr_value(label)),
    }
}

/// Escape the content of a tag that decodes character references but no
/// markup.
fn escape_content(s: &str) -> String {
    let src = Src::new(s.as_bytes(), 0);
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.char_indices() {
        match c {
            '&' if entity_at(src, i, s.len()).is_some() => out.push_str("&amp;"),
            '<' if src.at(i + 1) == b'/' => out.push_str("&lt;"),
            // Next to a line feed it would be part of the line ending.
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
    out
}

/// Percent-encode what would end a link target. Transclusions stay as they
/// are.
fn escape_target(s: &str, url: bool) -> String {
    let src = Src::new(s.as_bytes(), 0);
    let templates = match (s.find("{{"), s.rfind("}}")) {
        (Some(a), Some(b)) if a < b => a..b + 2,
        _ => 0..0,
    };
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.char_indices() {
        if templates.contains(&i) {
            out.push(c);
            continue;
        }
        let ends = if url {
            url_end(src, i, i + 1) == i
        } else {
            matches!(c, '[' | ']' | '{' | '}' | '<' | '>' | '|' | '\n')
        };
        if c == '&' && (entity_at(src, i, s.len()).is_some()) {
            out.push_str("&amp;");
        } else if ends {
            for b in c.encode_utf8(&mut [0; 4]).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn comment(content: &str) -> String {
    format!("<!--{}-->", content.replace("-->", "--&gt;"))
}
