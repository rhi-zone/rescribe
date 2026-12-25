//! The writer: turns events into Muse markup as they arrive.
//!
//! ```
//! use muse_fmt::{MuseEvent, writer::Writer};
//!
//! let mut w = Writer::new(Vec::new());
//! w.write_event(MuseEvent::StartHeading { level: 1, anchor: None });
//! w.write_event(MuseEvent::Text("Hello".into()));
//! w.write_event(MuseEvent::EndHeading);
//! assert_eq!(w.finish(), b"* Hello\n");
//! ```

use std::io::Write;

use crate::ast::*;
use crate::events::{MuseEvent, OwnedMuseEvent};
use crate::machine::{follows, roman};
use crate::render::{Context, attribute, literal_attributes, render};

/// Streaming Muse writer.
///
/// Each paragraph, heading, table row or other block without child blocks goes
/// to the sink when it ends, so memory use is bounded by the largest of these
/// and the nesting depth.
///
/// Two lists in a row that would read as one get an empty comment between them,
/// as the Text::Amuse manual suggests.
///
/// Muse has no syntax for a few combinations: a heading, line comment or
/// footnote definition inside a list item, and an anchor that isn't at the
/// start of a paragraph line. Their text is written, but reads back as text.
pub struct Writer<W: Write> {
    sink: W,
    error: Option<std::io::Error>,
    out: String,
    stack: Vec<Frame>,
    /// Inline events of the open paragraph, heading, cell, term or verse line.
    inlines: Vec<OwnedMuseEvent>,
    /// A list or footnote marker was just written, and its first block goes on
    /// the same line.
    at_marker: bool,
    /// A term was just written, without the line's end.
    after_term: bool,
    /// Extra indentation of an indented quote or centered or right block.
    extra: usize,
    heading: (u8, Option<HeadingAnchor>),
    row: Option<(RowKind, Vec<String>)>,
    first_row: bool,
    body_started: bool,
}

struct Frame {
    kind: FrameKind,
    /// Column of the contents.
    indent: usize,
    children: usize,
    /// The first column where markers of a list in it can be.
    markers: usize,
    last: Last,
}

/// The last child of a frame. Lists and footnotes would take in anything
/// indented that follows.
#[derive(Clone, Copy, PartialEq)]
enum Last {
    Other,
    List(Written),
    /// Column of the contents.
    Note(usize),
}

/// A finished list.
#[derive(Clone, Copy, PartialEq)]
struct Written {
    /// `None` for a definition list.
    kind: Option<ListKind>,
    /// The number of the last item.
    last: u32,
    col: usize,
}

enum FrameKind {
    Document,
    Tag(String),
    List { kind: ListKind, last: Option<u32> },
    Definitions,
    Item,
    Desc,
    Note,
    Verse { syntax: VerseSyntax, indent: usize },
}

fn opening_tag(kind: &RegionKind) -> (String, String) {
    match kind {
        RegionKind::Biblio => ("<biblio>".into(), "</biblio>".into()),
        RegionKind::Play => ("<play>".into(), "</play>".into()),
        RegionKind::Language(code) => (format!("<[{code}]>"), format!("</[{code}]>")),
        RegionKind::RightToLeft => ("<<<".into(), ">>>".into()),
        RegionKind::LeftToRight => (">>>".into(), "<<<".into()),
        RegionKind::Div(attrs) => {
            let attrs: String = attrs.iter().map(|(k, v)| attribute(k, v)).collect();
            (format!("<div{attrs}>"), "</div>".into())
        }
    }
}

/// A number as written in a list marker. `None` if it's past what letters or
/// Roman numerals can express.
pub(crate) fn label(style: NumberStyle, value: u32) -> Option<String> {
    let letter = |first: u8| {
        let n = u8::try_from(value).ok().filter(|n| (1..=26).contains(n))?;
        Some(char::from(first + n - 1).to_string())
    };
    match style {
        NumberStyle::Decimal => Some(value.to_string()),
        NumberStyle::LowerAlpha => letter(b'a'),
        NumberStyle::UpperAlpha => letter(b'A'),
        NumberStyle::LowerRoman => roman(value),
        NumberStyle::UpperRoman => roman(value).map(|s| s.to_uppercase()),
    }
}

/// The number for the first item of a list.
fn first_label(style: NumberStyle, start: u32) -> String {
    label(style, start)
        .or_else(|| label(style, 1))
        .unwrap_or_default()
}

/// The marker of an item, given the number of the one before it.
fn marker(kind: ListKind, last: Option<u32>) -> String {
    let ListKind::Ordered { style, start } = kind else {
        return "-".into();
    };
    let label = match last {
        None => first_label(style, start),
        Some(last) => label(style, last.saturating_add(1))
            .filter(|label| follows(kind, last, Some(label.as_bytes())))
            // 1 means "the next one".
            .unwrap_or_else(|| first_label(style, 1)),
    };
    label + "."
}

/// Whether a list right after one whose last number is `last`, with markers in
/// the same column, would continue it. `None` is a definition list.
pub(crate) fn joins(previous: Option<ListKind>, last: u32, kind: Option<ListKind>) -> bool {
    match (previous, kind) {
        (None, None) => true,
        (Some(previous), Some(kind)) => {
            let label = match kind {
                ListKind::Bullet => None,
                ListKind::Ordered { style, start } => Some(first_label(style, start)),
            };
            follows(previous, last, label.as_deref().map(str::as_bytes))
        }
        _ => false,
    }
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            error: None,
            out: String::new(),
            stack: vec![Frame {
                kind: FrameKind::Document,
                indent: 0,
                children: 0,
                markers: 1,
                last: Last::Other,
            }],
            inlines: Vec::new(),
            at_marker: false,
            after_term: false,
            extra: 0,
            heading: (1, None),
            row: None,
            first_row: false,
            body_started: false,
        }
    }

    /// The first error from the sink. Nothing is written after it.
    pub fn error(&self) -> Option<&std::io::Error> {
        self.error.as_ref()
    }

    /// Write out what is left and return the sink.
    pub fn finish(mut self) -> W {
        self.flush();
        self.sink
    }

    fn flush(&mut self) {
        if self.error.is_none()
            && let Err(e) = self.sink.write_all(self.out.as_bytes())
        {
            self.error = Some(e);
        }
        self.out.clear();
    }

    fn end_line(&mut self) {
        self.out.push('\n');
        self.flush();
    }

    fn spaces(&mut self, n: usize) {
        self.out.extend(std::iter::repeat_n(' ', n));
    }

    fn top(&mut self) -> &mut Frame {
        // The document's frame is never popped.
        let last = self.stack.len() - 1;
        &mut self.stack[last]
    }

    fn indent(&self) -> usize {
        self.stack.last().map_or(0, |f| f.indent)
    }

    fn in_item(&self) -> bool {
        matches!(
            self.stack.last().map(|f| &f.kind),
            Some(FrameKind::Item | FrameKind::Desc | FrameKind::Note)
        )
    }

    fn push(&mut self, kind: FrameKind, indent: usize) {
        self.push_item(kind, indent, indent + 1);
    }

    fn push_item(&mut self, kind: FrameKind, indent: usize, markers: usize) {
        self.stack.push(Frame {
            kind,
            indent,
            children: 0,
            markers,
            last: Last::Other,
        });
    }

    fn pop(&mut self) -> Option<Frame> {
        if self.stack.len() > 1 {
            self.stack.pop()
        } else {
            None
        }
    }

    /// Separate a block from the one before it, and move to its column.
    fn begin(&mut self, paragraph: bool) {
        let indent = self.indent();
        if self.at_marker {
            self.at_marker = false;
            // A description's column isn't where its first line starts, which
            // only paragraphs don't mind.
            if matches!(self.top().kind, FrameKind::Desc) && !paragraph {
                self.out.push('\n');
                self.spaces(indent);
            } else {
                self.out.push(' ');
            }
        } else {
            if self.top().children > 0 {
                self.out.push('\n');
            }
            self.spaces(indent);
        }
        let top = self.top();
        top.children += 1;
        top.last = Last::Other;
        self.body_started = true;
    }

    /// Start a list, returning the column of its markers. Each item moves to
    /// that column itself.
    fn begin_list(&mut self, kind: Option<ListKind>, indent: usize) -> usize {
        let in_item = self.in_item();
        let indent = match kind {
            // Further in, it wouldn't be read as a list.
            Some(_) if !in_item => indent.min(7),
            _ => indent,
        };
        let mut col = self.top().markers + indent;
        match self.top().last {
            Last::Note(content) if col >= content => col = self.top().markers,
            Last::List(list) => {
                let nests = col > list.col + 1;
                let level = !nests && col + 1 >= list.col;
                if nests || (level && joins(list.kind, list.last, kind)) {
                    self.comment("", CommentSyntax::Line);
                }
            }
            _ => {}
        }
        if self.at_marker {
            let text = self.indent();
            if matches!(self.top().kind, FrameKind::Desc) || col < text {
                self.at_marker = false;
                self.out.push('\n');
            } else {
                self.spaces(col - text);
            }
        } else if self.top().children > 0 && (!in_item || self.top().last != Last::Other) {
            self.out.push('\n');
        }
        let top = self.top();
        top.children += 1;
        top.last = Last::Other;
        if in_item {
            // What follows the list mustn't be indented enough to be in it.
            top.indent = top.indent.min(col + 1);
        }
        self.body_started = true;
        col
    }

    fn end_list(&mut self) {
        if std::mem::replace(&mut self.after_term, false) {
            self.end_line();
        }
        if std::mem::replace(&mut self.at_marker, false) {
            // An empty list as the first thing in an item.
            self.end_line();
        }
        let Some(frame) = self.pop() else {
            return;
        };
        let (kind, last) = match frame.kind {
            FrameKind::List { kind, last } => (Some(kind), last.unwrap_or(0)),
            _ => (None, 0),
        };
        self.top().last = Last::List(Written {
            kind,
            last,
            col: frame.indent,
        });
    }

    fn begin_marker(&mut self, col: usize) {
        if self.at_marker {
            self.at_marker = false;
            self.out.push(' ');
        } else {
            self.spaces(col);
        }
    }

    fn end_item(&mut self) {
        if self.at_marker {
            self.at_marker = false;
            self.end_line();
        }
        self.pop();
    }

    fn start_aligned(&mut self, name: &str, syntax: BlockSyntax, extra: usize) {
        let absorbed = self.top().last != Last::Other && extra > 2;
        if syntax == BlockSyntax::Indent && !self.in_item() && !absorbed {
            self.extra = extra;
        } else {
            self.start_tag(&format!("<{name}>"), format!("</{name}>"));
        }
    }

    fn start_tag(&mut self, open: &str, close: String) {
        self.begin(false);
        self.out.push_str(open);
        self.end_line();
        let indent = self.indent();
        self.push(FrameKind::Tag(close), indent);
    }

    fn end_tag(&mut self) {
        if self.extra > 0 {
            self.extra = 0;
            return;
        }
        if let Some(Frame {
            kind: FrameKind::Tag(close),
            indent,
            ..
        }) = self.pop()
        {
            self.spaces(indent);
            self.out.push_str(&close);
            self.end_line();
        }
    }

    fn raw_block(&mut self, open: &str, content: &str, close: &str) {
        self.begin(false);
        let indent = self.indent();
        self.out.push_str(open);
        self.out.push('\n');
        for line in content.split('\n') {
            if !line.is_empty() {
                self.spaces(indent);
                self.out.push_str(line);
            }
            self.out.push('\n');
        }
        self.spaces(indent);
        self.out.push_str(close);
        self.end_line();
    }

    fn take_inlines(&mut self, context: Context) -> String {
        let text = render(&self.inlines, &context);
        self.inlines.clear();
        text
    }

    /// For text that has to stay on one line.
    fn take_line(&mut self) -> String {
        self.take_inlines(Context::default())
    }

    fn paragraph(&mut self) {
        let anchor_first = !self.body_started && self.extra == 0;
        self.begin(true);
        let extra = self.extra;
        self.spaces(extra);
        let prefix = self.indent() + extra;
        let in_item = self.in_item();
        if anchor_first && matches!(self.inlines.first(), Some(MuseEvent::Anchor { .. })) {
            // Unindented, it would be read as a directive.
            self.out.push(' ');
        }
        let text = self.take_inlines(Context {
            line_start: true,
            lines: Some(prefix),
            list_markers: in_item || (prefix > 0 && extra <= 8),
            in_item,
        });
        self.out.push_str(&text);
        self.end_line();
    }

    fn end_heading(&mut self) {
        let first = !self.body_started;
        self.begin(false);
        let indent = self.indent();
        let (level, anchor) = std::mem::replace(&mut self.heading, (1, None));
        if let Some(HeadingAnchor { name, below: false }) = &anchor {
            if first {
                // Unindented, it would be read as a directive.
                self.out.push(' ');
            }
            self.out.push('#');
            self.out.push_str(name);
            self.out.push('\n');
            self.spaces(indent);
        }
        self.out
            .extend(std::iter::repeat_n('*', usize::from(level.max(1))));
        self.out.push(' ');
        let in_item = self.in_item();
        let text = self.take_inlines(Context {
            line_start: false,
            lines: Some(indent),
            list_markers: indent > 0,
            in_item,
        });
        self.out.push_str(&text);
        if let Some(HeadingAnchor { name, below: true }) = &anchor {
            self.out.push('\n');
            self.spaces(indent);
            self.out.push('#');
            self.out.push_str(name);
        }
        self.end_line();
    }

    fn end_verse_line(&mut self) {
        let Some(&Frame {
            kind:
                FrameKind::Verse {
                    syntax,
                    indent: line_indent,
                },
            indent,
            children,
            ..
        }) = self.stack.last()
        else {
            return self.inlines.clear();
        };
        let empty = self.inlines.is_empty();
        let text = self.take_line();
        self.top().children += 1;
        if syntax == VerseSyntax::Marker {
            // The first line follows the indentation written by `begin`.
            if children > 0 {
                self.spaces(indent);
            }
            self.out.push('>');
            if !empty {
                self.out.push(' ');
            }
        } else if !empty {
            self.spaces(indent);
        }
        if !empty {
            self.spaces(line_indent);
            self.out.push_str(&text);
        }
        self.end_line();
    }

    fn end_row(&mut self) {
        let Some((kind, mut cells)) = self.row.take() else {
            return;
        };
        if !std::mem::replace(&mut self.first_row, false) {
            let indent = self.indent();
            self.spaces(indent);
        }
        let bar = match &kind {
            RowKind::Caption => {
                self.out.push_str("|+ ");
                self.out.push_str(&cells.join(" "));
                self.out.push_str(" +|");
                return self.end_line();
            }
            RowKind::Rule => {
                self.out.push_str("|---|");
                return self.end_line();
            }
            RowKind::Alignment(columns) => {
                let align = |c: &ColumnAlign| match c {
                    ColumnAlign::Unspecified => "---".to_owned(),
                    ColumnAlign::Left => ":---".to_owned(),
                    ColumnAlign::Right => "---:".to_owned(),
                    ColumnAlign::Center => ":---:".to_owned(),
                    ColumnAlign::Width(percent) => format!("--- {percent} ---"),
                };
                cells = columns.iter().map(align).collect();
                "|"
            }
            RowKind::Body => {
                for cell in &mut cells {
                    if crate::scan::column_align(cell.as_bytes()).is_some() {
                        *cell = format!("<verbatim>{cell}</verbatim>");
                    }
                }
                "|"
            }
            RowKind::Header => "||",
            RowKind::Footer => "|||",
        };
        if cells.is_empty() {
            cells.push(String::new());
        }
        self.out.push_str(bar);
        for cell in cells {
            self.out.push(' ');
            self.out.push_str(&cell);
            self.out.push(' ');
            self.out.push_str(bar);
        }
        self.end_line();
    }

    fn code_block(&mut self, content: &str, syntax: CodeBlockSyntax) {
        let in_tag = !content.contains("</example>");
        let in_braces = !content.split('\n').any(|l| l.trim_ascii() == "}}}");
        if (syntax == CodeBlockSyntax::Tag && in_tag) || !in_braces {
            self.raw_block("<example>", content, "</example>");
        } else {
            self.raw_block("{{{", content, "}}}");
        }
    }

    fn comment(&mut self, content: &str, syntax: CommentSyntax) {
        let one_line = !content.contains('\n') && content.trim_ascii() == content;
        if syntax == CommentSyntax::Line && one_line && !self.in_item() {
            self.begin(false);
            self.out.push(';');
            if !content.is_empty() {
                self.out.push(' ');
                self.out.push_str(content);
            }
            self.end_line();
        } else {
            self.raw_block("<comment>", content, "</comment>");
        }
    }

    pub fn write_event(&mut self, event: MuseEvent<'_>) {
        match event {
            MuseEvent::StartDocument => {}
            MuseEvent::EndDocument => self.flush(),
            MuseEvent::Directive { name, value } => {
                self.out.push('#');
                self.out.push_str(&name);
                if !value.is_empty() {
                    self.out.push(' ');
                    self.out.push_str(&value.replace('\n', " "));
                }
                self.end_line();
                self.top().children += 1;
            }

            MuseEvent::StartParagraph
            | MuseEvent::StartVerseLine { .. }
            | MuseEvent::StartTableCell
            | MuseEvent::StartHeading { .. }
            | MuseEvent::StartDefinitionTerm => {
                self.inlines.clear();
                match event {
                    MuseEvent::StartHeading { level, anchor } => {
                        self.heading = (level, anchor);
                    }
                    MuseEvent::StartVerseLine { indent: columns } => {
                        if let FrameKind::Verse { indent, .. } = &mut self.top().kind {
                            *indent = columns;
                        }
                    }
                    _ => {}
                }
            }
            MuseEvent::EndParagraph => self.paragraph(),
            MuseEvent::EndHeading => self.end_heading(),
            MuseEvent::EndVerseLine => self.end_verse_line(),
            MuseEvent::EndTableCell => {
                let cell = self.take_line();
                if let Some((_, cells)) = &mut self.row {
                    cells.push(cell);
                }
            }

            MuseEvent::StartBlockquote { syntax } => self.start_aligned("quote", syntax, 2),
            MuseEvent::StartCenteredBlock { syntax } => self.start_aligned("center", syntax, 6),
            MuseEvent::StartRightBlock { syntax } => self.start_aligned("right", syntax, 20),
            MuseEvent::StartRegion { kind } => {
                let (open, close) = opening_tag(&kind);
                self.start_tag(&open, close);
            }
            MuseEvent::EndBlockquote
            | MuseEvent::EndCenteredBlock
            | MuseEvent::EndRightBlock
            | MuseEvent::EndRegion => self.end_tag(),

            MuseEvent::StartVerse { syntax } => {
                self.begin(false);
                let indent = self.indent();
                if syntax == VerseSyntax::Tag {
                    self.out.push_str("<verse>");
                    self.end_line();
                }
                self.push(FrameKind::Verse { syntax, indent: 0 }, indent);
            }
            MuseEvent::EndVerse => {
                if let Some(Frame {
                    kind:
                        FrameKind::Verse {
                            syntax: VerseSyntax::Tag,
                            ..
                        },
                    indent,
                    ..
                }) = self.pop()
                {
                    self.spaces(indent);
                    self.out.push_str("</verse>");
                    self.end_line();
                }
            }

            MuseEvent::LiteralBlock {
                style,
                exact,
                content,
            } => {
                let style = literal_attributes(style.as_deref(), exact);
                self.raw_block(&format!("<literal{style}>"), &content, "</literal>");
            }
            MuseEvent::SrcBlock { lang, content } => {
                let lang = lang.map_or(String::new(), |l| attribute("lang", &l));
                self.raw_block(&format!("<src{lang}>"), &content, "</src>");
            }
            MuseEvent::CodeBlock { content, syntax } => self.code_block(&content, syntax),
            MuseEvent::Comment { content, syntax } => self.comment(&content, syntax),
            MuseEvent::EvaluatedBlock { source } => {
                self.begin(false);
                let indent = self.indent();
                for (n, line) in source.split('\n').enumerate() {
                    if n > 0 {
                        self.out.push('\n');
                        self.spaces(if line.is_empty() { 0 } else { indent });
                    }
                    self.out.push_str(line);
                }
                self.end_line();
            }
            MuseEvent::GridTable { content } => {
                self.begin(false);
                let indent = self.indent();
                for (n, line) in content.lines().enumerate() {
                    if n > 0 {
                        self.out.push('\n');
                        self.spaces(indent);
                    }
                    self.out.push_str(line);
                }
                self.end_line();
            }
            MuseEvent::HorizontalRule => {
                self.begin(false);
                self.out.push_str("----");
                self.end_line();
            }
            MuseEvent::PageBreak => {
                self.begin(false);
                self.out.push_str("      * * * * *");
                self.end_line();
            }

            MuseEvent::StartTable => {
                self.begin(false);
                self.first_row = true;
            }
            MuseEvent::EndTable => {
                if std::mem::replace(&mut self.first_row, false) {
                    // Without rows, there is no table to write.
                    self.end_line();
                }
            }
            MuseEvent::StartTableRow { kind } => self.row = Some((kind, Vec::new())),
            MuseEvent::EndTableRow => self.end_row(),

            MuseEvent::StartList { kind, indent } => {
                let col = self.begin_list(Some(kind), indent);
                self.push(FrameKind::List { kind, last: None }, col);
            }
            MuseEvent::StartListItem => {
                let col = self.indent();
                let marker = match &mut self.top().kind {
                    FrameKind::List { kind, last } => {
                        let marker = marker(*kind, *last);
                        *last = Some(match (*last, *kind) {
                            (Some(last), _) => last.saturating_add(1),
                            (None, ListKind::Ordered { start, .. }) => start,
                            (None, ListKind::Bullet) => 1,
                        });
                        marker
                    }
                    _ => "-".into(),
                };
                self.begin_marker(col);
                self.out.push_str(&marker);
                self.at_marker = true;
                self.push_item(FrameKind::Item, col + marker.len() + 1, col + 2);
            }
            MuseEvent::EndListItem | MuseEvent::EndDefinitionDesc | MuseEvent::EndFootnoteDef => {
                self.end_item();
            }
            MuseEvent::StartDefinitionList { indent } => {
                let col = self.begin_list(None, indent);
                self.push(FrameKind::Definitions, col);
            }
            MuseEvent::EndDefinitionTerm => {
                if std::mem::replace(&mut self.after_term, true) {
                    self.end_line();
                }
                let col = self.indent();
                self.begin_marker(col);
                if !self.inlines.is_empty() {
                    let term = self.take_inlines(Context {
                        line_start: true,
                        lines: None,
                        list_markers: true,
                        in_item: true,
                    });
                    self.out.push_str(&term);
                    self.out.push(' ');
                }
                self.out.push_str("::");
            }
            MuseEvent::StartDefinitionDesc => {
                let col = self.indent();
                if !std::mem::replace(&mut self.after_term, false) {
                    self.spaces(col);
                    self.out.push_str("::");
                }
                self.at_marker = true;
                self.push_item(FrameKind::Desc, col + 2, col + 2);
            }
            MuseEvent::EndList | MuseEvent::EndDefinitionList => self.end_list(),
            MuseEvent::StartFootnoteDef { label, secondary } => {
                self.begin(false);
                let (open, close) = if secondary { ('{', '}') } else { ('[', ']') };
                self.out.push(open);
                self.out.push_str(&label);
                self.out.push(close);
                let indent = self.indent() + label.chars().count() + 3;
                self.top().last = Last::Note(indent);
                self.at_marker = true;
                self.push_item(FrameKind::Note, indent, indent);
            }

            inline => self.inlines.push(inline.into_owned()),
        }
    }
}
