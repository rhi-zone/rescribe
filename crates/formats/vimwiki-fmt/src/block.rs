//! Block parser: a state machine fed one line at a time.
//!
//! [`Reader`] cuts lines from a byte buffer; [`BlockParser`] sends what each contributes to a
//! [`Sink`], keeping only the open containers as state. `parse()`, `events()` and
//! `StreamingParser` each drive a `Reader` with their own sink.

use std::ops::Range;

use crate::ast::{
    CellKind, ColumnAlign, CommentStyle, Diagnostic, PlaceholderKind, QuoteStyle, Severity, Span,
};
use crate::inline::{Closers, parse_inlines, send_comment};
use crate::line::{COMMENT_CLOSE, COMMENT_OPEN, Line, Source, find, is_blank};
use crate::sink::{Construct, Sink};

/// Nesting limit for lists and for `>` quotes. A deeper list item joins the deepest list as a
/// sibling, a deeper `>` stays text. This bounds the recursion of everything that walks or drops
/// the AST.
pub(crate) const MAX_NESTING: usize = 100;

/// `{{{` on a line that also closes it is inline code.
fn opens_code(text: &str) -> bool {
    text.starts_with("{{{") && !text[3..].contains("}}}")
}

fn opens_math(text: &str) -> bool {
    text.starts_with("{{$") && !text[3..].contains("}}")
}

/// Line splitter and block parser, with the position in the input.
#[derive(Default)]
pub(crate) struct Reader {
    blocks: BlockParser,
    offset: usize,
    /// How far the first line of the unread input was searched for its end.
    searched: usize,
    reported_encoding: bool,
}

impl Reader {
    /// Parse the next line of `rest`, the input not consumed so far, and return its length.
    /// `None` when `rest` holds no complete line; with `eof`, when it is empty.
    pub(crate) fn step<'a, S: Sink<'a>>(
        &mut self,
        rest: &'a [u8],
        eof: bool,
        sink: &mut S,
    ) -> Option<usize> {
        let newline = rest[self.searched..].iter().position(|&b| b == b'\n');
        let (end, next) = match newline {
            Some(p) => (self.searched + p, self.searched + p + 1),
            None if eof && !rest.is_empty() => (rest.len(), rest.len()),
            None => {
                self.searched = rest.len();
                return None;
            }
        };
        self.searched = 0;

        let mut raw = &rest[..end];
        while let [head @ .., b'\r'] = raw {
            raw = head;
        }
        let mut base = self.offset;
        if base == 0
            && let Some(stripped) = raw.strip_prefix(b"\xEF\xBB\xBF")
        {
            raw = stripped;
            base = 3;
        }
        match std::str::from_utf8(raw) {
            Ok(text) => self.blocks.line(&Source::new(text, base), sink),
            Err(error) => {
                if !self.reported_encoding {
                    self.reported_encoding = true;
                    let at = base + error.valid_up_to();
                    self.blocks.warn(
                        Span::new(at, at + error.error_len().unwrap_or(1)),
                        "input is not valid UTF-8; invalid bytes were replaced",
                        "vimwiki::invalid-utf8",
                    );
                }
                let mut text = String::with_capacity(raw.len());
                let mut anchors = Vec::new();
                let mut original = 0;
                for chunk in raw.utf8_chunks() {
                    text.push_str(chunk.valid());
                    original += chunk.valid().len();
                    if !chunk.invalid().is_empty() {
                        text.push(char::REPLACEMENT_CHARACTER);
                        original += chunk.invalid().len();
                        anchors.push((text.len(), original));
                    }
                }
                self.blocks
                    .line(&Source::repaired(&text, base, anchors), sink);
            }
        }
        self.offset += next;
        Some(next)
    }

    pub(crate) fn finish<'a, S: Sink<'a>>(&mut self, sink: &mut S) {
        self.blocks.finish(sink);
    }

    /// Bytes consumed so far.
    #[cfg(feature = "reader-batch")]
    pub(crate) fn offset(&self) -> usize {
        self.offset
    }

    #[cfg(feature = "reader-streaming")]
    pub(crate) fn diagnostics(&self) -> &[Diagnostic] {
        &self.blocks.diagnostics
    }

    pub(crate) fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.blocks.diagnostics)
    }
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Leaf {
    #[default]
    None,
    Paragraph,
    Quote {
        style: QuoteStyle,
        depth: usize,
        in_paragraph: bool,
    },
    Table,
    Definitions,
    Code,
    Math,
}

struct ListFrame {
    ordered: bool,
    indent: usize,
}

#[derive(Default)]
struct BlockParser {
    /// Open lists, outermost first; the last item of each is open too.
    lists: Vec<ListFrame>,
    /// Open block inside the innermost list item, or at top level.
    leaf: Leaf,
    /// Opening marker of the `%%+` comment that the next line continues.
    comment: Option<Span>,
    /// The previous line was blank.
    after_blank: bool,
    /// End of the last line that was not blank.
    last_end: usize,
    /// Opening line of the current code or math block.
    opener: Span,
    reported_nesting: bool,
    diagnostics: Vec<Diagnostic>,
}

impl BlockParser {
    fn warn(&mut self, span: Span, message: &str, code: &'static str) {
        self.diagnostics.push(
            Diagnostic::new(Severity::Warning, message)
                .with_span(span)
                .with_code(code),
        );
    }

    /// Span at the end of what was read so far, for constructs without a closing delimiter.
    fn end(&self) -> Span {
        Span::new(self.last_end, self.last_end)
    }

    fn line<'a, S: Sink<'a>>(&mut self, source: &Source<'_, 'a>, sink: &mut S) {
        let len = source.text.len();
        let mut start = 0;
        if self.comment.is_some() {
            let close = find(source.text.as_bytes(), 0, len, COMMENT_CLOSE);
            let end = close.unwrap_or(len);
            sink.comment_line(source.slice(0..end), source.span(0..end));
            self.last_end = source.position(end);
            if close.is_none() {
                return;
            }
            start = end + COMMENT_CLOSE.len();
            sink.end(Construct::Comment, source.span(end..start));
            self.last_end = source.position(start);
            self.comment = None;
            if source.text[start..].trim_matches(is_blank).is_empty() {
                return;
            }
        }

        if matches!(self.leaf, Leaf::Code | Leaf::Math) {
            self.verbatim_line(source, sink);
            self.last_end = source.position(len);
            return;
        }

        let text = source.text[start..].trim_matches(is_blank);
        let line_comment = text.starts_with("%%") && !text.as_bytes().starts_with(COMMENT_OPEN);
        let verbatim = line_comment || opens_code(text) || opens_math(text);
        let line = Line::new(source, start, verbatim);
        if !line.text().is_empty() {
            if line_comment {
                self.note(&line, sink);
                sink.start_comment(CommentStyle::Line, line.span(0..2));
                let end = line.text().len();
                sink.comment_line(line.slice(2..end), line.span(2..end));
                sink.end(Construct::Comment, line.span(end..end));
            } else {
                self.text_line(&line, sink);
            }
        } else if line.has_comments() {
            self.note(&line, sink);
        } else if line.open_comment.is_none() {
            self.close_leaf(sink);
            self.after_blank = true;
            return;
        }
        if !line.text().is_empty() || line.has_comments() {
            self.last_end = line.whole().end;
        }

        // What the line's own construct had no place for.
        if line.has_comments() || line.open_comment.is_some() {
            self.trailing_comments(&line, sink);
        }
        self.after_blank = false;
    }

    fn verbatim_line<'a, S: Sink<'a>>(&mut self, source: &Source<'_, 'a>, sink: &mut S) {
        let whole = 0..source.text.len();
        let span = source.span(whole.clone());
        let text = source.text.trim_matches(is_blank);
        match self.leaf {
            Leaf::Code if text == "}}}" => {
                self.leaf = Leaf::None;
                sink.end(Construct::CodeBlock, span);
            }
            Leaf::Math if text == "}}$" => {
                self.leaf = Leaf::None;
                sink.end(Construct::MathBlock, span);
            }
            Leaf::Code => sink.code_line(source.slice(whole), span),
            _ => sink.math_line(source.slice(whole), span),
        }
    }

    fn trailing_comments<'a, S: Sink<'a>>(&mut self, line: &Line<'_, 'a>, sink: &mut S) {
        while let Some(comment) = line.next_comment(usize::MAX) {
            if self.leaf == Leaf::Definitions {
                self.close_leaf(sink);
            }
            send_comment(line.source, comment, CommentStyle::Block, sink);
        }
        let Some(open) = line.open_comment else {
            return;
        };
        let style = if line.text().is_empty() && !line.has_comments() {
            self.note(line, sink);
            CommentStyle::Block
        } else {
            match self.leaf {
                Leaf::Paragraph
                | Leaf::Quote {
                    in_paragraph: true, ..
                } => CommentStyle::Inline,
                Leaf::Definitions => {
                    self.close_leaf(sink);
                    CommentStyle::Block
                }
                _ => CommentStyle::Block,
            }
        };
        let content = open + COMMENT_OPEN.len();
        let end = line.source.text.len();
        let marker = line.source.span(open..content);
        sink.start_comment(style, marker);
        sink.comment_line(
            line.source.slice(content..end),
            line.source.span(content..end),
        );
        self.comment = Some(marker);
        self.last_end = line.source.position(end);
    }

    /// Block starts are tried in the order of vimwiki's own converter (`s:parse_line` in
    /// `autoload/vimwiki/html.vim`).
    fn text_line<'a, S: Sink<'a>>(&mut self, line: &Line<'_, 'a>, sink: &mut S) {
        let text = line.text();
        let bytes = text.as_bytes();
        if bytes[0] == b'%' && self.directive(line, sink) {
            return;
        }
        // An unclosed comment after the opening line would be content of the block.
        if line.open_comment.is_none() && (opens_code(text) || opens_math(text)) {
            self.start_block(line, sink);
            while let Some(comment) = line.next_comment(usize::MAX) {
                send_comment(line.source, comment, CommentStyle::Block, sink);
            }
            self.opener = line.whole();
            if opens_code(text) {
                self.leaf = Leaf::Code;
                let start = text.len() - text[3..].trim_start_matches(is_blank).len();
                let attributes = (start < text.len()).then(|| line.slice(start..text.len()));
                sink.start_code_block(attributes, line.whole());
            } else {
                self.leaf = Leaf::Math;
                start_math(line, sink);
            }
            return;
        }
        if self.table_row(line, sink) {
            return;
        }
        if let Some(marker) = list_marker(line.trimmed_start()) {
            self.list_item(line, marker, sink);
            return;
        }
        let heading = heading(text);
        if !self.lists.is_empty() {
            if line.indent > 0 && !(self.after_blank && heading.is_some()) {
                self.continue_item(line, sink);
                return;
            }
            self.close_all(sink);
        }
        let whole = line.content(0, text.len());
        if let Some(level) = heading {
            let end = text.len() - level;
            self.close_leaf(sink);
            sink.start_heading(level, line.indent > 0, line.span(0..level));
            self.inlines(line, line.content(level, end), sink);
            self.comments(line, usize::MAX, sink);
            sink.end(Construct::Heading, line.span(end..text.len()));
        } else if line.indent >= 4 {
            self.quote_line(line, QuoteStyle::Indented, 1, whole, sink);
        } else if bytes[0] == b'>' {
            let mut depth = 0;
            let mut rest = text;
            while depth < MAX_NESTING
                && let Some(after) = rest.strip_prefix('>')
            {
                depth += 1;
                rest = after.trim_start_matches(is_blank);
            }
            let content = line.content(text.len() - rest.len(), text.len());
            self.quote_line(line, QuoteStyle::Arrow, depth, content, sink);
        } else if line.is_rule() {
            self.close_leaf(sink);
            sink.horizontal_rule(line.whole());
        } else if let Some(separator) = definition_separator(bytes) {
            self.definition(line, separator, sink);
        } else {
            self.paragraph_line(line, whole, sink);
        }
    }

    /// Send the comments that start before `position` in the source.
    fn comments<'a, S: Sink<'a>>(&self, line: &Line<'_, 'a>, position: usize, sink: &mut S) {
        while let Some(comment) = line.next_comment(position) {
            send_comment(line.source, comment, CommentStyle::Inline, sink);
        }
    }

    /// Parse a range of the source line, after any comments left over from before it.
    fn inlines<'a, S: Sink<'a>>(
        &mut self,
        line: &Line<'_, 'a>,
        content: Range<usize>,
        sink: &mut S,
    ) {
        self.comments(line, content.start, sink);
        line.skip_comments(content.end);
        parse_inlines(line.source, content, false, &mut self.diagnostics, sink);
    }

    fn soft_break<'a, S: Sink<'a>>(&self, line: &Line<'_, 'a>, sink: &mut S) {
        sink.soft_break(Span::new(self.last_end, line.whole().start));
    }

    fn paragraph_line<'a, S: Sink<'a>>(
        &mut self,
        line: &Line<'_, 'a>,
        content: Range<usize>,
        sink: &mut S,
    ) {
        if self.leaf == Leaf::Paragraph {
            self.soft_break(line, sink);
        } else {
            self.close_leaf(sink);
            sink.start_paragraph(line.source.span(content.start..content.start));
            self.leaf = Leaf::Paragraph;
        }
        self.inlines(line, content, sink);
    }

    fn quote_line<'a, S: Sink<'a>>(
        &mut self,
        line: &Line<'_, 'a>,
        style: QuoteStyle,
        depth: usize,
        content: Range<usize>,
        sink: &mut S,
    ) {
        let (mut open, mut in_paragraph) = match self.leaf {
            Leaf::Quote {
                style: s,
                depth,
                in_paragraph,
            } if s == style => (depth, in_paragraph),
            _ => {
                self.close_leaf(sink);
                (0, false)
            }
        };
        if in_paragraph && (open != depth || content.is_empty()) {
            sink.end(Construct::Paragraph, self.end());
            in_paragraph = false;
        }
        while open > depth {
            sink.end(Construct::Blockquote, self.end());
            open -= 1;
        }
        while open < depth {
            sink.start_blockquote(style, line.span(0..0));
            open += 1;
        }
        if !content.is_empty() {
            if in_paragraph {
                self.soft_break(line, sink);
            } else {
                sink.start_paragraph(line.source.span(content.start..content.start));
                in_paragraph = true;
            }
            self.inlines(line, content, sink);
        }
        self.leaf = Leaf::Quote {
            style,
            depth,
            in_paragraph,
        };
    }

    /// Prepare for a comment or placeholder on a line of its own, which does not interrupt the
    /// block around it.
    fn note<'a, S: Sink<'a>>(&mut self, line: &Line<'_, 'a>, sink: &mut S) {
        match self.leaf {
            Leaf::Paragraph
            | Leaf::Quote {
                in_paragraph: true, ..
            } => self.soft_break(line, sink),
            Leaf::Table | Leaf::Quote { .. } => {}
            _ => self.start_block(line, sink),
        }
    }

    /// `%title` and the other placeholders, and `%plainhtml`.
    fn directive<'a, S: Sink<'a>>(&mut self, line: &Line<'_, 'a>, sink: &mut S) -> bool {
        let text = line.text();
        if text[1..].starts_with("plainhtml") {
            self.start_block(line, sink);
            sink.plain_html(line.slice("%plainhtml".len()..text.len()), line.whole());
            return true;
        }
        let name_end = text.find(is_blank).unwrap_or(text.len());
        let value = text.len() - text[name_end..].trim_start_matches(is_blank).len();
        let has_value = value < text.len();
        let kind = match &text[1..name_end] {
            "title" => PlaceholderKind::Title,
            "date" => PlaceholderKind::Date,
            "template" => PlaceholderKind::Template,
            "nohtml" if !has_value => PlaceholderKind::NoHtml,
            _ => return false,
        };
        self.note(line, sink);
        sink.placeholder(
            kind,
            has_value.then(|| line.slice(value..text.len())),
            line.whole(),
        );
        true
    }

    fn table_row<'a, S: Sink<'a>>(&mut self, line: &Line<'_, 'a>, sink: &mut S) -> bool {
        let text = line.text();
        if text.len() < 3 || !text.starts_with('|') || !text.ends_with('|') || text.contains("||") {
            return false;
        }
        if self.leaf != Leaf::Table {
            self.start_block(line, sink);
            sink.start_table(line.indent > 0, line.span(0..0));
            self.leaf = Leaf::Table;
        }
        if let Some(columns) = separator_columns(text) {
            sink.table_separator(columns, line.whole());
            return true;
        }
        sink.start_table_row(line.span(0..1));
        for Range { start, end } in cells(text.as_bytes()) {
            let kind = match text[start..end].trim_matches(is_blank) {
                ">" => CellKind::SpanLeft,
                "\\/" => CellKind::SpanUp,
                _ => CellKind::Normal,
            };
            sink.start_table_cell(kind, line.span(start..start));
            if kind == CellKind::Normal {
                self.inlines(line, line.content(start, end), sink);
            } else {
                self.comments(line, line.at(end), sink);
            }
            if end + 1 >= text.len() {
                self.comments(line, usize::MAX, sink);
            }
            sink.end(Construct::TableCell, line.span(end..end));
        }
        sink.end(Construct::TableRow, line.span(text.len()..text.len()));
        true
    }

    fn list_item<'a, S: Sink<'a>>(&mut self, line: &Line<'_, 'a>, marker_len: usize, sink: &mut S) {
        self.close_leaf(sink);
        let text = line.text();
        let ordered = !matches!(&text[..marker_len], "*" | "-");
        let mut indent = line.column();
        while self.lists.last().is_some_and(|l| l.indent > indent) {
            self.close_list(sink);
        }
        if self.lists.len() >= MAX_NESTING
            && let Some(deepest) = self.lists.last()
            && deepest.indent < indent
        {
            indent = deepest.indent;
            if !self.reported_nesting {
                self.reported_nesting = true;
                self.warn(
                    line.whole(),
                    "list nesting is too deep; the item was attached to the deepest list",
                    "vimwiki::nesting-limit",
                );
            }
        }
        let sibling = match self.lists.last() {
            Some(list) if list.indent == indent && list.ordered == ordered => true,
            Some(list) if list.indent == indent => {
                self.close_list(sink);
                false
            }
            _ => false,
        };
        if sibling {
            sink.end(Construct::ListItem, self.end());
        } else {
            sink.start_list(ordered, indent, line.span(0..0));
            self.lists.push(ListFrame { ordered, indent });
        }

        let after_marker = text[marker_len..].trim_start_matches(is_blank);
        let (checkbox, content) = match checkbox(after_marker) {
            Some((symbol, rest)) => (Some(symbol), rest),
            None => (None, after_marker),
        };
        let split = text.len() - content.len();
        sink.start_list_item(line.slice(0..marker_len), checkbox, line.span(0..split));
        let content = line.content(split, text.len());
        if !content.is_empty() {
            self.paragraph_line(line, content, sink);
        }
    }

    /// An indented line continues the innermost item whose marker it is indented deeper than, or
    /// else the outermost one.
    fn continue_item<'a, S: Sink<'a>>(&mut self, line: &Line<'_, 'a>, sink: &mut S) {
        let column = line.column();
        while self.lists.len() > 1 && self.lists.last().is_some_and(|l| l.indent >= column) {
            self.close_leaf(sink);
            self.close_list(sink);
        }
        self.paragraph_line(line, line.content(0, line.text().len()), sink);
    }

    fn definition<'a, S: Sink<'a>>(&mut self, line: &Line<'_, 'a>, separator: usize, sink: &mut S) {
        if self.leaf != Leaf::Definitions {
            self.close_leaf(sink);
            sink.start_definition_list(line.span(0..0));
            self.leaf = Leaf::Definitions;
        }
        let text = line.text();
        let after = separator + 2;
        let has_term = !text[..separator].trim_end_matches(is_blank).is_empty();
        if has_term {
            sink.start_definition_term(line.span(0..0));
            self.inlines(line, line.content(0, separator), sink);
            sink.end(Construct::DefinitionTerm, line.span(separator..after));
        }
        let content = line.content(after, text.len());
        if !has_term || !content.is_empty() {
            let start = if has_term { after } else { separator };
            sink.start_definition_desc(has_term, line.span(start..after));
            self.inlines(line, content, sink);
            sink.end(Construct::DefinitionDesc, line.span(text.len()..text.len()));
        }
    }

    /// Prepare for a code, math, table or raw block, or a comment or placeholder, which nests in
    /// the open list item unless a blank line and a lack of indentation separate it.
    fn start_block<'a, S: Sink<'a>>(&mut self, line: &Line<'_, 'a>, sink: &mut S) {
        self.close_leaf(sink);
        if self.after_blank {
            let column = line.column();
            while self.lists.last().is_some_and(|l| l.indent >= column) {
                self.close_list(sink);
            }
        }
    }

    fn close_leaf<'a, S: Sink<'a>>(&mut self, sink: &mut S) {
        let end = self.end();
        match std::mem::take(&mut self.leaf) {
            Leaf::None => {}
            Leaf::Paragraph => sink.end(Construct::Paragraph, end),
            Leaf::Quote {
                depth,
                in_paragraph,
                ..
            } => {
                if in_paragraph {
                    sink.end(Construct::Paragraph, end);
                }
                for _ in 0..depth {
                    sink.end(Construct::Blockquote, end);
                }
            }
            Leaf::Table => sink.end(Construct::Table, end),
            Leaf::Definitions => sink.end(Construct::DefinitionList, end),
            Leaf::Code => sink.end(Construct::CodeBlock, end),
            Leaf::Math => sink.end(Construct::MathBlock, end),
        }
    }

    fn close_list<'a, S: Sink<'a>>(&mut self, sink: &mut S) {
        if self.lists.pop().is_some() {
            sink.end(Construct::ListItem, self.end());
            sink.end(Construct::List, self.end());
        }
    }

    fn close_all<'a, S: Sink<'a>>(&mut self, sink: &mut S) {
        self.close_leaf(sink);
        while !self.lists.is_empty() {
            self.close_list(sink);
        }
    }

    fn finish<'a, S: Sink<'a>>(&mut self, sink: &mut S) {
        if let Some(marker) = self.comment.take() {
            self.warn(
                marker,
                "comment is never closed",
                "vimwiki::unclosed-comment",
            );
            sink.end(Construct::Comment, self.end());
        }
        if matches!(self.leaf, Leaf::Code | Leaf::Math) {
            self.warn(
                self.opener,
                "block is never closed; it extends to the end of the document",
                "vimwiki::unclosed-block",
            );
        }
        self.close_all(sink);
    }
}

fn start_math<'a, S: Sink<'a>>(line: &Line<'_, 'a>, sink: &mut S) {
    let text = line.text();
    let rest = text[3..].trim_start_matches(is_blank);
    let start = text.len() - rest.len();
    let word = &rest[..rest.find(is_blank).unwrap_or(rest.len())];
    let (environment, content) = match word.rfind('%') {
        Some(close) if close > 1 && word.starts_with('%') => (
            Some(line.slice(start + 1..start + close)),
            rest[close + 1..].trim_start_matches(is_blank),
        ),
        _ => (None, rest),
    };
    let split = text.len() - content.len();
    sink.start_math_block(environment, line.span(0..split));
    if !content.is_empty() {
        sink.math_line(line.slice(split..text.len()), line.span(split..text.len()));
    }
}

/// Level of a heading: 1 to 6 `=` on both sides, the same number, with at least two other
/// characters between.
fn heading(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let level = bytes.iter().take_while(|&&b| b == b'=').count();
    if !(1..=6).contains(&level)
        || bytes.iter().rev().take_while(|&&b| b == b'=').count() != level
        || text.len() < 2 * level + 2
    {
        return None;
    }
    text[level..text.len() - level].chars().nth(1)?;
    Some(level)
}

/// Length of the list marker that `rest` starts with; a blank must follow it.
fn list_marker(rest: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    let len = match bytes[0] {
        b'-' | b'*' | b'#' => 1,
        b'0'..=b'9' => {
            let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
            matches!(bytes.get(digits), Some(b'.' | b')')).then_some(digits + 1)?
        }
        first if first.is_ascii_alphabetic() => {
            let upper = first.is_ascii_uppercase();
            let letters = bytes
                .iter()
                .take_while(|b| b.is_ascii_alphabetic() && b.is_ascii_uppercase() == upper)
                .count();
            let roman = |b: &u8| b"ivxlcdm".contains(&b.to_ascii_lowercase());
            let valid = bytes.get(letters) == Some(&b')')
                && (letters <= 2 || bytes[..letters].iter().all(roman));
            valid.then_some(letters + 1)?
        }
        _ => return None,
    };
    matches!(bytes.get(len), Some(b' ' | b'\t')).then_some(len)
}

/// Checkbox symbol and the text after it. The symbols are the defaults of `g:vimwiki_listsyms`
/// (` .oOX`) and `g:vimwiki_listsym_rejected` (`-`), plus the common `x`.
fn checkbox(text: &str) -> Option<(char, &str)> {
    let bytes = text.as_bytes();
    if bytes.len() < 3 || bytes[0] != b'[' || bytes[2] != b']' || !b" .oOX-x".contains(&bytes[1]) {
        return None;
    }
    let rest = &text[3..];
    (rest.is_empty() || rest.starts_with(is_blank))
        .then(|| (bytes[1] as char, rest.trim_start_matches(is_blank)))
}

/// Position of the last `::` that ends the line or precedes a blank.
fn definition_separator(text: &[u8]) -> Option<usize> {
    let mut found = None;
    let mut i = 0;
    while i + 1 < text.len() {
        if text[i..].starts_with(b"::") && matches!(text.get(i + 2), None | Some(b' ' | b'\t')) {
            found = Some(i);
        }
        i += 1;
    }
    found
}

fn separator_columns(text: &str) -> Option<Vec<ColumnAlign>> {
    text[1..text.len() - 1]
        .split('|')
        .map(|column| {
            let (left, rest) = match column.strip_prefix(':') {
                Some(rest) => (true, rest),
                None => (false, column),
            };
            let (right, dashes) = match rest.strip_suffix(':') {
                Some(rest) => (true, rest),
                None => (false, rest),
            };
            (dashes.len() >= 2 && dashes.bytes().all(|b| b == b'-')).then_some(
                match (left, right) {
                    (false, false) => ColumnAlign::Default,
                    (true, false) => ColumnAlign::Left,
                    (true, true) => ColumnAlign::Center,
                    (false, true) => ColumnAlign::Right,
                },
            )
        })
        .collect()
}

/// Content ranges of the cells of a row. A `|` does not end a cell when it is escaped or inside a
/// link or transclusion.
fn cells(row: &[u8]) -> Vec<Range<usize>> {
    let mut cells = Vec::new();
    let mut start = 1;
    let mut i = 1;
    let mut closers = Closers::new(row, row.len());
    while i < row.len() {
        match row[i] {
            b'|' if row[i - 1] != b'\\' => {
                cells.push(start..i);
                i += 1;
                start = i;
            }
            b'[' | b'{' => i = closers.opaque(i).map_or(i + 1, |(_, _, end)| end),
            _ => i += 1,
        }
    }
    if start < row.len() {
        cells.push(start..row.len());
    }
    cells
}
