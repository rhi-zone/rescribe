//! Streaming CommonMark writer.
//!
//! ```
//! use commonmark_fmt::HeadingStyle;
//! use commonmark_fmt::events::Event;
//! use commonmark_fmt::writer::Writer;
//!
//! let mut w = Writer::new(Vec::new());
//! w.write_event(Event::StartHeading { level: 1, style: HeadingStyle::Atx });
//! w.write_event(Event::Text("Hello".into()));
//! w.write_event(Event::EndHeading { level: 1 });
//! assert_eq!(w.finish().unwrap(), b"# Hello\n");
//! ```

use std::fmt::Write as _;
use std::io::Write;

use pulldown_cmark::Parser;

use crate::delimiters::Delimiters;
use crate::events::Event;
use crate::options::*;

/// Streaming CommonMark writer.
///
/// Each paragraph, heading, table row, or other leaf goes to the sink as soon as
/// it ends, so memory use is bounded by the largest leaf and the nesting depth.
pub struct Writer<W: Write> {
    sink: W,
    error: Option<std::io::Error>,
    /// The leaf being written.
    out: String,
    /// What each new line starts with inside the open containers.
    prefix: String,
    /// `prefix` has yet to be written on the current line.
    line_start: bool,
    /// A container marker was just written. The space after it is only needed
    /// if something follows on the line.
    marker_space: bool,
    root: Container,
    /// An unclosed HTML block at the top level, which must come last: it would
    /// take in link definitions written after it.
    unclosed_html: Option<String>,
    stack: Vec<Frame>,
    /// No content yet on this line of a leaf, so characters that start blocks
    /// need escaping.
    fresh_line: bool,
    /// The leaf can't contain line endings.
    single_line: bool,
    /// Where `out` ended after the last opening delimiter or cell start, next
    /// to which whitespace must be written as an entity.
    after_open: usize,
    /// Where `out` ended after the last reference in brackets, which a
    /// following `(` or `:` would turn into something else.
    after_reference: usize,
    /// The same, for shortcut references only: a following `[` matters too.
    after_shortcut: usize,
    /// The leaf comes right after a link definition.
    follows_def: bool,
    /// The last leaf written was a paragraph or link definition, which text on
    /// the next line would continue even from outside its container.
    open_paragraph: bool,
    /// If quotes have closed since, a blank line of the outermost one, which
    /// ends the paragraph without making a list around the quote loose.
    quote_line: String,
    /// The spelling of emphasis is settled when a leaf ends.
    delimiters: Delimiters,
}

/// `after_open` and its like when there is no such place.
const NOWHERE: usize = usize::MAX;

struct Container {
    kind: ContainerKind,
    /// Length of the enclosing container's prefix.
    outer_prefix: usize,
    tight: bool,
    /// The last block written in this container.
    previous: Previous,
}

#[derive(Clone, Copy, PartialEq)]
enum ContainerKind {
    Root,
    Blockquote,
    Item {
        bullet: Option<char>,
        task: bool,
    },
    /// A footnote definition or a definition list's definition.
    #[cfg(any(feature = "footnotes", feature = "definition-lists"))]
    Definition,
}

#[derive(Clone, Copy, PartialEq)]
enum Previous {
    Nothing,
    Paragraph,
    List(ListKind),
    Blockquote,
    /// Indented code after this would become part of it.
    IndentedCode,
    /// Indented code after this would become part of it.
    #[cfg(any(feature = "footnotes", feature = "definition-lists"))]
    Definition,
    LinkDef,
    Other,
}

/// How a block starts, as to what comes before it.
#[derive(Clone, Copy, PartialEq)]
enum Opening {
    /// With something that ends an open paragraph.
    Interrupting,
    /// With what would be text in an open paragraph.
    Text,
    /// The same, and would be text after a link definition too.
    TextAfterDef,
}

enum Frame {
    Container(Container),
    List {
        kind: ListKind,
        tight: bool,
        items: u64,
        /// If a paragraph is on the line before, which an empty item would become
        /// part of, the blank line that prevents it.
        separator: Option<String>,
    },
    #[cfg(feature = "definition-lists")]
    DefinitionList {
        tight: bool,
        has_items: bool,
    },
    #[cfg(feature = "tables")]
    Table(Vec<ColumnAlignment>),
    /// A block with inline content, which begins at `mark` in `out`.
    Leaf {
        kind: LeafKind,
        mark: usize,
    },
    Span(&'static str),
    Link {
        url: String,
        title: Option<String>,
        kind: LinkKind,
        /// Where the text begins, after the opening bracket.
        mark: usize,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum LeafKind {
    Paragraph,
    /// Opened by inline content directly in a container.
    ImplicitParagraph,
    AtxHeading,
    /// The underline character.
    SetextHeading(&'static str),
    #[cfg(feature = "definition-lists")]
    Term,
    #[cfg(feature = "tables")]
    Cell,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Self::with_capacity(sink, 1024)
    }

    /// Like [`Writer::new`], with room for a leaf of `capacity` bytes.
    pub fn with_capacity(sink: W, capacity: usize) -> Self {
        Writer {
            sink,
            error: None,
            out: String::with_capacity(capacity),
            prefix: String::new(),
            line_start: true,
            marker_space: false,
            root: Container {
                kind: ContainerKind::Root,
                outer_prefix: 0,
                tight: false,
                previous: Previous::Nothing,
            },
            unclosed_html: None,
            stack: Vec::new(),
            fresh_line: false,
            single_line: false,
            after_open: NOWHERE,
            after_reference: NOWHERE,
            after_shortcut: NOWHERE,
            follows_def: false,
            open_paragraph: false,
            quote_line: String::new(),
            delimiters: Delimiters::default(),
        }
    }

    /// Flush and return the sink, or the first error it gave.
    pub fn finish(mut self) -> std::io::Result<W> {
        self.end_implicit_paragraph();
        self.write_unclosed_html();
        self.flush();
        match self.error {
            Some(error) => Err(error),
            None => Ok(self.sink),
        }
    }

    // ── Output ───────────────────────────────────────────────────────────────

    fn flush(&mut self) {
        if self.error.is_none() {
            self.error = self.sink.write_all(self.out.as_bytes()).err();
        }
        self.out.clear();
        self.forget_places();
    }

    /// Drop what is known about places in `out`, after shortening it.
    fn forget_places(&mut self) {
        self.after_open = NOWHERE;
        self.after_reference = NOWHERE;
        self.after_shortcut = NOWHERE;
        self.delimiters.clear();
    }

    fn begin_line(&mut self) {
        if self.line_start {
            self.out.push_str(&self.prefix);
            self.line_start = false;
        }
        if self.marker_space {
            self.out.push(' ');
            self.marker_space = false;
        }
    }

    /// Write text without line endings.
    fn put(&mut self, text: &str) {
        if !text.is_empty() {
            self.begin_line();
            self.out.push_str(text);
        }
    }

    /// End the line, or write a blank one if nothing is on it.
    fn newline(&mut self) {
        if self.line_start {
            self.out.push_str(self.prefix.trim_end());
        } else if self.marker_space {
            self.split_bullets();
        }
        self.marker_space = false;
        self.out.push('\n');
        self.line_start = true;
    }

    /// Three nested bullets with nothing after them are a thematic break. Put at
    /// most two on a line.
    fn split_bullets(&mut self) {
        let Some(bullet @ ('-' | '*')) = self.out.chars().next_back() else {
            return;
        };
        let line = self.out.rfind('\n').map_or(0, |at| at + 1);
        let others = self.out[line..].trim_end_matches([bullet, ' ']).len();
        let run = &self.out[line + others..];
        let start = self.out.len() - run.trim_start().len();
        let count = run.matches(bullet).count();
        if count < 3 {
            return;
        }
        self.out.truncate(start);
        for i in 0..count {
            if i > 0 && i % 2 == 0 {
                // Each of these items indents by two.
                let indent = self.prefix.len() - 2 * (count - i);
                self.out.push('\n');
                self.out.push_str(&self.prefix[..indent]);
            } else if i > 0 {
                self.out.push(' ');
            }
            self.out.push(bullet);
        }
    }

    /// Write lines verbatim, each after `indent`.
    fn put_lines(&mut self, text: &str, indent: &str) {
        for line in text.lines() {
            if !line.is_empty() {
                self.put(indent);
                self.put(line);
            }
            self.newline();
        }
    }

    // ── Blocks ───────────────────────────────────────────────────────────────

    fn container(&mut self) -> &mut Container {
        match self.stack.last_mut() {
            Some(Frame::Container(container)) => container,
            _ => &mut self.root,
        }
    }

    /// Separate a new block from the one before it, which is returned.
    fn open_block(&mut self, block: Previous, opening: Opening) -> Previous {
        self.end_implicit_paragraph();
        let container = self.container();
        let (kind, tight) = (container.kind, container.tight);
        let previous = std::mem::replace(&mut container.previous, block);
        let joins_paragraph =
            std::mem::take(&mut self.open_paragraph) && opening != Opening::Interrupting;
        let quote_line = std::mem::take(&mut self.quote_line);
        let blank = match (previous, block) {
            // Only a paragraph can share a line with a checkbox.
            (Previous::Nothing, b) => {
                matches!(kind, ContainerKind::Item { task: true, .. }) && b != Previous::Paragraph
            }
            // It may be the only sign that the list is loose.
            (Previous::LinkDef, Previous::LinkDef) => {
                !tight && matches!(kind, ContainerKind::Item { .. })
            }
            _ if !tight => true,
            _ if joins_paragraph && !quote_line.is_empty() => {
                self.out.push_str(&quote_line);
                self.line_start = false;
                true
            }
            // A loose list is better than merged blocks.
            (Previous::Blockquote, Previous::Blockquote) => true,
            (Previous::LinkDef, _) => opening == Opening::TextAfterDef,
            _ => joins_paragraph,
        };
        if blank {
            self.newline();
        }
        self.follows_def = previous == Previous::LinkDef;
        previous
    }

    fn open_container(&mut self, kind: ContainerKind, tight: bool, indent: &str) {
        self.marker_space = true;
        self.stack.push(Frame::Container(Container {
            kind,
            outer_prefix: self.prefix.len(),
            tight,
            previous: Previous::Nothing,
        }));
        self.prefix.push_str(indent);
    }

    fn close_container(&mut self) {
        self.end_implicit_paragraph();
        if let Some(Frame::Container(container)) = self.stack.pop() {
            if container.previous == Previous::Nothing {
                self.newline();
                self.open_paragraph = false;
                if let Some(Frame::List {
                    items: 1,
                    separator: Some(separator),
                    ..
                }) = self.stack.last()
                {
                    let blank = if separator.is_empty() {
                        self.prefix[..container.outer_prefix].trim_end()
                    } else {
                        separator
                    };
                    self.out.insert_str(0, &format!("{blank}\n"));
                }
            }
            if container.kind == ContainerKind::Blockquote && self.open_paragraph {
                let quote = self.prefix.trim_end();
                if self.quote_line.is_empty() {
                    self.quote_line.push_str(quote);
                } else {
                    self.quote_line.truncate(quote.len());
                }
            }
            self.prefix.truncate(container.outer_prefix);
            self.flush();
        }
    }

    fn open_leaf(&mut self, kind: LeafKind) {
        self.begin_line();
        self.forget_places();
        let mark = self.out.len();
        self.stack.push(Frame::Leaf { kind, mark });
        self.single_line = match kind {
            LeafKind::AtxHeading => true,
            #[cfg(feature = "tables")]
            LeafKind::Cell => true,
            _ => false,
        };
        self.fresh_line = !self.single_line;
        self.after_open = mark;
    }

    fn close_leaf(&mut self) {
        let Some(Frame::Leaf { kind, mark }) = self.stack.pop() else {
            return;
        };
        self.open_paragraph = matches!(kind, LeafKind::Paragraph | LeafKind::ImplicitParagraph);
        self.quote_line.clear();
        if self.out.len() > mark {
            self.protect_trailing_space();
            if let Some(text) = self.delimiters.settle(&self.out, mark) {
                self.out.truncate(mark);
                self.out.push_str(&text);
            }
        } else if kind == LeafKind::AtxHeading {
            self.out.pop();
        }
        match kind {
            LeafKind::AtxHeading => {
                // A last word of hashes would be taken for a closing sequence.
                let text = self.out.get(mark..).unwrap_or_default();
                let word = text.trim_end_matches('#');
                if word.len() < text.len() && (word.is_empty() || word.ends_with([' ', '\t'])) {
                    self.out.insert(self.out.len() - 1, '\\');
                }
            }
            LeafKind::SetextHeading(underline) => {
                self.newline();
                self.put(underline);
            }
            #[cfg(feature = "tables")]
            LeafKind::Cell => {
                // The row is split at pipes before anything else is parsed.
                if self.out[mark..].contains('|') {
                    let cell = self.out.split_off(mark);
                    self.out.push_str(&cell.replace('|', "\\|"));
                }
                self.out.push_str(" |");
                return;
            }
            _ => {}
        }
        self.newline();
        self.flush();
    }

    fn end_implicit_paragraph(&mut self) {
        if matches!(
            self.stack.last(),
            Some(Frame::Leaf {
                kind: LeafKind::ImplicitParagraph,
                ..
            })
        ) {
            self.close_leaf();
        }
    }

    fn code_block(&mut self, info: Option<&str>, content: &str, style: CodeBlockStyle) {
        self.end_implicit_paragraph();
        let container = self.container();
        let (previous, tight) = (container.previous, container.tight);
        let absorbed = match previous {
            Previous::List(_) | Previous::IndentedCode => true,
            Previous::Paragraph | Previous::LinkDef => tight,
            #[cfg(any(feature = "footnotes", feature = "definition-lists"))]
            Previous::Definition => true,
            _ => false,
        };
        // Blank lines at either end would not be part of indented code.
        let edges_filled = |mut lines: std::str::Lines<'_>| {
            let filled = |line: Option<&str>| line.is_some_and(|l| !l.trim().is_empty());
            filled(lines.clone().next()) && filled(lines.next_back())
        };
        if style == CodeBlockStyle::Indented
            && info.is_none()
            && !absorbed
            && edges_filled(content.lines())
        {
            self.open_block(Previous::IndentedCode, Opening::TextAfterDef);
            #[cfg(any(feature = "footnotes", feature = "definition-lists"))]
            if previous == Previous::Nothing && self.container().kind == ContainerKind::Definition {
                self.newline();
            }
            self.put_lines(content, "    ");
            return self.flush();
        }

        self.open_block(Previous::Other, Opening::Interrupting);
        let info = info.unwrap_or_default();
        let fence_char = if style == CodeBlockStyle::Tildes || info.contains('`') {
            '~'
        } else {
            '`'
        };
        let fence = fence_char
            .to_string()
            .repeat(3.max(longest_run(content, fence_char) + 1));
        self.put(&fence);
        let mut escaped = String::new();
        if info.starts_with(fence_char) {
            escaped.push('\\');
        }
        escape_literal(info, "", &mut escaped);
        self.put(&escaped);
        self.newline();
        self.put_lines(content, "");
        self.put(&fence);
        self.newline();
        self.flush();
    }

    fn write_unclosed_html(&mut self) {
        if let Some(html) = self.unclosed_html.take() {
            self.html_block(&html);
        }
    }

    fn html_block(&mut self, content: &str) {
        let opening = if html_kind(content).is_some() {
            Opening::Interrupting
        } else {
            Opening::TextAfterDef
        };
        let previous = self.open_block(Previous::Other, opening);
        // An item's content starts where its first line does, so indented HTML
        // has to go on the line after the marker.
        if previous == Previous::Nothing
            && !self.line_start
            && content.starts_with(' ')
            && self.container().kind != ContainerKind::Blockquote
        {
            self.newline();
        }
        self.put_lines(content, "");
        self.flush();
    }

    fn start_list(&mut self, kind: ListKind, tight: bool) {
        // Next to a list of the same kind, it would continue that list.
        self.end_implicit_paragraph();
        let container = self.container();
        let could_join = container.tight && container.previous != Previous::Nothing;
        let mut separator = None;
        let opening = if !(could_join && self.open_paragraph) {
            Opening::Interrupting
        } else if matches!(kind, ListKind::Ordered { start, .. } if start != 1) {
            // Only a list that starts at one can interrupt a paragraph.
            Opening::TextAfterDef
        } else {
            separator = Some(std::mem::take(&mut self.quote_line));
            Opening::Interrupting
        };
        let previous = self.open_block(Previous::List(kind), opening);
        let kind = match (previous, kind) {
            (
                Previous::List(ListKind::Unordered { marker: before }),
                ListKind::Unordered { marker },
            ) if before == marker => ListKind::Unordered {
                marker: if marker == '*' { '-' } else { '*' },
            },
            (
                Previous::List(ListKind::Ordered { marker: before, .. }),
                ListKind::Ordered { marker, start },
            ) if before == marker => ListKind::Ordered {
                start,
                marker: match marker {
                    OrderedMarker::Period => OrderedMarker::Paren,
                    OrderedMarker::Paren => OrderedMarker::Period,
                },
            },
            (_, kind) => kind,
        };
        self.container().previous = Previous::List(kind);
        self.stack.push(Frame::List {
            kind,
            tight,
            items: 0,
            separator,
        });
    }

    fn start_item(&mut self, number: Option<ItemNumber>, checked: Option<bool>) {
        let Some(Frame::List {
            kind, tight, items, ..
        }) = self.stack.last_mut()
        else {
            return;
        };
        let (kind, tight, index) = (*kind, *tight, *items);
        *items += 1;
        if index > 0 && !tight {
            self.newline();
        }
        let (marker, bullet) = match kind {
            ListKind::Unordered { marker } => {
                let bullet = match marker {
                    '*' | '+' => marker,
                    _ => '-',
                };
                (bullet.to_string(), Some(bullet))
            }
            ListKind::Ordered { start, marker } => {
                let counted = start.saturating_add(index);
                let value = number.filter(|_| index > 0).map_or(counted, |n| n.value);
                // Longer numbers don't start list items.
                let value = value.min(999_999_999);
                let digits = number.map_or(1, |n| n.digits.min(9)).into();
                let punctuation = match marker {
                    OrderedMarker::Period => '.',
                    OrderedMarker::Paren => ')',
                };
                (format!("{value:0digits$}{punctuation}"), None)
            }
        };
        self.put(&marker);
        let kind = ContainerKind::Item {
            bullet,
            task: checked.is_some(),
        };
        self.open_container(kind, tight, &" ".repeat(marker.len() + 1));
        if let Some(checked) = checked {
            self.put(if checked { "[x]" } else { "[ ]" });
            self.marker_space = true;
        }
    }

    fn thematic_break(&mut self, mut marker: ThematicBreakMarker) {
        let previous = self.open_block(Previous::Other, Opening::Interrupting);
        let container = self.container();
        let is_underline = previous == Previous::Paragraph && container.tight;
        // `- ---` is one long thematic break.
        let bullet = match container.kind {
            ContainerKind::Item { bullet, .. } if previous == Previous::Nothing => bullet,
            _ => None,
        };
        if match marker {
            ThematicBreakMarker::Hyphen => is_underline || bullet == Some('-'),
            ThematicBreakMarker::Asterisk => bullet == Some('*'),
            ThematicBreakMarker::Underscore => false,
        } {
            marker = ThematicBreakMarker::Underscore;
        }
        self.put(match marker {
            ThematicBreakMarker::Hyphen => "---",
            ThematicBreakMarker::Asterisk => "***",
            ThematicBreakMarker::Underscore => "___",
        });
        self.newline();
        self.flush();
    }

    // ── Inlines ──────────────────────────────────────────────────────────────

    /// Prepare for inline content. Returns whether it is the first on a line after
    /// a link definition.
    fn open_inline(&mut self) -> bool {
        if matches!(self.stack.last(), None | Some(Frame::Container(_))) {
            self.open_block(Previous::Paragraph, Opening::Text);
            self.open_leaf(LeafKind::ImplicitParagraph);
        }
        self.fresh_line = false;
        std::mem::take(&mut self.follows_def)
    }

    fn start_span(&mut self, delimiter: &'static str) {
        self.open_inline();
        self.begin_line();
        self.delimiters.open(self.out.len(), delimiter);
        self.put(delimiter);
        self.after_open = self.out.len();
        self.stack.push(Frame::Span(delimiter));
    }

    fn end_span(&mut self) {
        let Some(Frame::Span(delimiter)) = self.stack.pop() else {
            return;
        };
        self.protect_trailing_space();
        self.begin_line();
        self.delimiters.close(self.out.len(), delimiter);
        self.put(delimiter);
    }

    /// Whitespace before a line ending is dropped, and whitespace before a
    /// closing delimiter stops it from closing.
    fn protect_trailing_space(&mut self) {
        if let Some(c) = self.out.chars().next_back()
            && c.is_whitespace()
            && c != '\n'
        {
            self.out.pop();
            push_entity(&mut self.out, c);
        }
    }

    fn text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(Frame::Link {
            kind: LinkKind::Autolink,
            ..
        }) = self.stack.last()
        {
            return self.put(text);
        }
        let fresh =
            self.fresh_line || matches!(self.stack.last(), None | Some(Frame::Container(_)));
        let follows_def = self.open_inline();
        let at_edge = fresh || self.after_open == self.out.len();
        let after_reference = self.after_reference == self.out.len();
        self.begin_line();

        for (i, c) in text.char_indices() {
            let next = text[i + c.len_utf8()..].chars().next();
            let before_word = next.is_some_and(char::is_alphanumeric);
            let first = i == 0;
            let escape = match c {
                '\n' | '\r' => {
                    push_entity(&mut self.out, c);
                    continue;
                }
                _ if first && at_edge && c.is_whitespace() => {
                    push_entity(&mut self.out, c);
                    continue;
                }
                '\\' | '*' | '_' | '`' | '[' | ']' | '~' | '<' => true,
                '$' => cfg!(feature = "math"),
                '&' => starts_entity(&text[i..]),
                '(' => first && (after_reference || follows_def),
                // This would be the definition's title.
                '"' | '\'' => first && follows_def,
                '>' => first && fresh,
                '#' | '-' | '+' | '=' => first && fresh && !before_word,
                // Table delimiter rows and definitions.
                '|' => first && fresh && cfg!(feature = "tables"),
                ':' => {
                    first
                        && (after_reference
                            || fresh && cfg!(any(feature = "tables", feature = "definition-lists")))
                }
                '.' | ')' => {
                    fresh
                        && (1..=9).contains(&i)
                        && !before_word
                        && text[..i].bytes().all(|b| b.is_ascii_digit())
                }
                _ => false,
            };
            if escape {
                self.out.push('\\');
            }
            self.out.push(c);
        }
    }

    /// Drop the blank line between a link definition and the leaf just opened.
    /// A line of only a tag starts an HTML block, except right after a
    /// definition.
    fn join_definition(&mut self) {
        if let Some(Frame::Leaf { mark, .. }) = self.stack.last_mut()
            && let Some(blank) = self.out[..*mark].find('\n').map(|at| at + 1)
        {
            self.out.drain(..blank);
            *mark -= blank;
        }
    }

    /// Write verbatim source that may span lines.
    fn raw_inline(&mut self, source: &str) {
        for (i, line) in source.split('\n').enumerate() {
            if i > 0 {
                if self.single_line {
                    self.put(" ");
                } else {
                    self.newline();
                }
            }
            self.put(line);
        }
    }

    fn code(&mut self, content: &str) {
        self.open_inline();
        let mut runs: Vec<usize> = content
            .split(|c| c != '`')
            .map(str::len)
            .filter(|&n| n > 0)
            .collect();
        runs.sort_unstable();
        runs.dedup();
        let length = runs
            .iter()
            .zip(1..)
            .find(|&(&run, n)| run != n)
            .map_or(runs.len() + 1, |(_, n)| n);
        let fence = "`".repeat(length);
        // One space is stripped from each end if both have one and there is
        // anything else.
        let pad = content.starts_with('`')
            || content.ends_with('`')
            || content.is_empty()
            || (content.starts_with(' ')
                && content.ends_with(' ')
                && !content.trim_matches(' ').is_empty());
        self.put(&fence);
        if pad {
            self.put(" ");
        }
        self.put(&content.replace('\n', " "));
        if pad {
            self.put(" ");
        }
        self.put(&fence);
    }

    fn soft_break(&mut self) {
        let fresh = self.fresh_line;
        self.open_inline();
        if self.single_line {
            return self.put(" ");
        }
        if !fresh {
            self.protect_trailing_space();
        }
        self.newline();
        self.fresh_line = true;
    }

    fn hard_break(&mut self, style: HardBreakStyle) {
        let fresh = self.fresh_line;
        self.open_inline();
        if self.single_line {
            return self.put(" ");
        }
        // Spaces alone on a line would make it blank.
        if style == HardBreakStyle::Backslash || fresh {
            self.put("\\");
        } else {
            self.protect_trailing_space();
            self.put("  ");
        }
        self.newline();
        self.fresh_line = true;
    }

    fn start_link(&mut self, bracket: &str, url: String, title: Option<String>, kind: LinkKind) {
        let bracket = if kind == LinkKind::Autolink {
            "<"
        } else {
            bracket
        };
        self.open_inline();
        if bracket == "[" {
            if self.after_shortcut == self.out.len() {
                // Or that reference would take this for its label.
                self.put("[]");
            }
            self.escape_exclamation_mark();
        }
        self.put(bracket);
        self.delimiters.start_link();
        self.stack.push(Frame::Link {
            url,
            title,
            kind,
            mark: self.out.len(),
        });
    }

    /// Keep a bracket after `!` from starting an image.
    fn escape_exclamation_mark(&mut self) {
        if self.out.ends_with('!') {
            self.out.pop();
            self.out.push_str("\\!");
        }
    }

    fn end_link(&mut self) {
        let Some(Frame::Link {
            url,
            title,
            kind,
            mark,
        }) = self.stack.pop()
        else {
            return;
        };
        match kind {
            LinkKind::Autolink => {
                let text = &self.out[mark..];
                let is_target = text == url || url.strip_prefix("mailto:") == Some(text);
                if is_target && !text.contains([' ', '<', '>']) {
                    self.delimiters.end_link();
                    return self.put(">");
                }
                let text = self.out.split_off(mark);
                self.out.pop();
                self.out.push('[');
                self.text(&text);
            }
            LinkKind::Full { label } => {
                self.put("][");
                self.put(&label);
                self.put("]");
                self.delimiters.end_link();
                self.after_reference = self.out.len();
                return;
            }
            LinkKind::Collapsed { ref label } | LinkKind::Shortcut { ref label } => {
                // The text is the label, but escaping may have changed how it is
                // written, and labels are compared as written.
                let settled = self.delimiters.settle_link(&self.out, mark);
                let mut written = settled.as_deref().unwrap_or(&self.out[mark..]);
                let joined;
                if !self.prefix.is_empty() {
                    joined = written.replace(&format!("\n{}", self.prefix), "\n");
                    written = &joined;
                }
                let is_label = written
                    .split_ascii_whitespace()
                    .eq(label.split_ascii_whitespace());
                if is_label || is_read_the_same(written, label) {
                    self.delimiters.drop_link();
                    if !is_label || settled.is_some() {
                        self.out.truncate(mark);
                        self.put(label);
                    }
                } else {
                    self.put("][");
                    self.put(label);
                    self.put("]");
                    self.delimiters.end_link();
                    self.after_reference = self.out.len();
                    return;
                }
                self.put("]");
                if matches!(kind, LinkKind::Collapsed { .. }) {
                    self.put("[]");
                } else {
                    self.after_shortcut = self.out.len();
                }
                self.after_reference = self.out.len();
                return;
            }
            LinkKind::Inline => {}
        }
        self.put("](");
        if !url.is_empty() || title.is_some() {
            self.destination(&url, title.as_deref());
        }
        self.put(")");
        self.delimiters.end_link();
    }

    fn destination(&mut self, url: &str, title: Option<&str>) {
        let mut out = String::new();
        let bracketed = url.is_empty()
            || url.starts_with('<')
            || url.contains(|c: char| c == ' ' || c.is_ascii_control());
        if bracketed {
            out.push('<');
            escape_literal(url, "<>", &mut out);
            out.push('>');
        } else if parentheses_match(url) {
            escape_literal(url, "<", &mut out);
        } else {
            escape_literal(url, "<()", &mut out);
        }
        if let Some(title) = title {
            out.push_str(" \"");
            escape_literal(title, "\"<", &mut out);
            out.push('"');
        }
        self.put(&out);
    }

    #[cfg(feature = "footnotes")]
    fn footnote_reference(&mut self, label: &str) {
        self.open_inline();
        self.escape_exclamation_mark();
        self.put("[^");
        self.put(label);
        self.put("]");
        self.after_reference = self.out.len();
    }

    /// Feed one event to the writer.
    pub fn write_event(&mut self, event: Event<'_>) {
        if !matches!(event, Event::LinkDef { .. }) {
            self.write_unclosed_html();
        }
        match event {
            Event::StartDocument | Event::EndDocument => {}
            Event::StartParagraph => {
                self.open_block(Previous::Paragraph, Opening::Text);
                self.open_leaf(LeafKind::Paragraph);
            }
            Event::StartHeading { level, style } => {
                let underline = match (style, level) {
                    (HeadingStyle::Setext, 1) => Some("==="),
                    (HeadingStyle::Setext, 2) => Some("---"),
                    _ => None,
                };
                match underline {
                    Some(underline) => {
                        self.open_block(Previous::Other, Opening::Text);
                        self.open_leaf(LeafKind::SetextHeading(underline));
                    }
                    None => {
                        self.open_block(Previous::Other, Opening::Interrupting);
                        self.put(&"#".repeat(level.clamp(1, 6).into()));
                        self.marker_space = true;
                        self.open_leaf(LeafKind::AtxHeading);
                    }
                }
            }
            Event::EndParagraph | Event::EndHeading { .. } => self.close_leaf(),
            Event::StartBlockquote => {
                self.open_block(Previous::Blockquote, Opening::Interrupting);
                self.put(">");
                self.open_container(ContainerKind::Blockquote, false, "> ");
            }
            Event::EndBlockquote | Event::EndItem => self.close_container(),
            Event::StartList { kind, tight } => self.start_list(kind, tight),
            Event::EndList => {
                self.stack.pop_if(|f| matches!(f, Frame::List { .. }));
            }
            #[cfg(feature = "task-lists")]
            Event::StartItem { number, checked } => self.start_item(number, checked),
            #[cfg(not(feature = "task-lists"))]
            Event::StartItem { number } => self.start_item(number, None),
            Event::CodeBlock {
                language,
                content,
                style,
            } => self.code_block(language.as_deref(), &content, style),
            Event::HtmlBlock(content) => {
                self.end_implicit_paragraph();
                if self.stack.is_empty() && is_unclosed_html(&content) {
                    self.unclosed_html = Some(content.into_owned());
                } else {
                    self.html_block(&content);
                }
            }
            Event::ThematicBreak { marker } => self.thematic_break(marker),
            #[cfg(feature = "frontmatter")]
            Event::FrontMatter { kind, content } => {
                let delimiter = match kind {
                    FrontMatterKind::Yaml => "---",
                    FrontMatterKind::Toml => "+++",
                };
                self.open_block(Previous::Other, Opening::Interrupting);
                self.put(delimiter);
                self.newline();
                self.put_lines(&content, "");
                self.put(delimiter);
                self.newline();
                self.flush();
            }
            Event::LinkDef { label, url, title } => {
                self.open_block(Previous::LinkDef, Opening::Text);
                self.put("[");
                self.put(&label);
                self.put("]: ");
                self.destination(&url, title.as_deref());
                self.newline();
                self.flush();
                self.open_paragraph = true;
            }

            #[cfg(feature = "footnotes")]
            Event::StartFootnoteDefinition { label } => {
                self.open_block(Previous::Definition, Opening::Interrupting);
                self.put("[^");
                self.put(&label);
                self.put("]:");
                self.open_container(ContainerKind::Definition, false, "    ");
            }
            #[cfg(feature = "footnotes")]
            Event::EndFootnoteDefinition => self.close_container(),
            #[cfg(feature = "footnotes")]
            Event::FootnoteReference { label } => self.footnote_reference(&label),

            #[cfg(feature = "definition-lists")]
            Event::StartDefinitionList { tight } => {
                self.open_block(Previous::Definition, Opening::Text);
                self.stack.push(Frame::DefinitionList {
                    tight,
                    has_items: false,
                });
            }
            #[cfg(feature = "definition-lists")]
            Event::EndDefinitionList => {
                self.stack
                    .pop_if(|f| matches!(f, Frame::DefinitionList { .. }));
            }
            #[cfg(feature = "definition-lists")]
            Event::StartDefinitionListTitle => {
                if let Some(Frame::DefinitionList { has_items, .. }) = self.stack.last_mut()
                    && std::mem::replace(has_items, true)
                {
                    self.newline();
                }
                self.open_leaf(LeafKind::Term);
            }
            #[cfg(feature = "definition-lists")]
            Event::EndDefinitionListTitle => self.close_leaf(),
            #[cfg(feature = "definition-lists")]
            Event::StartDefinitionListDefinition => {
                let tight = match self.stack.last() {
                    Some(Frame::DefinitionList { tight, .. }) => *tight,
                    _ => true,
                };
                if !tight {
                    self.newline();
                }
                // The marker's width sets the indentation, even if the content
                // starts on the next line.
                self.put(":   ");
                self.open_container(ContainerKind::Definition, tight, "    ");
                self.marker_space = false;
            }
            #[cfg(feature = "definition-lists")]
            Event::EndDefinitionListDefinition => self.close_container(),

            #[cfg(feature = "tables")]
            Event::StartTable { alignments } => {
                self.open_block(Previous::Other, Opening::Interrupting);
                self.stack.push(Frame::Table(alignments));
            }
            #[cfg(feature = "tables")]
            Event::EndTable => {
                self.stack.pop_if(|f| matches!(f, Frame::Table(_)));
            }
            #[cfg(feature = "tables")]
            Event::StartTableHead => {}
            #[cfg(feature = "tables")]
            Event::EndTableHead => {
                if let Some(Frame::Table(alignments)) = self.stack.last() {
                    let mut row = String::from("|");
                    for alignment in alignments {
                        row.push_str(match alignment {
                            ColumnAlignment::None => " --- |",
                            ColumnAlignment::Left => " :-- |",
                            ColumnAlignment::Center => " :-: |",
                            ColumnAlignment::Right => " --: |",
                        });
                    }
                    self.put(&row);
                    self.newline();
                    self.flush();
                }
            }
            #[cfg(feature = "tables")]
            Event::StartTableRow => self.put("|"),
            #[cfg(feature = "tables")]
            Event::EndTableRow => {
                self.newline();
                self.flush();
            }
            #[cfg(feature = "tables")]
            Event::StartTableCell => {
                self.put(" ");
                self.open_leaf(LeafKind::Cell);
            }
            #[cfg(feature = "tables")]
            Event::EndTableCell => self.close_leaf(),

            Event::StartEmphasis { marker } => self.start_span(match marker {
                EmphasisMarker::Asterisk => "*",
                EmphasisMarker::Underscore => "_",
            }),
            Event::StartStrong { marker } => self.start_span(match marker {
                EmphasisMarker::Asterisk => "**",
                EmphasisMarker::Underscore => "__",
            }),
            #[cfg(feature = "strikethrough")]
            Event::StartStrikethrough { marker } => self.start_span(match marker {
                StrikethroughMarker::Single => "~",
                StrikethroughMarker::Double => "~~",
            }),
            Event::EndEmphasis | Event::EndStrong => self.end_span(),
            #[cfg(feature = "strikethrough")]
            Event::EndStrikethrough => self.end_span(),
            Event::StartLink { url, title, kind } => self.start_link(
                "[",
                url.into_owned(),
                title.map(|t| t.into_owned()),
                kind.map(|l| l.into_owned()),
            ),
            Event::StartImage { url, title, kind } => self.start_link(
                "![",
                url.into_owned(),
                title.map(|t| t.into_owned()),
                kind.map(|l| l.into_owned()),
            ),
            Event::EndLink | Event::EndImage => self.end_link(),

            Event::Text(text) => self.text(&text),
            Event::Code(content) => self.code(&content),
            Event::HtmlInline(html) => {
                if self.open_inline() && !self.single_line {
                    self.join_definition();
                }
                self.raw_inline(&html);
            }
            Event::SoftBreak => self.soft_break(),
            Event::HardBreak { style } => self.hard_break(style),
            #[cfg(feature = "math")]
            Event::InlineMath(source) => {
                self.open_inline();
                self.put("$");
                self.raw_inline(&source);
                self.put("$");
            }
            #[cfg(feature = "math")]
            Event::DisplayMath(source) => {
                self.open_inline();
                self.put("$$");
                self.raw_inline(&source);
                self.put("$$");
            }
        }
    }
}

// ── Escaping ─────────────────────────────────────────────────────────────────

pub(crate) fn push_entity(out: &mut String, c: char) {
    // Writing to a String doesn't fail.
    let _ = write!(out, "&#{};", u32::from(c));
}

/// Whether text starting with `&` could be read as an entity.
fn starts_entity(text: &str) -> bool {
    let name = &text[1..];
    let name = name.strip_prefix('#').unwrap_or(name);
    let rest = name.trim_start_matches(|c: char| c.is_ascii_alphanumeric());
    rest.len() < name.len() && rest.starts_with(';')
}

/// Escape an info string, destination, or title, where only escapes, entities
/// and `special` characters mean anything. Backticks (and dollar signs) are
/// escaped because code spans (and math) bind tighter than links.
fn escape_literal(text: &str, special: &str, out: &mut String) {
    for (i, c) in text.char_indices() {
        if c.is_ascii_control() {
            push_entity(out, c);
            continue;
        }
        if matches!(c, '\\' | '`')
            || (c == '$' && cfg!(feature = "math"))
            || (c == '&' && starts_entity(&text[i..]))
            || special.contains(c)
        {
            out.push('\\');
        }
        out.push(c);
    }
}

/// Whether a destination's parentheses can stay unescaped. Parsers limit how
/// deep they may nest, to 32 in pulldown-cmark and cmark.
fn parentheses_match(url: &str) -> bool {
    let mut depth = 0;
    for b in url.bytes() {
        match b {
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        if !(0..32).contains(&depth) {
            return false;
        }
    }
    depth == 0
}

/// Whether an HTML block only ends with its container, for want of the closing
/// text its kind needs.
fn is_unclosed_html(content: &str) -> bool {
    matches!(html_kind(content), Some(Some(closing)) if !content.contains(closing))
}

/// What ends an HTML block of a kind that can interrupt a paragraph: some text,
/// or for `Some(None)`, a blank line. The remaining kind, a line of only a tag,
/// gives `None`.
fn html_kind(content: &str) -> Option<Option<&'static str>> {
    let tag = content.trim_start().strip_prefix('<')?;
    if tag.starts_with("!--") {
        return Some(Some("-->"));
    } else if tag.starts_with('?') {
        return Some(Some("?>"));
    } else if tag.starts_with("![CDATA[") {
        return Some(Some("]]>"));
    } else if tag.starts_with('!') {
        return Some(Some(">"));
    }
    let name = tag.strip_prefix('/').unwrap_or(tag);
    let length = name.bytes().take_while(u8::is_ascii_alphanumeric).count();
    let (name, rest) = name.split_at(length);
    if !(rest.is_empty()
        || rest.starts_with(['>', ' ', '\t', '\r', '\n'])
        || rest.starts_with("/>"))
    {
        return None;
    }
    let name = name.to_ascii_lowercase();
    match name.as_str() {
        "pre" | "style" | "script" | "textarea" if tag.starts_with('/') => None,
        "pre" => Some(Some("</pre>")),
        "style" => Some(Some("</style>")),
        "script" => Some(Some("</script>")),
        "textarea" => Some(Some("</textarea>")),
        _ => BLOCK_TAGS.contains(&name.as_str()).then_some(None),
    }
}

/// From the spec's section on HTML blocks, start condition 6.
#[rustfmt::skip]
const BLOCK_TAGS: [&str; 62] = [
    "address", "article", "aside", "base", "basefont", "blockquote", "body", "caption", "center",
    "col", "colgroup", "dd", "details", "dialog", "dir", "div", "dl", "dt", "fieldset",
    "figcaption", "figure", "footer", "form", "frame", "frameset", "h1", "h2", "h3", "h4", "h5",
    "h6", "head", "header", "hr", "html", "iframe", "legend", "li", "link", "main", "menu",
    "menuitem", "nav", "noframes", "ol", "optgroup", "option", "p", "param", "search", "section",
    "summary", "table", "tbody", "td", "tfoot", "th", "thead", "title", "tr", "track", "ul",
];

fn longest_run(text: &str, c: char) -> usize {
    text.split(|other| other != c)
        .map(str::len)
        .max()
        .unwrap_or(0)
}

/// Whether two texts in brackets have the same content, whitespace aside.
fn is_read_the_same(a: &str, b: &str) -> bool {
    use pulldown_cmark::{Event, Options};

    // Text that only an extension reads as markup counts as different if one of
    // the two has it escaped.
    let mut options = Options::empty();
    if cfg!(feature = "strikethrough") {
        options.insert(Options::ENABLE_STRIKETHROUGH);
    }
    if cfg!(feature = "math") {
        options.insert(Options::ENABLE_MATH);
    }
    let content = |text: &str| {
        let mut content = String::new();
        for event in Parser::new_ext(&format!("[{text}]"), options) {
            match event {
                Event::Text(text) => content.push_str(&text),
                Event::SoftBreak => content.push(' '),
                // Can't be mistaken for text, which has no null characters.
                other => {
                    let _ = write!(content, "\0{other:?}\0");
                }
            }
        }
        content
    };
    let (a, b) = (content(a), content(b));
    a.split_ascii_whitespace().eq(b.split_ascii_whitespace())
}

#[cfg(all(
    test,
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "writer-builder"
))]
mod tests {
    use super::*;
    use crate::ast::CmDoc;
    use crate::events::OwnedEvent;
    use std::borrow::Cow;

    fn run(events: Vec<OwnedEvent>) -> String {
        let mut w = Writer::new(Vec::<u8>::new());
        for e in events {
            w.write_event(e);
        }
        let bytes = w.finish().unwrap();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn test_writer_paragraph() {
        let out = run(vec![
            OwnedEvent::StartDocument,
            OwnedEvent::StartParagraph,
            OwnedEvent::Text(Cow::Borrowed("Hello")),
            OwnedEvent::EndParagraph,
            OwnedEvent::EndDocument,
        ]);
        assert!(out.contains("Hello"), "got: {out:?}");
        assert!(out.ends_with('\n'), "should end with newline, got: {out:?}");
    }

    #[test]
    fn test_writer_heading() {
        let out = run(vec![
            OwnedEvent::StartDocument,
            OwnedEvent::StartHeading {
                level: 2,
                style: HeadingStyle::Atx,
            },
            OwnedEvent::Text(Cow::Borrowed("My heading")),
            OwnedEvent::EndHeading { level: 2 },
            OwnedEvent::EndDocument,
        ]);
        assert!(out.starts_with("## My heading"), "got: {out:?}");
    }

    #[test]
    fn test_writer_matches_emit() {
        let input = "# Title\n\nA paragraph with *em* and **strong**.\n\n- item one\n- item two\n";
        let (doc, _) = crate::parse::parse(input.as_bytes());
        let expected = String::from_utf8(crate::emit::emit(&doc)).unwrap();

        let evts: Vec<_> = crate::events::events_str(input)
            .map(|e| e.into_owned())
            .collect();
        let out = run(evts);

        let (ast_expected, _) = crate::parse::parse(expected.as_bytes());
        let (ast_out, _) = crate::parse::parse(out.as_bytes());
        assert_eq!(
            ast_expected.strip_spans(),
            ast_out.strip_spans(),
            "writer output doesn't match emit output\nexpected:\n{expected}\ngot:\n{out}"
        );
    }

    #[test]
    fn test_writer_code_block() {
        let out = run(vec![
            OwnedEvent::StartDocument,
            OwnedEvent::CodeBlock {
                language: Some(Cow::Borrowed("rust")),
                content: Cow::Borrowed("fn main() {}\n"),
                style: CodeBlockStyle::Backticks,
            },
            OwnedEvent::EndDocument,
        ]);
        assert!(out.contains("```rust"), "got: {out:?}");
        assert!(out.contains("fn main() {}"), "got: {out:?}");
    }

    #[test]
    fn test_writer_blockquote() {
        let out = run(vec![
            OwnedEvent::StartDocument,
            OwnedEvent::StartBlockquote,
            OwnedEvent::StartParagraph,
            OwnedEvent::Text(Cow::Borrowed("quoted")),
            OwnedEvent::EndParagraph,
            OwnedEvent::EndBlockquote,
            OwnedEvent::EndDocument,
        ]);
        assert!(out.contains("> quoted"), "got: {out:?}");
    }

    #[test]
    fn test_writer_thematic_break() {
        let out = run(vec![
            OwnedEvent::StartDocument,
            OwnedEvent::ThematicBreak {
                marker: ThematicBreakMarker::Hyphen,
            },
            OwnedEvent::EndDocument,
        ]);
        assert!(out.contains("---"), "got: {out:?}");
    }

    #[test]
    fn test_writer_link() {
        let out = run(vec![
            OwnedEvent::StartDocument,
            OwnedEvent::StartParagraph,
            OwnedEvent::StartLink {
                url: Cow::Borrowed("https://example.com"),
                title: None,
                kind: LinkKind::Inline,
            },
            OwnedEvent::Text(Cow::Borrowed("click")),
            OwnedEvent::EndLink,
            OwnedEvent::EndParagraph,
            OwnedEvent::EndDocument,
        ]);
        assert!(out.contains("[click](https://example.com)"), "got: {out:?}");
    }

    #[test]
    fn test_writer_image() {
        let out = run(vec![
            OwnedEvent::StartDocument,
            OwnedEvent::StartParagraph,
            OwnedEvent::StartImage {
                url: Cow::Borrowed("img.png"),
                title: None,
                kind: LinkKind::Inline,
            },
            OwnedEvent::Text(Cow::Borrowed("alt text")),
            OwnedEvent::EndImage,
            OwnedEvent::EndParagraph,
            OwnedEvent::EndDocument,
        ]);
        assert!(out.contains("![alt text](img.png)"), "got: {out:?}");
    }

    #[test]
    fn test_writer_emphasis_strong() {
        let out = run(vec![
            OwnedEvent::StartDocument,
            OwnedEvent::StartParagraph,
            OwnedEvent::StartEmphasis {
                marker: EmphasisMarker::Asterisk,
            },
            OwnedEvent::Text(Cow::Borrowed("em")),
            OwnedEvent::EndEmphasis,
            OwnedEvent::Text(Cow::Borrowed(" and ")),
            OwnedEvent::StartStrong {
                marker: EmphasisMarker::Asterisk,
            },
            OwnedEvent::Text(Cow::Borrowed("strong")),
            OwnedEvent::EndStrong,
            OwnedEvent::EndParagraph,
            OwnedEvent::EndDocument,
        ]);
        assert!(out.contains("*em*"), "got: {out:?}");
        assert!(out.contains("**strong**"), "got: {out:?}");
    }

    fn assert_round_trip(input: &str) {
        let (doc, _) = crate::parse::parse_str(input);
        let emitted = String::from_utf8(crate::emit::emit(&doc)).unwrap();

        let mut w = Writer::new(Vec::new());
        for event in crate::events::events_str(input) {
            w.write_event(event);
        }
        let streamed = String::from_utf8(w.finish().unwrap()).unwrap();
        assert_eq!(emitted, streamed, "writer and emit differ for {input:?}");

        let (again, _): (CmDoc, _) = crate::parse::parse_str(&emitted);
        assert_eq!(
            doc.strip_spans(),
            again.strip_spans(),
            "round trip failed for {input:?}, emitted {emitted:?}"
        );
    }

    #[test]
    fn round_trips() {
        for input in [
            // Markers and styles.
            "* a\n* b\n\n+ c\n\n1) d\n2) e\n\n1. f\n",
            "a\nb\n===\n\nc\n---\n\n# d\n\n#e\n===\n\n#\n",
            "_a_ __b__ *c **d***\n",
            "~~~a`b\n```\n~~~\n\n    code\n\n      more\n",
            "***\n\n___\n\n- ***\n- a\n\n  ---\n",
            "a\\\nb  \nc\n",
            // Lists.
            "- one\n\n  two\n\n- three\n",
            "- > a\n\n  > b\n",
            "- - - a\n- b\n  - c\n\n    d\n",
            "-     code\n-\n- a\n",
            "-\n   <div>\n   x\n   </div>\n",
            "999999999. a\n1. b\n",
            // Links.
            "[a][b] [b][] [b] ![b] ![*x* y][b]\\(z)\n\n[b]: <a b> 't\"u'\n",
            "[foo_bar] [Foo  baz!][]\n\n[foo_bar]: /x\n[foo baz!]: </y\\>>\n",
            "<http://a.b/?c=d&e> <a@b.c>\n",
            "[a](b(c)d) [a](<b)c> \"t\") [a]() [a](/u?a&amp;copy;)\n",
            "\\![a](b) !\\[a](b)\n",
            // Text that looks like markup.
            "\\# a\n\\- b\n1\\. c\n\\> d\n\\=\n",
            "&amp;amp; \\&copy; &#32;a&#32;\nb&#10;c\n",
            "*&nbsp;a&nbsp;*\n",
            "# a \\#\n\n# \\#\n\n# b#\n",
            "\\*a\\* \\_b\\_ \\`c\\` \\<d> \\~e\\~ \\$f\\$\n",
            "`` a`b `` ` `` ` ``` `` ` ```\n",
            // Containers.
            "> a\n>\n> > b\n>\n> ```\n> c\n>\n> d\n> ```\n",
            "> <!-- a\n>\n> b -->\n\n[x]: /y\n",
            "[x]: /y\n\na\n\n<!-- b\n\nc\n",
            "[x]: /y\n\n<PRE>\na\n",
            "[x]: /y\n\n<!-- a -->\n",
            // Delimiters next to words.
            "&ouml;_b_ _b_&ouml; &#97;**(b)**&#99; &#97;*&#32;b&#32;*&#99;\n",
            "*a***b** **a***b* &#97;***(b)***&#99; a*b*c \u{201c}_b_\u{201d}\n",
            // Blocks that need something between them to stay apart.
            "- > a\n  >\n  b\n",
            "- > a\n  >\n      code\n",
            "- > a\n  >\n  <b>\n",
            "- > a\n  - b\n",
            "-\n  -\n    -\n",
            "*\n  *\n    *\n      *\n        * a\n",
            "1. -\n     -\n       -\n\n         <b>\n",
            // Link definitions that keep blocks apart.
            "    a\n\n[r]: /u\n\n    b\n",
            "- > # a\n  [r]: /u\n  > # b\n",
            "[r]: /u\n<b>\nx\n",
            "- [r]: /u\n  <b>\n  x\n\n  y\n",
            "[r]: /u\n\\(x)\n",
            "- [a]: /u\n\n  b\n",
            "- a\n\n[r]: /u\n\n- b\n",
            "- [a]: /u\n- b\n- # c\n  [d]: /v\n",
            "> a\n>\n> [r]: /u\n\nb\n[s]: /v\n",
            "- a\n\n[b]: /1\n[c]: /2\n\nd\n",
            "[r]: /u\n    # x\n===\n",
            // Tabs.
            "* a\n\t* b\n\n\t\tcode\n",
            "x\n\n- # a\n\t- b\n- c\n",
            ">\t- a\n>\t+ b\n",
            // A shortcut reference before other brackets.
            "[a]![b](c) [a]<http://x> !![b](c)\n\n[a]: /u\n",
            ">\n\na <b\nc=\"d\"> e\n",
            // Delimiters next to each other.
            "*&#97;***(b)**\n",
            "*(b)***&#97;**\n",
            "**(a)***&#98;*\n",
            "***a*****b** [*&#97;***(b)**](c)\n",
            // Spans in others with the same delimiter.
            "*&#120;*a**\n",
            "**a*&#120;*\n",
            "**&#120;**a****\n",
            "****a** b**\n",
            "**x&#46;*(a)***\n",
            "**a*b*c**\n",
            "*a [*b*](c) d*\n",
            // Item numbers.
            "1. a\n1. b\n1. c\n",
            "- a\n- -\n- b\n",
            "3) a\n7) b\n0) c\n",
            "01. a\n002. b\n3. c\n",
            // Labels that the text is written differently from.
            "[R&amp;D] [R&amp;D][] [*a* &copy;]\n\n[R&amp;D]: /1\n[*a* &copy;]: /2\n",
            "[*&#97;***(b)**]\n\n[*&#97;***(b)**]: /1\n",
            // Repeated link definitions.
            "[r]: /1\n\np\n\n[r]: /2\n<b>\nx\n",
            "[r]: /1\n\n- [r]: /2\n\n  b\n",
            "[r]: /1\n\n- > # a\n  [r]: /2\n  > # b\n",
            "[r]: /1\n\n> [R]:\n> </2 x>\n> 't\n> [r]: u'\n> [s]: /3\n> [r]: /4\n",
            // A definition at the end of a quote.
            "- > [r]: /u\n  >\n  b\n",
            "- > [r]: /u\n  >\n  2. b\n",
            // A quote at the end of a nested list.
            "- - > a\n    >\n  b\n",
            "- - > > a\n    >\n  b\n",
            "- > a\n  >\n  2. b\n",
            "- > a\n  >\n  -\n",
            // Loose only because of a blank line between definitions.
            "- [a]: /1\n\n  [b]: /2\n",
        ] {
            assert_round_trip(input);
        }
    }

    #[test]
    fn plain_spelling_of_emphasis() {
        for input in ["a**b**c *d **e***\n", "**foo*bar*baz**\n", "*(a)* b\n"] {
            let (doc, _) = crate::parse::parse_str(input);
            assert_eq!(crate::emit::emit(&doc), input.as_bytes());
        }
    }

    /// Documents that no input gives, as other formats' converters build them.
    #[test]
    fn round_trips_built_documents() {
        use crate::ast::{Block, Inline, ListItem};
        use rescribe_format_api::Span;

        let span = Span::NONE;
        let text = |content: &str| Inline::Text {
            content: content.to_string(),
            span,
        };
        let strong = |content: &str| Inline::Strong {
            marker: EmphasisMarker::Asterisk,
            inlines: vec![text(content)],
            span,
        };
        let emphasis = |marker, content: &str| Inline::Emphasis {
            marker,
            inlines: vec![text(content)],
            span,
        };
        let paragraph = |inlines| Block::Paragraph { inlines, span };
        let list = |start, blocks| Block::List {
            kind: ListKind::Ordered {
                start,
                marker: OrderedMarker::Period,
            },
            items: vec![ListItem {
                blocks,
                span,
                number: None,
                #[cfg(feature = "task-lists")]
                checked: None,
            }],
            tight: true,
            span,
        };
        let emit = |blocks| {
            let doc = CmDoc {
                blocks,
                link_defs: Vec::new(),
                #[cfg(feature = "frontmatter")]
                frontmatter: None,
            };
            let emitted = String::from_utf8(crate::emit::emit(&doc)).unwrap();
            let (again, _) = crate::parse::parse_str(&emitted);
            (doc, again.strip_spans(), emitted)
        };

        let inlines = [
            vec![text("a"), strong("(b)"), text("c")],
            vec![text("a"), strong(" b "), text("c")],
            vec![
                text("a"),
                emphasis(EmphasisMarker::Underscore, "b"),
                text("c"),
            ],
            vec![text("é"), strong("\u{20ac}"), text("é")],
            vec![strong("*"), text("a"), strong("_")],
        ];
        for inlines in inlines {
            let (doc, again, emitted) = emit(vec![paragraph(inlines)]);
            assert_eq!(doc, again, "emitted {emitted:?}");
        }

        let nested = |outer: fn(Vec<Inline>) -> Inline, inner| paragraph(vec![outer(inner)]);
        let in_emphasis = |inlines| Inline::Emphasis {
            marker: EmphasisMarker::Asterisk,
            inlines,
            span: Span::NONE,
        };
        let in_strong = |inlines| Inline::Strong {
            marker: EmphasisMarker::Asterisk,
            inlines,
            span: Span::NONE,
        };
        let em = |content| emphasis(EmphasisMarker::Asterisk, content);
        for (block, expected) in [
            (nested(in_emphasis, vec![em("a")]), "*_a_*\n"),
            (nested(in_strong, vec![em("a")]), "**_a_**\n"),
            (nested(in_strong, vec![strong("a")]), "****a****\n"),
            (nested(in_emphasis, vec![strong("a")]), "***a***\n"),
            (
                nested(in_emphasis, vec![text("."), em("(a)")]),
                "*._(a)_*\n",
            ),
            (paragraph(vec![em("a"), em("b")]), "*a*_b_\n"),
        ] {
            let (_, _, emitted) = emit(vec![block]);
            assert_eq!(emitted, expected);
        }

        let (_, _, emitted) = emit(vec![paragraph(vec![strong("a"), strong("b")])]);
        assert_eq!(emitted, "**a**__b__\n");

        // These lose their tightness, but not their structure.
        let nested = |start, inner| list(1, vec![paragraph(vec![text("a")]), list(start, inner)]);
        for (start, inner) in [(2, vec![paragraph(vec![text("b")])]), (1, Vec::new())] {
            let (_, again, emitted) = emit(vec![nested(start, inner)]);
            let Block::List { items, .. } = &again.blocks[0] else {
                panic!("expected a list, emitted {emitted:?}");
            };
            assert!(
                matches!(
                    items[0].blocks[..],
                    [Block::Paragraph { .. }, Block::List { .. }]
                ),
                "emitted {emitted:?}"
            );
        }
    }

    #[test]
    #[cfg(feature = "task-lists")]
    fn round_trips_task_lists() {
        assert_round_trip("- [ ] a\n- [x] b\n- c\n");
        assert_round_trip("- [ ] a\n\n  b\n\n- [x] c\n");
        assert_round_trip("- [ ]\n  # a\n- [x]\n");
    }

    #[test]
    #[cfg(feature = "tables")]
    fn round_trips_tables() {
        assert_round_trip("| a\\|b | `c\\|d` |\n|:-|-:|\n| *e* |\n| f | g | h |\n");
        assert_round_trip("a | b\n\\--- | ---\n");
    }

    #[test]
    #[cfg(feature = "footnotes")]
    fn round_trips_footnotes() {
        assert_round_trip("a[^1]\n\n[^1]: b\n\n    c\n\n    - d\n");
        assert_round_trip("a[^1]\n\n[^1]:\n        code\n");
        assert_round_trip("a[^1]\n\n[r]: /1\n\n[^1]: [r]: /2\n    <b>\n    x\n");
    }

    #[test]
    #[cfg(feature = "definition-lists")]
    fn round_trips_definition_lists() {
        assert_round_trip("a\n: b\n: c\n\nd\n: e\n");
        assert_round_trip("a\n\n: b\n\n  c\n\n: d\n");
        assert_round_trip("a\n:   [r]: /u\n    <b>\n    x\n");
        assert_round_trip("[r]: /u\n\na\n: b\n:   [r]: /v\n    <b>\n    x\n\nc\n");
    }

    #[test]
    #[cfg(feature = "math")]
    fn round_trips_math() {
        assert_round_trip("$a\\$b$ $$c|d$$ e\n");
    }

    #[test]
    fn deep_nesting() {
        let (doc, _) = crate::parse::parse_str(&">".repeat(100_000));
        crate::emit::emit(&doc);
    }

    #[test]
    fn reports_sink_errors() {
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("broken"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut w = Writer::new(Broken);
        w.write_event(Event::ThematicBreak {
            marker: ThematicBreakMarker::Hyphen,
        });
        assert!(w.finish().is_err());
    }

    #[test]
    fn test_writer_incremental_flush_before_finish() {
        use std::cell::RefCell;
        use std::rc::Rc;

        struct ObservableSink(Rc<RefCell<Vec<u8>>>);
        impl Write for ObservableSink {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.borrow_mut().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let observed = Rc::new(RefCell::new(Vec::<u8>::new()));
        let mut w = Writer::new(ObservableSink(observed.clone()));
        w.write_event(Event::StartDocument);
        w.write_event(Event::StartParagraph);
        w.write_event(Event::Text(Cow::Borrowed("Hello world")));
        w.write_event(Event::EndParagraph);
        w.write_event(Event::EndDocument);
        let pre_finish = observed.borrow().len();
        let _ = w.finish();
        assert!(pre_finish > 0, "nothing was written before finish()");
    }

    #[test]
    fn test_writer_out_buffer_stays_bounded() {
        let mut w = Writer::new(Vec::<u8>::new());
        w.write_event(Event::StartDocument);
        let mut max_out_len = 0usize;
        for i in 0..5000 {
            w.write_event(Event::StartHeading {
                level: 2,
                style: HeadingStyle::Atx,
            });
            w.write_event(Event::Text(Cow::Owned(format!("Section {i}"))));
            w.write_event(Event::EndHeading { level: 2 });
            w.write_event(Event::StartParagraph);
            w.write_event(Event::Text(Cow::Borrowed(
                "Some reasonably long paragraph text repeated to pad out the section body a bit.",
            )));
            w.write_event(Event::EndParagraph);
            max_out_len = max_out_len.max(w.out.len());
        }
        w.write_event(Event::EndDocument);
        let _ = w.finish();
        assert!(max_out_len < 8192, "the buffer grew to {max_out_len} bytes");
    }
}
