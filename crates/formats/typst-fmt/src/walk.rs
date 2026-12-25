//! Interprets `typst-syntax`'s tree as the constructs of [`crate::ast`].
//!
//! The tree is a flat sequence of tokens and nodes at each level: it has no
//! paragraphs or lists, splits text at arbitrary points, and keeps comments
//! and whitespace wherever they occur. [`Walker`] visits one node per
//! [`Walker::step`] and passes what it recognizes to a [`Sink`], so that
//! reading events and building an AST need no intermediate form. It keeps its
//! own stack, because the nesting depth is up to the input.

use std::borrow::Cow;
use std::ops::Range;

use typst_syntax::{SyntaxKind, SyntaxNode, ast as typ, is_newline};

#[cfg(any(feature = "reader-ast", feature = "reader-batch"))]
use crate::ast::{Diagnostic, Severity};
use crate::ast::{LinkForm, Span};
use crate::sink::Sink;
use crate::syntax::{self, At, BodyArgs, CellPlan, RowPlan, Shape, broken, children, is_comment};

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Markup,
    /// Tokens of a construct around its markup: only the markup and comments
    /// count.
    Shell,
    /// Code or markup with syntax errors, read as text.
    Broken,
}

enum Work {
    /// The children `next..end` of `node`; the first of them is at `offset`.
    Nodes {
        node: SyntaxNode,
        next: usize,
        end: usize,
        offset: usize,
        mode: Mode,
    },
    /// An expression in code, without a `#`.
    Expr(At),
    Rows(std::vec::IntoIter<RowPlan>),
    Cells(std::vec::IntoIter<CellPlan>),
    Document(Range<usize>),
    /// The description of a term item, whose nodes from this index on follow
    /// the colon.
    Desc {
        item: SyntaxNode,
        from: usize,
        range: Range<usize>,
    },
    Caption(At),
    /// Input from this offset on, which wasn't parsed.
    Rest(usize),
    Close(Range<usize>),
}

#[derive(Clone, Copy, PartialEq)]
enum ListKind {
    Bullet,
    Number,
    Term,
}

impl ListKind {
    fn of(kind: SyntaxKind) -> Option<Self> {
        match kind {
            SyntaxKind::ListItem => Some(ListKind::Bullet),
            SyntaxKind::EnumItem => Some(ListKind::Number),
            SyntaxKind::TermItem => Some(ListKind::Term),
            _ => None,
        }
    }
}

struct OpenList {
    kind: ListKind,
    start: usize,
    /// Comments at child indices below this precede another item of the list.
    item_at: usize,
}

/// Whitespace whose meaning depends on what follows.
#[derive(Clone)]
enum Gap {
    Space(Range<usize>),
    Newline(Range<usize>),
    Blank(Range<usize>),
}

/// State of the construct that content is being added to.
#[derive(Default)]
struct Context {
    /// Whether it holds blocks. Otherwise it holds inline content.
    block: bool,
    /// Whether whitespace at its edges is insignificant.
    trim: bool,
    /// Start of the open paragraph.
    paragraph: Option<usize>,
    list: Option<OpenList>,
    gap: Option<Gap>,
    /// Whether whitespace has no effect because of what precedes it.
    absorb: bool,
    /// End of the last content.
    end: usize,
}

impl Context {
    fn blocks() -> Self {
        Context {
            block: true,
            absorb: true,
            ..Default::default()
        }
    }

    fn trimmed() -> Self {
        Context {
            trim: true,
            absorb: true,
            ..Default::default()
        }
    }

    fn inline() -> Self {
        Context::default()
    }
}

struct TextRun {
    range: Range<usize>,
    /// Set once the text differs from the source at `range`.
    owned: Option<String>,
}

/// Maps offsets in repaired input to the original input.
struct Repairs(Vec<(usize, usize)>);

pub(crate) struct Walker<'a> {
    input: Cow<'a, str>,
    repairs: Repairs,
    original_len: usize,
    contexts: Vec<Context>,
    work: Vec<Work>,
    text: Option<TextRun>,
    #[cfg(any(feature = "reader-ast", feature = "reader-batch"))]
    tree: syntax::Tree,
}

impl<'a> Walker<'a> {
    pub(crate) fn new(input: &'a str) -> Self {
        Self::with(Cow::Borrowed(input), Repairs(Vec::new()), input.len())
    }

    /// Invalid UTF-8 is read as U+FFFD; spans still refer to `input`.
    pub(crate) fn from_bytes(input: &'a [u8]) -> Self {
        if let Ok(input) = std::str::from_utf8(input) {
            return Self::new(input);
        }
        let mut text = String::with_capacity(input.len());
        let mut repairs = Vec::new();
        let mut pos = 0;
        for chunk in input.utf8_chunks() {
            text.push_str(chunk.valid());
            pos += chunk.valid().len();
            if !chunk.invalid().is_empty() {
                text.push(char::REPLACEMENT_CHARACTER);
                pos += chunk.invalid().len();
                repairs.push((text.len(), pos));
            }
        }
        Self::with(Cow::Owned(text), Repairs(repairs), input.len())
    }

    fn with(input: Cow<'a, str>, repairs: Repairs, original_len: usize) -> Self {
        let tree = syntax::parse(&input);
        let root = tree.root().clone();
        let all = 0..input.len();
        Walker {
            input,
            repairs,
            original_len,
            contexts: Vec::new(),
            work: vec![
                Work::Close(all.clone()),
                Work::Rest(tree.parsed()),
                Work::Nodes {
                    next: 0,
                    end: root.children().len(),
                    node: root,
                    offset: 0,
                    mode: Mode::Markup,
                },
                Work::Document(all),
            ],
            text: None,
            #[cfg(any(feature = "reader-ast", feature = "reader-batch"))]
            tree,
        }
    }

    #[cfg(any(feature = "reader-ast", feature = "reader-batch"))]
    pub(crate) fn diagnostics(&self) -> Vec<Diagnostic> {
        let mut diagnostics = self.tree.diagnostics();
        for d in &mut diagnostics {
            d.span = self.span(d.span.start..d.span.end);
        }
        if let Some(&(_, end)) = self.repairs.0.first() {
            diagnostics.insert(
                0,
                Diagnostic::new(
                    Severity::Warning,
                    "input is not valid UTF-8; invalid bytes were replaced by U+FFFD",
                )
                .with_span(Span::new(end - 1, end)),
            );
        }
        diagnostics
    }

    fn span(&self, range: Range<usize>) -> Span {
        let map = |pos: usize| {
            let i = self.repairs.0.partition_point(|&(at, _)| at <= pos);
            match i.checked_sub(1) {
                Some(i) => {
                    let (at, original) = self.repairs.0[i];
                    (original + pos - at).min(self.original_len)
                }
                None => pos,
            }
        };
        Span::new(map(range.start), map(range.end))
    }

    fn slice(&self, range: Range<usize>) -> Cow<'a, str> {
        match &self.input {
            Cow::Borrowed(s) => Cow::Borrowed(&s[range]),
            Cow::Owned(s) => Cow::Owned(s[range].to_owned()),
        }
    }

    /// Advance by one node. Returns whether anything was left to do.
    pub(crate) fn step<S: Sink<'a>>(&mut self, sink: &mut S) -> bool {
        let Some(work) = self.work.last_mut() else {
            return false;
        };
        match work {
            Work::Nodes {
                node,
                next,
                end,
                offset,
                mode,
            } => {
                let Some(child) = node.children().as_slice()[..*end].get(*next).cloned() else {
                    let markup = *mode == Mode::Markup;
                    self.work.pop();
                    if markup {
                        self.close_list(sink);
                    }
                    return true;
                };
                let (start, mode) = (*offset, *mode);
                *next += 1;
                *offset += child.len();
                match mode {
                    Mode::Markup => self.markup(child, start, sink),
                    Mode::Shell => self.shell(child, start, sink),
                    Mode::Broken => self.broken(child, start, sink),
                }
            }
            Work::Rows(rows) => {
                if let Some(row) = rows.next() {
                    let span = row.span();
                    sink.start_table_row(row.kind, self.span(span.clone()));
                    let cells = Work::Cells(row.cells.into_iter());
                    self.open(span, Context::default(), Some(cells));
                } else {
                    self.work.pop();
                }
            }
            Work::Cells(cells) => {
                if let Some(cell) = cells.next() {
                    let content = Self::content(cell.content);
                    sink.start_table_cell(
                        cell.colspan,
                        cell.rowspan,
                        cell.args.map(Cow::Owned),
                        self.span(cell.span.clone()),
                    );
                    self.open(cell.span, Context::trimmed(), Some(content));
                } else {
                    self.work.pop();
                }
            }
            _ => match self.work.pop() {
                Some(Work::Expr((node, start))) => self.expr(node, start, start, sink),
                Some(Work::Document(range)) => {
                    sink.start_document(self.span(range));
                    self.contexts.push(Context::blocks());
                }
                Some(Work::Desc { item, from, range }) => {
                    sink.start_desc(self.span(range.clone()));
                    let nodes = Work::Nodes {
                        next: from,
                        end: item.children().len(),
                        node: item,
                        offset: range.start,
                        mode: Mode::Shell,
                    };
                    self.open(range, Context::trimmed(), Some(nodes));
                }
                Some(Work::Caption(at)) => {
                    // The figure's body shares the figure's context.
                    self.close_paragraph(sink);
                    self.close_list(sink);
                    self.flush_text(sink);
                    let range = at.1..at.1 + at.0.len();
                    sink.start_caption(self.span(range.clone()));
                    self.open(
                        range,
                        Context::trimmed(),
                        Some(Self::nodes(at, Mode::Shell)),
                    );
                }
                Some(Work::Rest(from)) => self.rest(from, sink),
                Some(Work::Close(range)) => {
                    self.finish_context(sink);
                    self.flush_text(sink);
                    sink.end(self.span(range));
                }
                _ => {}
            },
        }
        true
    }

    fn context(&mut self) -> &mut Context {
        if self.contexts.is_empty() {
            self.contexts.push(Context::blocks());
        }
        let last = self.contexts.len() - 1;
        &mut self.contexts[last]
    }

    // ── Output ───────────────────────────────────────────────────────────

    fn flush_text<S: Sink<'a>>(&mut self, sink: &mut S) {
        if let Some(run) = self.text.take() {
            let text = match run.owned {
                Some(text) => Cow::Owned(text),
                None => self.slice(run.range.clone()),
            };
            let span = self.span(run.range);
            sink.text(text, span);
        }
    }

    fn push_text(&mut self, text: &str, range: Range<usize>) {
        let literal = self.input[range.clone()] == *text;
        match &mut self.text {
            Some(run) => {
                let contiguous = run.range.end == range.start;
                if !(literal && contiguous && run.owned.is_none()) {
                    let so_far = &self.input[run.range.clone()];
                    run.owned
                        .get_or_insert_with(|| so_far.to_owned())
                        .push_str(text);
                }
                run.range.end = range.end;
            }
            None => {
                self.text = Some(TextRun {
                    range,
                    owned: (!literal).then(|| text.to_owned()),
                });
            }
        }
    }

    /// Continue with `content` in a construct that was just started.
    fn open(&mut self, range: Range<usize>, context: Context, content: Option<Work>) {
        self.work.push(Work::Close(range));
        self.work.extend(content);
        self.contexts.push(context);
    }

    /// Prepare for an inline construct at `range`, and return its span.
    fn at_inline<S: Sink<'a>>(&mut self, range: Range<usize>, sink: &mut S) -> Span {
        self.inline(range.clone(), sink);
        self.flush_text(sink);
        self.span(range)
    }

    /// Prepare for a block at `range`, and return its span.
    fn at_block<S: Sink<'a>>(&mut self, range: Range<usize>, sink: &mut S) -> Span {
        self.block(range.clone(), sink);
        self.flush_text(sink);
        self.span(range)
    }

    fn place<S: Sink<'a>>(&mut self, block: bool, range: Range<usize>, sink: &mut S) -> Span {
        if block {
            self.at_block(range, sink)
        } else {
            self.at_inline(range, sink)
        }
    }

    /// Input that wasn't parsed, as text: one line per step.
    fn rest<S: Sink<'a>>(&mut self, from: usize, sink: &mut S) {
        let rest = &self.input[from..];
        if rest.is_empty() {
            return;
        }
        let end = from + rest.find('\n').map_or(rest.len(), |i| i + 1);
        let line = self.input[from..end].to_owned();
        self.work.push(Work::Rest(end));
        if line.trim().is_empty() {
            self.gap(Gap::Blank(from..end), sink);
        } else {
            self.loose_text(&line, from, sink);
        }
    }

    /// The children of `node` within the current construct.
    fn nodes((node, offset): At, mode: Mode) -> Work {
        Work::Nodes {
            next: 0,
            end: node.children().len(),
            node,
            offset,
            mode,
        }
    }

    /// The content of an argument: a content block or another expression.
    fn content(at: At) -> Work {
        if at.0.kind() == SyntaxKind::ContentBlock {
            Self::nodes(at, Mode::Shell)
        } else {
            Work::Expr(at)
        }
    }

    // ── Paragraphs, lists and whitespace ─────────────────────────────────

    /// Prepare for inline content at `range`.
    fn inline<S: Sink<'a>>(&mut self, range: Range<usize>, sink: &mut S) {
        self.close_list(sink);
        let context = self.context();
        let gap = context.gap.take();
        let absorb = std::mem::take(&mut context.absorb);
        context.end = range.end;
        if context.block && context.paragraph.is_none() {
            context.paragraph = Some(range.start);
            self.flush_text(sink);
            sink.start_paragraph(self.span(range));
        } else if !absorb {
            self.fill(gap, sink);
        }
    }

    fn fill<S: Sink<'a>>(&mut self, gap: Option<Gap>, sink: &mut S) {
        match gap {
            Some(Gap::Space(range)) => self.push_text(" ", range),
            Some(Gap::Newline(range)) => {
                self.flush_text(sink);
                sink.soft_break(self.span(range));
            }
            Some(Gap::Blank(range)) => {
                self.flush_text(sink);
                sink.parbreak(self.span(range));
            }

            None => {}
        }
    }

    /// Prepare for a block at `range`.
    fn block<S: Sink<'a>>(&mut self, range: Range<usize>, sink: &mut S) {
        self.close_paragraph(sink);
        self.close_list(sink);
        let context = self.context();
        context.gap = None;
        context.absorb = true;
        context.end = range.end;
    }

    fn close_paragraph<S: Sink<'a>>(&mut self, sink: &mut S) {
        let context = self.context();
        let end = context.end;
        if let Some(start) = context.paragraph.take() {
            context.gap = None;
            context.absorb = true;
            self.flush_text(sink);
            sink.end(self.span(start..end));
        }
    }

    fn close_list<S: Sink<'a>>(&mut self, sink: &mut S) {
        let context = self.context();
        let end = context.end;
        if let Some(list) = context.list.take() {
            self.flush_text(sink);
            sink.end(self.span(list.start..end));
        }
    }

    fn finish_context<S: Sink<'a>>(&mut self, sink: &mut S) {
        let context = self.context();
        if !context.block && !context.trim && !context.absorb {
            let gap = context.gap.take();
            if !matches!(gap, Some(Gap::Blank(_))) {
                self.fill(gap, sink);
            }
        }
        self.close_paragraph(sink);
        self.close_list(sink);
        self.contexts.pop();
    }

    fn gap<S: Sink<'a>>(&mut self, gap: Gap, sink: &mut S) {
        let blank = matches!(gap, Gap::Blank(_));
        let context = self.context();
        if context.block && blank {
            self.close_paragraph(sink);
            return;
        }
        let stronger = match (&context.gap, &gap) {
            (None, _) => true,
            (Some(Gap::Space(_)), _) => true,
            (Some(Gap::Newline(_)), Gap::Blank(_)) => true,
            _ => false,
        };
        if stronger {
            context.gap = Some(gap);
        }
    }

    /// Text that may contain whitespace of any kind.
    fn loose_text<S: Sink<'a>>(&mut self, text: &str, start: usize, sink: &mut S) {
        let space = |c: char| matches!(c, ' ' | '\t') || is_newline(c);
        let mut pos = 0;
        while pos < text.len() {
            let rest = &text[pos..];
            let blank = rest.starts_with(space);
            let len = rest.find(|c| space(c) != blank).unwrap_or(rest.len());
            let range = start + pos..start + pos + len;
            let piece = &rest[..len];
            if !blank {
                self.inline(range.clone(), sink);
                self.push_text(piece, range);
            } else if piece.contains(is_newline) {
                self.gap(Gap::Newline(range), sink);
            } else {
                self.gap(Gap::Space(range), sink);
            }
            pos += len;
        }
    }

    // ── Nodes ────────────────────────────────────────────────────────────

    fn broken<S: Sink<'a>>(&mut self, node: SyntaxNode, start: usize, sink: &mut S) {
        if node.kind() == SyntaxKind::Markup {
            self.work.push(Self::nodes((node, start), Mode::Markup));
        } else if node.children().len() > 0 {
            self.work.push(Self::nodes((node, start), Mode::Broken));
        } else {
            self.loose_text(node.text(), start, sink);
        }
    }

    fn shell<S: Sink<'a>>(&mut self, node: SyntaxNode, start: usize, sink: &mut S) {
        if node.kind() == SyntaxKind::Markup {
            self.work.push(Self::nodes((node, start), Mode::Markup));
        } else if is_comment(node.kind()) {
            self.comment(&node, start, sink);
        }
    }

    fn markup<S: Sink<'a>>(&mut self, node: SyntaxNode, start: usize, sink: &mut S) {
        let range = start..start + node.len();
        match node.kind() {
            SyntaxKind::Space => {
                let gap = if node.text().contains(is_newline) {
                    Gap::Newline(range)
                } else {
                    Gap::Space(range)
                };
                self.gap(gap, sink);
            }
            SyntaxKind::Parbreak => self.gap(Gap::Blank(range), sink),
            SyntaxKind::Text => {
                self.inline(range.clone(), sink);
                self.push_text(node.text(), range);
            }
            SyntaxKind::Escape => {
                if let Some(escape) = node.cast::<typ::Escape>() {
                    self.inline(range.clone(), sink);
                    self.push_text(escape.get().encode_utf8(&mut [0; 4]), range);
                }
            }
            kind if is_comment(kind) => self.comment(&node, start, sink),
            SyntaxKind::Shebang => {
                let span = self.at_block(range.clone(), sink);
                sink.raw(self.slice(range), span);
            }
            SyntaxKind::Linebreak => {
                let span = self.at_inline(range, sink);
                sink.line_break(span);
                self.context().absorb = true;
            }
            SyntaxKind::SmartQuote => {
                let span = self.at_inline(range, sink);
                sink.smart_quote(node.text() == "\"", span);
            }
            SyntaxKind::Shorthand => {
                let span = self.at_inline(range.clone(), sink);
                sink.shorthand(self.slice(range), span);
            }
            SyntaxKind::Link => {
                let span = self.at_inline(range.clone(), sink);
                sink.start_link(self.slice(range.clone()), LinkForm::Bare, span);
                self.open(range, Context::inline(), None);
            }
            SyntaxKind::Label => {
                let name = self.slice(range.start + 1..range.end - 1);
                let block = self.at_block_level();
                let span = self.place(block, range, sink);
                sink.label(name, span);
            }
            SyntaxKind::Raw => self.raw(&node, range, sink),
            SyntaxKind::Equation if !node.erroneous() => self.equation(&node, range, sink),
            SyntaxKind::Ref => self.reference(node, range, sink),
            SyntaxKind::Strong if !broken(&node) => {
                let span = self.at_inline(range.clone(), sink);
                sink.start_strong(false, span);
                let nodes = Self::nodes((node, start), Mode::Shell);
                self.open(range, Context::inline(), Some(nodes));
            }
            SyntaxKind::Emph if !broken(&node) => {
                let span = self.at_inline(range.clone(), sink);
                sink.start_emph(false, span);
                let nodes = Self::nodes((node, start), Mode::Shell);
                self.open(range, Context::inline(), Some(nodes));
            }
            SyntaxKind::Heading => {
                let level = node
                    .children()
                    .find(|c| c.kind() == SyntaxKind::HeadingMarker)
                    .map_or(1, SyntaxNode::len);
                let span = self.at_block(range.clone(), sink);
                sink.start_heading(level, span);
                let nodes = Self::nodes((node, start), Mode::Shell);
                self.open(range, Context::trimmed(), Some(nodes));
            }
            SyntaxKind::ListItem | SyntaxKind::EnumItem | SyntaxKind::TermItem
                if !broken(&node) =>
            {
                self.item(node, range, sink);
            }
            SyntaxKind::Hash => match self.take_expr() {
                Some((expr, expr_start)) => self.expr(expr, expr_start, start, sink),
                None => self.loose_text("#", start, sink),
            },
            // Only occurs as the terminator of the preceding expression.
            SyntaxKind::Semicolon => {}
            _ => self.broken(node, start, sink),
        }
    }

    /// Whether the current context holds blocks and no paragraph is open.
    fn at_block_level(&mut self) -> bool {
        let context = self.context();
        context.block && context.paragraph.is_none()
    }

    /// Take the expression that follows a `#`.
    fn take_expr(&mut self) -> Option<At> {
        let Some(Work::Nodes {
            node, next, offset, ..
        }) = self.work.last_mut()
        else {
            return None;
        };
        let expr = node.children().as_slice().get(*next)?;
        if expr.kind() == SyntaxKind::Error || expr.is_empty() || !expr.is::<typ::Expr>() {
            return None;
        }
        let at = (expr.clone(), *offset);
        *next += 1;
        *offset += expr.len();
        Some(at)
    }

    fn comment<S: Sink<'a>>(&mut self, node: &SyntaxNode, start: usize, sink: &mut S) {
        let range = start..start + node.len();
        let mut text = self.slice(range.clone());
        if node.kind() == SyntaxKind::BlockComment {
            // Without this, whatever is written after it would be part of it.
            for _ in 0..unclosed_comments(&text) {
                text.to_mut().push_str("*/");
            }
        }
        if self.item_follows() {
            self.flush_text(sink);
            sink.list_comment(text, self.span(range));
            return;
        }
        let block = self.at_block_level();
        let span = self.place(block, range, sink);
        sink.comment(text, span);
    }

    /// Whether only whitespace and comments separate the current position
    /// from another item of the open list.
    fn item_follows(&mut self) -> bool {
        let Some(list) = self.contexts.last_mut().and_then(|c| c.list.as_mut()) else {
            return false;
        };
        let Some(Work::Nodes { node, next, .. }) = self.work.last() else {
            return false;
        };
        if *next <= list.item_at {
            return true;
        }
        let siblings = node.children().as_slice();
        for (i, sibling) in siblings.iter().enumerate().skip(*next) {
            match sibling.kind() {
                SyntaxKind::Space | SyntaxKind::Parbreak => {}
                kind if is_comment(kind) => {}
                kind => {
                    let follows = ListKind::of(kind) == Some(list.kind) && !broken(sibling);
                    if follows {
                        list.item_at = i;
                    }
                    return follows;
                }
            }
        }
        false
    }

    /// Whether the list starting before the current position has no blank
    /// lines between its items.
    fn is_tight(&self, kind: ListKind) -> bool {
        let Some(Work::Nodes { node, next, .. }) = self.work.last() else {
            return true;
        };
        let mut blank = false;
        for sibling in node.children().as_slice().iter().skip(*next) {
            match sibling.kind() {
                SyntaxKind::Parbreak => blank = true,
                SyntaxKind::Space => {}
                k if is_comment(k) => {}
                k if ListKind::of(k) == Some(kind) && !broken(sibling) => {
                    if blank {
                        return false;
                    }
                }
                _ => break,
            }
        }
        true
    }

    fn item<S: Sink<'a>>(&mut self, node: SyntaxNode, range: Range<usize>, sink: &mut S) {
        let Some(kind) = ListKind::of(node.kind()) else {
            return;
        };
        let continues = matches!(&self.context().list, Some(list) if list.kind == kind);
        if !continues {
            let span = self.at_block(range.clone(), sink);
            let tight = self.is_tight(kind);
            match kind {
                ListKind::Term => sink.start_definition_list(tight, span),
                _ => sink.start_list(kind == ListKind::Number, tight, span),
            }
            self.context().list = Some(OpenList {
                kind,
                start: range.start,
                item_at: 0,
            });
        }
        let context = self.context();
        context.gap = None;
        context.end = range.end;
        if kind != ListKind::Term {
            let number = node
                .children()
                .find(|c| c.kind() == SyntaxKind::EnumMarker)
                .and_then(|c| c.text().strip_suffix('.')?.parse().ok());
            sink.start_list_item(number, self.span(range.clone()));
            let nodes = Self::nodes((node, range.start), Mode::Shell);
            self.open(range, Context::blocks(), Some(nodes));
            return;
        }
        let count = node.children().len();
        let (colon, colon_at) = children(&node, range.start)
            .enumerate()
            .find(|(_, (c, _))| c.kind() == SyntaxKind::Colon)
            .map_or((count, range.end), |(i, (_, at))| (i, at));
        let desc_at = (colon_at + 1).min(range.end);
        self.work.push(Work::Desc {
            item: node.clone(),
            from: (colon + 1).min(count),
            range: desc_at..range.end,
        });
        let term = range.start..colon_at;
        sink.start_term(self.span(term.clone()));
        let nodes = Work::Nodes {
            node,
            next: 0,
            end: colon,
            offset: range.start,
            mode: Mode::Shell,
        };
        self.open(term, Context::trimmed(), Some(nodes));
    }

    fn raw<S: Sink<'a>>(&mut self, node: &SyntaxNode, range: Range<usize>, sink: &mut S) {
        let Some(raw) = node.cast::<typ::Raw>() else {
            return;
        };
        let fence = node.children().next().map_or(1, SyntaxNode::len);
        // An empty text is written as two single backticks.
        let lang = raw.lang().map(|l| Cow::Owned(l.get().to_string()));
        let mut texts = children(node, range.start).filter(|(c, _)| c.kind() == SyntaxKind::Text);
        let content = match (texts.next(), texts.next()) {
            (None, _) => Cow::Borrowed(""),
            (Some((text, at)), None) => self.slice(at..at + text.len()),
            _ => {
                let mut content = String::with_capacity(range.len());
                for (i, line) in raw.lines().enumerate() {
                    if i > 0 {
                        content.push('\n');
                    }
                    content.push_str(line.get());
                }
                Cow::Owned(content)
            }
        };
        let span = self.place(raw.block(), range, sink);
        if raw.block() {
            sink.code_block(lang, content, fence, span);
        } else {
            sink.code(lang, content, fence, span);
        }
    }

    fn equation<S: Sink<'a>>(&mut self, node: &SyntaxNode, range: Range<usize>, sink: &mut S) {
        let inner = range.start + 1..range.end - 1;
        let span = self.at_inline(range, sink);
        if node.cast::<typ::Equation>().is_some_and(|e| e.block()) {
            let source = &self.input[inner.clone()];
            let from = inner.start + (source.len() - source.trim_start().len());
            let to = from + source.trim().len();
            sink.math_display(self.slice(from..to), span);
        } else {
            sink.math_inline(self.slice(inner), span);
        }
    }

    fn reference<S: Sink<'a>>(&mut self, node: SyntaxNode, range: Range<usize>, sink: &mut S) {
        let mut parts = children(&node, range.start);
        let marker = parts.next().map(|(c, at)| (c.clone(), at));
        let supplement = parts
            .find(|(c, _)| c.kind() == SyntaxKind::ContentBlock)
            .map(|(c, at)| (c.clone(), at));
        drop(parts);
        let (Some((marker, at)), false) =
            (marker, supplement.as_ref().is_some_and(|(c, _)| broken(c)))
        else {
            self.broken(node, range.start, sink);
            return;
        };
        let target = self.slice(at + 1..at + marker.len());
        let span = self.at_inline(range.clone(), sink);
        sink.start_ref(target, supplement.is_some(), span);
        let nodes = supplement.map(|s| Self::nodes(s, Mode::Shell));
        self.open(range, Context::trimmed(), nodes);
    }

    // ── Code ─────────────────────────────────────────────────────────────

    /// `start` is the position of the `#`, or of the expression in code.
    fn expr<S: Sink<'a>>(&mut self, node: SyntaxNode, at: usize, start: usize, sink: &mut S) {
        let range = start..at + node.len();
        // Content written with `#` may only be an atomic expression, while
        // arguments may be any.
        let wrap = at == start && !node.erroneous() && !is_atomic(&node);
        let shape = if wrap {
            Shape::Other
        } else {
            syntax::shape(&self.input, &node, at)
        };
        let depends_on_place = matches!(
            shape,
            Shape::Image(_)
                | Shape::HorizontalRule
                | Shape::Call(_)
                | Shape::Statement
                | Shape::Other
        );
        let standalone = depends_on_place && self.at_block_level() && self.is_alone();
        match shape {
            Shape::Broken => {
                self.loose_text(&"#"[..at - start], start, sink);
                self.broken(node, at, sink);
            }
            Shape::RawText => self.raw(&node, at..range.end, sink),
            Shape::Equation => self.equation(&node, at..range.end, sink),
            Shape::LineBreak => {
                let span = self.at_inline(range, sink);
                sink.line_break(span);
                self.context().absorb = true;
            }
            Shape::Image(image) => {
                let span = self.place(standalone, range, sink);
                sink.image(
                    Cow::Owned(image.url),
                    image.alt.map(Cow::Owned),
                    image.args.map(Cow::Owned),
                    span,
                );
            }
            Shape::HorizontalRule if standalone => {
                let span = self.at_block(range, sink);
                sink.horizontal_rule(span);
            }
            Shape::RawCall {
                content,
                lang,
                block,
            } => {
                let span = self.place(block, range, sink);
                let (lang, content) = (lang.map(Cow::Owned), Cow::Owned(content));
                if block {
                    sink.code_block(lang, content, 0, span);
                } else {
                    sink.code(lang, content, 0, span);
                }
            }
            Shape::Link { url, body } => {
                let form = match body {
                    Some(_) => LinkForm::CallWithBody,
                    None => LinkForm::Call,
                };
                let span = self.at_inline(range.clone(), sink);
                sink.start_link(Cow::Owned(url), form, span);
                self.open(range, Context::inline(), body.map(Self::content));
            }
            Shape::Table(table) => {
                let span = self.at_block(range.clone(), sink);
                sink.start_table(
                    table.columns,
                    table.tracks.map(Cow::Owned),
                    table.args.map(Cow::Owned),
                    span,
                );
                let rows = Work::Rows(table.rows.into_iter());
                self.open(range, Context::default(), Some(rows));
            }
            Shape::Figure(figure) => {
                let span = self.at_block(range.clone(), sink);
                sink.start_figure(figure.content, figure.args.map(Cow::Owned), span);
                let caption = figure.caption.map(Work::Caption);
                self.open(range, Context::blocks(), caption);
                self.work.extend(figure.body.map(Self::content));
            }
            Shape::Call(call) => {
                let args = match call.args {
                    BodyArgs::None => None,
                    BodyArgs::Source(range) => Some(self.slice(range)),
                    BodyArgs::Rest(rest) => rest.map(Cow::Owned),
                };
                let name = self.slice(call.name);
                let known_inline = is_inline_function(&name);
                let block = call.block_quote || (standalone && !known_inline);
                let span = self.place(block, range.clone(), sink);
                let context = if block && name == "quote" {
                    sink.start_quote(args, span);
                    Context::blocks()
                } else if self.at_block_level() {
                    sink.start_call(name, args, span);
                    Context::blocks()
                } else {
                    start_inline_call(name, args, span, sink)
                };
                self.open(range, context, Some(Self::content(call.body)));
            }
            Shape::Statement | Shape::Other | Shape::HorizontalRule => {
                let statement = matches!(shape, Shape::Statement);
                let block = standalone || (statement && self.at_block_level());
                let span = self.place(block, range.clone(), sink);
                let source = if wrap {
                    Cow::Owned(format!("#({})", &self.input[range]))
                } else if at == start {
                    Cow::Owned(format!("#{}", &self.input[range]))
                } else {
                    self.slice(range)
                };
                sink.raw(source, span);
            }
        }
    }

    /// Whether the expression just taken, which begins a paragraph, is all of
    /// that paragraph.
    fn is_alone(&self) -> bool {
        for work in self.work.iter().rev() {
            let Work::Nodes {
                node,
                next,
                end,
                offset,
                mode,
            } = work
            else {
                return true;
            };
            let mut at = *offset;
            let mut hash = false;
            for sibling in node.children().as_slice()[..*end].iter().skip(*next) {
                let start = at;
                at += sibling.len();
                if hash {
                    return syntax::shape(&self.input, sibling, start).is_block();
                }
                match (mode, sibling.kind()) {
                    (Mode::Shell, _) => return true,
                    (_, SyntaxKind::Space) => {}
                    _ if sibling.is_empty() => {}
                    (Mode::Broken, _) => return false,
                    (_, SyntaxKind::Semicolon) => {}
                    (_, SyntaxKind::Parbreak | SyntaxKind::Heading) => return true,
                    (_, SyntaxKind::ListItem | SyntaxKind::EnumItem | SyntaxKind::TermItem) => {
                        return !broken(sibling);
                    }
                    (_, SyntaxKind::Raw) => {
                        return sibling.cast::<typ::Raw>().is_some_and(|r| r.block());
                    }
                    (_, SyntaxKind::Hash) => hash = true,
                    _ => return false,
                }
            }
            if hash {
                return false;
            }
        }
        true
    }
}

/// Number of `*/` that `text`, a block comment, lacks at its end.
fn unclosed_comments(text: &str) -> usize {
    let mut depth = 0;
    let mut bytes = text.bytes().peekable();
    while let Some(b) = bytes.next() {
        match (b, bytes.peek()) {
            (b'/', Some(b'*')) => {
                bytes.next();
                depth += 1;
            }
            (b'*', Some(b'/')) => {
                bytes.next();
                depth -= 1i32;
            }
            _ => {}
        }
    }
    depth.max(0) as usize
}

/// Standard functions that produce inline content, so that a call standing on
/// its own is a paragraph.
fn is_inline_function(name: &str) -> bool {
    matches!(
        name,
        "strong"
            | "emph"
            | "underline"
            | "strike"
            | "overline"
            | "highlight"
            | "sub"
            | "super"
            | "smallcaps"
            | "footnote"
            | "link"
            | "text"
            | "upper"
            | "lower"
            | "box"
    )
}

/// Start a call in inline content, and return the context of its body.
fn start_inline_call<'a, S: Sink<'a>>(
    name: Cow<'a, str>,
    args: Option<Cow<'a, str>>,
    span: Span,
    sink: &mut S,
) -> Context {
    if args.is_none() {
        match &*name {
            "strong" => sink.start_strong(true, span),
            "emph" => sink.start_emph(true, span),
            "underline" => sink.start_underline(span),
            "strike" => sink.start_strike(span),
            "sub" => sink.start_subscript(span),
            "super" => sink.start_superscript(span),
            "smallcaps" => sink.start_small_caps(span),
            "footnote" => {
                sink.start_footnote(span);
                return Context::trimmed();
            }
            _ => sink.start_call(name, args, span),
        }
    } else {
        sink.start_call(name, args, span);
    }
    Context::inline()
}

/// Whether the expression means the same directly after a `#`: that takes
/// only an atom with calls and field accesses attached without whitespace.
fn is_atomic(node: &SyntaxNode) -> bool {
    let mut node = node;
    loop {
        match node.kind() {
            SyntaxKind::Ident
            | SyntaxKind::None
            | SyntaxKind::Auto
            | SyntaxKind::Bool
            | SyntaxKind::Int
            | SyntaxKind::Float
            | SyntaxKind::Numeric
            | SyntaxKind::Str
            | SyntaxKind::Raw
            | SyntaxKind::Equation
            | SyntaxKind::CodeBlock
            | SyntaxKind::ContentBlock
            | SyntaxKind::Parenthesized
            | SyntaxKind::Array
            | SyntaxKind::Dict => return true,
            SyntaxKind::FuncCall | SyntaxKind::FieldAccess => {
                if node.children().any(|c| c.kind().is_trivia()) {
                    return false;
                }
                match node.children().next() {
                    Some(target) => node = target,
                    None => return false,
                }
            }
            _ => return false,
        }
    }
}
