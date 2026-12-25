//! BBCode writer driven by events.
//!
//! Start and end tags are written as their events arrive; the writer keeps
//! only the stack of open nodes. Output goes to the sink after every
//! top-level block, and within a block whenever [`FLUSH_AT`] bytes have
//! gathered. Text that ends in what could be the beginning of a tag is held
//! back until it is clear whether what follows completes it.
//!
//! ```
//! use bbcode_fmt::{Event, Tag, Writer};
//!
//! let mut w = Writer::new(Vec::new());
//! w.write_event(Event::StartParagraph);
//! w.write_event(Event::StartBold { tag: Tag::default() });
//! w.write_event(Event::Text("Hello".into()));
//! w.write_event(Event::EndBold);
//! w.write_event(Event::EndParagraph);
//! assert_eq!(w.finish(), b"[b]Hello[/b]\n\n");
//! ```

use std::borrow::Cow;
use std::io::Write;

use crate::ast::{AlignKind, Tag};
use crate::events::Event;
use crate::syntax::*;

const FLUSH_AT: usize = 8192;

/// Line ends that the parser takes as a plain separator of blocks. It reports
/// more than these as blank lines.
const SEPARATOR: &str = "\n\n";

/// Streaming BBCode writer.
///
/// `Start*` and `End*` events must be balanced; an `End*` event closes the
/// innermost open node.
pub struct Writer<W: Write> {
    sink: W,
    formatter: Formatter,
    result: std::io::Result<()>,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Self::with_capacity(sink, 0)
    }

    /// Like [`Writer::new`], but reserves the output buffer up front.
    pub fn with_capacity(sink: W, out_capacity: usize) -> Self {
        Writer {
            sink,
            formatter: Formatter {
                out: String::with_capacity(out_capacity),
                ..Formatter::default()
            },
            result: Ok(()),
        }
    }

    pub fn write_event(&mut self, event: Event<'_>) {
        self.formatter.event(event);
        if self.formatter.stack.is_empty() || self.formatter.out.len() >= FLUSH_AT {
            self.flush(self.formatter.settled());
        }
    }

    /// Write what is left and return the sink. Errors of the sink are
    /// ignored; see [`Writer::try_finish`].
    pub fn finish(mut self) -> W {
        self.flush(self.formatter.out.len());
        self.sink
    }

    /// Like [`Writer::finish`], but returns the first error of the sink.
    /// Nothing was written after it.
    pub fn try_finish(mut self) -> std::io::Result<W> {
        self.flush(self.formatter.out.len());
        self.result.map(|()| self.sink)
    }

    fn flush(&mut self, len: usize) {
        if len == 0 {
            return;
        }
        if self.result.is_ok() {
            self.result = self.sink.write_all(&self.formatter.out.as_bytes()[..len]);
        }
        self.formatter.discard(len);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Previous {
    None,
    Paragraph,
    Other,
}

enum Node {
    Paragraph,
    Block {
        kind: BlockKind,
        /// The last child written.
        previous: Previous,
    },
    /// `None`: a [`crate::Inline::Span`] whose tag the parser doesn't know.
    Format(Option<FormatKind>),
}

struct Frame {
    node: Node,
    closer: Cow<'static, str>,
}

/// Text that is the beginning of a tag, if what follows completes it.
struct Unfinished {
    /// Position of the `[` in the output.
    at: usize,
    /// Length of the text from there on.
    text_len: usize,
    context: Context,
    contents: ContentScanner,
}

/// Turns nodes into text. `crate::emit` uses it without a sink.
#[derive(Default)]
pub(crate) struct Formatter {
    out: String,
    stack: Vec<Frame>,
    unfinished: Vec<Unfinished>,
    /// The output isn't empty.
    started: bool,
    /// The last thing written was blank lines, which separate already.
    after_blank: bool,
}

impl Formatter {
    #[cfg(feature = "writer-builder")]
    pub fn finish(self) -> String {
        self.out
    }

    /// How much of the output can't change any more.
    fn settled(&self) -> usize {
        self.unfinished.first().map_or(self.out.len(), |u| u.at)
    }

    /// Remove the first `len` bytes of the output, which must be settled
    /// unless this is the end.
    fn discard(&mut self, len: usize) {
        self.out.drain(..len);
        for unfinished in &mut self.unfinished {
            unfinished.at = unfinished.at.saturating_sub(len);
        }
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::StartParagraph => self.open_paragraph(),
            Event::StartBlockquote { tag } => self.open_block(BlockKind::Quote, false, &tag),
            Event::StartList { tag } => self.open_block(BlockKind::List, false, &tag),
            Event::StartListItem { tag } => self.open_block(BlockKind::Item, false, &tag),
            Event::StartTable { tag } => self.open_block(BlockKind::Table, false, &tag),
            Event::StartTableRow { tag } => self.open_block(BlockKind::Row, false, &tag),
            Event::StartTableCell { is_header, tag } => {
                self.open_block(BlockKind::Cell, is_header, &tag);
            }
            Event::StartHeading { level, tag } => self.open_heading(level, &tag),
            Event::StartAlignment { kind, tag } => {
                self.open_block(BlockKind::Align(kind), false, &tag);
            }
            Event::StartSpoiler { tag } => self.open_block(BlockKind::Spoiler, false, &tag),
            Event::StartIndent { tag } => self.open_block(BlockKind::Indent, false, &tag),
            Event::StartBold { tag } => self.open_format(FormatKind::Bold, &tag),
            Event::StartItalic { tag } => self.open_format(FormatKind::Italic, &tag),
            Event::StartUnderline { tag } => self.open_format(FormatKind::Underline, &tag),
            Event::StartStrikethrough { tag } => {
                self.open_format(FormatKind::Strikethrough, &tag);
            }
            Event::StartSubscript { tag } => self.open_format(FormatKind::Subscript, &tag),
            Event::StartSuperscript { tag } => self.open_format(FormatKind::Superscript, &tag),
            Event::StartLink { tag } => self.open_format(FormatKind::Link, &tag),
            Event::StartEmail { tag } => self.open_format(FormatKind::Email, &tag),
            Event::StartColor { tag } => self.open_format(FormatKind::Color, &tag),
            Event::StartSize { tag } => self.open_format(FormatKind::Size, &tag),
            Event::StartFont { tag } => self.open_format(FormatKind::Font, &tag),
            Event::StartSpan { name, tag } => self.open_span(&name, &tag),
            Event::EndParagraph
            | Event::EndBlockquote
            | Event::EndList
            | Event::EndListItem
            | Event::EndTable
            | Event::EndTableRow
            | Event::EndTableCell
            | Event::EndHeading
            | Event::EndAlignment
            | Event::EndSpoiler
            | Event::EndIndent
            | Event::EndBold
            | Event::EndItalic
            | Event::EndUnderline
            | Event::EndStrikethrough
            | Event::EndSubscript
            | Event::EndSuperscript
            | Event::EndLink
            | Event::EndEmail
            | Event::EndColor
            | Event::EndSize
            | Event::EndFont
            | Event::EndSpan => self.close(),
            Event::BlankLines { count } => self.blank_lines(count),
            Event::CodeBlock { tag, content } => self.code_block(&tag, &content),
            Event::Preformatted { tag, content } => self.preformatted(&tag, &content),
            Event::HorizontalRule { tag, has_end_tag } => self.rule(&tag, has_end_tag),
            Event::Text(text) => self.text(&text),
            Event::LineBreak => self.line_break(),
            Event::BareLink { tag, url } => self.uri(UriKind::Url, &tag, &url),
            Event::BareEmail { tag, addr } => self.uri(UriKind::Email, &tag, &addr),
            Event::InlineCode { tag, content } => self.inline_code(&tag, &content),
            Event::Noparse { tag, content } => self.noparse(&tag, &content),
            Event::InlineImage { tag, url } => self.image(&tag, url.as_deref()),
            Event::Media { name, tag, content } => self.media(&name, &tag, &content),
        }
    }

    // ── Nodes with children ───────────────────────────────────────────────

    pub fn open_paragraph(&mut self) {
        self.separate(Previous::Paragraph);
        self.push(Node::Paragraph, "");
        self.settle();
    }

    /// `is_header` matters only for cells.
    pub fn open_block(&mut self, kind: BlockKind, is_header: bool, tag: &Tag) {
        let (name, closer) = match kind {
            BlockKind::Quote => ("quote", "[/quote]"),
            BlockKind::List => ("list", "[/list]"),
            BlockKind::Item => ("*", ""),
            BlockKind::Table => ("table", "[/table]"),
            BlockKind::Row => ("tr", "[/tr]"),
            BlockKind::Cell if is_header => ("th", "[/th]"),
            BlockKind::Cell => ("td", "[/td]"),
            BlockKind::Heading => return self.open_heading(1, tag),
            BlockKind::Align(AlignKind::Center) => ("center", "[/center]"),
            BlockKind::Align(AlignKind::Left) => ("left", "[/left]"),
            BlockKind::Align(AlignKind::Right) => ("right", "[/right]"),
            BlockKind::Spoiler => ("spoiler", "[/spoiler]"),
            BlockKind::Indent => ("indent", "[/indent]"),
        };
        self.separate(Previous::Other);
        self.start_tag(name, tag);
        self.push(block(kind), closer);
        self.settle();
    }

    pub fn open_heading(&mut self, level: u8, tag: &Tag) {
        self.separate(Previous::Other);
        let level = level.clamp(1, 6);
        if tag.alias.as_deref() == Some("h") {
            self.out.push_str(&format!("[h={level}"));
            push_arguments(
                &mut self.out,
                &Tag {
                    alias: None,
                    value: None,
                    attributes: tag.attributes.clone(),
                },
            );
            self.out.push(']');
            self.push(block(BlockKind::Heading), "[/h]");
        } else {
            self.start_tag(&format!("h{level}"), tag);
            self.push(block(BlockKind::Heading), format!("[/h{level}]"));
        }
        self.settle();
    }

    pub fn open_format(&mut self, kind: FormatKind, tag: &Tag) {
        let name = match (kind, tag.alias.as_deref()) {
            (FormatKind::Strikethrough, Some("strike")) => "strike",
            _ => kind.name(),
        };
        if kind.needs_argument() && tag.argument(name).is_none() {
            // Without the argument it would be another node, or text.
            let mut tag = tag.clone();
            tag.value = Some("".into());
            self.start_tag(name, &tag);
        } else {
            self.start_tag(name, tag);
        }
        self.push(Node::Format(Some(kind)), format!("[/{name}]"));
        self.settle();
    }

    pub fn open_span(&mut self, name: &str, tag: &Tag) {
        self.start_tag(name, tag);
        self.push(Node::Format(span_kind(name)), format!("[/{name}]"));
        self.settle();
    }

    pub fn close(&mut self) {
        let Some(frame) = self.stack.pop() else {
            return;
        };
        if let Node::Block { kind, .. } = frame.node
            && !matches!(
                kind,
                BlockKind::Item | BlockKind::Row | BlockKind::Cell | BlockKind::Heading
            )
            && !self.after_blank
        {
            self.out.push('\n');
        }
        if !frame.closer.is_empty() {
            self.out.push_str(&frame.closer);
            self.after_blank = false;
        }
        match frame.node {
            Node::Paragraph => self.end_child(Previous::Paragraph),
            Node::Block { .. } => self.end_child(Previous::Other),
            Node::Format(_) => {}
        }
        self.settle();
    }

    fn push(&mut self, node: Node, closer: impl Into<Cow<'static, str>>) {
        self.stack.push(Frame {
            node,
            closer: closer.into(),
        });
    }

    /// Write the line ends between a block and what precedes it.
    fn separate(&mut self, next: Previous) {
        self.started = true;
        if std::mem::take(&mut self.after_blank) {
            return;
        }
        let Some(Frame {
            node: Node::Block { kind, previous },
            ..
        }) = self.stack.last()
        else {
            return;
        };
        let same_line = match kind {
            BlockKind::Row => true,
            BlockKind::Item | BlockKind::Cell => *previous == Previous::None,
            _ => false,
        };
        if !same_line {
            self.out.push('\n');
        }
        // Only a blank line keeps two paragraphs apart.
        if *previous == Previous::Paragraph && next == Previous::Paragraph {
            self.out.push('\n');
        }
    }

    fn end_child(&mut self, child: Previous) {
        match self.stack.last_mut() {
            None => self.out.push_str(SEPARATOR),
            Some(Frame {
                node: Node::Block { previous, .. },
                ..
            }) => *previous = child,
            Some(_) => {}
        }
    }

    // ── Blocks without children ───────────────────────────────────────────

    pub fn blank_lines(&mut self, count: usize) {
        let has_separator = match self.stack.last() {
            None => self.started,
            Some(Frame {
                node: Node::Block { kind, .. },
                ..
            }) if kind.holds_blocks() => self.after_blank,
            _ => return,
        };
        if count == 0 {
            return;
        }
        if !has_separator {
            self.out.push_str(SEPARATOR);
        }
        self.out.extend(std::iter::repeat_n('\n', count));
        self.started = true;
        self.after_blank = true;
        self.settle();
    }

    pub fn code_block(&mut self, tag: &Tag, content: &str) {
        self.verbatim_block(VerbatimKind::Code, tag, content);
    }

    pub fn preformatted(&mut self, tag: &Tag, content: &str) {
        self.verbatim_block(VerbatimKind::Pre, tag, content);
    }

    /// The parser strips one line end after the start tag and one before the
    /// end tag. After a trailing `\r` a `\n` would be taken as part of it.
    fn verbatim_block(&mut self, kind: VerbatimKind, tag: &Tag, content: &str) {
        self.separate(Previous::Other);
        let (name, tag) = verbatim_tag(kind, tag, false, content)
            .unwrap_or_else(|| (kind.names()[0], Cow::Borrowed(tag)));
        self.start_tag(name, &tag);
        self.out.push('\n');
        self.out.push_str(content);
        self.out
            .push(if content.ends_with('\r') { '\r' } else { '\n' });
        self.end_tag(name);
        self.end_child(Previous::Other);
        self.settle();
    }

    pub fn rule(&mut self, tag: &Tag, has_end_tag: bool) {
        self.separate(Previous::Other);
        self.start_tag("hr", tag);
        if has_end_tag {
            self.end_tag("hr");
        }
        self.end_child(Previous::Other);
        self.settle();
    }

    // ── Inlines without children ──────────────────────────────────────────

    pub fn line_break(&mut self) {
        self.out.push('\n');
        self.settle();
    }

    pub fn inline_code(&mut self, tag: &Tag, content: &str) {
        self.verbatim_inline(VerbatimKind::InlineCode, tag, content);
    }

    pub fn noparse(&mut self, tag: &Tag, content: &str) {
        self.verbatim_inline(VerbatimKind::Noparse, tag, content);
    }

    fn verbatim_inline(&mut self, kind: VerbatimKind, tag: &Tag, content: &str) {
        let in_heading = self.context().top == Some(BlockKind::Heading);
        let (name, tag) = verbatim_tag(kind, tag, in_heading, content)
            .unwrap_or_else(|| (kind.names()[0], Cow::Borrowed(tag)));
        self.start_tag(name, &tag);
        self.out.push_str(content);
        self.end_tag(name);
        self.settle();
    }

    /// A link to its own text. If the text can't be in the tag, the target is
    /// written as an argument too.
    pub fn uri(&mut self, kind: UriKind, tag: &Tag, content: &str) {
        let name = kind.name();
        if fits_as_content(content, name) {
            self.start_tag(name, tag);
            self.out.push_str(content);
            self.end_tag(name);
            self.settle();
            return;
        }
        let mut tag = tag.clone();
        tag.value = Some(content.into());
        let format = match kind {
            UriKind::Email => FormatKind::Email,
            _ => FormatKind::Link,
        };
        self.open_format(format, &tag);
        self.text(content);
        self.close();
    }

    pub fn image(&mut self, tag: &Tag, url: Option<&str>) {
        match url {
            Some(url) if tag.image_source().is_none() && fits_as_content(url, "img") => {
                self.start_tag("img", tag);
                self.out.push_str(url);
            }
            Some(url) => {
                self.start_tag("img", &tag.clone().with_attribute("src", url));
            }
            None => self.start_tag("img", tag),
        }
        self.end_tag("img");
        self.settle();
    }

    /// `content` must be on one line. Line ends in it become spaces.
    pub fn media(&mut self, name: &str, tag: &Tag, content: &str) {
        let name = media_name(name).unwrap_or(name);
        self.start_tag(name, tag);
        let line_end_to_space = |c| if matches!(c, '\n' | '\r') { ' ' } else { c };
        self.out.extend(content.chars().map(line_end_to_space));
        self.end_tag(name);
        self.settle();
    }

    fn start_tag(&mut self, name: &str, tag: &Tag) {
        self.out.push('[');
        self.out.push_str(name);
        push_arguments(&mut self.out, tag);
        self.out.push(']');
    }

    fn end_tag(&mut self, name: &str) {
        self.out.push_str("[/");
        self.out.push_str(name);
        self.out.push(']');
    }

    // ── Text ──────────────────────────────────────────────────────────────

    /// Write text, wrapping in `[noparse]` each tag that would be read as
    /// markup. Tags the parser took as text at this place are left alone.
    pub fn text(&mut self, text: &str) {
        let win = Window::prefix(text.as_bytes());
        let context = self.context();
        let mut contents = ContentScanner::default();
        let first_unfinished = self.unfinished.len();
        let mut written = 0;
        let mut from = 0;
        while let Some(offset) = text[from..].find('[') {
            let at = from + offset;
            match self.reading(&win, at, &context, &mut contents) {
                Reading::Text => from = at + 1,
                Reading::Unfinished => {
                    self.out.push_str(&text[written..at]);
                    self.unfinished.push(Unfinished {
                        at: self.out.len(),
                        text_len: 0,
                        context,
                        contents: ContentScanner::default(),
                    });
                    written = at;
                    from = at + 1;
                }
                Reading::Markup { end } => {
                    self.out.push_str(&text[written..at]);
                    self.out.push_str("[noparse]");
                    self.out.push_str(&text[at..end]);
                    self.out.push_str("[/noparse]");
                    written = end;
                    from = end;
                }
            }
        }
        self.out.push_str(&text[written..]);
        for unfinished in &mut self.unfinished[first_unfinished..] {
            unfinished.text_len = self.out.len() - unfinished.at;
        }
        self.settle();
    }

    /// How the parser reads the literal `[` at `at`.
    fn reading(
        &self,
        win: &Window<'_>,
        at: usize,
        context: &Context,
        contents: &mut ContentScanner,
    ) -> Reading {
        let (known, name_end) = match scan_name(win, at) {
            Name::Incomplete => return Reading::Unfinished,
            Name::Close { kind, end } if self.closes(kind) => return Reading::Markup { end },
            Name::Text(_) | Name::Close { .. } => return Reading::Text,
            Name::Open(known, name_end) => (known, name_end),
        };
        if misplaced(known.kind, context).is_some() {
            return Reading::Text;
        }
        let opener = match scan_opener(win, known, name_end) {
            Ok(opener) => opener,
            Err(Stop::Incomplete) => return Reading::Unfinished,
            Err(Stop::Malformed) => return Reading::Text,
        };
        if let TagKind::Uri(kind) = opener.kind
            && !(kind == UriKind::Image && opener.tag.image_source().is_some())
        {
            match contents.scan(win, opener.end, kind.name()) {
                Content::Incomplete => return Reading::Unfinished,
                Content::Missing => return Reading::Text,
                Content::Found { .. } => {}
            }
        }
        Reading::Markup { end: opener.end }
    }

    /// Look again at the unfinished tags, now that more is written, and
    /// protect those that have become markup.
    fn settle(&mut self) {
        const START: &str = "[noparse]";
        const END: &str = "[/noparse]";
        let mut unfinished = std::mem::take(&mut self.unfinished);
        for i in (0..unfinished.len()).rev() {
            let Unfinished {
                at,
                text_len,
                context,
                contents,
            } = &mut unfinished[i];
            let win = Window::prefix(&self.out.as_bytes()[*at..]);
            match self.reading(&win, 0, context, contents) {
                Reading::Unfinished => {}
                Reading::Text => {
                    unfinished.remove(i);
                }
                Reading::Markup { .. } => {
                    // Taking the name out of the tag is enough.
                    let name = self.out[*at + 1..*at + *text_len].bytes();
                    let is_name = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'*');
                    let end = *at + 1 + name.take_while(is_name).count();
                    self.out.insert_str(end, END);
                    self.out.insert_str(*at, START);
                    unfinished.remove(i);
                    for later in &mut unfinished[i..] {
                        later.at += START.len() + END.len();
                    }
                    for earlier in &mut unfinished[..i] {
                        earlier.contents = ContentScanner::default();
                    }
                }
            }
        }
        self.unfinished = unfinished;
    }

    fn context(&self) -> Context {
        let mut context = Context {
            top: None,
            depth: 0,
            in_link: false,
        };
        for frame in &self.stack {
            match frame.node {
                Node::Paragraph => {}
                Node::Block { kind, .. } => {
                    context.top = Some(kind);
                    context.depth += usize::from(kind.counts_toward_depth());
                }
                Node::Format(kind) => {
                    context.depth += 1;
                    context.in_link |= kind.is_some_and(FormatKind::is_link);
                }
            }
        }
        context
    }

    fn closes(&self, tag: TagKind) -> bool {
        self.stack.iter().any(|frame| match frame.node {
            Node::Paragraph => false,
            Node::Block { kind, .. } => tag == TagKind::Block(kind),
            Node::Format(kind) => kind.is_some_and(|kind| tag == TagKind::Format(kind)),
        })
    }
}

enum Reading {
    Text,
    /// It depends on what follows.
    Unfinished,
    /// A tag that ends at `end`.
    Markup {
        end: usize,
    },
}

fn block(kind: BlockKind) -> Node {
    Node::Block {
        kind,
        previous: Previous::None,
    }
}

/// The name and tag to write verbatim content with: those asked for, unless
/// the content has their end tag in it and another name avoids that. `None` if
/// none does.
pub(crate) fn verbatim_tag<'t>(
    kind: VerbatimKind,
    tag: &'t Tag,
    in_heading: bool,
    content: &str,
) -> Option<(&'static str, Cow<'t, Tag>)> {
    let fits = |name: &&&'static str| !contains_closer(content, name);
    let names = kind.names();
    let alias = |names: &'static [&'static str]| {
        let alias = tag.alias.as_deref()?;
        names.iter().find(|name| **name == alias)
    };
    let mut wanted = alias(names);
    if kind == VerbatimKind::InlineCode && in_heading {
        // In a heading these are inline too.
        wanted = wanted
            .or_else(|| alias(VerbatimKind::Code.names()))
            .or_else(|| alias(VerbatimKind::Pre.names()));
    }
    let wanted = wanted.unwrap_or(&names[0]);
    if fits(&wanted) {
        return Some((*wanted, Cow::Borrowed(tag)));
    }
    if kind != VerbatimKind::Code {
        let name = names.iter().find(fits)?;
        return Some((*name, Cow::Borrowed(tag)));
    }
    // The name is also the language.
    let language = tag.language();
    let mut tag = tag.clone();
    tag.alias = None;
    if *wanted != "code" && fits(&&"code") {
        if tag.argument("lang").is_none() {
            tag.value = Some((*wanted).into());
        }
        return Some(("code", Cow::Owned(tag)));
    }
    let name = names[1..].iter().find(|name| language == Some(**name))?;
    if name == wanted || !fits(&name) {
        return None;
    }
    tag.value = None;
    Some((*name, Cow::Owned(tag)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(events: impl IntoIterator<Item = Event<'static>>) -> String {
        let mut w = Writer::new(Vec::new());
        for event in events {
            w.write_event(event);
        }
        String::from_utf8(w.finish()).unwrap()
    }

    #[test]
    fn literal_tags_are_protected_only_where_they_would_be_markup() {
        let write = |text: &'static str| {
            write([
                Event::StartParagraph,
                Event::Text(text.into()),
                Event::EndParagraph,
            ])
        };
        assert_eq!(write("a [b] c"), "a [noparse][b][/noparse] c\n\n");
        assert_eq!(write("a [/b] [*] [x] c"), "a [/b] [*] [x] c\n\n");
        assert_eq!(write("[img] x"), "[img] x\n\n");
        assert_eq!(
            write("[img] x[/img]"),
            "[noparse][img][/noparse] x[/img]\n\n"
        );
    }

    /// What follows a text may complete a tag that the text has begun.
    #[test]
    fn unfinished_tags_are_protected_once_they_are_finished() {
        let link = || Event::StartLink {
            tag: Tag::with_value("a]"),
        };
        for (text, next, expected) in [
            ("[b", "]", "[noparse][b[/noparse]\n]\n\n"),
            ("[b", ".]", "[b\n.]\n\n"),
            ("[/b", "]", "[/b\n]\n\n"),
            ("[url]", "x", "[url]\nx\n\n"),
        ] {
            let events = [
                Event::StartParagraph,
                Event::Text(text.into()),
                Event::LineBreak,
                Event::Text(next.into()),
                Event::EndParagraph,
            ];
            assert_eq!(write(events), expected);
        }
        for (text, last, expected) in [
            (
                "[url]",
                "",
                "[noparse][url[/noparse]][url=\"a]\"]x[/url]\n\n",
            ),
            (
                "[color=\"",
                " ]",
                "[noparse][color[/noparse]=\"[url=\"a]\"]x[/url] ]\n\n",
            ),
            (
                "[b=[i=\"",
                "",
                "[b=[noparse][i[/noparse]=\"[url=\"a]\"]x[/url]\n\n",
            ),
        ] {
            let events = [
                Event::StartParagraph,
                Event::Text(text.into()),
                link(),
                Event::Text("x".into()),
                Event::EndLink,
                Event::Text(last.into()),
                Event::EndParagraph,
            ];
            assert_eq!(write(events), expected);
        }
    }

    #[test]
    fn large_blocks_reach_the_sink_before_they_end() {
        let sink = std::cell::RefCell::new(Vec::new());
        struct Shared<'a>(&'a std::cell::RefCell<Vec<u8>>);
        impl Write for Shared<'_> {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.borrow_mut().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut w = Writer::new(Shared(&sink));
        w.write_event(Event::StartIndent {
            tag: Tag::default(),
        });
        for _ in 0..FLUSH_AT {
            w.write_event(Event::StartParagraph);
            w.write_event(Event::Text("xx".into()));
            w.write_event(Event::EndParagraph);
        }
        assert!(sink.borrow().len() > FLUSH_AT);
    }
}
