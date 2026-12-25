//! Finds what a page loses by being written.
//!
//! ZimWiki has no escapes outside of tables, so whether text can be written
//! depends on everything around it. Rather than predict that, this reads the
//! output back and compares. Where Zim is known to lose what this crate's
//! parser keeps, [`ZimLosses`] looks for the cause instead.

use crate::ast::*;
use crate::emit::{emit, walk_blocks};
use crate::events::Event;
use crate::inline::Style;
use crate::parse::parse_bytes;
use crate::writer::Writer;

impl ZimwikiDoc {
    /// Like `emit`, and reports what reads back differently from the output,
    /// such as text that looks like markup. This costs about as much as
    /// writing and parsing the page, or up to twice that if there are
    /// differences.
    ///
    /// What counts is how this crate reads the output. It reads some things
    /// more leniently than Zim, as the [crate documentation](crate) lists. Of
    /// these, two are reported as well: image addresses with a `?`, which Zim
    /// cuts there, and nested lists that Zim merges with the list before.
    ///
    /// There is one diagnostic for each top-level block that reads back
    /// differently, quoting where the differences start and end. Its severity
    /// is `Info` if they are only whitespace or colons that move out of
    /// italics. Differences without a meaning, such as the order in which
    /// styles are nested, are not reported.
    pub fn emit_checked(&self) -> (Vec<u8>, Vec<Diagnostic>) {
        let output = emit(self);
        let losses = losses(self, &output);
        (output, losses)
    }
}

/// What comes before a block, as far as it matters to how the block is read.
#[derive(Clone, Copy, PartialEq)]
enum Before {
    Nothing,
    Headers,
    Block,
}

fn losses(doc: &ZimwikiDoc, output: &[u8]) -> Vec<Diagnostic> {
    let mut zim = ZimLosses::default();
    walk_blocks(&doc.blocks, &mut |event| zim.event(&event));
    let mut losses = zim.losses;

    let (mut read, _) = parse_bytes(output);
    let headers_kept = doc.headers.len() == read.headers.len()
        && doc
            .headers
            .iter()
            .zip(&read.headers)
            .all(|(a, b)| a.name == b.name && a.value == b.value);
    let mut before = Before::Headers;
    if !headers_kept {
        losses.push(loss("the page headers read back differently".to_string()));
        (read, _) = parse_bytes(&emit_after(Before::Nothing, &doc.blocks));
    }
    if !headers_kept || doc.headers.is_empty() {
        before = Before::Nothing;
    }
    let read = tokens(&read.blocks);
    if tokens(&doc.blocks) == read {
        return losses;
    }

    let mut separately = Vec::new();
    for block in &doc.blocks {
        let block = std::slice::from_ref(block);
        let expected = tokens(block);
        let (page, _) = parse_bytes(&emit_after(before, block));
        let own = usize::from(before == Before::Block);
        let mut found = tokens(page.blocks.get(own..).unwrap_or(&[]));
        if expected != found {
            let mut loss = loss(describe(&expected, &found));
            if without_details(&expected) == without_details(&found) {
                loss.severity = Severity::Info;
            }
            losses.push(loss);
        }
        separately.append(&mut found);
        if before != Before::Block && !emit_after(Before::Nothing, block).is_empty() {
            before = Before::Block;
        }
    }
    if separately != read {
        let place = describe(&separately, &read);
        losses.push(loss(format!("next to other blocks, {place}")));
    }
    losses
}

fn loss(message: String) -> Diagnostic {
    Diagnostic::new(Severity::Warning, message).with_code("zimwiki::reads-differently")
}

fn emit_after(before: Before, blocks: &[Block]) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    match before {
        Before::Nothing => {}
        Before::Headers => writer.write_event(Event::Header {
            name: "Content-Type".to_string(),
            value: "text/x-zim-wiki".into(),
        }),
        Before::Block => {
            writer.write_event(Event::StartParagraph { indent: 0 });
            writer.write_event(Event::Text("x".into()));
            writer.write_event(Event::EndParagraph);
        }
    }
    walk_blocks(blocks, &mut |event| writer.write_event(event));
    writer.finish()
}

/// Says where `expected`, which differs from `found`, does so.
fn describe(expected: &[Token], found: &[Token]) -> String {
    let shared =
        |a: &mut dyn Iterator<Item = (&Token, &Token)>| a.take_while(|(a, b)| a == b).count();
    let start = shared(&mut expected.iter().zip(found));
    let (rest, found) = (&expected[start..], &found[start..]);
    let end = rest.len() - shared(&mut rest.iter().rev().zip(found.iter().rev()));
    let texts = |tokens| <[Token]>::iter(tokens).filter_map(Token::text);
    let Some(mut first) = texts(rest).next() else {
        return "a block reads back differently".to_string();
    };
    let last = texts(&rest[..end]).skip(1).last();
    if let (Some(Token::Piece { .. }), Some(Token::Piece { .. })) = (rest.first(), found.first())
        && let Some(other) = found[0].text()
    {
        let same = first.chars().zip(other.chars()).take_while(|(a, b)| a == b);
        let differing = &first[same.map(|(c, _)| c.len_utf8()).sum()..];
        if !differing.is_empty() {
            first = differing;
        }
    }
    let quote = |text: &str| text.chars().take(60).collect::<String>();
    match last {
        Some(last) => format!(
            "reads back differently from {:?} to {:?}",
            quote(first),
            quote(last)
        ),
        None => format!("reads back differently at {:?}", quote(first)),
    }
}

/// `tokens` without whitespace in text, line breaks at the edges of
/// paragraphs, and the italics of colons.
fn without_details(tokens: &[Token]) -> Vec<Token> {
    let mut out = Vec::new();
    for token in tokens {
        match token {
            Token::Piece {
                styles,
                is_link,
                content: Content::Text(text),
            } => {
                let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                for part in text.split_inclusive(':') {
                    let word = part.trim_end_matches(':');
                    let mut plain = *styles;
                    plain[Style::Italic as usize] = 0;
                    push_text(&mut out, *styles, *is_link, word);
                    push_text(&mut out, plain, *is_link, &part[word.len()..]);
                }
            }
            Token::Break if matches!(out.last(), Some(Token::Paragraph(_))) => {}
            Token::End => {
                while matches!(out.last(), Some(Token::Break)) {
                    out.pop();
                }
                end_unless_empty(&mut out, |token| matches!(token, Token::Paragraph(_)));
            }
            token => out.push(token.clone()),
        }
    }
    out
}

/// Finds what Zim reads differently from this crate.
#[derive(Default)]
struct ZimLosses {
    losses: Vec<Diagnostic>,
    /// For each open list, whether it is ordered and whether its last item
    /// has a nested list.
    lists: Vec<(bool, bool)>,
    /// The nested list that ended right before.
    ended: Option<(bool, bool)>,
}

impl ZimLosses {
    fn event(&mut self, event: &Event<'_>) {
        let ended = self.ended.take();
        match event {
            Event::StartList { ordered, .. } => {
                self.lists.push((*ordered, false));
                self.ended = ended.filter(|(before, _)| before != ordered);
            }
            Event::StartListItem { marker } => {
                if let Some(list) = self.lists.last_mut() {
                    list.1 = false;
                }
                if ended.is_some_and(|(_, nests)| nests || *marker == Marker::UnicodeBullet) {
                    self.add("Zim adds a nested list to the list of the other kind before it");
                }
            }
            Event::EndList => {
                let list = self.lists.pop();
                if let Some(parent) = self.lists.last_mut() {
                    parent.1 = true;
                    self.ended = list;
                }
            }
            Event::InlineImage { url, .. } if url.find('?').is_some_and(|at| at > 0) => {
                self.add(&format!(
                    "Zim ignores what follows the ? in the image address {url}"
                ));
            }
            _ => {}
        }
    }

    fn add(&mut self, message: &str) {
        self.losses
            .push(Diagnostic::new(Severity::Warning, message).with_code("zimwiki::zim-differs"));
    }
}

/// A page as a flat sequence in which pages that mean the same are equal.
#[derive(Debug, Clone, PartialEq)]
enum Token {
    Paragraph(usize),
    Heading(u8),
    Code {
        indent: usize,
        content: String,
    },
    Object {
        indent: usize,
        object_type: String,
        params: String,
        content: String,
    },
    Rule,
    List {
        ordered: bool,
        indent: usize,
    },
    Item(Marker),
    Table,
    Row,
    Cell(Column),
    /// Ends any of the above that has content.
    End,
    Break,
    /// The target of the links that follow in the same paragraph, heading or
    /// cell, up to the next target.
    Target(String),
    Piece {
        /// How often each [`Style`] applies. Only for scripts does more than
        /// once differ from once.
        styles: [u8; 6],
        is_link: bool,
        content: Content,
    },
}

#[derive(Debug, Clone, PartialEq)]
enum Content {
    Text(String),
    Code(String),
    Image {
        url: String,
        options: Option<String>,
        alt: Option<String>,
    },
    Anchor(String),
    Tag(String),
}

impl Token {
    fn text(&self) -> Option<&str> {
        match self {
            Token::Code { content, .. }
            | Token::Object { content, .. }
            | Token::Target(content) => Some(content),
            Token::Piece { content, .. } => match content {
                Content::Text(text)
                | Content::Code(text)
                | Content::Image { url: text, .. }
                | Content::Anchor(text)
                | Content::Tag(text) => Some(text),
            },
            _ => None,
        }
    }
}

fn tokens(blocks: &[Block]) -> Vec<Token> {
    let mut tokens = Tokens::default();
    walk_blocks(blocks, &mut |event| tokens.event(event));
    tokens.out
}

#[derive(Default)]
struct Tokens {
    out: Vec<Token>,
    styles: [u8; 6],
    /// Targets of the links since the last end of inline content.
    targets: Vec<String>,
    /// Indices in `targets` of the open links, and whether these have content
    /// yet.
    links: Vec<(usize, bool)>,
    /// Index in `targets` of the last [`Token::Target`].
    target: Option<usize>,
    columns: Vec<Column>,
    row: usize,
    cell: usize,
}

impl Tokens {
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Header { .. } => {}
            Event::StartParagraph { indent } => self.out.push(Token::Paragraph(indent)),
            Event::EndParagraph => {
                self.end_inlines();
                end_unless_empty(&mut self.out, |token| matches!(token, Token::Paragraph(_)));
            }
            Event::StartHeading { level } => self.out.push(Token::Heading(level)),
            Event::CodeBlock { indent, content } => self.out.push(Token::Code {
                indent,
                content: content.into_owned(),
            }),
            Event::Object {
                indent,
                object_type,
                params,
                content,
            } => {
                let content = content.into_owned();
                self.out
                    .push(if object_type == "code" && params.is_empty() {
                        Token::Code { indent, content }
                    } else {
                        Token::Object {
                            indent,
                            object_type: object_type.into_owned(),
                            params: params.into_owned(),
                            content,
                        }
                    });
            }
            Event::HorizontalRule => self.out.push(Token::Rule),
            Event::StartList { ordered, indent } => self.out.push(Token::List { ordered, indent }),
            Event::EndList => {
                end_unless_empty(&mut self.out, |token| matches!(token, Token::List { .. }));
            }
            Event::StartListItem { marker } => self.out.push(Token::Item(marker)),
            Event::StartTable { columns } => {
                self.out.push(Token::Table);
                self.columns = columns;
                self.row = 0;
            }
            Event::EndTable => match self.row {
                0 => {
                    self.out.pop();
                }
                rows => {
                    if rows == 1 {
                        // The writer adds the second row that Zim requires.
                        self.out.push(Token::Row);
                        for _ in 0..self.columns.len() {
                            self.start_cell();
                            self.out.push(Token::End);
                        }
                        self.out.push(Token::End);
                    }
                    self.out.push(Token::End);
                }
            },
            Event::StartTableRow => {
                self.out.push(Token::Row);
                self.cell = 0;
            }
            Event::EndTableRow => {
                if self.cell == 0 {
                    self.start_cell();
                    self.out.push(Token::End);
                }
                if self.row == 0 {
                    let width = self.columns.len().max(self.cell);
                    self.columns.resize(width, Column::default());
                }
                self.out.push(Token::End);
                self.row += 1;
                self.cell = 0;
            }
            Event::StartTableCell => self.start_cell(),
            Event::EndHeading | Event::EndTableCell => {
                self.end_inlines();
                self.out.push(Token::End);
            }
            Event::EndListItem => self.out.push(Token::End),

            Event::Text(text) => self.lines(&text, Content::Text),
            Event::InlineCode(text) => self.lines(&text, Content::Code),
            Event::LineBreak => self.out.push(Token::Break),
            Event::StartBold => self.style(Style::Bold, true),
            Event::EndBold => self.style(Style::Bold, false),
            Event::StartItalic => self.style(Style::Italic, true),
            Event::EndItalic => self.style(Style::Italic, false),
            Event::StartUnderline => self.style(Style::Underline, true),
            Event::EndUnderline => self.style(Style::Underline, false),
            Event::StartStrikethrough => self.style(Style::Strikethrough, true),
            Event::EndStrikethrough => self.style(Style::Strikethrough, false),
            Event::StartSubscript => self.style(Style::Subscript, true),
            Event::EndSubscript => self.style(Style::Subscript, false),
            Event::StartSuperscript => self.style(Style::Superscript, true),
            Event::EndSuperscript => self.style(Style::Superscript, false),
            Event::StartLink { url, .. } => {
                if self.targets.last().is_none_or(|last| *last != url) {
                    self.targets.push(url.into_owned());
                }
                self.links.push((self.targets.len() - 1, false));
            }
            Event::EndLink => {
                if let Some(&(target, false)) = self.links.last() {
                    self.piece(Content::Text(self.targets[target].clone()));
                }
                self.links.pop();
            }
            Event::InlineImage { url, options, alt } => self.piece(Content::Image {
                url: url.into_owned(),
                options: options.map(|options| options.into_owned()),
                alt: alt.map(|alt| alt.into_owned()),
            }),
            Event::Anchor { name } => self.piece(Content::Anchor(name.into_owned())),
            Event::Tag { name } => self.piece(Content::Tag(name.into_owned())),
        }
    }

    fn end_inlines(&mut self) {
        self.targets.clear();
        self.target = None;
    }

    fn start_cell(&mut self) {
        let mut column = self.columns.get(self.cell).copied().unwrap_or_default();
        column.wrap &= self.row == 0;
        self.out.push(Token::Cell(column));
        self.cell += 1;
    }

    fn style(&mut self, style: Style, start: bool) {
        let count = &mut self.styles[style as usize];
        *count = if start {
            count.saturating_add(1)
        } else {
            count.saturating_sub(1)
        };
    }

    fn lines(&mut self, text: &str, content: fn(String) -> Content) {
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.out.push(Token::Break);
            }
            if !line.is_empty() {
                self.piece(content(line.to_string()));
            }
        }
    }

    fn piece(&mut self, content: Content) {
        for (_, has_content) in &mut self.links {
            *has_content = true;
        }
        let mut styles = self.styles;
        for style in [
            Style::Bold,
            Style::Italic,
            Style::Underline,
            Style::Strikethrough,
        ] {
            let count = &mut styles[style as usize];
            *count = (*count).min(1);
        }
        let link = self.links.last().map(|&(target, _)| target);
        if link.is_some_and(|target| self.target != Some(target)) {
            self.target = link;
            let target = link.map(|target| self.targets[target].clone());
            self.out.extend(target.map(Token::Target));
        }
        let is_link = link.is_some();
        if let Content::Text(text) = &content {
            push_text(&mut self.out, styles, is_link, text);
        } else {
            self.out.push(Token::Piece {
                styles,
                is_link,
                content,
            });
        }
    }
}

/// Adds text, to the last piece if that is alike.
fn push_text(out: &mut Vec<Token>, styles: [u8; 6], is_link: bool, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(Token::Piece {
        styles: last_styles,
        is_link: last_is_link,
        content: Content::Text(last),
    }) = out.last_mut()
        && *last_styles == styles
        && *last_is_link == is_link
    {
        last.push_str(text);
        return;
    }
    out.push(Token::Piece {
        styles,
        is_link,
        content: Content::Text(text.to_string()),
    });
}

/// Ends what was started last, or takes that back if it has no content.
fn end_unless_empty(out: &mut Vec<Token>, is_start: fn(&Token) -> bool) {
    if out.last().is_some_and(is_start) {
        out.pop();
    } else {
        out.push(Token::End);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_target_is_kept_once() {
        let mut label = Vec::new();
        for _ in 0..100 {
            label.push(Inline::Text("a".to_string(), Span::NONE));
            label.push(Inline::Code("b".to_string(), Span::NONE));
        }
        let link = Inline::Link {
            url: "u".to_string(),
            children: label,
            autolink: false,
            span: Span::NONE,
        };
        let tokens = tokens(&[Block::Paragraph {
            indent: 0,
            inlines: vec![link],
            span: Span::NONE,
        }]);
        let targets = tokens
            .iter()
            .filter(|token| matches!(token, Token::Target(_)));
        assert_eq!(targets.count(), 1);
    }
}
