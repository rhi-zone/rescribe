//! Access to `typst-syntax`: running its parser, and recognizing the calls
//! that [`crate::ast`] models.
//!
//! Positions are byte offsets, computed from node lengths: the tree covers
//! its input exactly, and `typst_syntax::parse` assigns no spans.

use std::collections::BTreeMap;
use std::ops::Range;

use typst_syntax::ast::{self as typ, Expr};
use typst_syntax::{SyntaxKind, SyntaxNode};

use crate::ast::RowKind;
#[cfg(any(feature = "reader-ast", feature = "reader-batch"))]
use crate::ast::{Diagnostic, Severity, Span};
use crate::depth;

/// Widest cell spanning rows whose columns are tracked one by one.
const MAX_BLOCK_SPAN: usize = 1024;
/// Run `typst_syntax::parse` on as much of `input` as is safe.
pub(crate) fn parse(input: &str) -> Tree {
    let parsed = depth::safe_len(input);
    Tree {
        root: typst_syntax::parse(&input[..parsed]),
        parsed,
        #[cfg(any(feature = "reader-ast", feature = "reader-batch"))]
        len: input.len(),
    }
}

pub(crate) struct Tree {
    root: SyntaxNode,
    parsed: usize,
    #[cfg(any(feature = "reader-ast", feature = "reader-batch"))]
    len: usize,
}

impl Tree {
    pub(crate) fn root(&self) -> &SyntaxNode {
        &self.root
    }

    /// How much of the input the tree covers. What follows is nested too
    /// deeply.
    pub(crate) fn parsed(&self) -> usize {
        self.parsed
    }

    #[cfg(any(feature = "reader-ast", feature = "reader-batch"))]
    pub(crate) fn diagnostics(&self) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        let mut stack = vec![(&self.root, 0)];
        while let Some((node, start)) = stack.pop() {
            if node.kind() == SyntaxKind::Error {
                for error in node.errors() {
                    let mut message = error.message.to_string();
                    for hint in &error.hints {
                        message.push_str("; hint: ");
                        message.push_str(hint);
                    }
                    out.push(
                        Diagnostic::new(Severity::Warning, message)
                            .with_span(Span::new(start, start + node.len())),
                    );
                }
                continue;
            }
            let first = stack.len();
            stack.extend(children(node, start).filter(|(n, _)| n.erroneous()));
            stack[first..].reverse();
        }
        if self.parsed < self.len {
            let message = format!(
                "nested more than {} levels deep; the input from here on is read as text",
                depth::MAX_NESTING
            );
            out.push(
                Diagnostic::new(Severity::Error, message)
                    .with_span(Span::new(self.parsed, self.len)),
            );
        }
        out
    }
}

/// The children of a node that starts at `start`, with their offsets.
pub(crate) fn children(
    node: &SyntaxNode,
    start: usize,
) -> impl Iterator<Item = (&SyntaxNode, usize)> {
    node.children().scan(start, |pos, child| {
        let at = *pos;
        *pos += child.len();
        Some((child, at))
    })
}

pub(crate) fn is_comment(kind: SyntaxKind) -> bool {
    matches!(kind, SyntaxKind::LineComment | SyntaxKind::BlockComment)
}

/// Whether one of the node's own tokens is an error, such as a missing or
/// unclosed delimiter.
pub(crate) fn broken(node: &SyntaxNode) -> bool {
    node.children().any(|c| c.kind() == SyntaxKind::Error)
}

/// A node and its offset.
pub(crate) type At = (SyntaxNode, usize);

fn range(node: &SyntaxNode, start: usize) -> Range<usize> {
    start..start + node.len()
}

/// What an expression after `#` is modeled as.
pub(crate) enum Shape {
    /// Contains syntax errors that no modeled construct can hold.
    Broken,
    /// Raw text in backticks.
    RawText,
    Equation,
    Image(ImageCall),
    Link {
        url: String,
        body: Option<At>,
    },
    LineBreak,
    HorizontalRule,
    RawCall {
        content: String,
        lang: Option<String>,
        block: bool,
    },
    Table(TableCall),
    Figure(FigureCall),
    Call(BodyCall),
    /// `let`, `set`, `show` and `import`, which produce no content.
    Statement,
    Other,
}

impl Shape {
    /// Whether the construct ends a paragraph it occurs in.
    pub(crate) fn is_block(&self) -> bool {
        match self {
            Shape::Table(_) | Shape::Figure(_) => true,
            Shape::RawCall { block, .. } => *block,
            Shape::Call(call) => call.block_quote,
            _ => false,
        }
    }
}

pub(crate) struct ImageCall {
    pub url: String,
    pub alt: Option<String>,
    pub args: Option<String>,
}

pub(crate) struct BodyCall {
    pub name: Range<usize>,
    pub args: BodyArgs,
    pub body: At,
    pub block_quote: bool,
}

pub(crate) enum BodyArgs {
    None,
    /// Verbatim source between the parentheses.
    Source(Range<usize>),
    /// What is left after taking the body out of the parentheses.
    Rest(Option<String>),
}

pub(crate) struct FigureCall {
    /// A `ContentBlock` or any other expression.
    pub body: Option<At>,
    pub content: bool,
    pub caption: Option<At>,
    pub args: Option<String>,
}

pub(crate) struct TableCall {
    pub columns: usize,
    pub tracks: Option<String>,
    pub args: Option<String>,
    pub rows: Vec<RowPlan>,
}

pub(crate) struct RowPlan {
    pub kind: RowKind,
    pub cells: Vec<CellPlan>,
}

impl RowPlan {
    pub(crate) fn span(&self) -> Range<usize> {
        let start = self.cells.first().map_or(0, |c| c.span.start);
        let end = self.cells.last().map_or(0, |c| c.span.end);
        start..end
    }
}

pub(crate) struct CellPlan {
    pub colspan: usize,
    pub rowspan: usize,
    pub args: Option<String>,
    /// A `ContentBlock` or any other expression.
    pub content: At,
    pub span: Range<usize>,
}

struct Named<'t> {
    name: &'t str,
    value: (&'t SyntaxNode, usize),
    range: Range<usize>,
}

struct Args<'t> {
    /// Source range between the parentheses, if there are any.
    parens: Option<Range<usize>>,
    positional: Vec<(&'t SyntaxNode, usize)>,
    named: Vec<Named<'t>>,
    trailing: Vec<(&'t SyntaxNode, usize)>,
    /// Whether every argument is in one of the lists above, with no comment
    /// or `..spread` among them.
    complete: bool,
}

fn read_args(args: &SyntaxNode, start: usize) -> Args<'_> {
    let mut out = Args {
        parens: None,
        positional: Vec::new(),
        named: Vec::new(),
        trailing: Vec::new(),
        complete: true,
    };
    let mut open = None;
    for (node, at) in children(args, start) {
        match node.kind() {
            SyntaxKind::LeftParen => open = Some(at + node.len()),
            SyntaxKind::RightParen => out.parens = open.take().map(|from| from..at),
            SyntaxKind::Comma | SyntaxKind::Space => {}
            SyntaxKind::Named => {
                let mut name = "";
                let mut value = None;
                for (part, part_at) in children(node, at) {
                    match part.kind() {
                        SyntaxKind::Ident if name.is_empty() => name = part.text(),
                        SyntaxKind::Colon | SyntaxKind::Space => {}
                        kind if is_comment(kind) => out.complete = false,
                        _ => value = Some((part, part_at)),
                    }
                }
                match value {
                    Some(value) if !name.is_empty() => out.named.push(Named {
                        name,
                        value,
                        range: range(node, at),
                    }),
                    _ => out.complete = false,
                }
            }
            SyntaxKind::Spread | SyntaxKind::Error => out.complete = false,
            kind if is_comment(kind) => out.complete = false,
            _ if open.is_some() => out.positional.push((node, at)),
            _ => out.trailing.push((node, at)),
        }
    }
    out
}

fn own((node, at): (&SyntaxNode, usize)) -> At {
    (node.clone(), at)
}

fn is_content(node: &SyntaxNode) -> bool {
    node.kind() == SyntaxKind::ContentBlock
}

/// Whether the node can be shown as content: errors may only occur in the
/// markup inside.
fn usable(node: &SyntaxNode) -> bool {
    if is_content(node) {
        !broken(node)
    } else {
        !node.erroneous()
    }
}

fn str_value(node: &SyntaxNode) -> Option<String> {
    match node.cast::<Expr>()? {
        Expr::Str(s) => Some(s.get().to_string()),
        _ => None,
    }
}

fn int_value(node: &SyntaxNode) -> Option<usize> {
    match node.cast::<Expr>()? {
        Expr::Int(i) => i.get().try_into().ok(),
        _ => None,
    }
}

struct Reader<'s> {
    input: &'s str,
}

impl Reader<'_> {
    fn join<'n>(&self, named: impl IntoIterator<Item = &'n Named<'n>>) -> Option<String> {
        let parts: Vec<&str> = named
            .into_iter()
            .map(|n| &self.input[n.range.clone()])
            .collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    fn image(&self, args: &Args) -> Option<Shape> {
        let ([(url, _)], []) = (&args.positional[..], &args.trailing[..]) else {
            return None;
        };
        let alt = args
            .named
            .iter()
            .position(|n| n.name == "alt" && str_value(n.value.0).is_some());
        let rest = args
            .named
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != alt);
        Some(Shape::Image(ImageCall {
            url: str_value(url)?,
            alt: alt.and_then(|i| str_value(args.named[i].value.0)),
            args: self.join(rest.map(|(_, n)| n)),
        }))
    }

    fn link(&self, args: &Args) -> Option<Shape> {
        if !args.named.is_empty() {
            return None;
        }
        let (url, body) = match (&args.positional[..], &args.trailing[..]) {
            ([url], []) => (url, None),
            ([url], [body]) => (url, Some(*body)),
            ([url, body], []) if is_content(body.0) => (url, Some(*body)),
            _ => return None,
        };
        Some(Shape::Link {
            url: str_value(url.0)?,
            body: body.map(own),
        })
    }

    fn raw(&self, args: &Args) -> Option<Shape> {
        let ([(content, _)], []) = (&args.positional[..], &args.trailing[..]) else {
            return None;
        };
        let (mut lang, mut block) = (None, false);
        for named in &args.named {
            match (named.name, named.value.0.cast::<Expr>()?) {
                ("lang", Expr::Str(s)) => lang = Some(s.get().to_string()),
                ("block", Expr::Bool(b)) => block = b.get(),
                _ => return None,
            }
        }
        Some(Shape::RawCall {
            content: str_value(content)?,
            lang,
            block,
        })
    }

    fn rule(&self, args: &Args) -> Option<Shape> {
        let ([], [], [length]) = (&args.positional[..], &args.trailing[..], &args.named[..]) else {
            return None;
        };
        let value = range(length.value.0, length.value.1);
        (length.name == "length" && &self.input[value] == "100%").then_some(Shape::HorizontalRule)
    }

    fn figure(&self, args: &Args) -> Option<Shape> {
        let body = match (&args.positional[..], &args.trailing[..]) {
            ([], []) => None,
            ([body], []) | ([], [body]) => Some(*body),
            _ => return None,
        };
        let caption = args
            .named
            .iter()
            .position(|n| n.name == "caption" && is_content(n.value.0));
        let rest = args
            .named
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != caption);
        // Only looks into calls that hold no figure themselves, so that nested
        // figures are not visited once per level.
        let direct = body.is_none_or(|(node, at)| {
            let callee = node.children().next().map(|c| c.text().as_str());
            matches!(callee, Some("image" | "table"))
                && matches!(self.shape(node, at), Shape::Image(_) | Shape::Table(_))
        });
        Some(Shape::Figure(FigureCall {
            content: !direct,
            body: body.map(own),
            caption: caption.map(|i| own(args.named[i].value)),
            args: self.join(rest.map(|(_, n)| n)),
        }))
    }

    fn table(&self, args: &Args) -> Option<Shape> {
        let mut columns = 1;
        let mut tracks = None;
        let mut rest = Vec::new();
        for named in &args.named {
            if named.name != "columns" {
                rest.push(named);
                continue;
            }
            match named.value.0.cast::<Expr>()? {
                Expr::Int(_) => columns = int_value(named.value.0)?.max(1),
                Expr::Array(array) => {
                    let mut count = 0;
                    for item in array.items() {
                        match item {
                            typ::ArrayItem::Pos(_) => count += 1,
                            typ::ArrayItem::Spread(_) => return None,
                        }
                    }
                    columns = count.max(1);
                    tracks = Some(self.input[range(named.value.0, named.value.1)].to_owned());
                }
                _ => return None,
            }
        }
        let mut rows = Rows::new(columns);
        for &(node, at) in args.positional.iter().chain(&args.trailing) {
            let group = node
                .cast::<typ::FuncCall>()
                .and_then(|_| self.table_part(node, at));
            match group {
                Some(("table.header", part)) => self.group(&mut rows, RowKind::Header, &part)?,
                Some(("table.footer", part)) => self.group(&mut rows, RowKind::Footer, &part)?,
                Some(("table.cell", _)) | None => rows.push(self.cell(node, at)?),
                Some(_) => return None,
            }
        }
        rows.finish_row();
        Some(Shape::Table(TableCall {
            columns,
            tracks,
            args: self.join(rest),
            rows: rows.rows,
        }))
    }

    /// Name and arguments of a `table.something(..)` call.
    fn table_part<'t>(&self, node: &'t SyntaxNode, at: usize) -> Option<(&str, Args<'t>)> {
        let mut parts = children(node, at);
        let (callee, callee_at) = parts.next()?;
        let name = &self.input[range(callee, callee_at)];
        let (args, args_at) = parts.next()?;
        name.starts_with("table.")
            .then(|| (name, read_args(args, args_at)))
    }

    fn group(&self, rows: &mut Rows, kind: RowKind, args: &Args) -> Option<()> {
        if !args.complete || !args.named.is_empty() {
            return None;
        }
        // The AST can't tell an empty group, nor where one ends and another of
        // the same kind begins.
        let follows = rows.rows.last().is_some_and(|r| r.kind == kind) && rows.current.is_empty();
        if follows || (args.positional.is_empty() && args.trailing.is_empty()) {
            return None;
        }
        rows.start_group(kind);
        for &(node, at) in args.positional.iter().chain(&args.trailing) {
            rows.push(self.cell(node, at)?);
        }
        rows.start_group(RowKind::Body);
        Some(())
    }

    fn cell(&self, node: &SyntaxNode, at: usize) -> Option<CellPlan> {
        let span = range(node, at);
        if node.cast::<typ::FuncCall>().is_some()
            && let Some((name, args)) = self.table_part(node, at)
        {
            if name != "table.cell" || !args.complete {
                return None;
            }
            let content = match (&args.positional[..], &args.trailing[..]) {
                ([body], []) | ([], [body]) => *body,
                _ => return None,
            };
            let (mut colspan, mut rowspan, mut rest) = (1, 1, Vec::new());
            for named in &args.named {
                match named.name {
                    // Explicitly placed cells don't follow the source order.
                    "x" | "y" => return None,
                    "colspan" => colspan = int_value(named.value.0)?.max(1),
                    "rowspan" => rowspan = int_value(named.value.0)?.max(1),
                    _ => rest.push(named),
                }
            }
            if rowspan > 1 && colspan > MAX_BLOCK_SPAN {
                return None;
            }
            return Some(CellPlan {
                colspan,
                rowspan,
                args: self.join(rest),
                content: own(content),
                span,
            });
        }
        usable(node).then(|| CellPlan {
            colspan: 1,
            rowspan: 1,
            args: None,
            content: (node.clone(), at),
            span,
        })
    }

    fn body_call(&self, name: Range<usize>, args: &Args) -> Option<Shape> {
        let block_quote = &self.input[name.clone()] == "quote"
            && args
                .named
                .iter()
                .any(|n| n.name == "block" && n.value.0.text() == "true");
        let (args, body) = match (&args.positional[..], &args.trailing[..]) {
            (_, [body]) => {
                let source = match &args.parens {
                    Some(range) => BodyArgs::Source(range.clone()),
                    None => BodyArgs::None,
                };
                (source, *body)
            }
            ([body], []) if is_content(body.0) && args.complete => {
                (BodyArgs::Rest(self.join(&args.named)), *body)
            }
            _ => return None,
        };
        Some(Shape::Call(BodyCall {
            name,
            args,
            body: own(body),
            block_quote,
        }))
    }

    fn call(&self, node: &SyntaxNode, start: usize) -> Option<Shape> {
        let mut parts = children(node, start);
        let (callee, callee_at) = parts.next()?;
        let (args_node, args_at) = parts.next()?;
        if callee.erroneous() || broken(args_node) {
            return None;
        }
        let args = read_args(args_node, args_at);
        let nodes = args.positional.iter().chain(&args.trailing);
        if !nodes
            .clone()
            .all(|(n, _)| usable(n) || self.is_table_part(n))
        {
            return None;
        }
        if !args.named.iter().all(|n| usable(n.value.0)) {
            return None;
        }
        let name = range(callee, callee_at);
        let shape = if args.complete {
            match &self.input[name.clone()] {
                "image" => self.image(&args),
                "link" => self.link(&args),
                "linebreak" => (args.positional.is_empty()
                    && args.named.is_empty()
                    && args.trailing.is_empty())
                .then_some(Shape::LineBreak),
                "line" => self.rule(&args),
                "raw" => self.raw(&args),
                "table" => self.table(&args),
                "figure" => self.figure(&args),
                _ => None,
            }
        } else {
            None
        };
        // What stays verbatim source must be free of errors.
        let verbatim_ok = args_node.children().all(|n| match n.kind() {
            SyntaxKind::ContentBlock => usable(n),
            _ => !n.erroneous(),
        });
        shape.or_else(|| {
            let call = self.body_call(name, &args)?;
            let in_parens = args.positional.iter().any(|(n, _)| n.erroneous());
            (verbatim_ok && (!in_parens || args.trailing.is_empty())).then_some(call)
        })
    }

    fn is_table_part(&self, node: &SyntaxNode) -> bool {
        node.kind() == SyntaxKind::FuncCall
            && node
                .children()
                .next()
                .is_some_and(|c| c.kind() == SyntaxKind::FieldAccess && !c.erroneous())
            && node
                .children()
                .nth(1)
                .is_some_and(|args| !broken(args) && args.children().all(usable_arg))
    }

    fn shape(&self, node: &SyntaxNode, start: usize) -> Shape {
        let modeled = match node.kind() {
            SyntaxKind::Raw => Some(Shape::RawText),
            SyntaxKind::Equation if !node.erroneous() => Some(Shape::Equation),
            SyntaxKind::ContentBlock if !broken(node) => Some(Shape::Call(BodyCall {
                name: start..start,
                args: BodyArgs::None,
                body: (node.clone(), start),
                block_quote: false,
            })),
            SyntaxKind::FuncCall => self.call(node, start),
            _ => None,
        };
        modeled.unwrap_or(if node.erroneous() {
            Shape::Broken
        } else if matches!(
            node.kind(),
            SyntaxKind::LetBinding
                | SyntaxKind::SetRule
                | SyntaxKind::ShowRule
                | SyntaxKind::ModuleImport
        ) {
            Shape::Statement
        } else {
            Shape::Other
        })
    }
}

fn usable_arg(node: &SyntaxNode) -> bool {
    node.kind() == SyntaxKind::Space || usable(node)
}

/// Recognize the expression `node`, which starts at `start` in `input`.
pub(crate) fn shape(input: &str, node: &SyntaxNode, start: usize) -> Shape {
    Reader { input }.shape(node, start)
}

/// Distributes cells over rows the way Typst's automatic placement does.
struct Rows {
    columns: usize,
    kind: RowKind,
    rows: Vec<RowPlan>,
    current: Vec<CellPlan>,
    column: usize,
    /// Columns taken by a cell from an earlier row, with the number of rows,
    /// including the current one, for which that holds.
    taken: BTreeMap<usize, usize>,
    /// Cells of the current row with a `rowspan`.
    spans: Vec<(Range<usize>, usize)>,
}

impl Rows {
    fn new(columns: usize) -> Self {
        Rows {
            columns,
            kind: RowKind::Body,
            rows: Vec::new(),
            current: Vec::new(),
            column: 0,
            taken: BTreeMap::new(),
            spans: Vec::new(),
        }
    }

    fn start_group(&mut self, kind: RowKind) {
        self.finish_row();
        self.taken.clear();
        self.kind = kind;
    }

    fn finish_row(&mut self) {
        if self.current.is_empty() {
            return;
        }
        self.rows.push(RowPlan {
            kind: self.kind,
            cells: std::mem::take(&mut self.current),
        });
        self.column = 0;
        self.taken.retain(|_, rows| {
            *rows -= 1;
            *rows > 0
        });
        for (columns, rows) in self.spans.drain(..) {
            for column in columns {
                self.taken.insert(column, rows - 1);
            }
        }
        // Rows without room for any cell hold none in the source either.
        if self.taken.len() >= self.columns {
            let full = self.taken.values().copied().min().unwrap_or(0);
            self.taken.retain(|_, rows| {
                *rows -= full;
                *rows > 0
            });
        }
    }

    fn push(&mut self, cell: CellPlan) {
        while self.taken.contains_key(&self.column) {
            self.column += 1;
        }
        if self.column >= self.columns {
            self.finish_row();
            while self.taken.contains_key(&self.column) {
                self.column += 1;
            }
        }
        let end = self
            .column
            .saturating_add(cell.colspan)
            .min(self.columns.max(self.column + 1));
        if cell.rowspan > 1 {
            self.spans.push((self.column..end, cell.rowspan));
        }
        self.column = end;
        self.current.push(cell);
        while self.taken.contains_key(&self.column) {
            self.column += 1;
        }
        if self.column >= self.columns {
            self.finish_row();
        }
    }
}
