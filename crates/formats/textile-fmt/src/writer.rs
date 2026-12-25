//! Streaming writer: [`TextileEvent`]s in, Textile out.
//!
//! Every event is written when it arrives; the only thing held back is white
//! space, until it is known whether text follows it. Characters of text that
//! would be read as markup are written as character references.
//!
//! What Textile has no syntax for is written as the closest thing it has:
//! blocks in a list item become lines of the item, a code block among them
//! inline code. Within `bc.` and its like nothing can be escaped, so a line
//! that looks like a signature is indented by a space if it follows a blank
//! line.
//!
//! ```no_run
//! use textile_fmt::{TextileEvent, writer::Writer};
//!
//! let mut w = Writer::new(Vec::new());
//! w.write_event(TextileEvent::StartHeading { level: 1, attrs: Default::default() });
//! w.write_event(TextileEvent::Text("Hello".into()));
//! w.write_event(TextileEvent::EndHeading);
//! assert_eq!(w.finish(), b"h1. Hello\n\n");
//! ```

use std::io::{self, Write};

use crate::ast::{Align, BlockAttrs, DefinitionStyle, PhraseKind, RowGroupKind};
use crate::events::TextileEvent;
use crate::inline::{
    acronym_len, closes_before, is_delimiter, is_word, opens_after, verbatim_after,
};
use crate::syntax::{self, Allow, ItemKind, scan_attrs};

/// Output is handed to the sink in pieces of about this size, and whenever a
/// block, list item or row ends.
const CHUNK: usize = 4096;

enum Frame {
    Paragraph {
        empty: bool,
        /// Without a signature or bare, and not within another block.
        plain: bool,
    },
    /// A heading, footnote or endnote.
    Text,
    Caption,
    Quote {
        extended: bool,
        first: bool,
    },
    List {
        style: ListStyle,
        first: bool,
    },
    /// A list item, term or description.
    Item {
        empty: bool,
    },
    Table {
        first_line: bool,
        first_row: bool,
    },
    Row {
        first: bool,
        /// Until the first cell is written.
        attrs: Option<BlockAttrs>,
    },
    Cell {
        empty: bool,
    },
    Phrase {
        kind: PhraseKind,
        bracketed: bool,
    },
    Link {
        url: String,
        title: Option<String>,
        bracketed: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListStyle {
    Bullet,
    Ordered,
    Definitions,
    RedCloth,
}

/// What the position in the output means to the parser.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    /// In the middle of text.
    Inner,
    /// At the start of inline content, where white space is dropped.
    Start,
    /// Also at the start of a line, where a list or table can begin.
    Line,
    /// Also at the start of a cell, where its attributes can be.
    Cell,
    /// Also at the start of a block, where a signature can be.
    Block,
}

/// See the [module documentation](self).
pub struct Writer<W: Write> {
    sink: W,
    error: Option<io::Error>,
    out: String,
    stack: Vec<Frame>,
    /// Where in `out` the open paragraph starts, if it is
    /// [plain](Frame::Paragraph) and none of it has been handed on.
    paragraph_at: Option<usize>,
    /// The last block was extended, so the next one needs a signature.
    after_extended: bool,
    position: Position,
    /// The last character written.
    last: char,
    /// White space not written yet.
    space: String,
    /// The last thing written is a URL, which would take in what follows.
    after_url: bool,
    /// A `!` that could begin an image was written at the end of some text.
    image_open: bool,
    /// A `"` that could begin a link was written.
    quote_open: bool,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            error: None,
            out: String::new(),
            stack: Vec::new(),
            paragraph_at: None,
            after_extended: false,
            position: Position::Block,
            last: '\n',
            space: String::new(),
            after_url: false,
            image_open: false,
            quote_open: false,
        }
    }

    /// Write out what is left and return the sink. I/O errors are ignored; use
    /// [`try_finish`](Self::try_finish) to see them.
    pub fn finish(mut self) -> W {
        self.flush();
        self.sink
    }

    /// Write out what is left and return the sink, or the first I/O error.
    pub fn try_finish(mut self) -> io::Result<W> {
        self.flush();
        match self.error {
            Some(e) => Err(e),
            None => Ok(self.sink),
        }
    }

    fn flush(&mut self) {
        if self.error.is_none()
            && let Err(e) = self.sink.write_all(self.out.as_bytes())
        {
            self.error = Some(e);
        }
        self.out.clear();
        self.paragraph_at = None;
    }

    pub fn write_event(&mut self, event: TextileEvent<'_>) {
        let ends_unit = matches!(
            event,
            TextileEvent::EndParagraph
                | TextileEvent::EndHeading
                | TextileEvent::EndListItem
                | TextileEvent::EndTableRow
                | TextileEvent::EndFootnoteDef
                | TextileEvent::EndNoteDef
                | TextileEvent::EndDefinitionDesc
                | TextileEvent::EndList
                | TextileEvent::EndTable
                | TextileEvent::EndDefinitionList
                | TextileEvent::EndBlockquote
        );
        self.process(event);
        if ends_unit || self.out.len() >= CHUNK || self.stack.is_empty() {
            self.flush();
        }
    }

    // ── Output ────────────────────────────────────────────────────────────────

    /// Write markup.
    fn put(&mut self, s: &str) {
        if let Some(c) = s.chars().next_back() {
            self.out.push_str(s);
            self.last = c;
            self.after_url = false;
        }
    }

    fn put_reference(&mut self, c: char) {
        match c {
            '"' => self.put("&quot;"),
            '&' => self.put("&amp;"),
            '<' => self.put("&lt;"),
            c => self.put(&format!("&#{};", c as u32)),
        }
    }

    /// Write the space held back, followed by more on the same line.
    fn put_space(&mut self) {
        let space = std::mem::take(&mut self.space);
        self.put(&space);
    }

    /// Write the space held back where trailing space would be dropped.
    fn put_final_space(&mut self) {
        let mut space = std::mem::take(&mut self.space);
        if let Some(c) = space.pop() {
            self.put(&space);
            self.put_reference(c);
        }
    }

    /// Get ready to write an inline construct.
    fn begin_inline(&mut self) {
        self.put_space();
        self.position = Position::Inner;
        for frame in self.stack.iter_mut().rev() {
            match frame {
                Frame::Paragraph { empty, .. } | Frame::Item { empty } | Frame::Cell { empty } => {
                    *empty = false
                }
                _ => {}
            }
        }
    }

    fn attrs(&mut self, attrs: &BlockAttrs) {
        // Leave out the characters that would end the attribute.
        let clean = |s: &Option<String>, barred: &[char]| {
            s.as_deref()
                .unwrap_or_default()
                .replace(['\n', '\r'], "")
                .replace(barred, "")
        };
        let class = clean(&attrs.class, &['(', ')', '#']);
        let id = clean(&attrs.id, &['(', ')']);
        let style = clean(&attrs.style, &['{', '}']);
        let lang = clean(&attrs.lang, &['[', ']']);
        if attrs.id.is_some() {
            self.put(&format!("({class}#{id})"));
        } else if !class.is_empty() {
            self.put(&format!("({class})"));
        }
        if !style.is_empty() {
            self.put(&format!("{{{style}}}"));
        }
        if !lang.is_empty() {
            self.put(&format!("[{lang}]"));
        }
        for _ in 0..attrs.indent_left {
            self.put("(");
        }
        for _ in 0..attrs.indent_right {
            self.put(")");
        }
        if let Some(align) = attrs.align {
            self.put(align.marker());
        }
        if let Some(valign) = attrs.valign {
            self.put(valign.marker().encode_utf8(&mut [0; 4]));
        }
    }

    // ── Blocks ────────────────────────────────────────────────────────────────

    /// Separate a block from what comes before it. `signed` blocks have a
    /// signature of their own.
    fn begin_block(&mut self, signed: bool) {
        let position = std::mem::replace(&mut self.position, Position::Block);
        if !self.in_cell() {
            // Links and images can't reach over the edges of a block, but over
            // those of a cell.
            self.image_open = false;
            self.quote_open = false;
        }
        match self.stack.last_mut() {
            Some(Frame::Cell { empty }) => {
                if std::mem::replace(empty, false) {
                    self.position = position;
                } else {
                    self.put("\n");
                    self.position = Position::Line;
                }
            }
            Some(Frame::Quote { extended, first }) => {
                if std::mem::take(first) {
                    self.position = Position::Line;
                } else if *extended {
                    self.put("\n\n");
                } else {
                    self.put("\n");
                    self.position = Position::Line;
                }
            }
            Some(Frame::Item { empty }) => {
                if !std::mem::replace(empty, false) {
                    self.put("\n");
                }
                self.position = Position::Line;
            }
            _ => {
                if self.after_extended && !signed {
                    // Without this, the block would continue the extended one.
                    self.put("###. \n\n");
                }
                self.after_extended = false;
            }
        }
    }

    fn end_block(&mut self) {
        self.position = Position::Block;
        if !matches!(
            self.stack.last(),
            Some(Frame::Quote { .. } | Frame::Item { .. } | Frame::Cell { .. })
        ) {
            self.put("\n\n");
        }
    }

    fn nested(&self) -> bool {
        !self.stack.is_empty()
    }

    /// Write a signature with attributes; the text follows.
    fn sign(&mut self, tag: &str, attrs: &BlockAttrs) {
        self.put(tag);
        self.attrs(attrs);
        self.put(". ");
        self.position = Position::Start;
    }

    /// `bc.`, `pre.`, `notextile.` or `###.`
    fn verbatim_block(&mut self, tag: &str, attrs: &BlockAttrs, content: &str) {
        self.begin_block(true);
        let content = content.trim_end_matches(['\n', '\r']);
        let blank_line = content.split('\n').skip(1).any(syntax::is_blank);
        self.put(tag);
        self.attrs(attrs);
        self.put(if blank_line { ".. " } else { ". " });
        let mut after_blank = false;
        for (i, line) in content.split('\n').enumerate() {
            if i > 0 {
                self.put("\n");
                if after_blank && syntax::signature(line).is_some() {
                    // There is no way to escape a signature here.
                    self.put(" ");
                }
            }
            self.put(line);
            after_blank = i > 0 && syntax::is_blank(line);
        }
        self.after_extended = blank_line;
        self.end_block();
    }

    /// How many lists are open, within the open cell if there is one.
    fn list_depth(&self) -> usize {
        self.stack
            .iter()
            .rev()
            .take_while(|f| !matches!(f, Frame::Cell { .. }))
            .filter(|f| matches!(f, Frame::List { .. }))
            .count()
    }

    fn start_list(&mut self, style: ListStyle) {
        let first = self.list_depth() == 0;
        if first {
            self.begin_block(false);
        }
        self.stack.push(Frame::List { style, first });
    }

    fn end_list(&mut self) {
        self.stack.pop();
        if self.list_depth() == 0 {
            self.end_block();
        }
    }

    fn start_item(&mut self, kind: ItemKind, number: &str, attrs: &BlockAttrs) {
        let depth = self.list_depth().clamp(1, syntax::MAX_LIST_DEPTH);
        if let Some(Frame::List { style, first }) = self.stack.last_mut() {
            let first = std::mem::take(first);
            if *style == ListStyle::RedCloth {
                if kind == ItemKind::Description {
                    self.put(if first { "- :=" } else { "" });
                } else {
                    self.begin_line(first);
                    self.put("-");
                    self.attrs(&inline_attrs(attrs));
                }
            } else {
                self.begin_line(first);
                let marker = match kind {
                    ItemKind::Bullet => "*",
                    ItemKind::Ordered => "#",
                    ItemKind::Term => ";",
                    ItemKind::Description => ":",
                };
                self.put(&marker.repeat(depth));
                self.put(number);
                self.attrs(&inline_attrs(attrs));
            }
            self.put(" ");
        }
        self.position = Position::Start;
        self.stack.push(Frame::Item { empty: true });
    }

    /// Start a line of a list or table that has lines before it unless `first`.
    fn begin_line(&mut self, first: bool) {
        if !first {
            self.put("\n");
        }
    }

    fn begin_table_line(&mut self) {
        if let Some(Frame::Table { first_line, .. }) = self.stack.last_mut() {
            let first = std::mem::take(first_line);
            self.begin_line(first);
        }
    }

    /// Give the open paragraph a signature after all, without which it would be
    /// read as something else. Returns whether it has one now, or needs none.
    fn sign_paragraph(&mut self) -> bool {
        if let Some(Frame::Paragraph { plain, .. }) = self.stack.first_mut()
            && *plain
        {
            let Some(at) = self.paragraph_at.take() else {
                return false;
            };
            *plain = false;
            self.out.insert_str(at, "p. ");
        }
        true
    }

    fn end_content(&mut self) {
        self.put_final_space();
        self.stack.pop();
    }

    fn process(&mut self, event: TextileEvent<'_>) {
        use TextileEvent as E;
        match event {
            E::StartParagraph { attrs, bare } => {
                let top = !self.nested();
                let bare = top && bare;
                let signed = top && !bare && (self.after_extended || !attrs.is_empty());
                self.begin_block(signed);
                if signed {
                    self.sign("p", &attrs);
                    self.position = Position::Line;
                } else if bare {
                    self.put(" ");
                    self.position = Position::Start;
                }
                let plain = top && !signed && !bare;
                self.paragraph_at = plain.then_some(self.out.len());
                self.stack.push(Frame::Paragraph {
                    empty: plain,
                    plain,
                });
            }
            E::EndParagraph => {
                self.put_final_space();
                if let Some(Frame::Paragraph { empty: true, .. }) = self.stack.pop() {
                    self.put("p. ");
                }
                self.paragraph_at = None;
                self.end_block();
            }

            E::StartHeading { level, attrs } => {
                let nested = self.nested();
                self.begin_block(true);
                if !nested {
                    self.sign(&format!("h{}", level.clamp(1, 6)), &attrs);
                }
                self.stack.push(Frame::Text);
            }
            E::StartFootnoteDef { label, attrs } => {
                self.begin_block(true);
                self.sign(&format!("fn{label}"), &attrs);
                self.stack.push(Frame::Text);
            }
            E::StartNoteDef {
                label,
                backlinks,
                attrs,
            } => {
                self.begin_block(false);
                let link = backlinks.map(String::from).unwrap_or_default();
                self.sign(&format!("note#{label}{link}"), &inline_attrs(&attrs));
                self.stack.push(Frame::Text);
            }
            E::EndHeading | E::EndFootnoteDef | E::EndNoteDef => {
                self.end_content();
                self.end_block();
            }

            E::CodeBlock {
                content,
                preformatted,
                attrs,
            } => {
                if self.nested() {
                    self.begin_block(true);
                    self.code(content.trim_end_matches('\n'));
                    self.end_block();
                } else {
                    let tag = if preformatted { "pre" } else { "bc" };
                    self.verbatim_block(tag, &attrs, &content);
                }
            }
            E::RawBlock { content } => {
                if self.nested() {
                    self.begin_block(true);
                    self.raw(content.trim_end_matches('\n'));
                    self.end_block();
                } else {
                    self.verbatim_block("notextile", &BlockAttrs::default(), &content);
                }
            }
            E::HtmlBlock { content } => {
                if !self.nested() && syntax::is_html_block(&content) {
                    self.begin_block(false);
                    self.put(&content);
                    self.end_block();
                } else {
                    self.process(E::RawBlock { content });
                }
            }
            E::Comment { content } => {
                if !self.nested() {
                    self.verbatim_block("###", &BlockAttrs::default(), &content);
                }
            }
            E::HorizontalRule => {
                self.begin_block(false);
                self.put("---");
                self.end_block();
            }
            E::NoteList {
                attrs,
                start,
                backlinks,
                unreferenced,
            } => {
                self.begin_block(false);
                self.put("notelist");
                self.attrs(&attrs);
                if let Some(c) = start {
                    self.put(&format!(":{c}"));
                }
                if let Some(c) = backlinks {
                    self.put(&c.to_string());
                }
                self.put(if unreferenced { "+." } else { "." });
                self.end_block();
            }
            E::LinkAlias { name, url } => {
                // It needs a line of its own.
                if let Some(Frame::Item { empty } | Frame::Cell { empty }) = self.stack.last_mut() {
                    *empty = false;
                }
                self.begin_block(false);
                self.put(&format!("[{name}]{url}"));
                self.end_block();
            }

            E::StartBlockquote {
                attrs,
                cite,
                extended,
            } => {
                // A quote within a quote or list item has no syntax; its
                // blocks join those around it.
                if !self.nested() {
                    self.begin_block(true);
                    self.put("bq");
                    self.attrs(&attrs);
                    self.put(if extended { ".." } else { "." });
                    if let Some(url) = cite {
                        self.put(":");
                        self.url(&url, "");
                    }
                    self.put(" ");
                }
                // A nested one takes over the separators of the block around it.
                let frame = match self.stack.last_mut() {
                    Some(Frame::Quote { extended, first }) => Frame::Quote {
                        extended: *extended,
                        first: std::mem::take(first),
                    },
                    Some(Frame::Item { empty }) => Frame::Item {
                        empty: std::mem::take(empty),
                    },
                    _ => Frame::Quote {
                        extended,
                        first: true,
                    },
                };
                self.stack.push(frame);
            }
            E::EndBlockquote => {
                let extended =
                    matches!(self.stack.pop(), Some(Frame::Quote { extended: true, .. }));
                if !self.nested() {
                    self.end_block();
                    self.after_extended = extended;
                }
            }

            E::StartList { ordered: true } => self.start_list(ListStyle::Ordered),
            E::StartList { ordered: false } => self.start_list(ListStyle::Bullet),
            E::StartDefinitionList { style } => self.start_list(match style {
                DefinitionStyle::Textile => ListStyle::Definitions,
                DefinitionStyle::RedCloth => ListStyle::RedCloth,
            }),
            E::EndList | E::EndDefinitionList => self.end_list(),
            E::StartListItem { attrs, number } => {
                let ordered = matches!(
                    self.stack.last(),
                    Some(Frame::List {
                        style: ListStyle::Ordered,
                        ..
                    })
                );
                if ordered {
                    let number = number.unwrap_or_default();
                    self.start_item(ItemKind::Ordered, &number, &attrs);
                } else {
                    self.start_item(ItemKind::Bullet, "", &attrs);
                }
            }
            E::StartDefinitionTerm { attrs } => self.start_item(ItemKind::Term, "", &attrs),
            E::StartDefinitionDesc { attrs } => self.start_item(ItemKind::Description, "", &attrs),
            E::EndListItem | E::EndDefinitionDesc | E::EndDefinitionTerm => {
                self.end_content();
                if !self.nested() {
                    self.end_block();
                }
                if matches!(event, E::EndDefinitionTerm)
                    && let Some(Frame::List {
                        style: ListStyle::RedCloth,
                        ..
                    }) = self.stack.last()
                {
                    self.put(" :=");
                }
            }

            E::StartTable { attrs, summary } => {
                self.begin_block(false);
                let mut first_line = true;
                if !attrs.is_empty() || summary.is_some() {
                    self.put("table");
                    self.attrs(&attrs);
                    self.put(".");
                    if let Some(summary) = summary {
                        self.put(" ");
                        self.put(&summary.replace(['\n', '\r'], " "));
                    }
                    first_line = false;
                }
                self.stack.push(Frame::Table {
                    first_line,
                    first_row: true,
                });
            }
            E::EndTable => {
                self.stack.pop();
                self.end_block();
            }
            E::StartTableCaption { attrs } => {
                self.begin_table_line();
                self.put("|=");
                self.attrs(&attrs);
                self.put(". ");
                self.position = Position::Start;
                self.stack.push(Frame::Caption);
            }
            E::TableColumns { spec } => {
                self.begin_table_line();
                self.put("|:");
                self.put(&spec);
                self.put("|");
            }
            E::StartTableRow { attrs, group } => {
                if let Some(group) = group {
                    self.begin_table_line();
                    self.put(match group.kind {
                        RowGroupKind::Head => "|^",
                        RowGroupKind::Body => "|-",
                        RowGroupKind::Foot => "|~",
                    });
                    self.attrs(&group.attrs);
                    self.put(".");
                }
                let mut first = false;
                if let Some(Frame::Table { first_row, .. }) = self.stack.last_mut() {
                    first = std::mem::take(first_row);
                }
                self.stack.push(Frame::Row {
                    first: first && attrs.is_empty(),
                    attrs: Some(attrs),
                });
            }
            E::StartTableCell {
                is_header,
                attrs,
                colspan,
                rowspan,
            } => {
                if let Some(Frame::Row { first, attrs: row }) = self.stack.last_mut()
                    && let Some(row) = row.take()
                {
                    // `|=. ` at the start of a table would be a caption.
                    let caption = *first && !is_header && attrs.align == Some(Align::Center);
                    self.begin_row(&row);
                    self.put(if caption { ". " } else { "" });
                }
                self.put("|");
                self.position = Position::Start;
                if is_header || colspan.is_some() || rowspan.is_some() || !attrs.is_empty() {
                    self.put(if is_header { "_" } else { "" });
                    if let Some(n) = colspan {
                        self.put(&format!("\\{n}"));
                    }
                    if let Some(n) = rowspan {
                        self.put(&format!("/{n}"));
                    }
                    self.attrs(&attrs);
                    self.put(". ");
                    self.position = Position::Line;
                } else {
                    self.position = Position::Cell;
                }
                self.stack.push(Frame::Cell { empty: true });
            }
            E::EndTableCaption | E::EndTableCell => self.end_content(),
            E::EndTableRow => {
                if let Some(Frame::Row { attrs: None, .. }) = self.stack.pop() {
                    self.put("|");
                }
            }

            E::Text(s) => self.text(&s),
            E::StartPhrase {
                kind,
                attrs,
                cite,
                bracketed,
            } => {
                self.begin_inline();
                self.put(if bracketed { "[" } else { "" });
                self.put(kind.delimiter());
                self.attrs(&inline_attrs(&attrs));
                if let Some(cite) = cite.filter(|url| syntax::is_phrase_cite(url, kind)) {
                    self.put(":");
                    self.url(&cite, "");
                    self.put(" ");
                }
                self.stack.push(Frame::Phrase { kind, bracketed });
                self.position = Position::Start;
            }
            E::EndPhrase => {
                self.put_final_space();
                if let Some(Frame::Phrase { kind, bracketed }) = self.stack.pop() {
                    self.put(kind.delimiter());
                    self.put(if bracketed { "]" } else { "" });
                }
                self.position = Position::Inner;
            }
            E::StartLink {
                url,
                title,
                attrs,
                bracketed,
            } => {
                self.begin_inline();
                self.put(if bracketed { "[\"" } else { "\"" });
                self.attrs(&inline_attrs(&attrs));
                self.stack.push(Frame::Link {
                    url,
                    title,
                    bracketed,
                });
                self.position = Position::Start;
            }
            E::EndLink => {
                self.put_final_space();
                if let Some(Frame::Link {
                    url,
                    title,
                    bracketed,
                }) = self.stack.pop()
                {
                    if self.position == Position::Start {
                        // Without text there would be no link.
                        self.put("$");
                    }
                    if let Some(title) = title.filter(|t| !t.is_empty()) {
                        self.put(&format!("({})", parenthesized(&title)));
                    }
                    self.put("\":");
                    self.url(&url, "");
                    self.put(if bracketed { "]" } else { "" });
                    self.after_url = !bracketed;
                }
                self.position = Position::Inner;
            }
            E::InlineCode(s) => self.code(&s),
            E::RawInline { content } => self.raw(&content),
            E::HtmlInline { content } => {
                let first = self.position == Position::Block;
                let unwraps =
                    syntax::is_block_tag(&content) || first && syntax::starts_html_block(&content);
                let splits_cell =
                    content.contains('|') && self.in_cell() && !content.starts_with("<!--");
                if splits_cell || unwraps && !self.sign_paragraph() {
                    // `==` hides the tag.
                    return self.raw(&content);
                }
                self.begin_inline();
                self.put(&content);
            }
            E::InlineImage {
                url,
                alt,
                attrs,
                href,
                bracketed,
            } => {
                self.begin_inline();
                self.put(if bracketed { "[!" } else { "!" });
                self.put(match attrs.align {
                    Some(align @ (Align::Left | Align::Right | Align::Center)) => align.marker(),
                    _ => "",
                });
                self.attrs(&inline_attrs(&attrs));
                self.url(&url, "(!");
                if let Some(alt) = alt.filter(|a| !a.is_empty()) {
                    self.put(&format!("({})", parenthesized(&alt)));
                }
                self.put("!");
                let linked = href.is_some();
                if let Some(href) = href {
                    self.put(":");
                    self.url(&href, "");
                }
                self.put(if bracketed { "]" } else { "" });
                self.after_url = linked && !bracketed;
            }
            E::FootnoteRef { label, linked } => {
                self.begin_inline();
                self.put(&format!("[{label}{}]", if linked { "" } else { "!" }));
            }
            E::NoteRef {
                label,
                attrs,
                linked,
            } => {
                self.begin_inline();
                self.put("[");
                self.attrs(&inline_attrs(&attrs));
                self.put(&format!("#{label}{}]", if linked { "" } else { "!" }));
            }
            E::LineBreak | E::SoftBreak => {
                self.put_final_space();
                if self.position != Position::Inner {
                    // A newline would leave a blank line, which ends the block.
                    if self.position == Position::Block {
                        self.sign_paragraph();
                    }
                    self.put("<br />");
                    self.position = Position::Inner;
                } else if matches!(event, E::LineBreak) {
                    self.put("\n");
                    self.position = Position::Line;
                } else {
                    self.put("\n ");
                    self.position = Position::Start;
                }
            }
            E::Acronym { text, title } => {
                self.begin_inline();
                self.put(&format!("{text}({})", parenthesized(&title)));
            }
        }
    }

    fn begin_row(&mut self, attrs: &BlockAttrs) {
        // The row is the innermost frame; its table is around it.
        let len = self.stack.len();
        if len >= 2
            && let Frame::Table { first_line, .. } = &mut self.stack[len - 2]
        {
            let first = std::mem::take(first_line);
            self.begin_line(first);
        }
        if !attrs.is_empty() {
            self.attrs(attrs);
            self.put(". ");
        }
    }

    // ── Inlines ───────────────────────────────────────────────────────────────

    /// Write a URL, percent-encoding what would end it.
    fn url(&mut self, url: &str, also: &str) {
        let mut depth = 0i32;
        let nested = url.chars().all(|c| {
            depth += (c == '[') as i32 - (c == ']') as i32;
            depth >= 0
        }) && depth == 0;
        let mut encoded = String::with_capacity(url.len());
        for c in url.chars() {
            if matches!(c, ' ' | '\t'..='\r')
                || "|^'\"*<".contains(c)
                || also.contains(c)
                || !nested && "[]".contains(c)
            {
                encoded.push_str(&format!("%{:02X}", c as u32));
            } else {
                encoded.push(c);
            }
        }
        self.put(&encoded);
    }

    fn code(&mut self, content: &str) {
        if content.is_empty() {
            return;
        }
        if content.contains('@') {
            self.verbatim("<code>", content, "</code>");
        } else {
            self.verbatim("@", content, "@");
        }
    }

    fn raw(&mut self, content: &str) {
        if content.is_empty() {
            return;
        }
        if content.contains("==") || content.starts_with('=') || content.ends_with('=') {
            self.verbatim("<notextile>", content, "</notextile>");
        } else {
            self.verbatim("==", content, "==");
        }
    }

    fn verbatim(&mut self, open: &str, content: &str, close: &str) {
        self.begin_inline();
        let bracketed = open.len() <= 2 && (self.last == '[' || !verbatim_after(self.last));
        self.put(if bracketed { "[" } else { "" });
        self.put(open);
        // A blank line would end the block.
        for (i, line) in content
            .split('\n')
            .enumerate()
            .filter(|(i, line)| *i == 0 || !syntax::is_blank(line))
        {
            self.put(if i > 0 { "\n" } else { "" });
            self.put(line);
        }
        self.put(close);
        self.put(if bracketed { "]" } else { "" });
    }

    fn encloses(&self, test: impl Fn(&Frame) -> bool) -> bool {
        self.stack.iter().rev().any(test)
    }

    /// Whether a `|` in text would be read as the end of something.
    fn in_cell(&self) -> bool {
        self.encloses(|f| matches!(f, Frame::Cell { .. } | Frame::Caption))
    }

    fn text(&mut self, s: &str) {
        let in_link = self.encloses(|f| matches!(f, Frame::Link { .. }));
        let in_cell = self.in_cell();
        let in_redcloth = self.encloses(|f| {
            matches!(
                f,
                Frame::List {
                    style: ListStyle::RedCloth,
                    ..
                }
            )
        });
        let mut special_next = false;
        let b = s.as_bytes();
        let mut run_end = 0;
        let mut run_escaped = false;
        let mut word_start = 0;
        for (i, c) in s.char_indices() {
            if c == ' ' || c == '\t' {
                if self.position == Position::Inner {
                    self.space.push(c);
                } else {
                    self.begin_inline();
                    self.put_reference(c);
                }
                word_start = i + 1;
                continue;
            }
            let position = self.position;
            let after_url = self.after_url && self.space.is_empty();
            self.begin_inline();
            let rest = &s[i..];
            let next = rest[c.len_utf8()..].chars().next();
            let prev = self.last;
            let opens = position != Position::Inner || opens_after(prev);
            let special = match c {
                c if c.is_ascii_control() => c != '\0',
                '*' | '_' | '-' | '+' | '^' | '~' | '%' | '?' => {
                    if i >= run_end {
                        let len = b[i..].iter().take_while(|&&x| x == b[i]).count();
                        run_end = i + len;
                        let next = s[run_end..].chars().next();
                        run_escaped = self.run_is_markup(b[i], len, next, opens)
                            || (position != Position::Inner || next.is_none())
                                && self.touches_delimiter(c);
                    }
                    run_escaped
                }
                '"' => {
                    let may_link = in_link
                        || self.quote_open
                            && next == Some(':')
                            && !rest[2..].starts_with(|c: char| c.is_ascii_whitespace());
                    self.quote_open |= !may_link;
                    may_link
                }
                ':' => i == 0 && matches!(prev, '"' | '!') || in_redcloth && next == Some('='),
                '@' => opens || verbatim_after(prev) || is_delimiter(prev),
                '=' => {
                    (opens || verbatim_after(prev) || is_delimiter(prev))
                        && matches!(next, None | Some('='))
                        || in_redcloth && next == Some(':')
                }
                // `!url!`, where the URL may turn out to be the next construct.
                '!' => {
                    let ends_image = self.image_open && prev != '!';
                    self.image_open |= next.is_none();
                    ends_image
                        || next.is_some_and(|c| !c.is_ascii_whitespace() && c != '!')
                            && !rest.starts_with("!= ")
                }
                '&' => syntax::reference_len(rest).is_some(),
                '<' => next.is_none_or(|c| c.is_ascii_alphabetic() || c == '/' || c == '!'),
                '|' => in_cell || position != Position::Inner,
                '[' => match next {
                    Some('0'..='9') => position == Position::Inner,
                    Some(_) => {
                        let used = scan_attrs(&rest[1..], Allow::Basic).used;
                        rest[1 + used..].starts_with('#')
                            || position != Position::Inner && syntax::link_alias(rest).is_some()
                    }
                    // With a `]` after the next construct, both would disappear.
                    None => true,
                },
                '(' => {
                    let word = &s[word_start..i];
                    let (bytes, chars) = acronym_len(word);
                    bytes == word.len() && chars >= 3 && word.starts_with(char::is_uppercase)
                }
                // The end of a title.
                ')' => in_link && next.is_none(),
                // Alone, this would stand for the URL.
                '$' => {
                    position != Position::Inner
                        && next.is_none()
                        && matches!(self.stack.last(), Some(Frame::Link { .. }))
                }
                _ => false,
            };
            if !is_word(c) {
                word_start = i + c.len_utf8();
            }
            let special = special
                || std::mem::take(&mut special_next)
                || position != Position::Inner && self.starts_markup(position, rest);
            if special && after_url && matches!(c, '<' | '"') {
                // These end the URL, while a reference would continue it.
                self.put(c.encode_utf8(&mut [0; 4]));
                special_next = true;
            } else if special {
                self.put_reference(c);
            } else {
                self.put(c.encode_utf8(&mut [0; 4]));
            }
        }
    }

    /// Whether a run of delimiters in text could open or close a phrase.
    fn run_is_markup(&self, b: u8, len: usize, next: Option<char>, opens: bool) -> bool {
        // At the end of the text, the run may go on in the next construct.
        let kind = PhraseKind::from_run(b, len);
        if kind.is_none() {
            return next.is_none() && b != b'?' && len < 3 && opens;
        }
        let can_open = opens && next.is_none_or(|c| !c.is_ascii_whitespace());
        let can_close = next.is_none_or(|c| closes_before(c) || c.is_ascii_punctuation())
            && self.encloses(|f| matches!(f, Frame::Phrase { kind: k, .. } if Some(*k) == kind));
        can_open || can_close
    }

    /// Whether text that begins or ends with `c`, at the edge of what encloses
    /// it, would run together with the delimiter there.
    fn touches_delimiter(&self, c: char) -> bool {
        matches!(self.stack.last(), Some(Frame::Phrase { kind, .. }) if kind.delimiter().starts_with(c))
    }

    /// Whether text at a position where markup other than phrases can start
    /// would be read as such.
    fn starts_markup(&self, position: Position, rest: &str) -> bool {
        if let Some(Frame::Phrase { .. } | Frame::Link { .. }) = self.stack.last() {
            // `*.` can begin a list item, `*:` give a source.
            return rest.starts_with(['.', ':']) || scan_attrs(rest, Allow::Basic).used > 0;
        }
        if position == Position::Start {
            return false;
        }
        if position == Position::Cell
            && (rest.starts_with(':') || syntax::cell_start(rest).is_some())
        {
            return true;
        }
        let line = rest.split('\n').next().unwrap_or(rest);
        syntax::list_marker(line).is_some()
            || syntax::redcloth_marker(line).is_some()
            || syntax::row_start(line).is_some()
            || syntax::table_signature(line).is_some()
            || syntax::is_rule(line.trim_end())
            || position == Position::Block
                && (syntax::signature(line).is_some()
                    || syntax::note_start(line).is_some()
                    || syntax::note_list(line).is_some())
    }
}

/// Inline constructs take neither alignment nor padding.
fn inline_attrs(attrs: &BlockAttrs) -> BlockAttrs {
    BlockAttrs {
        class: attrs.class.clone(),
        id: attrs.id.clone(),
        style: attrs.style.clone(),
        lang: attrs.lang.clone(),
        ..BlockAttrs::default()
    }
}

/// Text for between parentheses, where nothing can be escaped.
fn parenthesized(s: &str) -> String {
    let lines: Vec<_> = s.lines().filter(|l| !syntax::is_blank(l)).collect();
    lines.join("\n").replace(')', "]")
}
