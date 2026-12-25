//! Block parser: a state machine that consumes one line at a time.
//!
//! Each line is matched against the open containers from the outside in; what
//! is left of it either continues the open leaf block or opens new blocks.
//! The state holds positions, never text, so the caller decides how much of
//! the input to keep: everything from [`BlockParser::keep_from`] on.

use crate::ast::*;
use crate::attr::{AttrParser, Step};
use crate::inline::{MAX_NESTING, Segment, Source, normalize_label, parse_inlines};
use crate::sink::{Close, Leaf as LeafNode, Open, Sink};
use std::borrow::Cow;

#[derive(Debug)]
enum Container {
    Quote,
    Footnote {
        indent: usize,
    },
    Div {
        colons: usize,
    },
    List {
        indent: usize,
        /// `None` for a definition list.
        kind: Option<ListKind>,
        /// The other reading of a list such as `i.`, while both are possible.
        alternative: Option<ListKind>,
        tight: bool,
        /// Blank lines were seen since the last item or block.
        blank: bool,
        items: u32,
    },
    Item {
        indent: usize,
        /// Whether the item has any blocks yet.
        empty: bool,
        definition: Option<DefPart>,
    },
}

/// The part of a definition list item that is open.
#[derive(Clone, Copy, Debug, PartialEq)]
enum DefPart {
    Start,
    Term,
    Definition,
}

/// Attributes and start position of a block, fixed when it opens.
#[derive(Debug, Default)]
struct Opening {
    attr: Attr,
    start: usize,
}

#[derive(Debug)]
enum Leaf {
    Paragraph {
        opening: Opening,
        term: bool,
        segs: Vec<Segment>,
    },
    Heading {
        opening: Opening,
        level: u8,
        segs: Vec<Segment>,
    },
    Code {
        fence: Fence,
        indent: usize,
        raw: bool,
        start: usize,
    },
    Table(Table),
    Caption {
        indent: usize,
        start: usize,
        segs: Vec<Segment>,
    },
    LinkDef {
        opening: Opening,
        indent: usize,
        label: String,
        url: String,
        end: usize,
    },
    /// A `{...}` line that has not reached its `}`.
    Attributes {
        parser: AttrParser,
        indent: usize,
        segs: Vec<Segment>,
    },
}

#[derive(Debug)]
struct Table {
    /// The latest row, held until the next line shows whether it is a header.
    row: Option<(usize, usize, Vec<Segment>)>,
    alignments: Vec<Alignment>,
    end: usize,
    /// Blank lines were seen; only a caption can follow.
    blank: bool,
}

#[derive(Debug, Default)]
pub(crate) struct BlockParser {
    containers: Vec<Container>,
    leaf: Option<Leaf>,
    /// Attributes waiting for the block they precede, and their range.
    pending: Option<(Attr, Span)>,
    /// End of the last line that had content.
    last_end: usize,
    reported_nesting: bool,
}

/// A position in a line, with the line's bounds.
#[derive(Clone, Copy)]
struct Cursor<'s> {
    src: Source<'s>,
    /// Bounds of the line, `next` being the start of the one after.
    line: Segment,
    /// End of the line without trailing blanks.
    end: usize,
    pos: usize,
}

impl<'s> Cursor<'s> {
    fn skip_space(&mut self) {
        let rest = self.src.slice(self.pos, self.end);
        self.pos += rest.len() - rest.trim_start_matches([' ', '\t']).len();
    }

    fn indent(&self) -> usize {
        self.pos - self.line.start
    }

    fn at_end(&self) -> bool {
        self.pos >= self.end
    }

    fn rest(&self) -> &'s str {
        self.src.slice(self.pos.min(self.end), self.end)
    }

    fn segment(&self) -> Segment {
        Segment {
            start: self.pos,
            end: self.line.end,
            next: self.line.next,
        }
    }
}

fn is_blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t')
}

/// Whether `rest` at `len` is blank or at its end.
fn ends_marker(rest: &[u8], len: usize) -> bool {
    rest.get(len).is_none_or(|&b| is_blank(b))
}

fn run_len(rest: &str, c: u8) -> usize {
    rest.bytes().take_while(|&b| b == c).count()
}

impl BlockParser {
    /// Start of the earliest input that is still needed.
    pub(crate) fn keep_from(&self, pos: usize) -> usize {
        let segs = match &self.leaf {
            Some(
                Leaf::Paragraph { segs, .. }
                | Leaf::Heading { segs, .. }
                | Leaf::Caption { segs, .. }
                | Leaf::Attributes { segs, .. },
            ) => segs.first().map(|seg| seg.start),
            Some(Leaf::Table(table)) => table.row.as_ref().map(|row| row.0),
            _ => None,
        };
        segs.unwrap_or(pos)
    }

    /// Consume the line `line`, whose text `src` must contain.
    pub(crate) fn line<'s, S: Sink<'s>>(&mut self, src: Source<'s>, line: Segment, sink: &mut S) {
        let text = src.slice(line.start, line.end);
        let mut at = Cursor {
            src,
            line,
            end: line.start + text.trim_end_matches([' ', '\t']).len(),
            pos: line.start,
        };
        let mut matched = 0;
        while matched < self.containers.len() {
            at.skip_space();
            if let Container::Div { colons } = self.containers[matched] {
                let rest = at.rest();
                let fence = run_len(rest, b':');
                if fence >= colons && fence == rest.len() && !self.code_continues(matched, &at) {
                    self.close_to(matched + 1, src, sink);
                    self.flush_pending(sink);
                    self.last_end = at.end;
                    self.containers.pop();
                    sink.close(Close::Div, at.end);
                    return;
                }
            } else if !self.continues(matched, &mut at) {
                break;
            }
            matched += 1;
        }
        at.skip_space();
        self.content(matched, at, sink);
        if !at.at_end() {
            self.last_end = at.end;
        }
    }

    /// Close everything at the end of the input.
    pub(crate) fn finish<'s, S: Sink<'s>>(&mut self, src: Source<'s>, sink: &mut S) {
        self.close_to(0, src, sink);
        self.flush_pending(sink);
    }

    fn continues(&self, index: usize, at: &mut Cursor<'_>) -> bool {
        match &self.containers[index] {
            Container::Quote => {
                let rest = at.rest().as_bytes();
                let quoted = rest.first() == Some(&b'>') && ends_marker(rest, 1);
                at.pos += quoted as usize;
                quoted
            }
            Container::Div { .. } => true,
            Container::Footnote { indent } | Container::Item { indent, .. } => {
                at.at_end() || at.indent() > *indent
            }
            Container::List {
                indent,
                kind,
                alternative,
                ..
            } => {
                at.at_end()
                    || at.indent() > *indent
                    || parse_marker(at.rest())
                        .is_some_and(|m| m.continues(kind.as_ref(), alternative.as_ref()))
            }
        }
    }

    /// Whether a line that could close the div at `index` belongs to a code
    /// block inside it instead.
    fn code_continues(&self, index: usize, at: &Cursor<'_>) -> bool {
        matches!(self.leaf, Some(Leaf::Code { .. }))
            && self.containers[index + 1..]
                .iter()
                .all(|inner| match inner {
                    Container::Quote => false,
                    Container::Div { .. } => true,
                    Container::Footnote { indent }
                    | Container::Item { indent, .. }
                    | Container::List { indent, .. } => at.indent() > *indent,
                })
    }

    /// Handle what is left of a line after `matched` containers continued.
    fn content<'s, S: Sink<'s>>(&mut self, mut matched: usize, mut at: Cursor<'s>, sink: &mut S) {
        let all_matched = matched == self.containers.len();
        if all_matched && self.continue_leaf(&mut at, sink) {
            return;
        }
        if at.at_end() {
            self.blank(matched, at.src, sink);
            return;
        }
        let mut opened = false;
        while !at.at_end() {
            let Some(done) = self.open_block(&mut matched, &mut at, opened, sink) else {
                break;
            };
            opened = true;
            if done {
                return;
            }
            at.skip_space();
        }
        if at.at_end() {
            return;
        }
        let seg = at.segment();
        if !opened
            && !all_matched
            && let Some(Leaf::Paragraph { segs, .. } | Leaf::Heading { segs, .. }) = &mut self.leaf
        {
            segs.push(seg);
            return;
        }
        self.close_to(matched, at.src, sink);
        self.open_paragraph(vec![seg], sink);
    }

    /// Try to use the line for the open leaf.
    fn continue_leaf<'s, S: Sink<'s>>(&mut self, at: &mut Cursor<'s>, sink: &mut S) -> bool {
        let blank = at.at_end();
        let rest = at.rest();
        match &mut self.leaf {
            None => false,
            Some(Leaf::Paragraph { segs, .. }) => {
                if !blank {
                    segs.push(at.segment());
                }
                !blank
            }
            Some(Leaf::Heading { level, segs, .. }) => {
                if blank {
                    return false;
                }
                let marks = run_len(rest, b'#');
                let level = *level as usize;
                if (1..=u8::MAX as usize).contains(&marks) && ends_marker(rest.as_bytes(), marks) {
                    if marks != level {
                        return false;
                    }
                    at.pos += marks;
                    at.skip_space();
                }
                if !at.at_end() {
                    segs.push(at.segment());
                }
                true
            }
            Some(Leaf::Caption { indent, segs, .. }) => {
                if blank || at.indent() <= *indent {
                    return false;
                }
                segs.push(at.segment());
                true
            }
            Some(Leaf::Code {
                fence, indent, raw, ..
            }) => {
                let marker = match fence.marker {
                    FenceMarker::Backtick => b'`',
                    FenceMarker::Tilde => b'~',
                };
                let run = run_len(rest, marker);
                if run >= fence.len && run == rest.len() {
                    let close = if *raw { Close::Raw } else { Close::Code };
                    sink.close(close, at.end);
                    self.leaf = None;
                    return true;
                }
                // Blanks beyond the fence's own indentation are content.
                let pos = if blank { at.line.end } else { at.pos };
                let content = pos - (pos - at.line.start).saturating_sub(*indent);
                let ending = at.src.slice(at.line.end, at.line.next);
                let line = if ending == "\n" {
                    Cow::Borrowed(at.src.slice(content, at.line.next))
                } else {
                    Cow::Owned(at.src.slice(content, at.line.end).to_string() + "\n")
                };
                let span = Span::new(content, at.line.next);
                let leaf = if *raw {
                    LeafNode::RawLine(line)
                } else {
                    LeafNode::CodeLine(line)
                };
                sink.leaf(leaf, Attr::default(), span);
                self.last_end = at.line.end;
                true
            }
            Some(Leaf::Table(table)) => {
                if blank {
                    table.blank = true;
                    return true;
                }
                if rest.starts_with('^') && ends_marker(rest.as_bytes(), 1) {
                    table.flush_row(None, at.src, sink);
                    let indent = at.indent();
                    let start = at.pos;
                    at.pos += 1;
                    at.skip_space();
                    let segs = if at.at_end() {
                        Vec::new()
                    } else {
                        vec![at.segment()]
                    };
                    self.leaf = Some(Leaf::Caption {
                        indent,
                        start,
                        segs,
                    });
                    return true;
                }
                !table.blank && table.line(at, sink)
            }
            Some(Leaf::LinkDef {
                indent, url, end, ..
            }) => {
                if blank || at.indent() <= *indent || rest.contains([' ', '\t']) {
                    return false;
                }
                url.push_str(rest);
                *end = at.end;
                true
            }
            Some(Leaf::Attributes {
                parser,
                indent,
                segs,
            }) => {
                if !blank && at.indent() > *indent {
                    segs.push(at.segment());
                    let mut step = parser.feed('\n');
                    let mut end = at.pos;
                    for c in rest.chars() {
                        if step != Step::More {
                            break;
                        }
                        step = parser.feed(c);
                        end += c.len_utf8();
                    }
                    if step == Step::More {
                        return true;
                    }
                    if step == Step::Done
                        && end == at.end
                        && let Some(Leaf::Attributes { parser, segs, .. }) = self.leaf.take()
                    {
                        self.add_pending(parser.finish(), Span::new(segs[0].start, at.end));
                        return true;
                    }
                    self.attributes_to_paragraph(sink);
                    return true;
                }
                self.attributes_to_paragraph(sink);
                if let Some(Leaf::Paragraph { segs, .. }) = &mut self.leaf
                    && !blank
                {
                    segs.push(at.segment());
                }
                !blank
            }
        }
    }

    /// What looked like a block attribute is the start of a paragraph.
    fn attributes_to_paragraph<'s, S: Sink<'s>>(&mut self, sink: &mut S) {
        if let Some(Leaf::Attributes { segs, .. }) = self.leaf.take() {
            self.open_paragraph(segs, sink);
        }
    }

    fn add_pending(&mut self, attr: Attr, span: Span) {
        match &mut self.pending {
            Some((pending, range)) => {
                pending.merge(attr);
                range.end = span.end;
            }
            None => self.pending = Some((attr, span)),
        }
    }

    fn blank<'s, S: Sink<'s>>(&mut self, matched: usize, src: Source<'s>, sink: &mut S) {
        self.close_to(matched, src, sink);
        self.flush_pending(sink);
        self.mark_blank();
    }

    /// Note a blank line directly inside a list item.
    fn mark_blank(&mut self) {
        if let [
            ..,
            Container::List { blank, .. },
            Container::Item { empty, .. },
        ] = &mut self.containers[..]
            && !*empty
        {
            *blank = true;
        }
    }

    /// Try to open a block at the cursor. Returns whether it used up the
    /// line, or `None` if there is no block start.
    fn open_block<'s, S: Sink<'s>>(
        &mut self,
        matched: &mut usize,
        at: &mut Cursor<'s>,
        opened: bool,
        sink: &mut S,
    ) -> Option<bool> {
        let rest = at.rest();
        let bytes = rest.as_bytes();
        let start = at.pos;
        let src = at.src;
        match bytes[0] {
            b'>' if ends_marker(bytes, 1) && self.may_nest(1, at, sink) => {
                self.close_to(*matched, src, sink);
                let opening = self.open(false, start, sink);
                sink.open(Open::Blockquote, opening.attr, opening.start);
                self.containers.push(Container::Quote);
                at.pos += 1;
            }
            b'#' => {
                let marks = run_len(rest, b'#');
                let level = u8::try_from(marks).ok()?;
                if !ends_marker(bytes, marks) {
                    return None;
                }
                self.close_to(*matched, src, sink);
                let opening = self.open(false, start, sink);
                at.pos += marks;
                at.skip_space();
                self.leaf = Some(Leaf::Heading {
                    opening,
                    level,
                    segs: if at.at_end() {
                        Vec::new()
                    } else {
                        vec![at.segment()]
                    },
                });
                return Some(true);
            }
            b'[' => {
                let close = rest.find(']')?;
                if bytes.get(close + 1) != Some(&b':') || !ends_marker(bytes, close + 2) {
                    return None;
                }
                if close > 2 && bytes[1] == b'^' {
                    let label = normalize_label(&rest[2..close]);
                    if label.is_empty() || !self.may_nest(1, at, sink) {
                        return None;
                    }
                    self.close_to(*matched, src, sink);
                    let opening = self.open(false, start, sink);
                    sink.open(Open::Footnote(label), opening.attr, opening.start);
                    self.containers.push(Container::Footnote {
                        indent: at.indent(),
                    });
                    at.pos += close + 2;
                } else {
                    let label = normalize_label(&rest[1..close]);
                    let url = rest[close + 2..].trim_start_matches([' ', '\t']);
                    if label.is_empty() || url.contains([' ', '\t']) {
                        return None;
                    }
                    self.close_to(*matched, src, sink);
                    self.leaf = Some(Leaf::LinkDef {
                        opening: self.open(false, start, sink),
                        indent: at.indent(),
                        label,
                        url: url.to_string(),
                        end: at.end,
                    });
                    return Some(true);
                }
            }
            b'|' => {
                let row = Row::parse(at)?;
                self.close_to(*matched, src, sink);
                let opening = self.open(false, start, sink);
                let mut table = Table {
                    row: None,
                    alignments: Vec::new(),
                    end: at.end,
                    blank: false,
                };
                match row {
                    Row::Separator(alignments) => table.alignments = alignments,
                    Row::Cells(cells) => table.row = Some((start, at.end, cells)),
                }
                sink.open(
                    Open::Table(table.alignments.clone()),
                    opening.attr,
                    opening.start,
                );
                self.leaf = Some(Leaf::Table(table));
                return Some(true);
            }
            b'{' => {
                let mut parser = AttrParser::new();
                let mut step = Step::More;
                let mut end = start;
                for c in rest.chars() {
                    step = parser.feed(c);
                    end += c.len_utf8();
                    if step != Step::More {
                        break;
                    }
                }
                match step {
                    Step::Done if end == at.end => {
                        self.close_to(*matched, src, sink);
                        self.add_pending(parser.finish(), Span::new(start, end));
                    }
                    Step::More => {
                        self.close_to(*matched, src, sink);
                        self.leaf = Some(Leaf::Attributes {
                            parser,
                            indent: at.indent(),
                            segs: vec![at.segment()],
                        });
                    }
                    _ => return None,
                }
                return Some(true);
            }
            b':' if bytes.starts_with(b":::") => {
                let colons = run_len(rest, b':');
                let class = rest[colons..].trim_start_matches([' ', '\t']);
                let valid = class
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
                if !valid || !self.may_nest(1, at, sink) {
                    return None;
                }
                self.close_to(*matched, src, sink);
                let opening = self.open(false, start, sink);
                sink.open(
                    Open::Div {
                        class: (!class.is_empty()).then(|| class.to_string()),
                        colons,
                    },
                    opening.attr,
                    opening.start,
                );
                self.containers.push(Container::Div { colons });
                return Some(true);
            }
            c @ (b'`' | b'~') => {
                let len = run_len(rest, c);
                let info = rest[len..].trim_start_matches([' ', '\t']);
                if len < 3 || info.contains([' ', '\t', '`']) {
                    return None;
                }
                self.close_to(*matched, src, sink);
                let opening = self.open(false, start, sink);
                let fence = Fence {
                    marker: if c == b'`' {
                        FenceMarker::Backtick
                    } else {
                        FenceMarker::Tilde
                    },
                    len,
                };
                let format = info.strip_prefix('=').map(str::to_string);
                let raw = format.is_some();
                let node = match format {
                    Some(format) => Open::Raw { format, fence },
                    None => Open::Code {
                        language: (!info.is_empty()).then(|| info.to_string()),
                        fence,
                    },
                };
                sink.open(node, opening.attr, opening.start);
                self.leaf = Some(Leaf::Code {
                    fence,
                    indent: at.indent(),
                    raw,
                    start,
                });
                return Some(true);
            }
            c => {
                if let Some(marker) = thematic_break(rest)
                    && (opened || !self.expects_item(*matched))
                {
                    self.close_to(*matched, src, sink);
                    let opening = self.open(false, start, sink);
                    sink.leaf(
                        LeafNode::ThematicBreak(marker),
                        opening.attr,
                        Span::new(opening.start, at.end),
                    );
                    return Some(true);
                }
                if !(c.is_ascii_alphanumeric() || b"-+*:(".contains(&c)) {
                    return None;
                }
                let marker = parse_marker(rest)?;
                if !self.open_item(*matched, marker, at, sink) {
                    return None;
                }
            }
        }
        *matched = self.containers.len();
        Some(false)
    }

    /// Whether the innermost matched container is a list, which it only is
    /// if the line starts with a marker that continues the list.
    fn expects_item(&self, matched: usize) -> bool {
        matched > 0 && matches!(self.containers[matched - 1], Container::List { .. })
    }

    fn open_item<'s, S: Sink<'s>>(
        &mut self,
        matched: usize,
        marker: Marker,
        at: &mut Cursor<'s>,
        sink: &mut S,
    ) -> bool {
        let start = at.pos;
        let indent = at.indent();
        let definition = marker.kinds.is_empty();
        let mut number = None;
        if self.expects_item(matched) {
            self.close_to(matched, at.src, sink);
            if let Some(Container::List {
                kind,
                alternative,
                tight,
                blank,
                items,
                ..
            }) = self.containers.last_mut()
            {
                if std::mem::take(blank) && !definition {
                    *tight = false;
                    sink.blank_line();
                }
                let kinds = &marker.kinds;
                if alternative.is_some() {
                    let fits = |kind: &Option<ListKind>| {
                        kind.as_ref()
                            .is_some_and(|k| kinds.iter().any(|m| same_list(k, m)))
                    };
                    if !fits(kind) {
                        *kind = alternative.take();
                        if let Some(kind) = kind {
                            sink.list_kind(kind.clone());
                        }
                    } else if !fits(alternative) {
                        *alternative = None;
                    }
                }
                number = kind
                    .as_ref()
                    .and_then(|k| kinds.iter().find(|m| same_list(k, m)))
                    .and_then(start_of)
                    .filter(|&n| {
                        let start = kind.as_ref().and_then(start_of);
                        start.and_then(|start| start.checked_add(*items)) != Some(n)
                    });
                *items = items.saturating_add(1);
            }
        } else {
            if !self.may_nest(2, at, sink) {
                return false;
            }
            self.close_to(matched, at.src, sink);
            let opening = self.open(true, start, sink);
            let mut kinds = marker.kinds.into_iter();
            let kind = kinds.next();
            sink.open(
                match &kind {
                    Some(kind) => Open::List(kind.clone()),
                    None => Open::DefList,
                },
                opening.attr,
                opening.start,
            );
            self.containers.push(Container::List {
                indent,
                kind,
                alternative: kinds.next(),
                tight: true,
                blank: false,
                items: 1,
            });
        }
        sink.open(
            if definition {
                Open::DefItem
            } else {
                Open::Item {
                    checked: marker.checked,
                    number,
                }
            },
            Attr::default(),
            start,
        );
        self.containers.push(Container::Item {
            indent,
            empty: true,
            definition: definition.then_some(DefPart::Start),
        });
        at.pos += marker.len;
        true
    }

    fn may_nest<'s, S: Sink<'s>>(&mut self, levels: usize, at: &Cursor<'s>, sink: &mut S) -> bool {
        let allowed = self.containers.len() + levels <= MAX_NESTING;
        if !allowed && !self.reported_nesting {
            self.reported_nesting = true;
            sink.diagnostic(
                Diagnostic::new(Severity::Warning, "blocks nested too deeply")
                    .with_span(Span::new(at.pos, at.end))
                    .with_code("djot::nesting-limit"),
            );
        }
        allowed
    }

    /// Settle what the start of a block implies for its container, and claim
    /// the attributes that precede it.
    fn open<'s, S: Sink<'s>>(&mut self, is_list: bool, start: usize, sink: &mut S) -> Opening {
        let opening = match self.pending.take() {
            Some((attr, span)) => Opening {
                attr,
                start: span.start,
            },
            None => Opening {
                attr: Attr::default(),
                start,
            },
        };
        self.enter_item(is_list, false, opening.start, sink);
        opening
    }

    /// Returns whether the block is the term of a definition.
    fn enter_item<'s, S: Sink<'s>>(
        &mut self,
        is_list: bool,
        is_paragraph: bool,
        start: usize,
        sink: &mut S,
    ) -> bool {
        let [
            ..,
            Container::List { tight, blank, .. },
            Container::Item {
                empty, definition, ..
            },
        ] = &mut self.containers[..]
        else {
            return false;
        };
        *empty = false;
        let blank = std::mem::take(blank);
        match definition {
            None => {
                // A blank line before a sublist does not make a list loose.
                if blank && !is_list {
                    *tight = false;
                    sink.blank_line();
                }
                false
            }
            Some(part) => {
                let is_term = *part == DefPart::Start && is_paragraph;
                if is_term {
                    *part = DefPart::Term;
                    return true;
                }
                if *part == DefPart::Start {
                    sink.open(Open::Term, Attr::default(), start);
                    sink.close(Close::Term, start);
                }
                if *part != DefPart::Definition {
                    sink.open(Open::Desc, Attr::default(), start);
                    *part = DefPart::Definition;
                }
                false
            }
        }
    }

    /// Open a paragraph in the innermost container.
    fn open_paragraph<'s, S: Sink<'s>>(&mut self, segs: Vec<Segment>, sink: &mut S) {
        let (attr, start) = match self.pending.take() {
            Some((attr, span)) => (attr, span.start),
            None => (Attr::default(), segs[0].start),
        };
        let term = self.enter_item(false, true, start, sink);
        self.leaf = Some(Leaf::Paragraph {
            opening: Opening { attr, start },
            term,
            segs,
        });
    }

    /// Report attributes that turned out to precede nothing.
    fn flush_pending<'s, S: Sink<'s>>(&mut self, sink: &mut S) {
        if let Some((attr, span)) = self.pending.take() {
            if attr.has_attributes() {
                sink.diagnostic(
                    Diagnostic::new(Severity::Warning, "attributes attach to nothing")
                        .with_span(span)
                        .with_code("djot::unattached-attributes"),
                );
            }
            self.enter_item(false, false, span.start, sink);
            sink.leaf(LeafNode::BlockAttributes, attr, span);
        }
    }

    /// Close the open leaf and all containers past the first `depth`.
    ///
    /// Pending attributes survive if their container does: they wait for the
    /// block about to open there.
    fn close_to<'s, S: Sink<'s>>(&mut self, depth: usize, src: Source<'s>, sink: &mut S) {
        self.close_leaf(src, sink);
        while self.containers.len() > depth {
            self.flush_pending(sink);
            let end = self.last_end;
            match self.containers.pop() {
                Some(Container::Quote) => sink.close(Close::Blockquote, end),
                Some(Container::Footnote { .. }) => sink.close(Close::Footnote, end),
                Some(Container::Div { .. }) => {
                    sink.diagnostic(
                        Diagnostic::new(Severity::Warning, "div is not closed")
                            .with_span(Span::new(end, end))
                            .with_code("djot::unclosed-div"),
                    );
                    sink.close(Close::Div, end);
                }
                Some(Container::List { kind, tight, .. }) => {
                    let close = if kind.is_some() {
                        Close::List { tight }
                    } else {
                        Close::DefList
                    };
                    sink.close(close, end);
                }
                Some(Container::Item { definition, .. }) => {
                    let Some(part) = definition else {
                        sink.close(Close::Item, end);
                        continue;
                    };
                    if part == DefPart::Start {
                        sink.open(Open::Term, Attr::default(), end);
                        sink.close(Close::Term, end);
                    }
                    if part != DefPart::Definition {
                        sink.open(Open::Desc, Attr::default(), end);
                    }
                    sink.close(Close::Desc, end);
                    sink.close(Close::DefItem, end);
                }
                None => {}
            }
        }
    }

    fn close_leaf<'s, S: Sink<'s>>(&mut self, src: Source<'s>, sink: &mut S) {
        if matches!(self.leaf, Some(Leaf::Attributes { .. })) {
            self.attributes_to_paragraph(sink);
        }
        let end = self.last_end;
        match self.leaf.take() {
            None | Some(Leaf::Attributes { .. }) => {}
            Some(Leaf::Paragraph {
                opening,
                term,
                segs,
            }) => {
                let (open, close) = if term {
                    (Open::Term, Close::Term)
                } else {
                    (Open::Paragraph, Close::Paragraph)
                };
                sink.open(open, opening.attr, opening.start);
                parse_inlines(src, &segs, false, sink);
                sink.close(close, end);
            }
            Some(Leaf::Heading {
                opening,
                level,
                segs,
            }) => {
                sink.open(Open::Heading(level), opening.attr, opening.start);
                parse_inlines(src, &segs, false, sink);
                sink.close(Close::Heading, end);
            }
            Some(Leaf::Code { raw, start, .. }) => {
                sink.diagnostic(
                    Diagnostic::new(Severity::Warning, "code block is not closed")
                        .with_span(Span::new(start, end))
                        .with_code("djot::unclosed-code-block"),
                );
                sink.close(if raw { Close::Raw } else { Close::Code }, end);
            }
            Some(Leaf::Table(mut table)) => {
                table.flush_row(None, src, sink);
                sink.close(Close::Table, table.end);
                if table.blank {
                    self.mark_blank();
                }
            }
            Some(Leaf::Caption { start, segs, .. }) => {
                sink.open(Open::Caption, Attr::default(), start);
                parse_inlines(src, &segs, false, sink);
                sink.close(Close::Caption, end);
                sink.close(Close::Table, end);
            }
            Some(Leaf::LinkDef {
                opening,
                label,
                url,
                end,
                ..
            }) => sink.leaf(
                LeafNode::LinkDef { label, url },
                opening.attr,
                Span::new(opening.start, end),
            ),
        }
    }
}

impl Table {
    fn line<'s, S: Sink<'s>>(&mut self, at: &Cursor<'s>, sink: &mut S) -> bool {
        match Row::parse(at) {
            None => return false,
            Some(Row::Cells(cells)) => {
                self.flush_row(None, at.src, sink);
                self.row = Some((at.pos, at.end, cells));
            }
            Some(Row::Separator(alignments)) => {
                self.alignments.clone_from(&alignments);
                match &mut self.row {
                    Some(row) => row.1 = at.end,
                    // A separator below a separator governs no row of its own.
                    None => self.row = Some((at.pos, at.end, Vec::new())),
                }
                self.flush_row(Some(alignments), at.src, sink);
            }
        }
        self.end = at.end;
        true
    }

    fn flush_row<'s, S: Sink<'s>>(
        &mut self,
        separator: Option<Vec<Alignment>>,
        src: Source<'s>,
        sink: &mut S,
    ) {
        let Some((start, end, cells)) = self.row.take() else {
            return;
        };
        sink.open(Open::Row(separator), Attr::default(), start);
        for (index, cell) in cells.iter().enumerate() {
            let alignment = self.alignments.get(index).copied().unwrap_or_default();
            // `next` is the end of the cell, including its closing `|`.
            let start = if index == 0 {
                start
            } else {
                cells[index - 1].next - 1
            };
            sink.open(Open::Cell(alignment), Attr::default(), start);
            if cell.start < cell.end {
                parse_inlines(src, std::slice::from_ref(cell), true, sink);
            }
            sink.close(Close::Cell, cell.next);
        }
        sink.close(Close::Row, end);
    }
}

enum Row {
    Separator(Vec<Alignment>),
    Cells(Vec<Segment>),
}

impl Row {
    fn parse(at: &Cursor<'_>) -> Option<Row> {
        let rest = at.rest();
        let inner = rest.strip_prefix('|')?.strip_suffix('|')?;
        if let Some(alignments) = inner.split('|').map(separator_cell).collect() {
            return Some(Row::Separator(alignments));
        }
        let bytes = rest.as_bytes();
        let mut cells = Vec::new();
        let mut cell_start = 1;
        let mut i = 1;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' => i += 2,
                b'`' => {
                    let run = run_len(&rest[i..], b'`');
                    i += run;
                    loop {
                        // A row with unclosed verbatim is not a row.
                        i += rest[i..].find('`')?;
                        let close = run_len(&rest[i..], b'`');
                        i += close;
                        if close == run {
                            break;
                        }
                    }
                }
                b'|' => {
                    cells.push(cell_segment(rest, cell_start, i, at.pos));
                    i += 1;
                    cell_start = i;
                }
                _ => i += 1,
            }
        }
        (cell_start == bytes.len()).then_some(Row::Cells(cells))
    }
}

fn cell_segment(row: &str, start: usize, end: usize, base: usize) -> Segment {
    let raw = &row[start..end];
    let from = raw.len() - raw.trim_start_matches([' ', '\t']).len();
    let mut to = raw.trim_end_matches([' ', '\t']).len().max(from);
    let backslashes = raw[from..to].bytes().rev().take_while(|&b| b == b'\\');
    // The space of a trailing `\ ` belongs to the cell.
    if backslashes.count() % 2 == 1 && raw[to..].starts_with(' ') {
        to += 1;
    }
    Segment {
        start: base + start + from,
        end: base + start + to,
        next: base + end + 1,
    }
}

fn separator_cell(cell: &str) -> Option<Alignment> {
    let cell = cell.trim_matches([' ', '\t']);
    let left = cell.strip_prefix(':');
    let dashes = left.unwrap_or(cell);
    let right = dashes.strip_suffix(':');
    let dashes = right.unwrap_or(dashes);
    if dashes.is_empty() || dashes.bytes().any(|b| b != b'-') {
        return None;
    }
    Some(match (left.is_some(), right.is_some()) {
        (true, true) => Alignment::Center,
        (true, false) => Alignment::Left,
        (false, true) => Alignment::Right,
        (false, false) => Alignment::Default,
    })
}

fn thematic_break(rest: &str) -> Option<ThematicMarker> {
    let mut count = 0;
    for b in rest.bytes() {
        match b {
            b'-' | b'*' => count += 1,
            b' ' | b'\t' => {}
            _ => return None,
        }
    }
    (count >= 3).then_some(if rest.starts_with('*') {
        ThematicMarker::Star
    } else {
        ThematicMarker::Dash
    })
}

/// A list item marker.
pub(crate) struct Marker {
    pub(crate) len: usize,
    /// The list types it fits, preferred first; empty for a definition.
    kinds: Vec<ListKind>,
    checked: Option<bool>,
}

impl Marker {
    fn continues(&self, kind: Option<&ListKind>, alternative: Option<&ListKind>) -> bool {
        let Some(kind) = kind else {
            return self.kinds.is_empty();
        };
        self.kinds
            .iter()
            .any(|m| same_list(m, kind) || alternative.is_some_and(|a| same_list(m, a)))
    }
}

pub(crate) fn start_of(kind: &ListKind) -> Option<u32> {
    match kind {
        ListKind::Ordered { start, .. } => Some(*start),
        _ => None,
    }
}

/// Whether items of these types belong to one list.
fn same_list(a: &ListKind, b: &ListKind) -> bool {
    match (a, b) {
        (
            ListKind::Ordered {
                style: s1,
                delimiter: d1,
                ..
            },
            ListKind::Ordered {
                style: s2,
                delimiter: d2,
                ..
            },
        ) => s1 == s2 && d1 == d2,
        _ => a == b,
    }
}

/// Parse the list item marker that `rest` starts with, if any.
pub(crate) fn parse_marker(rest: &str) -> Option<Marker> {
    let bytes = rest.as_bytes();
    let bullet = match bytes.first()? {
        b'-' => Some(BulletStyle::Dash),
        b'*' => Some(BulletStyle::Star),
        b'+' => Some(BulletStyle::Plus),
        b':' if ends_marker(bytes, 1) => {
            return Some(Marker {
                len: 1,
                kinds: Vec::new(),
                checked: None,
            });
        }
        _ => None,
    };
    if let Some(style) = bullet {
        if !ends_marker(bytes, 1) {
            return None;
        }
        if let [_, b' ', b'[', c @ (b' ' | b'x' | b'X'), b']', ..] = bytes
            && ends_marker(bytes, 5)
        {
            return Some(Marker {
                len: 5,
                kinds: vec![ListKind::Task(style)],
                checked: Some(*c != b' '),
            });
        }
        return Some(Marker {
            len: 1,
            kinds: vec![ListKind::Bullet(style)],
            checked: None,
        });
    }
    let open = (bytes[0] == b'(') as usize;
    let len = bytes[open..]
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric())
        .count();
    let label = &rest[open..open + len];
    let delimiter = match bytes.get(open + len)? {
        b')' if open == 1 => OrderedDelimiter::Enclosed,
        b')' => OrderedDelimiter::Paren,
        b'.' if open == 0 => OrderedDelimiter::Period,
        _ => return None,
    };
    if !ends_marker(bytes, open + len + 1) {
        return None;
    }
    let mut kinds = Vec::new();
    let mut add = |style, start| {
        kinds.push(ListKind::Ordered {
            style,
            delimiter,
            start,
        });
    };
    if label.bytes().all(|b| b.is_ascii_digit()) {
        add(OrderedStyle::Decimal, label.parse().ok()?);
    } else {
        let upper = label.bytes().all(|b| b.is_ascii_uppercase());
        if !upper && !label.bytes().all(|b| b.is_ascii_lowercase()) {
            return None;
        }
        let (roman, alpha) = if upper {
            (OrderedStyle::UpperRoman, OrderedStyle::UpperAlpha)
        } else {
            (OrderedStyle::LowerRoman, OrderedStyle::LowerAlpha)
        };
        if let Some(value) = roman_value(label) {
            add(roman, value);
        }
        if let [letter] = label.as_bytes() {
            add(alpha, (letter.to_ascii_lowercase() - b'a') as u32 + 1);
        }
    }
    (!kinds.is_empty()).then_some(Marker {
        len: open + len + 1,
        kinds,
        checked: None,
    })
}

fn roman_value(label: &str) -> Option<u32> {
    let mut total: i64 = 0;
    let mut largest = 0;
    for b in label.bytes().rev() {
        let value = match b.to_ascii_lowercase() {
            b'i' => 1,
            b'v' => 5,
            b'x' => 10,
            b'l' => 50,
            b'c' => 100,
            b'd' => 500,
            b'm' => 1000,
            _ => return None,
        };
        if value < largest {
            total -= value;
        } else {
            largest = value;
            total += value;
        }
    }
    // Letters in another order are a word, not a number. Four of a kind are
    // an accepted variant.
    let label = label
        .to_ascii_lowercase()
        .replace("viiii", "ix")
        .replace("iiii", "iv")
        .replace("lxxxx", "xc")
        .replace("xxxx", "xl")
        .replace("dcccc", "cm")
        .replace("cccc", "cd");
    u32::try_from(total)
        .ok()
        .filter(|&n| n > 0 && roman(n) == label)
}

/// The position in the alphabet of a numeral that is a single letter.
pub(crate) fn numeral_letter(number: u32) -> Option<u32> {
    match roman(number).as_bytes() {
        [letter] => Some((letter - b'a') as u32 + 1),
        _ => None,
    }
}

pub(crate) fn roman(number: u32) -> String {
    const NUMERALS: [(u32, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    // There is no zero, and a label grows with its number.
    let mut rest = number.clamp(1, 1_000_000);
    let mut out = String::new();
    for (value, numeral) in NUMERALS {
        while rest >= value {
            out.push_str(numeral);
            rest -= value;
        }
    }
    out
}
