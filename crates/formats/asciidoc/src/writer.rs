//! Streaming writer.

use crate::ast::*;
use crate::block::{self, Base, Delimiter, Header, ListKind};
use crate::events::Event;
use crate::inline::{DocAttrs, comment_line, unescape_brackets};
use crate::markup::{Loss, Markup, Mode, Place, image_target, starts_block};
use crate::table::{self, Format};
use std::collections::HashSet;
use std::io::{self, Write};

/// Writes AsciiDoc from a stream of events.
///
/// Text reaches the sink at the end of each block. The writer holds one
/// paragraph, table row or Markdown quote, because delimiters and escapes
/// depend on what is between them.
///
/// What the language has no notation for is written as closely as possible and
/// reported once per kind; see [`Writer::diagnostics`]. Spaces at the ends of
/// lines and paragraphs have no meaning in AsciiDoc and are dropped.
pub struct Writer<W: Write> {
    sink: W,
    error: Option<io::Error>,
    losses: Vec<Diagnostic>,
    /// Pending output, and above it that of each open table cell or Markdown
    /// quote.
    buffers: Vec<String>,
    stack: Vec<Context>,
    /// The paragraph, heading, term or table cell being written.
    text: Option<Markup>,
    /// Start event of the block `text` or `code` belongs to.
    leaf: Option<Event<'static>>,
    code: String,
    held: Option<Held>,
    /// Whether the last term's line is still open for its description.
    term_open: bool,
    attrs: DocAttrs,
    header: Header,
    /// Whether anything but comments, directives and attribute entries is written.
    started: bool,
}

/// A block whose form depends on its content, with its first paragraph.
struct Held {
    start: Event<'static>,
    paragraph: Option<Markup>,
}

#[derive(Clone, Copy, PartialEq)]
enum Previous {
    None,
    /// Heading, comment, directive or attribute entry, which may be followed
    /// directly by a line of the last four or a document header line.
    Line,
    List,
    Other,
}

enum Context {
    /// The document, a delimited block or a table cell.
    Blocks {
        delimiter: Option<String>,
        previous: Previous,
    },
    /// A block written as its content alone.
    Transparent,
    /// The start event of a Markdown quote. Its content is in a buffer.
    Markdown(Box<Event<'static>>),
    List {
        marker: String,
        kind: ListKind,
        /// Lists left open by the last item's last child.
        tail: usize,
    },
    DefinitionList {
        marker: String,
        tail: usize,
    },
    Item {
        first: bool,
        description: bool,
        checkbox: bool,
        /// Depth of the open lists that the last child ended with.
        tail: usize,
    },
    Table(Box<TableContext>),
}

struct TableContext {
    delimiter: String,
    attrs: Attrs,
    format: Format,
    separator: char,
    columns: Option<Vec<Option<char>>>,
    column_count: usize,
    is_header: bool,
    row: Vec<(CellSpec, String)>,
    rows: usize,
    /// Rows left and columns taken by each cell that spans rows.
    spans: Vec<(usize, usize)>,
    /// Cells missing in the last row.
    missing: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Line,
    List,
    /// Doesn't nest without a `+` line.
    CalloutList,
    /// Starts with a space.
    Literal,
    Other,
}

fn has_metadata(attrs: &Attrs) -> bool {
    attrs.as_ref().is_some_and(|attrs| !attrs.is_empty())
}

fn single_line(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
}

/// The style and positional attributes that make a block of `event` out of a
/// paragraph or a block with the delimiter of `base`; `None` if impossible.
fn style_for<'e>(event: &'e Event<'_>, base: Base) -> Option<(Option<&'e str>, Vec<&'e str>)> {
    let any = matches!(base, Base::Paragraph | Base::Open);
    let plain = |own: Base, name: &'e str| {
        (base == own || any).then_some(((base != own).then_some(name), Vec::new()))
    };
    match event {
        Event::StartDiv { kind, .. } => match kind {
            DivKind::Example => plain(Base::Example, "example"),
            DivKind::Sidebar => plain(Base::Sidebar, "sidebar"),
            DivKind::Open => plain(Base::Open, "open"),
            DivKind::Admonition(name) => {
                (any || base == Base::Example).then_some((Some(name.as_str()), Vec::new()))
            }
        },
        Event::StartBlockquote {
            attribution,
            citation,
            verse,
            ..
        } => {
            if !any && base != Base::Quote {
                return None;
            }
            let mut positional: Vec<&str> = Vec::new();
            if attribution.is_some() || citation.is_some() {
                positional.push(attribution.as_deref().unwrap_or(""));
                positional.extend(citation.as_deref());
            }
            let style = if *verse { "verse" } else { "quote" };
            let implied = !verse && base == Base::Quote && positional.is_empty();
            Some(((!implied).then_some(style), positional))
        }
        Event::StartCodeBlock {
            language,
            literal,
            attrs,
            ..
        } => {
            if !any && !matches!(base, Base::Listing | Base::Literal) {
                return None;
            }
            if let Some(language) = language {
                return Some((Some("source"), vec![language]));
            }
            if !literal && attrs.as_ref().and_then(|a| a.style.as_deref()) == Some("source") {
                return Some((Some("source"), Vec::new()));
            }
            let (own, name) = if *literal {
                (Base::Literal, "literal")
            } else {
                (Base::Listing, "listing")
            };
            Some(((base != own).then_some(name), Vec::new()))
        }
        Event::RawBlock { .. } => plain(Base::Pass, "pass"),
        Event::MathBlock { flavor, .. } => (any || base == Base::Pass)
            .then_some((Some(flavor.as_deref().unwrap_or("stem")), Vec::new())),
        Event::BlockComment { .. } => plain(Base::Comment, "comment"),
        _ => None,
    }
}

fn default_delimiter(event: &Event<'_>) -> (Base, &'static str) {
    match event {
        Event::StartDiv { kind, .. } => match kind {
            DivKind::Sidebar => (Base::Sidebar, "****"),
            DivKind::Open => (Base::Open, "--"),
            _ => (Base::Example, "===="),
        },
        Event::StartBlockquote { .. } => (Base::Quote, "____"),
        Event::StartCodeBlock { literal: true, .. } => (Base::Literal, "...."),
        Event::StartCodeBlock { .. } => (Base::Listing, "----"),
        Event::BlockComment { .. } => (Base::Comment, "////"),
        _ => (Base::Pass, "++++"),
    }
}

fn metadata(event: &Event<'_>) -> (Attrs, BlockForm) {
    match event {
        Event::StartDiv { form, attrs, .. }
        | Event::StartBlockquote { form, attrs, .. }
        | Event::StartCodeBlock { form, attrs, .. }
        | Event::RawBlock { form, attrs, .. }
        | Event::MathBlock { form, attrs, .. }
        | Event::BlockComment { form, attrs, .. } => (attrs.clone(), form.clone()),
        _ => (None, BlockForm::Paragraph),
    }
}

/// Whether the style or paragraph prefix for `event` exists.
fn has_known_style(event: &Event<'_>) -> bool {
    match event {
        Event::StartDiv {
            kind: DivKind::Admonition(name),
            ..
        } => block::is_admonition(name),
        Event::MathBlock {
            flavor: Some(flavor),
            ..
        } => matches!(flavor.as_str(), "stem" | "latexmath" | "asciimath"),
        Event::RawBlock { format, .. } => format == "html",
        _ => true,
    }
}

fn credit(attribution: Option<&str>, citation: Option<&str>) -> Option<String> {
    let line = match (attribution, citation) {
        (None, None) => return None,
        (attribution, None) => format!("-- {}", attribution.unwrap_or("")),
        (attribution, Some(citation)) => {
            format!("-- {}, {citation}", attribution.unwrap_or(""))
        }
    };
    Some(line)
}

/// The line `-- attribution, source` of a quote; `Err` if it wouldn't be read
/// as one.
fn credit_line(event: &Event<'_>) -> Result<Option<String>, ()> {
    let Event::StartBlockquote {
        attribution,
        citation,
        ..
    } = event
    else {
        return Err(());
    };
    let Some(line) = credit(attribution.as_deref(), citation.as_deref()) else {
        return Ok(None);
    };
    let read = block::split_credit(&line["-- ".len()..]);
    let fits = !line.contains(['\n', '\r']) && read == (attribution.clone(), citation.clone());
    fits.then_some(Some(line)).ok_or(())
}

fn next_marker(marker: &str, kind: &ListKind) -> String {
    const ROMAN: [&str; 20] = [
        "i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi", "xii", "xiii", "xiv",
        "xv", "xvi", "xvii", "xviii", "xix", "xx",
    ];
    let letter = |last: u8| match marker.as_bytes().first() {
        Some(&letter) if letter < last => format!("{}.", char::from(letter + 1)),
        _ => marker.to_string(),
    };
    let number = |text: &str| text.parse::<u64>().ok().and_then(|n| n.checked_add(1));
    let roman = |text: &str| {
        let at = ROMAN.iter().position(|name| *name == text);
        at.and_then(|at| ROMAN.get(at + 1)).copied()
    };
    let name = marker.trim_matches(['<', '>', '.', ')']);
    match kind {
        ListKind::Bullet(_) | ListKind::Dots(_) => None,
        ListKind::Arabic => number(name).map(|n| format!("{n}.")),
        ListKind::Callout => number(name).map(|n| format!("<{n}>")),
        ListKind::LowerAlpha => Some(letter(b'z')),
        ListKind::UpperAlpha => Some(letter(b'Z')),
        ListKind::LowerRoman => roman(name).map(|name| format!("{name})")),
        ListKind::UpperRoman => {
            roman(&name.to_lowercase()).map(|name| format!("{})", name.to_uppercase()))
        }
    }
    .unwrap_or_else(|| marker.to_string())
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            error: None,
            losses: Vec::new(),
            buffers: vec![String::new()],
            stack: vec![Context::Blocks {
                delimiter: None,
                previous: Previous::None,
            }],
            text: None,
            leaf: None,
            code: String::new(),
            held: None,
            term_open: false,
            attrs: DocAttrs::new(),
            header: Header::None,
            started: false,
        }
    }

    /// What the output so far doesn't show of the events, one entry for each
    /// kind of loss.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.losses
    }

    fn lose(&mut self, loss: Loss) {
        if self.losses.iter().all(|known| known.message != loss) {
            let diagnostic = Diagnostic::new(Severity::Warning, loss);
            self.losses
                .push(diagnostic.with_code("asciidoc::not-written"));
        }
    }

    /// Feed one event to the writer.
    pub fn write_event(&mut self, event: Event<'_>) {
        self.process(event);
        if self.buffers.len() == 1 {
            self.flush();
        }
    }

    /// Write what is still pending and return the sink. Errors of the sink are
    /// dropped; use [`Writer::try_finish`] to see them.
    pub fn finish(mut self) -> W {
        self.end();
        self.sink
    }

    /// Like [`Writer::finish`], and also returns the
    /// [diagnostics](Writer::diagnostics).
    pub fn finish_with_diagnostics(mut self) -> (W, Vec<Diagnostic>) {
        self.end();
        (self.sink, self.losses)
    }

    /// Like [`Writer::finish`], but returns the first error of the sink.
    /// Nothing is written after an error.
    pub fn try_finish(mut self) -> io::Result<W> {
        self.end();
        match self.error {
            Some(error) => Err(error),
            None => Ok(self.sink),
        }
    }

    fn end(&mut self) {
        self.settle();
        while self.stack.len() > 1 {
            self.close();
        }
        self.flush();
    }

    fn flush(&mut self) {
        if let Some(out) = self.buffers.first_mut().filter(|out| !out.is_empty()) {
            if self.error.is_none() {
                self.error = self.sink.write_all(out.as_bytes()).err();
            }
            out.clear();
        }
    }

    fn put(&mut self, text: &str) {
        if let Some(out) = self.buffers.last_mut() {
            out.push_str(text);
        }
    }

    fn put_line(&mut self, line: &str) {
        self.put(line);
        self.put("\n");
    }

    fn context(&mut self) -> Option<&mut Context> {
        let mut contexts = self.stack.iter_mut().rev();
        contexts.find(|context| !matches!(context, Context::Transparent))
    }

    fn in_item(&mut self) -> bool {
        matches!(self.context(), Some(Context::Item { .. }))
    }

    fn at_top_level(&self) -> bool {
        self.buffers.len() == 1
            && self.stack[1..]
                .iter()
                .all(|context| matches!(context, Context::Transparent))
    }

    // ── Events ────────────────────────────────────────────────────────────────

    fn process(&mut self, event: Event<'_>) {
        match event {
            Event::StartDocument => {}
            Event::EndDocument => self.settle(),

            Event::StartParagraph { attrs } => {
                let holds = self
                    .held
                    .as_ref()
                    .is_some_and(|held| held.paragraph.is_none() && !has_metadata(&attrs));
                if !holds {
                    self.settle();
                }
                self.text = Some(Markup::new(false));
                let hard_breaks = attrs.as_ref().is_some_and(|a| a.has_option("hardbreaks"));
                if let Some(text) = &mut self.text {
                    text.hard_breaks = hard_breaks;
                }
                self.leaf = Some(Event::StartParagraph { attrs });
            }
            Event::EndParagraph => {
                let text = self.text.take().unwrap_or_default();
                let attrs = match self.leaf.take() {
                    Some(Event::StartParagraph { attrs }) => attrs,
                    _ => None,
                };
                match &mut self.held {
                    Some(held) if held.paragraph.is_none() => held.paragraph = Some(text),
                    _ => self.paragraph(text, attrs),
                }
            }
            Event::StartHeading { .. } | Event::StartDefinitionTerm => {
                self.settle();
                self.text = Some(Markup::new(true));
                self.leaf = Some(event.into_owned());
            }
            Event::EndHeading => {
                let text = self.text.take().unwrap_or_default();
                if let Some(Event::StartHeading {
                    level,
                    marker,
                    attrs,
                }) = self.leaf.take()
                {
                    self.heading(level, marker, attrs, text);
                }
            }
            Event::EndDefinitionTerm => {
                self.leaf = None;
                let text = self.text.take().unwrap_or_default();
                self.term(text);
            }

            Event::StartCodeBlock { .. } => {
                self.settle();
                self.code.clear();
                self.leaf = Some(event.into_owned());
            }
            Event::CodeBlockContent(text) => self.code.push_str(&text),
            Event::EndCodeBlock => {
                let content = std::mem::take(&mut self.code);
                if let Some(start) = self.leaf.take() {
                    self.verbatim(&start, &content);
                }
            }
            Event::RawBlock {
                ref format,
                ref content,
                ..
            } if format == "asciidoc" => {
                self.settle();
                self.separate(Shape::Other, &None);
                self.put_line(content);
            }
            Event::RawBlock { ref content, .. } | Event::MathBlock { ref content, .. } => {
                self.settle();
                self.verbatim(&event, content);
            }
            Event::BlockComment {
                ref text,
                ref form,
                ref attrs,
            } => {
                self.settle();
                let line = format!("//{text}");
                if *form == BlockForm::Prefixed
                    && !has_metadata(attrs)
                    && !text.contains('\n')
                    && comment_line(line.trim_ascii_end()) == Some(text)
                {
                    self.line(&line);
                } else {
                    self.verbatim(&event, text);
                }
            }

            Event::StartDiv { ref form, .. } | Event::StartBlockquote { ref form, .. } => {
                self.settle();
                let is_quote = matches!(event, Event::StartBlockquote { verse: false, .. });
                let verse = matches!(event, Event::StartBlockquote { verse: true, .. });
                let hold = verse || !matches!(form, BlockForm::Delimited(_));
                let markdown = is_quote && *form == BlockForm::Markdown;
                let start = event.into_owned();
                if !has_known_style(&start) {
                    self.lose("an admonition of an unknown kind reads back as something else");
                }
                if markdown {
                    self.stack.push(Context::Markdown(Box::new(start)));
                    self.stack.push(Context::Blocks {
                        delimiter: None,
                        previous: Previous::None,
                    });
                    self.buffers.push(String::new());
                } else if hold {
                    self.held = Some(Held {
                        start,
                        paragraph: None,
                    });
                } else {
                    self.open(&start, "");
                }
            }
            Event::EndDiv | Event::EndBlockquote => {
                self.settle_text();
                match self.held.take() {
                    Some(held) => self.close_held(held),
                    None => {
                        self.close();
                        if matches!(self.stack.last(), Some(Context::Markdown(_))) {
                            self.close();
                        }
                    }
                }
            }

            Event::StartList {
                ordered,
                marker,
                attrs,
            } => {
                self.settle();
                self.start_list(ordered, marker, attrs);
            }
            Event::StartListItem { checked } => {
                self.settle();
                self.start_item(checked);
            }
            Event::StartDefinitionList { marker, attrs } => {
                self.settle();
                self.separate(Shape::List, &attrs);
                self.metadata_lines(&attrs, None, &[]);
                let marker = self.definition_marker(marker);
                self.stack.push(Context::DefinitionList { marker, tail: 0 });
            }
            Event::StartDefinitionDesc => self.stack.push(Context::Item {
                first: true,
                description: true,
                checkbox: false,
                tail: 0,
            }),
            Event::EndList
            | Event::EndListItem
            | Event::EndDefinitionList
            | Event::EndDefinitionDesc
            | Event::EndTable => {
                self.settle();
                self.close();
            }

            Event::StartTable { delimiter, attrs } => {
                self.settle();
                self.start_table(delimiter, attrs);
            }
            Event::StartTableRow { is_header } => self.start_row(is_header),
            Event::EndTableRow => self.end_row(),
            Event::StartTableCell { spec } => {
                if let Some(Context::Table(table)) = self.stack.last_mut() {
                    table.row.push((spec, String::new()));
                    self.buffers.push(String::new());
                    self.stack.push(Context::Blocks {
                        delimiter: None,
                        previous: Previous::None,
                    });
                }
            }
            Event::EndTableCell => self.end_cell(),

            Event::HorizontalRule { marker, attrs } => {
                self.settle();
                let after_list = self.in_item()
                    || matches!(
                        self.context(),
                        Some(Context::Blocks {
                            previous: Previous::List,
                            ..
                        })
                    );
                let ambiguous = after_list && block::list_line(&marker).is_some();
                let marker = if block::is_rule(&marker) && !ambiguous {
                    marker
                } else {
                    "'''".to_string()
                };
                self.simple(&attrs, &marker);
            }
            Event::PageBreak { attrs } => {
                self.settle();
                self.simple(&attrs, "<<<");
            }
            Event::Figure { image, attrs } => {
                self.settle();
                self.figure(image, &attrs);
            }
            Event::BlockMacro {
                name,
                target,
                text,
                attrs,
            } => {
                self.settle();
                let line = macro_source(&name, "::", &target, &text);
                if block::block_macro(&line) != Some((&name, &target, &text)) {
                    self.lose("a block macro reads back as something else");
                }
                self.simple(&attrs, &line);
            }
            Event::Author { ref text } | Event::Revision { ref text } => {
                self.settle();
                let is_author = matches!(event, Event::Author { .. });
                let expected = if is_author {
                    Header::ExpectAuthor
                } else {
                    Header::ExpectRevision
                };
                let line = single_line(text);
                if self.header != expected
                    || !block::is_header_line(&line)
                    || line.trim_ascii_end() != text
                    || starts_block(&line, true, false)
                {
                    self.lose("an author or revision line can only follow the document title");
                }
                self.line(&line);
                self.header = if is_author {
                    Header::ExpectRevision
                } else {
                    Header::None
                };
            }
            Event::BlockDirective { name, target, text } => {
                self.settle();
                let line = macro_source(&name, "::", &target, &text);
                if block::parse_directive(&line) != Some((&name, &target, &text)) {
                    self.lose("a directive reads back as something else");
                }
                self.line(&single_line(&line));
            }
            Event::Metadata { key, value } => {
                self.settle();
                block::define(&mut self.attrs, &key, value.as_deref());
                let line = match &value {
                    None => format!(":!{key}:"),
                    Some(value) if value.is_empty() => format!(":{key}:"),
                    Some(value) => format!(":{key}: {}", single_line(value)),
                };
                let own = match &value {
                    None => (format!("!{key}"), ""),
                    Some(value) => (key, value.as_str()),
                };
                let read = block::attribute_entry(line.trim_ascii_end());
                if read != Some((&own.0, own.1)) || block::continued_value(own.1).1 {
                    self.lose("a document attribute reads back differently");
                }
                self.line(&line);
            }
            Event::OrphanAttributes { source } => {
                self.settle();
                self.separate(Shape::Other, &None);
                self.put_line(&source);
            }

            inline => {
                if self.text.is_none() {
                    // Inline content of a table cell, or outside of any block.
                    let cell = self.buffers.len() > 1;
                    self.release();
                    self.text = Some(Markup::new(false));
                    self.leaf = (!cell).then_some(Event::StartParagraph { attrs: None });
                }
                if let Some(text) = &mut self.text {
                    text.event(inline);
                }
            }
        }
    }

    /// Write inline content that no block event has ended.
    fn settle_text(&mut self) {
        if let Some(text) = self.text.take() {
            self.leaf = None;
            self.paragraph(text, None);
        }
    }

    fn settle(&mut self) {
        self.release();
        self.settle_text();
    }

    // ── Separation of blocks ──────────────────────────────────────────────────

    /// Write what has to come between the previous block and the next one,
    /// which has `attrs`.
    fn separate(&mut self, shape: Shape, attrs: &Attrs) {
        if std::mem::take(&mut self.term_open) {
            self.put("\n");
        }
        if shape != Shape::Line {
            self.header = Header::None;
            self.started = true;
        }
        let has_attrs = has_metadata(attrs);
        let has_title = attrs.as_ref().is_some_and(|attrs| attrs.title.is_some());
        let mut before = String::new();
        match self.context() {
            Some(Context::Blocks { previous, .. }) => {
                before.push_str(match previous {
                    Previous::None => "",
                    Previous::Line if shape == Shape::Line => "",
                    // Without a line in between, these would continue the list.
                    Previous::List
                        if matches!(shape, Shape::List | Shape::CalloutList | Shape::Literal)
                            && !has_attrs =>
                    {
                        "\n[]\n"
                    }
                    _ => "\n",
                });
                *previous = match shape {
                    Shape::Line => Previous::Line,
                    Shape::List | Shape::CalloutList => Previous::List,
                    _ => Previous::Other,
                };
            }
            Some(Context::Item {
                first,
                description,
                tail,
                ..
            }) => {
                if *first && !*description {
                    before.push_str("{empty}\n");
                }
                if shape != Shape::List || *tail > 0 || has_title {
                    // Each blank line attaches the block one list further out.
                    before.extend(std::iter::repeat_n('\n', *tail));
                    before.push_str("+\n");
                }
                *first = false;
                *tail = 0;
            }
            _ => {}
        }
        self.put(&before);
    }

    /// Write the title and attribute lines of a block.
    fn metadata_lines(&mut self, attrs: &Attrs, style: Option<&str>, positional: &[&str]) {
        let mut attrs = attrs.as_deref().cloned().unwrap_or_default();
        let mut titled = None;
        if let Some(title) = attrs.title.take() {
            let line = format!(".{}", single_line(&title));
            if block::block_title(line.trim_ascii_end()) == Some(title.as_str()) {
                self.put_line(&line);
            } else {
                titled = Some(title.clone());
                attrs.rest.named.push(("title".to_string(), title));
            }
        }
        let source = attrs.source(style, positional);
        if source.is_empty() {
            return;
        }
        let line = format!("[{}]", single_line(&source));
        let mut read = BlockAttrs::default();
        read.merge(&line[1..line.len() - 1]);
        if titled.is_some() {
            attrs.rest.named.pop();
            attrs.title = titled;
        }
        if let Some(style) = style {
            attrs.style = Some(style.to_string());
        }
        attrs.style = attrs.style.take().filter(|style| !style.is_empty());
        for (index, value) in positional.iter().enumerate() {
            if attrs.rest.positional.len() <= index {
                attrs.rest.positional.push(String::new());
            }
            attrs.rest.positional[index] = value.to_string();
        }
        if read != attrs || !block::is_attribute_line(&line) {
            self.lose("the attributes of a block read back differently");
        }
        self.put_line(&line);
    }

    fn figure(&mut self, image: ImageData, attrs: &Attrs) {
        let (target, loss) = image_target(&image.url);
        if let Some(loss) = loss {
            self.lose(loss);
        }
        let source = crate::attrs::image_source(&image);
        let line = single_line(&macro_source("image", "::", &target, &source));
        let filled = |value: &Option<String>| value.clone().filter(|value| !value.is_empty());
        let own = ImageData {
            url: target,
            resolved: None,
            alt: filled(&image.alt),
            width: filled(&image.width),
            height: filled(&image.height),
            attrs: image.attrs,
        };
        let read = block::block_macro(&line)
            .map(|(_, target, content)| crate::attrs::image(target, &unescape_brackets(content)));
        if read != Some(own) {
            self.lose("an image reads back differently");
        }
        self.simple(attrs, &line);
    }

    fn line(&mut self, line: &str) {
        self.separate(Shape::Line, &None);
        self.put_line(line);
    }

    /// Write a block that takes a single line.
    fn simple(&mut self, attrs: &Attrs, line: &str) {
        self.separate(Shape::Other, attrs);
        self.metadata_lines(attrs, None, &[]);
        self.put_line(&single_line(line));
    }

    // ── Paragraphs and headings ───────────────────────────────────────────────

    fn render(&mut self, text: Markup, place: Place, attrs: &Attrs, marker: &str) -> String {
        let checkbox = matches!(self.context(), Some(Context::Item { checkbox: true, .. }));
        let styled = attrs.as_ref().is_some_and(|attrs| attrs.style.is_some());
        let mode = Mode {
            place,
            styled,
            hard_breaks: text.hard_breaks,
            in_item: self.in_item(),
            checkbox,
            top_level: self.at_top_level(),
            marker,
        };
        let (mut out, losses) = text.finish(&mode, &self.attrs);
        for loss in losses {
            self.lose(loss);
        }
        if out.ends_with('\n') {
            out.pop();
        }
        out
    }

    fn paragraph(&mut self, text: Markup, attrs: Attrs) {
        if let Some(Context::Item {
            first: first @ true,
            description,
            ..
        }) = self.context()
            && !has_metadata(&attrs)
        {
            *first = false;
            let description = *description;
            let text = self.render(text, Place::Item, &attrs, "");
            if std::mem::take(&mut self.term_open) && description {
                self.put(" ");
            }
            self.put_line(&text);
            return;
        }
        if attrs
            .as_ref()
            .is_some_and(|attrs| !block::keeps_paragraph(attrs))
        {
            self.lose("the style of a paragraph makes it another kind of block");
        }
        self.separate(Shape::Other, &attrs);
        self.metadata_lines(&attrs, None, &[]);
        let text = self.render(text, Place::Paragraph, &attrs, "");
        self.put_line(&text);
    }

    fn heading(&mut self, level: usize, marker: HeadingMarker, mut attrs: Attrs, text: Markup) {
        if !(1..=6).contains(&level) {
            self.lose("headings have the levels 1 to 6");
        }
        let level = level.clamp(1, 6);
        let discrete = attrs
            .as_ref()
            .and_then(|attrs| attrs.style.as_deref())
            .is_some_and(|style| matches!(style, "discrete" | "float"));
        if !self.at_top_level() && !discrete {
            self.lose("only discrete headings can be inside a block");
            attrs.get_or_insert_default().style = Some("discrete".to_string());
        }
        let is_title = level == 1 && !self.started && self.at_top_level();
        let shape = if level == 1 {
            Shape::Line
        } else {
            Shape::Other
        };
        if let Some(Context::Blocks { previous, .. }) = self.context()
            && *previous == Previous::Line
        {
            *previous = Previous::Other;
        }
        self.separate(shape, &attrs);
        self.started = true;
        self.header = if is_title {
            Header::ExpectAuthor
        } else {
            Header::None
        };
        let title = self.render(text, Place::Heading, &attrs, "");
        let styled = attrs.as_ref().is_some_and(|attrs| attrs.style.is_some());
        self.metadata_lines(&attrs, None, &[]);
        if marker == HeadingMarker::Underline
            && let Some(mark) = ["=", "-", "~", "^", "+"].get(level - 1)
        {
            let underline = mark.repeat(title.chars().count());
            if !styled
                && self.at_top_level()
                && block::underline_level(&title, &underline).is_some()
                && block::list_line(&title).is_none()
                && !starts_block(&title, true, true)
                && !title.starts_with([' ', '\t'])
            {
                self.put_line(&title);
                self.put_line(&underline);
                return;
            }
        }
        let mark = if marker == HeadingMarker::Hash {
            "#"
        } else {
            "="
        };
        let mut line = format!("{} {title}", mark.repeat(level));
        if block::heading(&line)
            .is_some_and(|(_, _, range)| range.end < line.trim_ascii_end().len())
        {
            line.push_str("{empty}");
        }
        self.put_line(&line);
    }

    // ── Verbatim and delimited blocks ─────────────────────────────────────────

    /// Whether the open blocks and list items leave `content` in one paragraph
    /// that starts with an attribute line.
    fn fits_paragraph(&mut self, content: &str) -> bool {
        let top_level = self.at_top_level();
        let in_item = self.in_item();
        let first = content.split('\n').next().unwrap_or("");
        !content.is_empty()
            && content.trim_ascii_end() == content
            && !first.starts_with([' ', '\t'])
            && !starts_block(first.trim_ascii_end(), top_level, false)
            && block::list_line(first).is_none()
            && content.split('\n').skip(1).all(|line| {
                let line = line.trim_ascii_end();
                !(line.is_empty()
                    || block::is_attribute_line(line)
                    || block::delimiter(line).is_some()
                    || in_item && (line == "+" || block::list_line(line).is_some()))
            })
    }

    fn fits_indented(&mut self, content: &str, indent: &str) -> bool {
        let in_item = self.in_item();
        (!indent.is_empty() || content.starts_with([' ', '\t']))
            && indent.bytes().all(|b| matches!(b, b' ' | b'\t'))
            && content.trim_ascii_end() == content
            && content.split('\n').enumerate().all(|(index, line)| {
                !line.trim_ascii().is_empty()
                    && (index == 0
                        || !indent.is_empty()
                        || !(block::is_attribute_line(line.trim_ascii_end())
                            || block::delimiter(line.trim_ascii_end()).is_some()
                            || in_item && line.trim_ascii_end() == "+"))
                    && ((index > 0 && !in_item)
                        || block::list_line(&format!("{indent}{}", line.trim_ascii_end()))
                            .is_none())
            })
    }

    /// The delimiter to use for a block, and what kind of block it makes.
    fn choose_delimiter(
        &self,
        event: &Event<'_>,
        form: &BlockForm,
        content: &str,
    ) -> (Base, String) {
        let (mut base, default) = default_delimiter(event);
        let mut delimiter = default.to_string();
        if let BlockForm::Delimited(own) = form
            && let Some(Delimiter::Block(own_base)) = block::delimiter(own)
            && style_for(event, own_base).is_some()
        {
            base = own_base;
            delimiter.clone_from(own);
        }
        let is_delimiter = |line: &&str| block::delimiter(line).is_some();
        let lines: HashSet<&str> = content
            .lines()
            .map(str::trim_ascii_end)
            .filter(is_delimiter)
            .collect();
        let taken = |delimiter: &str| lines.contains(delimiter) || self.is_open(delimiter);
        if delimiter == "--" && taken("--") {
            (base, delimiter) = match default_delimiter(event) {
                (Base::Open, _) => (Base::Open, delimiter),
                (base, default) => (base, default.to_string()),
            };
        }
        if delimiter != "--" {
            while taken(&delimiter) {
                let mark = delimiter.chars().next().unwrap_or('-');
                delimiter.push(mark);
            }
        }
        (base, delimiter)
    }

    fn is_open(&self, delimiter: &str) -> bool {
        self.stack.iter().any(|context| match context {
            Context::Blocks {
                delimiter: Some(open),
                ..
            } => open == delimiter,
            Context::Table(table) => table.delimiter == delimiter,
            _ => false,
        })
    }

    fn verbatim(&mut self, event: &Event<'_>, content: &str) {
        let (attrs, form) = metadata(event);
        if !has_known_style(event) {
            self.lose("raw content or math in an unknown format reads back as another one");
        }
        match &form {
            BlockForm::Paragraph if self.fits_paragraph(content) => {
                let (style, positional) = style_for(event, Base::Paragraph).unwrap_or_default();
                self.separate(Shape::Other, &attrs);
                self.metadata_lines(&attrs, style, &positional);
                self.put_line(content);
                return;
            }
            BlockForm::Indented(indent)
                if matches!(
                    event,
                    Event::StartCodeBlock {
                        literal: true,
                        language: None,
                        ..
                    }
                ) && attrs.as_ref().is_none_or(|attrs| attrs.style.is_none())
                    && self.fits_indented(content, indent) =>
            {
                self.separate(Shape::Literal, &attrs);
                self.metadata_lines(&attrs, None, &[]);
                for line in content.split('\n') {
                    self.put_line(&format!("{indent}{line}"));
                }
                return;
            }
            BlockForm::Delimited(fence) if fence.starts_with("```") => {
                let language = match event {
                    Event::StartCodeBlock { language, .. } => language.as_deref().unwrap_or(""),
                    _ => "",
                };
                let opening = format!("```{language}");
                let taken = content.lines().any(|line| line.trim_ascii_end() == "```");
                if matches!(event, Event::StartCodeBlock { literal: false, .. })
                    && block::delimiter(&opening).is_some()
                    && !taken
                {
                    self.separate(Shape::Other, &attrs);
                    self.metadata_lines(&attrs, None, &[]);
                    self.fenced(&opening, content, "```");
                    return;
                }
            }
            _ => {}
        }
        let (base, delimiter) = self.choose_delimiter(event, &form, content);
        let (style, positional) = style_for(event, base).unwrap_or_default();
        self.separate(Shape::Other, &attrs);
        self.metadata_lines(&attrs, style, &positional);
        self.fenced(&delimiter, content, &delimiter);
    }

    fn fenced(&mut self, opening: &str, content: &str, closing: &str) {
        self.put_line(opening);
        if content.contains('\r') {
            self.lose("carriage returns are read back as part of line ends");
        }
        // The delimiter of a block around this one ends both.
        let ends = |line: &str| {
            block::delimiter(line.trim_ascii_end()).is_some() && self.is_open(line.trim_ascii_end())
        };
        if content.lines().any(ends) {
            let lines = content.split('\n').map(|line| {
                let space = if ends(line) { " " } else { "" };
                format!("{space}{line}")
            });
            let content = lines.collect::<Vec<_>>().join("\n");
            self.lose("a line that would end an enclosing block is indented");
            self.put_line(&content);
        } else if !content.is_empty() {
            self.put_line(content);
        }
        self.put_line(closing);
    }

    /// Open a delimited block. `content` is what it has to differ from.
    fn open(&mut self, start: &Event<'_>, content: &str) {
        let (attrs, form) = metadata(start);
        let (base, delimiter) = self.choose_delimiter(start, &form, content);
        if delimiter == "--" && self.is_open("--") {
            self.lose("an open block inside an open block is written as its content alone");
            self.stack.push(Context::Transparent);
            return;
        }
        let (style, positional) = style_for(start, base).unwrap_or_default();
        self.separate(Shape::Other, &attrs);
        self.metadata_lines(&attrs, style, &positional);
        self.put_line(&delimiter);
        self.stack.push(Context::Blocks {
            delimiter: Some(delimiter),
            previous: Previous::None,
        });
    }

    /// Write the held block as a delimited block, because it has more content.
    fn release(&mut self) {
        if let Some(held) = self.held.take() {
            self.open_held(held);
        }
    }

    fn open_held(&mut self, held: Held) {
        let Held { start, paragraph } = held;
        let verse = matches!(start, Event::StartBlockquote { verse: true, .. });
        match paragraph {
            Some(paragraph) if verse => {
                let text = self.render(paragraph, Place::Verse, &None, "");
                self.open(&start, &text);
                self.separate(Shape::Other, &None);
                self.put_line(&text);
            }
            Some(paragraph) => {
                self.open(&start, "");
                self.paragraph(paragraph, None);
            }
            None => self.open(&start, ""),
        }
    }

    /// Write a held block that turned out to have at most one paragraph.
    fn close_held(&mut self, held: Held) {
        let (attrs, form) = metadata(&held.start);
        let Held {
            start,
            paragraph: Some(paragraph),
        } = held
        else {
            self.open_held(held);
            self.close();
            return;
        };
        let has_style = attrs.as_ref().is_some_and(|attrs| attrs.style.is_some());
        if let (
            BlockForm::Prefixed,
            Event::StartDiv {
                kind: DivKind::Admonition(name),
                ..
            },
        ) = (&form, &start)
            && !has_style
        {
            let text = self.render(paragraph, Place::Prefixed, &None, "");
            self.separate(Shape::Other, &attrs);
            self.metadata_lines(&attrs, None, &[]);
            self.put_line(&format!("{name}: {text}"));
            return;
        }
        if form == BlockForm::Quoted
            && !has_style
            && let Ok(Some(credit)) = credit_line(&start)
        {
            let text = self.render(paragraph.clone(), Place::Prefixed, &None, "");
            let source = format!("\"{text}\"\n{credit}");
            let read = block::quoted_paragraph(&source);
            if read.is_some_and(|(range, _)| source[range] == text) && self.fits_paragraph(&source)
            {
                self.separate(Shape::Other, &attrs);
                self.metadata_lines(&attrs, None, &[]);
                self.put_line(&source);
                return;
            }
        }
        let verse = matches!(start, Event::StartBlockquote { verse: true, .. });
        if verse || form == BlockForm::Paragraph {
            let styled = Some(Box::new(BlockAttrs {
                style: Some(String::new()),
                ..BlockAttrs::default()
            }));
            let place = if verse {
                Place::Verse
            } else {
                Place::Paragraph
            };
            let text = self.render(paragraph, place, &styled, "");
            if form == BlockForm::Paragraph && (!verse || self.fits_paragraph(&text)) {
                let (style, positional) = style_for(&start, Base::Paragraph).unwrap_or_default();
                self.separate(Shape::Other, &attrs);
                self.metadata_lines(&attrs, style, &positional);
                self.put_line(&text);
                return;
            }
            self.open(&start, &text);
            self.separate(Shape::Other, &None);
            if !text.is_empty() {
                self.put_line(&text);
            }
            self.close();
            return;
        }
        self.open(&start, "");
        self.paragraph(paragraph, None);
        self.close();
    }

    /// Write a Markdown quote whose content is `content`, with delimiters if
    /// that has something the other form can't express.
    fn end_markdown(&mut self, start: &Event<'_>, content: &str) {
        let (attrs, _) = metadata(start);
        let content = content.trim_ascii_end();
        let credit = credit_line(start);
        let last = content.rsplit('\n').next().unwrap_or("");
        let mut quoted = String::new();
        for line in content.split('\n') {
            quoted.push_str(if line.is_empty() { ">\n" } else { "> " });
            if !line.is_empty() {
                quoted.push_str(line);
                quoted.push('\n');
            }
        }
        if let Ok(Some(credit)) = &credit {
            quoted.push_str("> ");
            quoted.push_str(credit);
        }
        let quoted = quoted.trim_ascii_end();
        let fits = credit.is_ok()
            && !(credit == Ok(None) && last.starts_with("-- "))
            && quoted.starts_with("> ")
            && attrs.as_ref().is_none_or(|attrs| attrs.style.is_none())
            && self.fits_paragraph(quoted);
        if fits {
            self.separate(Shape::Other, &attrs);
            self.metadata_lines(&attrs, None, &[]);
            self.put_line(quoted);
            return;
        }
        let (base, delimiter) = self.choose_delimiter(start, &BlockForm::Markdown, content);
        let (style, positional) = style_for(start, base).unwrap_or_default();
        self.separate(Shape::Other, &attrs);
        self.metadata_lines(&attrs, style, &positional);
        self.fenced(&delimiter, content, &delimiter);
    }

    // ── Lists ─────────────────────────────────────────────────────────────────

    /// The lists around the current position up to the next delimited block.
    fn enclosing_lists(&self) -> impl Iterator<Item = &Context> {
        let contexts = self.stack.iter().rev();
        contexts.take_while(|context| !matches!(context, Context::Blocks { .. }))
    }

    fn start_list(&mut self, ordered: bool, marker: String, attrs: Attrs) {
        let is_callout = block::ordered_kind(&marker) == Some(ListKind::Callout);
        let shape = if ordered && is_callout {
            Shape::CalloutList
        } else {
            Shape::List
        };
        self.separate(shape, &attrs);
        self.metadata_lines(&attrs, None, &[]);
        let enclosing: Vec<ListKind> = self
            .enclosing_lists()
            .filter_map(|context| match context {
                Context::List { kind, .. } => Some(kind.clone()),
                _ => None,
            })
            .collect();
        let kind_of = |marker: &str| {
            let line = format!("{marker} x");
            match block::list_line(&line)?.kind {
                block::LineKind::Item(kind) => Some(kind),
                block::LineKind::Term(_) => None,
            }
        };
        let asked = kind_of(&marker);
        let is_numbered = matches!(
            asked,
            Some(
                ListKind::Arabic
                    | ListKind::LowerAlpha
                    | ListKind::UpperAlpha
                    | ListKind::LowerRoman
                    | ListKind::UpperRoman
                    | ListKind::Callout
            )
        );
        let own = asked.filter(|kind| {
            matches!(kind, ListKind::Bullet(_)) != ordered && !enclosing.contains(kind)
        });
        if own.is_none() && is_numbered {
            self.lose("the numbering of a list inside a list with the same one is dropped");
        }
        let (marker, kind) = own.map(|kind| (marker, kind)).unwrap_or_else(|| {
            let mark = if ordered { "." } else { "*" };
            let mut marker = mark.to_string();
            loop {
                let kind = if ordered {
                    ListKind::Dots(marker.len())
                } else {
                    ListKind::Bullet(marker.clone())
                };
                if !enclosing.contains(&kind) {
                    return (marker, kind);
                }
                marker.push_str(mark);
            }
        });
        self.stack.push(Context::List {
            marker,
            kind,
            tail: 0,
        });
    }

    fn definition_marker(&mut self, marker: String) -> String {
        let enclosing: Vec<&str> = self
            .enclosing_lists()
            .filter_map(|context| match context {
                Context::DefinitionList { marker, .. } => Some(marker.as_str()),
                _ => None,
            })
            .collect();
        let markers = ["::", ":::", "::::", ";;"];
        if markers.contains(&marker.as_str()) && !enclosing.contains(&marker.as_str()) {
            return marker;
        }
        let free = markers.iter().find(|marker| !enclosing.contains(marker));
        let marker = free.unwrap_or(&"::").to_string();
        if free.is_none() {
            self.lose("description lists nest at most four deep");
        }
        marker
    }

    fn start_item(&mut self, checked: Option<bool>) {
        let Some(Context::List { marker, kind, .. }) = self.stack.last_mut() else {
            return;
        };
        let bullet = matches!(kind, ListKind::Bullet(_));
        let own = marker.clone();
        *marker = next_marker(marker, kind);
        self.put(&own);
        self.put(match checked {
            None => " ",
            Some(false) => " [ ] ",
            Some(true) => " [x] ",
        });
        self.stack.push(Context::Item {
            first: true,
            description: false,
            checkbox: bullet && checked.is_none(),
            tail: 0,
        });
    }

    fn term(&mut self, text: Markup) {
        let Some(Context::DefinitionList { marker, .. }) = self.stack.last() else {
            return self.paragraph(text, None);
        };
        let marker = marker.clone();
        if std::mem::take(&mut self.term_open) {
            self.put("\n");
        }
        let text = self.render(text, Place::Term, &None, &marker);
        self.put(&format!("{text}{marker}"));
        self.term_open = true;
    }

    fn close(&mut self) {
        if self.stack.len() < 2 {
            return;
        }
        match self.stack.pop() {
            Some(Context::Blocks { delimiter, .. }) => {
                if let Some(delimiter) = delimiter {
                    self.put_line(&delimiter);
                }
            }
            Some(Context::Item {
                first,
                description,
                tail: own,
                ..
            }) => {
                if first && !description {
                    self.put_line("{empty}");
                }
                if let Some(Context::List { tail, .. } | Context::DefinitionList { tail, .. }) =
                    self.stack.last_mut()
                {
                    *tail = own;
                }
            }
            Some(Context::List { tail: own, .. } | Context::DefinitionList { tail: own, .. }) => {
                if std::mem::take(&mut self.term_open) {
                    self.put("\n");
                }
                if let Some(Context::Item { tail, .. }) = self.context() {
                    *tail = own + 1;
                }
            }
            Some(Context::Table(table)) => self.end_table(*table),
            Some(Context::Markdown(start)) => {
                let content = self.buffers.pop().unwrap_or_default();
                self.end_markdown(&start, &content);
            }
            Some(Context::Transparent) | None => {}
        }
    }

    // ── Tables ────────────────────────────────────────────────────────────────

    fn start_table(&mut self, delimiter: String, attrs: Attrs) {
        self.separate(Shape::Other, &attrs);
        let mut delimiter = match block::delimiter(&delimiter) {
            Some(Delimiter::Table) => delimiter,
            _ if self.is_open("|===") => "!===".to_string(),
            _ => "|===".to_string(),
        };
        while self.is_open(&delimiter) {
            delimiter.push('=');
        }
        let (format, separator) = table::format_of(&delimiter, attrs.as_deref());
        let columns = table::columns_of(attrs.as_deref()).map(|columns| columns.styles);
        self.stack.push(Context::Table(Box::new(TableContext {
            delimiter,
            attrs,
            format,
            separator,
            column_count: columns.as_ref().map_or(0, Vec::len),
            columns,
            is_header: false,
            row: Vec::new(),
            rows: 0,
            spans: Vec::new(),
            missing: 0,
        })));
    }

    fn start_row(&mut self, is_header: bool) {
        self.settle();
        let Some(Context::Table(table)) = self.stack.last_mut() else {
            return;
        };
        table.is_header = is_header;
        let missing = std::mem::take(&mut table.missing);
        let misplaced = is_header && table.rows > 0;
        if misplaced {
            table.is_header = false;
        }
        if misplaced {
            self.lose("only the first row of a table can be a header");
        }
        if missing > 0 {
            self.lose("a table row with too few cells is filled with empty ones");
        }
        let Some(Context::Table(table)) = self.stack.last() else {
            return;
        };
        if missing > 0 {
            let separator = table.separator.to_string();
            let cells = match table.format {
                Format::Psv => vec![separator; missing].join(" "),
                _ => vec![separator; missing.saturating_sub(1)].concat(),
            };
            self.put_line(&cells);
        }
    }

    fn end_cell(&mut self) {
        self.release();
        let text = self.text.take();
        self.leaf = None;
        if self.buffers.len() < 2 || self.stack.len() < 2 {
            return;
        }
        let has_blocks = self.buffers.last().is_some_and(|cell| !cell.is_empty());
        let Some(Context::Table(table)) = self.stack.get(self.stack.len() - 2) else {
            return;
        };
        let columns = table.columns.as_deref().unwrap_or(&[]);
        let column = table.row.len().saturating_sub(1);
        let style = table
            .row
            .last()
            .and_then(|(spec, _)| table::cell_style(spec, columns, column, table.is_header));
        if let Some(text) = text {
            if has_blocks {
                self.paragraph(text, None);
            } else {
                let place = if style == Some('l') {
                    Place::Literal
                } else {
                    Place::Cell
                };
                let text = self.render(text, place, &None, "");
                self.put(&text);
            }
        }
        self.stack.pop();
        let content = self.buffers.pop().unwrap_or_default();
        let mut loss = None;
        if let Some(Context::Table(table)) = self.stack.last_mut()
            && let Some((spec, cell)) = table.row.last_mut()
        {
            if has_blocks && style != Some('a') {
                if table.is_header {
                    loss = Some("blocks in a header row read back as text");
                } else if spec.style.is_some() {
                    loss = Some("the style of a table cell with blocks is dropped");
                }
                spec.style = Some('a');
            }
            if table.format != Format::Psv && *spec != CellSpec::default() {
                loss = Some("cells of a CSV or DSV table can't have a style or span");
            }
            if table.format == Format::Dsv && content.trim_ascii_end().contains('\n') {
                loss = Some("line ends inside a DSV table cell are written as spaces");
            }
            *cell = content.trim_ascii_end().to_string();
        }
        if let Some(loss) = loss {
            self.lose(loss);
        }
    }

    fn end_row(&mut self) {
        let Some(Context::Table(table)) = self.stack.last_mut() else {
            return;
        };
        let row = std::mem::take(&mut table.row);
        if row.is_empty() {
            return;
        }
        let separator = table.separator;
        let line = match table.format {
            Format::Psv => {
                let cells = row.iter().map(|(spec, text)| {
                    let text = text.replace(separator, &format!("\\{separator}"));
                    format!("{}{separator}{text}", spec_source(spec))
                });
                cells.collect::<Vec<_>>().join(" ")
            }
            Format::Csv => {
                let cells = row.iter().map(|(_, text)| {
                    let special = |c| c == separator || matches!(c, '"' | '\n' | '\r');
                    if text.contains(special) || (row.len() == 1 && text.is_empty()) {
                        format!("\"{}\"", text.replace('"', "\"\""))
                    } else {
                        text.clone()
                    }
                });
                cells.collect::<Vec<_>>().join(&separator.to_string())
            }
            Format::Dsv => {
                let cells = row.iter().map(|(_, text)| {
                    single_line(text).replace(separator, &format!("\\{separator}"))
                });
                cells.collect::<Vec<_>>().join(&separator.to_string())
            }
        };

        for span in &mut table.spans {
            span.0 -= 1;
        }
        let taken: usize = table.spans.iter().map(|span| span.1).sum();
        let own: usize = row.iter().map(|(spec, _)| spec.colspan.max(1)).sum();
        table.spans.extend(
            row.iter()
                .filter(|(spec, _)| spec.rowspan > 1)
                .map(|(spec, _)| (spec.rowspan - 1, spec.colspan.max(1))),
        );
        // `taken` includes the cells that end in this row.
        table.spans.retain(|span| span.0 > 0);
        let is_first = table.rows == 0;
        table.rows += 1;
        if table.column_count == 0 {
            table.column_count = own;
        }
        table.missing = table.column_count.saturating_sub(own + taken);
        let too_wide = own + taken > table.column_count;

        let is_header = table.is_header;
        let mut attrs = table.attrs.clone();
        let delimiter = table.delimiter.clone();
        let has_columns = table.columns.is_some();
        if too_wide {
            self.lose("a table row with too many cells reads back as two rows");
        }
        let ends = |line: &str| {
            block::delimiter(line.trim_ascii_end()).is_some() && self.is_open(line.trim_ascii_end())
        };
        let line = if line.lines().any(ends) {
            let lines = line.split('\n').map(|line| {
                let space = if ends(line) { " " } else { "" };
                format!("{space}{line}")
            });
            let line = lines.collect::<Vec<_>>().join("\n");
            self.lose("a line that would end an enclosing block is indented");
            line
        } else {
            line
        };
        if is_first {
            let has_option = attrs.as_ref().is_some_and(|a| a.has_option("header"));
            let mut blank = false;
            if !has_columns {
                let (_, before_last) = row.split_last().unwrap_or((&row[0], &[]));
                if before_last.iter().any(|(_, text)| text.contains('\n')) {
                    // Without this, the first line gives the number of columns.
                    let cols = format!("{own}*");
                    let rest = &mut attrs.get_or_insert_default().rest;
                    rest.named.push(("cols".to_string(), cols));
                }
            }
            if is_header && !has_option {
                if line.contains('\n') {
                    let attrs = attrs.get_or_insert_default();
                    attrs.options.push("header".to_string());
                } else {
                    blank = true;
                }
            }
            self.metadata_lines(&attrs, None, &[]);
            self.put_line(&delimiter);
            self.put_line(&line);
            if blank {
                self.put("\n");
            }
        } else {
            self.put_line(&line);
        }
    }

    fn end_table(&mut self, table: TableContext) {
        if table.rows == 0 {
            self.metadata_lines(&table.attrs, None, &[]);
            self.put_line(&table.delimiter);
        }
        self.put_line(&table.delimiter);
    }
}

fn spec_source(spec: &CellSpec) -> String {
    let mut out = String::new();
    match (spec.colspan.max(1), spec.rowspan.max(1)) {
        (1, 1) => {}
        (columns, 1) => out.push_str(&format!("{columns}+")),
        (1, rows) => out.push_str(&format!(".{rows}+")),
        (columns, rows) => out.push_str(&format!("{columns}.{rows}+")),
    }
    out.extend(spec.halign);
    if let Some(valign) = spec.valign {
        out.push('.');
        out.push(valign);
    }
    out.extend(spec.style);
    out
}
