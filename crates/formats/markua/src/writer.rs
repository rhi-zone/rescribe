//! Writes events as Markua.
//!
//! ```
//! use markua::{MarkuaEvent, Writer};
//!
//! let mut writer = Writer::new(Vec::new());
//! writer.write_event(MarkuaEvent::StartParagraph);
//! writer.write_event(MarkuaEvent::Text("1 * 2".into()));
//! writer.write_event(MarkuaEvent::EndParagraph);
//! assert_eq!(writer.finish(), b"1 \\* 2\n");
//! ```

use crate::ast::{
    Alignment, Attribute, AttributeStyle, BlockForm, CodeFence, Delimiter, MathFormat,
    QuizItemKind, ReferenceForm, Substitution,
};
use crate::events::MarkuaEvent;
use crate::inline::{Options, flanking};
use crate::punctuation::is_punctuation;
use crate::scan::{self, HtmlEnd};
use crate::settings::settings_entries;
use std::fmt::Write as _;
use std::io::{self, Write};

/// Writes a document to a [`Write`] from a sequence of events such as the
/// readers produce.
///
/// Every line goes to the sink as soon as the events determine it, so the
/// writer holds the text of the current paragraph or table row, and one entry
/// per open container. Text is escaped where it would be read as markup.
pub struct Writer<W: Write> {
    sink: W,
    error: Option<io::Error>,
    /// The first frame is the document.
    frames: Vec<Frame>,
    tail: Tail,
    line: String,
    leaf: Leaf,
    /// Finished cells of the current row.
    cells: Vec<String>,
    /// Alignments of the current table, until its header row is written.
    alignments: Option<Vec<Alignment>>,
    /// Nested references whose label is written instead of their children.
    suppressed: usize,
    /// The last attribute list asks for a written answer.
    asks_written: bool,
    /// So does the list of the last question.
    written: bool,
    /// Nothing but settings so far.
    prologue: bool,
    options: Options,
}

#[derive(PartialEq)]
enum Kind {
    /// The document, a blockquote, a definition, or the like.
    Plain,
    Braces(String),
    /// A hint or a written answer.
    QuizText,
    List {
        ordered: bool,
        marker: char,
        /// Number of the next item.
        next: u32,
        /// Follows a paragraph without a blank line, which only works if the
        /// first item has text and no number other than 1.
        interrupts: bool,
        /// Width of the last item's marker.
        width: usize,
    },
    Item,
    DefinitionList,
}

/// An open container.
struct Frame {
    kind: Kind,
    /// Prefixes of the container's first line and of the others.
    first: String,
    rest: String,
    /// The first line has been written.
    started: bool,
    has_children: bool,
    /// A blank line goes before the next child.
    gap: bool,
    last: Last,
}

/// The previous child of a container.
#[derive(Clone, Copy, PartialEq)]
enum Last {
    Paragraph,
    LinkDefinition,
    Attributes {
        attached: bool,
    },
    /// With its marker, and the indentation that continues it.
    List(char, usize),
    /// A definition list or footnote, with the indentation that continues it.
    Indented(usize),
    /// With the character before the `>`.
    Quote(char),
    Quiz,
    Other,
}

/// What a line right after the last one could continue.
#[derive(Clone, Copy, PartialEq)]
enum Tail {
    Nothing,
    /// A paragraph, even out of nested containers.
    Text,
    Table,
    Html,
}

/// A block about to be written.
#[derive(Clone, Copy, PartialEq)]
enum Next {
    Paragraph,
    Setext,
    LinkDefinition,
    IndentedCode,
    Table,
    DefinitionList,
    /// HTML that cannot interrupt a paragraph.
    WeakHtml,
    Quote(char),
    Question,
    QuizLine,
    Other,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        let mut document = Frame::new(Kind::Plain, "", "");
        document.started = true;
        Writer {
            sink,
            error: None,
            frames: vec![document],
            tail: Tail::Nothing,
            line: String::new(),
            leaf: Leaf::default(),
            cells: Vec::new(),
            alignments: None,
            suppressed: 0,
            asks_written: false,
            written: false,
            prologue: true,
            options: Options::default(),
        }
    }

    /// Return the sink.
    pub fn finish(self) -> W {
        self.sink
    }

    /// The first error of the sink. Nothing is written after it.
    pub fn error(&self) -> Option<&io::Error> {
        self.error.as_ref()
    }

    pub fn write_event(&mut self, event: MarkuaEvent<'_>) {
        use MarkuaEvent as E;
        if self.suppressed > 0 {
            match event {
                E::StartReference { .. } => self.suppressed += 1,
                E::EndReference => self.suppressed -= 1,
                _ => {}
            }
            return;
        }
        let was_prologue = std::mem::replace(&mut self.prologue, false);
        match event {
            E::StartParagraph
            | E::StartHeading { .. }
            | E::StartDefinitionTerm
            | E::StartTableCell
            | E::StartQuizItem { .. } => {
                self.leaf.clear();
                self.leaf.italicize_underlines = self.options.italicize_underlines;
                self.leaf.single_line = match event {
                    E::StartHeading { level, setext } => !setext || level > 2,
                    E::StartDefinitionTerm | E::StartTableCell => true,
                    _ => false,
                };
                self.leaf.start = match event {
                    E::StartHeading { level, setext } => LeafKind::Heading { level, setext },
                    E::StartQuizItem { kind } => LeafKind::Quiz(kind),
                    _ => LeafKind::Other,
                };
            }
            E::EndParagraph => self.paragraph(),
            E::EndHeading => self.heading(),
            E::EndDefinitionTerm => self.term(),
            E::EndTableCell => {
                let text = self.leaf.take().replace('|', "\\|");
                self.cells.push(text);
            }
            E::EndQuizItem => self.quiz_item(),
            E::QuizAnswer { points, content } => {
                self.begin(Next::QuizLine);
                self.text_lines(&format!("!{points} "), &content);
                self.end(Last::Quiz, Tail::Text);
            }

            E::StartQuizHint => {
                self.begin(Next::Quote('%'));
                self.frames.push(Frame::new(Kind::QuizText, "% ", "% "));
            }
            E::EndQuizHint => self.close(Last::Quote('%')),
            E::StartWrittenAnswer if self.written => {
                self.begin(Next::Quote('!'));
                self.frames.push(Frame::new(Kind::QuizText, "! ", "! "));
            }
            E::StartWrittenAnswer => self.open_braces("answer".to_string(), Vec::new()),
            E::EndWrittenAnswer => self.close(Last::Quote('!')),

            E::StartBlockquote { form, attributes } => {
                if form == BlockForm::Braces || !attributes.is_empty() {
                    self.open_braces("blockquote".to_string(), attributes);
                } else {
                    self.begin(Next::Quote(' '));
                    self.frames.push(Frame::new(Kind::Plain, "> ", "> "));
                }
            }
            E::EndBlockquote => self.close(Last::Quote(' ')),
            E::StartSpecialBlock {
                kind,
                form,
                attributes,
            } => self.special_block(kind, form, attributes),
            E::EndSpecialBlock => {
                let letter = self
                    .frames
                    .last()
                    .and_then(|frame| frame.first.chars().next());
                self.close(Last::Quote(letter.unwrap_or(' ')));
            }
            E::StartList { ordered, marker } => self.start_list(ordered, marker),
            E::EndList => {
                if let Some(Frame {
                    kind: Kind::List { marker, width, .. },
                    ..
                }) = self.frames.last()
                {
                    let last = Last::List(*marker, *width);
                    self.frames.pop();
                    self.end(last, self.tail);
                }
            }
            E::StartListItem { number } => self.start_item(number),
            E::EndListItem => self.close(Last::Other),
            E::BlankLine => {
                if let Some(frame) = self.frames.last_mut() {
                    frame.gap = frame.has_children;
                }
            }
            E::StartDefinitionList => {
                self.begin(Next::DefinitionList);
                self.frames.push(Frame::new(Kind::DefinitionList, "", ""));
                self.top().started = true;
            }
            E::EndDefinitionList => {
                self.frames.pop();
                self.end(Last::Indented(2), self.tail);
            }
            E::StartDefinitionDesc => self.frames.push(Frame::new(Kind::Plain, ": ", "  ")),
            E::EndDefinitionDesc => self.close(Last::Other),
            E::StartFootnoteDefinition { label, endnote } => {
                self.begin(Next::Other);
                let caret = if endnote { "^^" } else { "^" };
                let first = format!("[{caret}{label}]: ");
                self.frames.push(Frame::new(Kind::Plain, &first, "    "));
            }
            E::EndFootnoteDefinition => self.close(Last::Indented(4)),

            E::StartTable { alignments } => {
                self.begin(Next::Table);
                self.alignments = Some(alignments);
            }
            E::StartTableRow { .. } => self.cells.clear(),
            E::EndTableRow => self.table_row(),
            E::EndTable => self.end(Last::Other, Tail::Table),
            E::CodeBlock {
                language,
                meta,
                fence,
                content,
            } => self.code_block(language, meta, fence, &content),
            E::HtmlBlock(html) => self.html_block(&html),
            E::LinkDefinition { label, url, title } => {
                self.begin(Next::LinkDefinition);
                let mut line = format!("[{label}]: ");
                push_target(&mut line, &url, title.as_deref(), true);
                self.write_line(&line);
                self.end(Last::LinkDefinition, Tail::Text);
            }
            E::HorizontalRule { marker } => {
                self.begin(Next::Other);
                self.write_line(match marker {
                    '_' => "___",
                    // `---` would make a heading of the paragraph above.
                    '-' if self.tail == Tail::Text => "- - -",
                    '-' => "---",
                    _ => "* * *",
                });
                self.end(Last::Other, Tail::Nothing);
            }
            E::PageBreak => self.brace_line("{pagebreak}"),
            E::Directive { keyword, argument } => {
                let space = if argument.is_empty() { "" } else { " " };
                self.brace_line(&format!("{{{keyword}{space}{argument}}}"));
            }
            E::BlockAttributes {
                attributes,
                attached,
            } => {
                self.asks_written = attached && scan::takes_written_answer(&attributes);
                if was_prologue && !attached {
                    self.prologue = true;
                    for Attribute { key, value, .. } in attributes.iter().rev() {
                        self.options.set(key, value);
                    }
                }
                self.begin(Next::Other);
                if let [
                    Attribute {
                        style: AttributeStyle::Caret,
                        ..
                    },
                ] = &attributes[..]
                {
                    self.write_line("^");
                } else {
                    self.write_line(&format!("{{{}}}", attribute_pairs(&attributes)));
                }
                self.end(Last::Attributes { attached }, Tail::Nothing);
            }
            E::Settings { content } => {
                self.prologue = was_prologue;
                self.options.set_all(&settings_entries(&content));
                self.begin(Next::Other);
                self.write_line("{");
                self.raw_lines("", &content);
                self.write_line("}");
                self.end(Last::Other, Tail::Nothing);
            }

            E::MalformedBraces { content } => self.brace_line(&content.replace('\n', " ")),

            E::Text(text) => self.leaf.text(&text),
            E::SoftBreak => self.leaf.breaks.push(Break::Soft),
            E::LineBreak { backslash } => {
                let spaces = !backslash && self.options.two_space_hack;
                self.leaf.breaks.push(if spaces {
                    Break::Spaces
                } else {
                    Break::Backslash
                });
            }
            E::StartStrong { delimiter } => self.leaf.open(delimiter_char(delimiter), 2),
            E::StartEmphasis { delimiter } => {
                let italics = self.options.italicize_underlines;
                self.leaf.open(
                    if italics {
                        delimiter_char(delimiter)
                    } else {
                        b'*'
                    },
                    1,
                );
            }
            E::StartUnderline => self.leaf.open(b'_', 1),
            E::StartStrikethrough => self.leaf.open(b'~', 2),
            E::StartSubscript => self.leaf.open(b'~', 1),
            E::StartSuperscript => self.leaf.open(b'^', 1),
            E::EndStrong
            | E::EndEmphasis
            | E::EndUnderline
            | E::EndStrikethrough
            | E::EndSubscript
            | E::EndSuperscript => self.leaf.close(),
            E::StartSpan => self.leaf.open_bracket("[", String::from("]")),
            E::StartLink { url, title } => {
                self.leaf.open_bracket("[", target(&url, title.as_deref()));
            }
            E::StartImage { url, title } => {
                self.leaf.open_bracket("![", target(&url, title.as_deref()));
            }
            E::StartReference { label, form, image } => {
                let open = if image { "![" } else { "[" };
                let valid = scan::label(&format!("[{label}]")) == Some(label.len() + 2);
                match form {
                    _ if !valid => self.leaf.open_bracket(open, "]".to_string()),
                    ReferenceForm::Full => self.leaf.open_bracket(open, format!("][{label}]")),
                    ReferenceForm::Collapsed | ReferenceForm::Shortcut => {
                        self.suppressed = 1;
                        let shortcut = form == ReferenceForm::Shortcut;
                        let end = if shortcut { "]" } else { "][]" };
                        self.leaf.markup(&format!("{open}{label}{end}"));
                        if shortcut && !image {
                            self.leaf.shortcut_end = self.leaf.out.len();
                        }
                    }
                }
            }
            E::EndSpan | E::EndLink | E::EndImage | E::EndReference => self.leaf.close_bracket(),
            E::InlineCode(code) => self.leaf.code(&code, ""),
            E::Math { content, format } => self.leaf.code(
                &content,
                match format {
                    MathFormat::Latex => "$",
                    MathFormat::AsciiMath => "@",
                },
            ),
            E::Autolink { url, .. } => {
                let link = format!("<{url}>");
                if scan::autolink(&link).is_some_and(|(len, _)| len == link.len()) {
                    self.leaf.markup(&link);
                } else {
                    self.leaf.open_bracket("[", target(&url, None));
                    self.leaf.text(&url);
                    self.leaf.close_bracket();
                }
            }
            E::FootnoteRef { label, endnote } => {
                let caret = if endnote { "^^" } else { "^" };
                self.leaf.markup(&format!("[{caret}{label}]"));
            }
            E::InlineAttributes { attributes } => {
                self.leaf.attributes(&attribute_pairs(&attributes));
            }
            E::Emoji { name } => self.leaf.word(&format!(":{name}:")),
            E::Blank { length } => self.leaf.word(&"_".repeat(length.max(4))),
            E::Substitution(substitution) => self.leaf.substitution(substitution),
            E::InlineHtml(html) => self.leaf.markup(&html),
        }
    }

    // ── Lines ────────────────────────────────────────────────────────────────

    /// Write a line in the innermost container.
    fn write_line(&mut self, text: &str) {
        while let Some(split) = self.ambiguous_marker(text) {
            self.write_prefixed(split, "");
        }
        self.write_prefixed(self.frames.len(), text);
    }

    /// If the markers of new list items and the text together would be a
    /// horizontal rule, as in `- - -`, the number of frames to put on a line of
    /// their own.
    fn ambiguous_marker(&self, text: &str) -> Option<usize> {
        let first = self.frames.iter().position(|frame| !frame.started)?;
        let mut line: String = self.frames[first..]
            .iter()
            .map(|frame| frame.first.as_str())
            .collect();
        line.push_str(text);
        let mut at = 0;
        for (i, frame) in self.frames.iter().enumerate().skip(first) {
            let rest = line[at..].trim_end_matches(' ');
            if frame.kind == Kind::Item && scan::thematic_break(rest.as_bytes()) {
                return Some(i + 1);
            }
            at += frame.first.len();
        }
        None
    }

    /// Write a line in the innermost of the first `depth` frames.
    fn write_prefixed(&mut self, depth: usize, text: &str) {
        self.interrupt(depth, text);
        self.line.clear();
        for frame in &mut self.frames[..depth] {
            self.line.push_str(if frame.started {
                &frame.rest
            } else {
                &frame.first
            });
            frame.started = true;
        }
        if text.is_empty() {
            self.line.truncate(self.line.trim_end_matches(' ').len());
        }
        self.line.push_str(text);
        self.line.push('\n');
        if self.error.is_none()
            && let Err(error) = self.sink.write_all(self.line.as_bytes())
        {
            self.error = Some(error);
        }
    }

    /// Separate a list from the paragraph above it if its first line, which is
    /// about to be written, would continue the paragraph.
    fn interrupt(&mut self, depth: usize, text: &str) {
        let Some(item) = self.frames[..depth].iter().position(|frame| !frame.started) else {
            return;
        };
        let empty = text.is_empty() && item + 1 == depth;
        let number = &self.frames[item].first;
        let other_number = number.starts_with(|c: char| c.is_ascii_digit())
            && !number.starts_with("1.")
            && !number.starts_with("1)");
        if let Some(list) = item.checked_sub(1)
            && let Kind::List { interrupts, .. } = &mut self.frames[list].kind
            && std::mem::take(interrupts)
            && (empty || other_number)
        {
            self.write_prefixed(list, "");
        }
    }

    /// Write lines verbatim, each after `prefix`.
    fn raw_lines(&mut self, prefix: &str, text: &str) {
        if text.is_empty() {
            return;
        }
        for line in text.split('\n') {
            if line.is_empty() {
                self.write_line("");
            } else if prefix.is_empty() {
                self.write_line(line);
            } else {
                self.write_line(&format!("{prefix}{line}"));
            }
        }
    }

    /// Write the lines of a paragraph, the first after `marker`.
    fn text_lines(&mut self, marker: &str, text: &str) {
        let quiz = self.in_quiz();
        let mut lines = text.split('\n');
        let first = format!("{marker}{}", lines.next().unwrap_or_default());
        self.write_line(if text.is_empty() {
            marker.trim_end_matches(' ')
        } else {
            &first
        });
        for line in lines {
            if scan::trim(line).is_empty() {
                continue;
            }
            // An indented line cannot start a block inside a paragraph.
            if starts_block(line, quiz) {
                self.write_line(&format!("    {line}"));
            } else {
                self.write_line(line);
            }
        }
    }

    // ── Blocks ───────────────────────────────────────────────────────────────

    /// Whether the lines of questions and answers mean something here.
    fn in_quiz(&self) -> bool {
        let quiz = self
            .frames
            .iter()
            .rev()
            .find_map(|frame| match &frame.kind {
                Kind::Braces(name) => match name.as_str() {
                    "quiz" | "exercise" => Some(true),
                    "answer" => Some(false),
                    _ => None,
                },
                Kind::QuizText => Some(false),
                _ => None,
            });
        quiz.unwrap_or(false)
    }

    fn top(&mut self) -> &mut Frame {
        let last = self.frames.len() - 1;
        &mut self.frames[last]
    }

    /// Separate the next block from the previous one. Returns whether a blank
    /// line did.
    fn begin(&mut self, next: Next) -> bool {
        let blank = self.needs_blank(next);
        if blank {
            self.write_line("");
        }
        let frame = self.top();
        frame.has_children = true;
        frame.gap = false;
        blank
    }

    fn needs_blank(&mut self, next: Next) -> bool {
        let tail = self.tail;
        let frame = self.top();
        if !frame.has_children {
            return false;
        }
        match (frame.last, next) {
            (Last::Attributes { attached }, _) => return !attached,
            (Last::LinkDefinition, Next::LinkDefinition) if !frame.gap => return false,
            (Last::Quiz | Last::Quote('%' | '!'), Next::QuizLine) if !frame.gap => return false,
            (Last::Quiz, Next::Quote('%' | '!')) if !frame.gap => return false,
            (Last::Quote('%'), Next::Quote('!')) | (Last::Quote('!'), Next::Quote('%'))
                if !frame.gap =>
            {
                return false;
            }
            _ => {}
        }
        if frame.gap || frame.kind != Kind::Item {
            return true;
        }
        // The next block has no blank line before it, unless that is the only
        // way to end the previous one.
        match (tail, next) {
            (_, Next::Quote(c)) if frame.last == Last::Quote(c) => true,
            (Tail::Html, _) => true,
            (Tail::Text, Next::IndentedCode | Next::WeakHtml) => true,
            (Tail::Text, Next::Table | Next::DefinitionList) => {
                !matches!(frame.last, Last::Paragraph | Last::LinkDefinition)
            }
            (Tail::Text, Next::Paragraph | Next::Setext) => frame.last != Last::LinkDefinition,
            (Tail::Text, Next::LinkDefinition) => true,
            (
                Tail::Table,
                Next::Paragraph
                | Next::Setext
                | Next::LinkDefinition
                | Next::Table
                | Next::DefinitionList,
            ) => true,
            _ => false,
        }
    }

    fn end(&mut self, last: Last, tail: Tail) {
        self.top().last = last;
        self.tail = tail;
    }

    /// Close the innermost container.
    fn close(&mut self, last: Last) {
        if self.frames.len() < 2 {
            return;
        }
        if !self.top().started {
            self.write_line("");
            self.tail = Tail::Nothing;
        }
        if let Kind::Braces(name) = &self.top().kind {
            let line = format!("{{/{name}}}");
            self.write_line(&line);
            self.frames.pop();
            self.end(Last::Other, Tail::Nothing);
            return;
        }
        self.frames.pop();
        let tail = match self.tail {
            Tail::Text => Tail::Text,
            _ => Tail::Nothing,
        };
        self.end(last, tail);
    }

    fn brace_line(&mut self, line: &str) {
        self.begin(Next::Other);
        self.write_line(line);
        self.end(Last::Other, Tail::Nothing);
    }

    fn open_braces(&mut self, name: String, attributes: Vec<Attribute>) {
        self.begin(Next::Other);
        let comma = if attributes.is_empty() { "" } else { ", " };
        self.write_line(&format!(
            "{{{name}{comma}{}}}",
            attribute_pairs(&attributes)
        ));
        let mut frame = Frame::new(Kind::Braces(name), "", "");
        frame.started = true;
        self.frames.push(frame);
    }

    fn special_block(&mut self, kind: String, form: BlockForm, mut attributes: Vec<Attribute>) {
        let letter = scan::special_letter(&kind);
        if let Some(letter) = letter
            && form == BlockForm::Prefix
            && attributes.is_empty()
        {
            self.begin(Next::Quote(letter));
            let prefix = format!("{letter}> ");
            self.frames.push(Frame::new(Kind::Plain, &prefix, &prefix));
            return;
        }
        if scan::is_brace_block(&kind) {
            self.open_braces(kind, attributes);
        } else {
            attributes.insert(
                0,
                Attribute {
                    key: "class".to_string(),
                    value: kind,
                    style: AttributeStyle::Unquoted,
                },
            );
            self.open_braces("blurb".to_string(), attributes);
        }
    }

    fn start_list(&mut self, ordered: bool, marker: char) {
        let after = self.top().last;
        let blank = self.begin(Next::Other);
        let mut marker = match (ordered, marker) {
            (true, ')') => ')',
            (true, _) => '.',
            (false, '+' | '*') => marker,
            (false, _) => '-',
        };
        // The same marker would continue the previous list.
        if self.top().has_children
            && let Last::List(previous, _) = after
            && previous == marker
        {
            marker = match marker {
                '.' => ')',
                ')' => '.',
                '-' => '*',
                _ => '-',
            };
        }
        let interrupts =
            !blank && matches!(after, Last::Paragraph | Last::LinkDefinition | Last::Quiz);
        let kind = Kind::List {
            ordered,
            marker,
            next: 1,
            interrupts,
            width: 0,
        };
        let mut frame = Frame::new(kind, "", "");
        frame.started = true;
        self.frames.push(frame);
    }

    fn start_item(&mut self, number: Option<u32>) {
        if self.top().has_children && self.top().gap {
            self.write_line("");
        }
        let frame = self.top();
        frame.has_children = true;
        frame.gap = false;
        let Kind::List {
            ordered,
            marker,
            next,
            width,
            ..
        } = &mut frame.kind
        else {
            return;
        };
        let first = if *ordered {
            let number = number.unwrap_or(*next).min(999_999_999);
            *next = number + 1;
            format!("{number}{marker} ")
        } else {
            format!("{marker} ")
        };
        *width = first.len();
        let rest = " ".repeat(first.len());
        self.frames.push(Frame::new(Kind::Item, &first, &rest));
    }

    fn paragraph(&mut self) {
        let text = self.leaf.take();
        if text.is_empty() {
            return;
        }
        let after_definition = self.top().last == Last::LinkDefinition;
        let blank = self.begin(Next::Paragraph);
        let text = self.guard(text, after_definition && !blank);
        self.text_lines("", &text);
        self.end(Last::Paragraph, Tail::Text);
    }

    fn heading(&mut self) {
        let LeafKind::Heading { level, setext } = self.leaf.start else {
            return;
        };
        let text = self.leaf.take();
        if setext && level <= 2 && !text.is_empty() {
            let after_definition = self.top().last == Last::LinkDefinition;
            let blank = self.begin(Next::Setext);
            let text = self.guard(text, after_definition && !blank);
            self.text_lines("", &text);
            self.write_line(if level == 1 { "===" } else { "---" });
        } else {
            self.begin(Next::Other);
            let mut text = text;
            let open = text.trim_end_matches('#').len();
            if open < text.len() && (open == 0 || text[..open].ends_with([' ', '\t'])) {
                text.insert(open, '\\');
            }
            let marker = "#".repeat(usize::from(level.clamp(1, 6)));
            let space = if text.is_empty() { "" } else { " " };
            self.write_line(&format!("{marker}{space}{text}"));
        }
        self.end(Last::Other, Tail::Nothing);
    }

    fn term(&mut self) {
        let mut text = self.leaf.take();
        if text.is_empty() {
            // Without a term there would be no definition.
            text.push_str("&#32;");
        }
        let blank = self.top().has_children;
        if blank {
            self.write_line("");
        }
        self.top().has_children = true;
        let list = self.frames.len() - 1;
        let after_definition = !blank
            && list
                .checked_sub(1)
                .is_some_and(|parent| self.frames[parent].last == Last::LinkDefinition);
        let text = self.guard(text, after_definition);
        self.write_line(&text);
        self.tail = Tail::Text;
    }

    fn quiz_item(&mut self) {
        let text = self.leaf.take();
        let LeafKind::Quiz(kind) = &self.leaf.start else {
            return;
        };
        let (next, marker) = match kind {
            QuizItemKind::Question(number) => (Next::Question, format!("?{number} ")),
            QuizItemKind::Choice(letter) => (Next::QuizLine, format!("{letter}) ")),
        };
        if matches!(kind, QuizItemKind::Question(_)) {
            self.written =
                self.asks_written && self.top().last == Last::Attributes { attached: true };
        }
        self.begin(next);
        self.text_lines(&marker, &text);
        self.end(Last::Quiz, Tail::Text);
    }

    /// Escape the start of a paragraph's text if it would start another block,
    /// or be the title of the link definition above.
    fn guard(&self, mut text: String, after_definition: bool) -> String {
        let line = text.split('\n').next().unwrap_or_default();
        let b = line.as_bytes();
        let quiz = scan::quiz(b).filter(|_| self.in_quiz());
        // Markup that would be a block of its own and has no escape.
        let line = scan::trim_end(line);
        if scan::html_block(line, false).is_some()
            || (line.starts_with('{') && line.ends_with('}'))
            || (b.first() != Some(&b'-') && scan::thematic_break(b))
        {
            text.insert_str(0, NOTHING);
            return text;
        }
        let at = if scan::special_prefix(b).is_some() {
            1
        } else if let Some((kind, _)) = quiz {
            usize::from(matches!(kind, scan::Quiz::Choice(_)))
        } else if let Some(marker) = scan::list_marker(b) {
            marker.len - 1
        } else if b.first() == Some(&b'>')
            || scan::atx(b).is_some()
            || is_definition(b)
            || (after_definition && line.starts_with(['"', '\'', '(']))
        {
            0
        } else if b.first() == Some(&b'-') && scan::thematic_break(b) {
            match scan::run(b, b'-') {
                // Escaping only the first would leave a dash.
                3 => {
                    text.insert(1, '\\');
                    0
                }
                2 => line.rfind('-').unwrap_or(0),
                _ => 0,
            }
        } else {
            return text;
        };
        text.insert(at, '\\');
        text
    }

    fn table_row(&mut self) {
        let mut cells = std::mem::take(&mut self.cells);
        let alignments = self.alignments.take();
        if let Some(alignments) = &alignments {
            // Otherwise it would not be a table.
            cells.resize(alignments.len().max(1), String::new());
        }
        self.write_line(&format!("| {} |", cells.join(" | ")));
        if let Some(mut alignments) = alignments {
            alignments.resize(cells.len(), Alignment::None);
            let row: Vec<_> = alignments
                .into_iter()
                .map(|alignment| match alignment {
                    Alignment::None => "---",
                    Alignment::Left => ":--",
                    Alignment::Center => ":-:",
                    Alignment::Right => "--:",
                })
                .collect();
            self.write_line(&format!("| {} |", row.join(" | ")));
        }
    }

    fn code_block(
        &mut self,
        language: Option<String>,
        meta: Option<String>,
        fence: CodeFence,
        content: &str,
    ) {
        // The code would belong to the list or footnote above.
        let absorbed = match self.top() {
            Frame {
                has_children: true,
                last: Last::List(_, width) | Last::Indented(width),
                ..
            } => *width <= 4,
            _ => false,
        };
        let blank = |line: Option<&str>| line.is_none_or(|line| scan::trim(line).is_empty());
        let indentable = language.is_none()
            && meta.is_none()
            && !blank(content.split('\n').next())
            && !blank(content.rsplit('\n').next())
            && !absorbed;
        if fence == CodeFence::Indented && indentable {
            self.begin(Next::IndentedCode);
            self.start_footnote();
            self.raw_lines("    ", content);
            self.end(Last::Other, Tail::Nothing);
            return;
        }
        let ch = if fence == CodeFence::Tilde { '~' } else { '`' };
        let longest = content
            .split(|c| c != ch)
            .map(str::len)
            .max()
            .unwrap_or_default();
        let fence = String::from(ch).repeat((longest + 1).max(3));
        let mut line = fence.clone();
        if let Some(language) = &language {
            if language.starts_with(ch) {
                line.push(' ');
            }
            push_info(&mut line, language, true);
        }
        if let Some(meta) = &meta {
            line.push(' ');
            push_info(&mut line, meta, false);
        }
        self.begin(Next::Other);
        self.write_line(&line);
        self.raw_lines("", content);
        self.write_line(&fence);
        self.end(Last::Other, Tail::Nothing);
    }

    /// Whitespace after a footnote's or item's marker belongs to the marker, so
    /// a block that starts with some goes to the next line.
    fn start_footnote(&mut self) {
        let frame = self.top();
        if !frame.started && frame.first.starts_with("[^") {
            self.write_line("");
        }
    }

    fn html_block(&mut self, html: &str) {
        let first = html.split('\n').next().unwrap_or_default();
        let trimmed = scan::trim(first);
        let weak = scan::html_block(trimmed, true).is_none();
        self.begin(if weak { Next::WeakHtml } else { Next::Other });
        let indent = first.len() - first.trim_start_matches(' ').len();
        let mut html = html;
        match self.top().last {
            Last::List(_, width) | Last::Indented(width) if indent >= width => {
                html = &html[indent..];
            }
            _ => {}
        }
        if indent > 0 && !self.top().started {
            self.write_line("");
        }
        self.raw_lines("", html);
        let ended = match scan::html_block(trimmed, false) {
            Some(HtmlEnd::BlankLine) | None => false,
            Some(end) => html.split('\n').any(|line| end.is_met(line)),
        };
        self.end(Last::Other, if ended { Tail::Nothing } else { Tail::Html });
    }
}

impl Frame {
    fn new(kind: Kind, first: &str, rest: &str) -> Self {
        Frame {
            kind,
            first: first.to_string(),
            rest: rest.to_string(),
            started: false,
            has_children: false,
            gap: false,
            last: Last::Other,
        }
    }
}

fn is_definition(line: &[u8]) -> bool {
    line.first() == Some(&b':') && line.get(1).is_none_or(|b| matches!(b, b' ' | b'\t'))
}

/// Whether a line in a paragraph would end it, or change what it is.
fn starts_block(line: &str, quiz: bool) -> bool {
    let line = line.trim_end_matches([' ', '\t']);
    let b = line.as_bytes();
    b.first() == Some(&b'>')
        || scan::special_prefix(b).is_some()
        || scan::atx(b).is_some()
        || scan::fence(b).is_some()
        || scan::html_block(line, true).is_some()
        || scan::setext(b).is_some()
        || scan::delimiter_row(line).is_some()
        || is_definition(b)
        || scan::thematic_break(b)
        || line == "^"
        || (line.starts_with('{') && line.ends_with('}'))
        || scan::footnote_definition(line).is_some()
        || (quiz && scan::quiz(b).is_some())
        || scan::list_marker(b).is_some()
}

fn delimiter_char(delimiter: Delimiter) -> u8 {
    match delimiter {
        Delimiter::Asterisk => b'*',
        Delimiter::Underscore => b'_',
    }
}

/// The pairs of an attribute list, without the braces.
pub(crate) fn attribute_pairs(attributes: &[Attribute]) -> String {
    let mut out = String::new();
    for Attribute { key, value, style } in attributes {
        if !out.is_empty() {
            out.push_str(", ");
        }
        let has = |chars: &[char]| value.contains(chars);
        let bare = match style {
            AttributeStyle::IdSugar if key == "id" => {
                !value.is_empty() && !has(&[',', '{', '}']) && !value.bytes().any(scan::is_ws)
            }
            AttributeStyle::Unquoted => {
                let read = scan::attribute_list(&format!("{{{key}: {value}}}"));
                matches!(
                    read.as_ref().map(|(list, _)| &list[..]),
                    Some([only]) if only.value == *value && only.style == *style
                )
            }
            _ => false,
        };
        if bare && *style == AttributeStyle::IdSugar {
            let _ = write!(out, "#{value}");
            continue;
        }
        let _ = write!(out, "{key}: ");
        if bare {
            out.push_str(value);
            continue;
        }
        let quote = match style {
            AttributeStyle::SingleQuoted => '\'',
            _ => '"',
        };
        out.push(quote);
        for c in value.chars() {
            if c == quote {
                out.push('\\');
            }
            out.push(if c == '\n' { ' ' } else { c });
        }
        if value.ends_with('\\') {
            // The reader trims the space, which keeps the backslash from
            // escaping the quote.
            out.push(' ');
        }
        out.push(quote);
    }
    out
}

fn push_reference(out: &mut String, c: char) {
    let _ = write!(out, "&#{};", u32::from(c));
}

/// Escape a word or the rest of a code block's info string.
fn push_info(out: &mut String, text: &str, word: bool) {
    let last = text.chars().count().saturating_sub(1);
    for (i, c) in text.chars().enumerate() {
        match c {
            '\\' | '&' => {
                out.push('\\');
                out.push(c);
            }
            '`' | '\n' | '\r' => push_reference(out, c),
            ' ' | '\t' if word || i == 0 || i == last => push_reference(out, c),
            _ => out.push(c),
        }
    }
}

/// `](url "title")`
fn target(url: &str, title: Option<&str>) -> String {
    let mut out = String::from("](");
    push_target(&mut out, url, title, false);
    out.push(')');
    out
}

fn push_target(out: &mut String, url: &str, title: Option<&str>, required: bool) {
    let angle = url.bytes().any(|b| b <= b' ' || b == 0x7f)
        || url.starts_with('<')
        || (url.is_empty() && (required || title.is_some()));
    let escape = |out: &mut String, text: &str, special: &[char]| {
        for (i, c) in text.char_indices() {
            match c {
                '\n' | '\r' => push_reference(out, c),
                '\\' => out.push_str("\\\\"),
                '&' if scan::entity(&text[i..]).is_some() => out.push_str("\\&"),
                _ => {
                    if special.contains(&c) {
                        out.push('\\');
                    }
                    out.push(c);
                }
            }
        }
    };
    if angle {
        out.push('<');
        escape(out, url, &['<', '>']);
        out.push('>');
    } else {
        escape(out, url, &['(', ')']);
    }
    if let Some(title) = title {
        out.push_str(" \"");
        escape(out, title, &['"']);
        out.push('"');
    }
}

// ── Inline text ──────────────────────────────────────────────────────────────

#[derive(Default)]
enum LeafKind {
    Heading {
        level: u8,
        setext: bool,
    },
    Quiz(QuizItemKind),
    #[default]
    Other,
}

/// The text of the open leaf block. Newlines in `out` are line breaks of the
/// source.
#[derive(Default)]
struct Leaf {
    start: LeafKind,
    out: String,
    /// Open emphasis and the like.
    open: Vec<Delim>,
    /// What closes the open brackets.
    brackets: Vec<String>,
    /// The delimiters `out` ends with. Whether they work depends on the
    /// character that comes next.
    edges: Vec<Edge>,
    /// The pair that closed last.
    closed: Option<(Delim, usize)>,
    /// `out` up to here ends in a code span, a shortcut reference, or a
    /// construct that cannot stand right before a letter.
    code_end: usize,
    shortcut_end: usize,
    word_end: usize,
    /// `out` up to here ends in the source of a [`Substitution`].
    substitution_end: usize,
    /// Has no line breaks: they become spaces.
    single_line: bool,
    italicize_underlines: bool,
    /// Text not in `out` yet, as the escapes depend on what surrounds it.
    text: String,
    /// Line breaks after that. They only go to `out` when something follows in
    /// the block, and never next to the inside of an emphasis delimiter.
    breaks: Vec<Break>,
    /// Emphasis opened after those that has no content yet.
    unopened: Vec<(u8, usize)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Break {
    Soft,
    Backslash,
    Spaces,
}

#[derive(Clone, Copy)]
struct Delim {
    ch: u8,
    len: usize,
    at: usize,
}

struct Edge {
    delim: Delim,
    opens: bool,
}

/// Has no effect in the output. Separates what would otherwise be read
/// together.
const SEPARATOR: &str = "<!-- -->";

/// Has no effect in the output either, but can start a paragraph and have
/// attributes.
const NOTHING: &str = "<span></span>";

impl Leaf {
    fn clear(&mut self) {
        *self = Leaf::default();
    }

    /// The finished text.
    fn take(&mut self) -> String {
        self.flush_text();
        self.breaks.clear();
        self.settle(None);
        if self.out.bytes().next_back().is_some_and(scan::is_ws) {
            self.encode_before(self.out.len());
        }
        let out = std::mem::take(&mut self.out);
        if self.single_line {
            // Raw HTML can have line breaks too.
            return out.replace('\n', " ");
        }
        out
    }

    fn escaped(&mut self, c: char) {
        self.out.push('\\');
        self.out.push(c);
    }

    /// Replace the character before `at`, a letter or whitespace, with a
    /// character reference.
    fn encode_before(&mut self, at: usize) {
        let Some(c) = self.out[..at].chars().next_back() else {
            return;
        };
        let mut reference = String::new();
        push_reference(&mut reference, c);
        let from = at - c.len_utf8();
        self.out.replace_range(from..at, &reference);
        let moved = reference.len() - c.len_utf8();
        let delims = self.open.iter_mut();
        let edges = self.edges.iter_mut().map(|edge| &mut edge.delim);
        for delim in delims.chain(edges) {
            if delim.at >= at {
                delim.at += moved;
            }
        }
        if let Some((delim, close)) = &mut self.closed {
            if delim.at >= at {
                delim.at += moved;
            }
            if *close >= at {
                *close += moved;
            }
        }
    }

    /// Write everything that waits for more content.
    fn ready(&mut self) {
        self.flush_text();
        for kind in std::mem::take(&mut self.breaks) {
            self.line_break(kind);
        }
        for (ch, len) in std::mem::take(&mut self.unopened) {
            self.put_open(ch, len);
        }
    }

    fn flush_text(&mut self) {
        if !self.text.is_empty() {
            let text = std::mem::take(&mut self.text);
            self.put_text(&text);
        }
    }

    /// Make sure the delimiters at the end of the text work when `after` comes
    /// next. Returns whether `after` has to be written as a character
    /// reference for that.
    fn settle(&mut self, after: Option<char>) -> bool {
        let Some(first) = self.edges.first().map(|edge| edge.delim) else {
            return false;
        };
        // Adjacent delimiters of one character are one run.
        let run = |edges: &[Edge], ch: u8| {
            let same = || edges.iter().filter(move |edge| edge.delim.ch == ch);
            (same().any(|e| e.opens), same().any(|e| !e.opens))
        };
        let split = self
            .edges
            .iter()
            .rposition(|edge| edge.delim.ch != first.ch)
            .map_or(0, |at| at + 1);
        let Delim {
            ch: last_ch,
            len: last_len,
            ..
        } = self.edges[self.edges.len() - 1].delim;
        let single = split == 0;
        let (last_opens, last_closes) = run(&self.edges[split..], last_ch);
        let (first_opens, first_closes) = run(&self.edges, first.ch);

        let mut encode = last_opens && after.is_some_and(char::is_whitespace);
        let mut before = self.out[..first.at].chars().next_back();
        if first_closes && before.is_some_and(char::is_whitespace) {
            self.encode_before(first.at);
            before = Some(';');
        }
        if last_closes {
            let before = if single {
                before
            } else {
                Some(first.ch as char)
            };
            encode |= !flanking(last_ch, last_len, before, after).1;
        }
        let after = if !single {
            Some(last_ch as char)
        } else if encode {
            Some('&')
        } else {
            after
        };
        if first_opens
            && before.is_some_and(|c| !c.is_whitespace() && !is_punctuation(c))
            && !flanking(first.ch, first.len, before, after).0
        {
            let at = self.edges[0].delim.at;
            self.encode_before(at);
        }
        self.edges.clear();
        encode && after.is_some()
    }

    /// Append markup that starts with punctuation.
    fn markup(&mut self, markup: &str) {
        self.ready();
        self.put_markup(markup);
    }

    /// Append an attribute list, which has to follow something.
    fn attributes(&mut self, pairs: &str) {
        self.ready();
        if self.out.is_empty() || self.out.ends_with(char::is_whitespace) {
            self.put_markup(NOTHING);
        } else if self.shortcut_end == self.out.len() {
            // Otherwise the brackets would be a span.
            self.out.push_str("[]");
        }
        self.put_markup(&format!("{{{pairs}}}"));
    }

    fn put_markup(&mut self, markup: &str) {
        self.settle(markup.chars().next());
        if self.shortcut_end == self.out.len()
            && !self.out.is_empty()
            && markup.starts_with('[')
            && !markup.starts_with("[^")
        {
            self.out.push_str(SEPARATOR);
        }
        self.out.push_str(markup);
    }

    /// Append markup that must not touch letters.
    fn word(&mut self, markup: &str) {
        self.ready();
        self.settle(markup.chars().next());
        if self.out.ends_with(char::is_alphanumeric) {
            self.encode_before(self.out.len());
        }
        self.out.push_str(markup);
        self.word_end = self.out.len();
    }

    fn text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if !(self.breaks.is_empty() && self.unopened.is_empty()) {
            self.ready();
        }
        self.text.push_str(text);
    }

    fn put_text(&mut self, text: &str) {
        // Letters for the rule that `_` does nothing inside a word.
        let letter = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() && !is_punctuation(c));
        let Some(first) = text.chars().next() else {
            return;
        };
        let mut encode = self.settle(Some(first));
        encode |=
            self.word_end == self.out.len() && !self.out.is_empty() && first.is_alphanumeric();
        let b = text.as_bytes();
        let mut skip = 0;
        for (i, c) in text.char_indices() {
            if i < skip {
                continue;
            }
            let next = text[i + c.len_utf8()..].chars().next();
            let before = self.out.chars().next_back();
            let line_start = before.is_none_or(|c| c == '\n');
            match c {
                _ if std::mem::take(&mut encode) => push_reference(&mut self.out, c),
                '\n' | '\r' | '\u{FEFF}' => push_reference(&mut self.out, c),
                _ if line_start && u8::try_from(c).is_ok_and(scan::is_ws) => {
                    push_reference(&mut self.out, c);
                }
                '\\' | '`' | '*' | '~' | '^' | '[' | '{' => self.escaped(c),
                ']' if !self.brackets.is_empty() => self.escaped(c),
                '_' if !(letter(before) && letter(next)) => self.escaped(c),
                '<' if next.is_none_or(|c| !c.is_whitespace()) => self.escaped(c),
                '!' if next.is_none() => self.escaped(c),
                '&' if scan::entity(&text[i..]).is_some() => self.escaped(c),
                ':' if before == Some(']')
                    || (scan::emoji(&text[i..]).is_some()
                        && !before.is_some_and(char::is_alphanumeric)) =>
                {
                    self.escaped(c);
                }
                '(' if before == Some(']') => self.escaped(c),
                '$' | '@' if i == 0 && self.code_end == self.out.len() => self.escaped(c),
                '.' if b[i..].starts_with(b"...") => self.escaped(c),
                '-' => {
                    let len = scan::run(&b[i..], b'-');
                    skip = i + len;
                    self.hyphens(len, before == Some('-'));
                }
                _ => self.out.push(c),
            }
        }
    }

    /// Append hyphens so that no two of them stand alone, which is a dash.
    fn hyphens(&mut self, len: usize, joined: bool) {
        let mut left = len;
        let mut escape = joined;
        while left > 0 {
            if escape || left == 2 {
                self.escaped('-');
                left -= 1;
                escape = false;
            } else {
                self.out.push_str(&"-".repeat(left));
                left = 0;
            }
        }
    }

    fn substitution(&mut self, substitution: Substitution) {
        self.ready();
        let source = substitution.source();
        let c = source.as_bytes()[0] as char;
        self.settle(Some(c));
        let text = &self.out[self.substitution_end..];
        let trailing = text.len() - text.trim_end_matches(c).len();
        let start = self.out.len() - trailing;
        // An escaped one is not part of the run.
        let escaped = self.out[..start].len() - self.out[..start].trim_end_matches('\\').len();
        let trailing = trailing.saturating_sub(escaped % 2);
        if trailing > 0 {
            self.out.truncate(self.out.len() - trailing);
            for _ in 0..trailing {
                self.escaped(c);
            }
        }
        let spaced = self.out.ends_with(' ');
        let as_character = match substitution {
            // Four hyphens in a row are text.
            Substitution::EmDash | Substitution::EnDash if self.out.ends_with("--") => true,
            Substitution::EmDash => spaced,
            Substitution::EnDash => !spaced,
            Substitution::Ellipsis => false,
        };
        self.out.push_str(if as_character {
            substitution.rendered()
        } else {
            source
        });
        self.substitution_end = self.out.len();
    }

    fn line_break(&mut self, kind: Break) {
        let nothing = self.out.is_empty() || self.out.ends_with('\n');
        if self.single_line {
            if !nothing && !self.out.ends_with(' ') {
                self.settle(Some(' '));
                self.out.push(' ');
            }
            return;
        }
        if kind == Break::Soft && nothing {
            return;
        }
        self.settle(Some('\n'));
        if self.out.bytes().next_back().is_some_and(scan::is_ws) && !nothing {
            self.encode_before(self.out.len());
        }
        self.out.push_str(match kind {
            Break::Soft => "",
            // Spaces alone would be a blank line.
            Break::Spaces if !nothing => "  ",
            _ => "\\",
        });
        self.out.push('\n');
    }

    fn code(&mut self, code: &str, suffix: &str) {
        self.ready();
        self.settle(Some('`'));
        if self.code_end == self.out.len() && !self.out.is_empty() {
            self.out.push_str(SEPARATOR);
        }
        let code = code.replace('\n', " ");
        let mut lengths: Vec<_> = code.split(|c| c != '`').map(str::len).collect();
        lengths.sort_unstable();
        lengths.dedup();
        // The shortest length no run in the code has. The split always yields
        // an empty string, unless the code is all backticks.
        let len = lengths
            .iter()
            .filter(|&&len| len > 0)
            .zip(1..)
            .take_while(|&(&len, expected)| len == expected)
            .count()
            + 1;
        let blank = code.bytes().all(|b| b == b' ');
        let pad = code.starts_with('`')
            || code.ends_with('`')
            || code.is_empty()
            || (!blank && code.starts_with(' ') && code.ends_with(' '));
        let fence = "`".repeat(len);
        // One space is enough for empty code, which has no other notation.
        let (left, right) = match (pad, code.is_empty()) {
            (true, false) => (" ", " "),
            (true, true) => (" ", ""),
            _ => ("", ""),
        };
        let _ = write!(self.out, "{fence}{left}{code}{right}{fence}{suffix}");
        if suffix.is_empty() {
            self.code_end = self.out.len();
        }
    }

    fn open_bracket(&mut self, open: &str, close: String) {
        self.markup(open);
        self.brackets.push(close);
    }

    fn close_bracket(&mut self) {
        self.ready();
        self.settle(Some(']'));
        if let Some(close) = self.brackets.pop() {
            self.out.push_str(&close);
        }
    }

    /// Open emphasis or the like.
    fn open(&mut self, ch: u8, len: usize) {
        self.unopened.push((ch, len));
    }

    fn put_open(&mut self, mut ch: u8, len: usize) {
        if let Some(edge) = self.edges.last() {
            // `*` and `_` can only stand for each other if they mean the same.
            let fixed =
                !self.italicize_underlines && (len == 1 || (!edge.opens && edge.delim.len == 1));
            if edge.delim.ch != ch {
                self.settle(Some(ch as char));
            } else if matches!(ch, b'~' | b'^') || fixed {
                self.put_markup(SEPARATOR);
            } else if !edge.opens && edge.delim.len == len {
                ch = other(ch);
                self.settle(Some(ch as char));
            }
        }
        let delim = Delim {
            ch,
            len,
            at: self.out.len(),
        };
        self.out.push_str(&String::from(ch as char).repeat(len));
        self.open.push(delim);
        self.edges.push(Edge { delim, opens: true });
    }

    fn close(&mut self) {
        // There is no notation for empty emphasis.
        if self.unopened.pop().is_some() {
            return;
        }
        self.flush_text();
        let Some(delim) = self.open.pop() else {
            return;
        };
        let Delim { ch, len, at } = delim;
        if let Some(edge) = self.edges.last() {
            let fixed = !self.italicize_underlines && edge.delim.len == 1;
            if edge.delim.ch != ch {
                self.settle(Some(ch as char));
            } else if matches!(ch, b'~' | b'^') || fixed {
                self.put_markup(SEPARATOR);
            }
        }
        let end = self.out.len();
        // `***a***` is strong in emphasis, and `**a**` is not emphasis in
        // emphasis, so an only child of the same character has to change.
        if let Some((inner, close)) = self.closed
            && inner.ch == ch
            && inner.len == 1
            && inner.at == at + len
            && close + 1 == end
            && matches!(ch, b'*' | b'_')
            && self.italicize_underlines
        {
            let changed = String::from(other(ch) as char);
            self.out.replace_range(inner.at..=inner.at, &changed);
            self.out.replace_range(close..=close, &changed);
            for edge in &mut self.edges {
                if edge.delim.at == close {
                    edge.delim.ch = other(ch);
                }
            }
        }
        self.out.push_str(&String::from(ch as char).repeat(len));
        self.edges.push(Edge {
            delim: Delim { ch, len, at: end },
            opens: false,
        });
        self.closed = Some((delim, end));
    }
}

fn other(ch: u8) -> u8 {
    if ch == b'*' { b'_' } else { b'*' }
}
