//! The syntax tree. It keeps every byte of the source: `emit(parse(x)) == x`
//! for valid UTF-8 `x`.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LatexDoc {
    pub nodes: Vec<Node>,
}

pub type Ast = LatexDoc;

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    /// Ordinary characters, including single line ends, and `^` and `_`,
    /// which are errors outside math. Other characters that are special to
    /// TeX appear here only where they have lost their function: parameters
    /// (`#1`), an unmatched `}`, unterminated math or `\verb`, and braces
    /// beyond TeX's nesting limit.
    Text { value: String, span: Span },
    /// Comment text without `%` and the line end. The line end is in the
    /// `IgnoredSpace` that follows, unless the input ends here.
    Comment { value: String, span: Span },
    /// Whitespace TeX discards: after a control word, after a comment, or at
    /// the start of a line.
    IgnoredSpace { value: String, span: Span },
    /// Whitespace with a blank line in it, equivalent to `\par`.
    ParBreak { value: String, span: Span },
    /// `{...}` that isn't an argument of a [`Node::Command`] or
    /// [`Node::Environment`].
    Group {
        body: Vec<Node>,
        /// Whether the source has the closing brace.
        closed: bool,
        span: Span,
    },
    /// A control sequence for which no arguments were read, normally because
    /// nothing in scope defines it. Groups after it are siblings.
    ControlSymbol { name: String, span: Span },
    /// A control sequence defined in scope, or a definition, with its
    /// arguments in source order.
    Command {
        name: String,
        args: Vec<Arg>,
        span: Span,
    },
    /// `\begin{name}...\end{name}`.
    Environment {
        name: String,
        /// Whether a definition is in scope. If not, `args` is empty and any
        /// arguments are at the start of `body`.
        defined: bool,
        /// Ignored whitespace between `\begin` and `{`.
        begin_space: String,
        args: Vec<Arg>,
        body: Vec<Node>,
        /// Ignored whitespace between `\end` and `{`; `None` if the source
        /// has no `\end` for this environment.
        end_space: Option<String>,
        span: Span,
    },
    /// The untokenized body of a `verbatim` or `verbatim*` environment.
    Verbatim { value: String, span: Span },
    /// `$...$`. The source has no unbraced `$`, blank line, or unbalanced
    /// `}` in it.
    MathInline { source: String, span: Span },
    /// `$$...$$`.
    MathDisplay { source: String, span: Span },
    /// `&`.
    AlignTab { span: Span },
    /// `~`, an active character. LaTeX defines it as a space at which a line
    /// can't break.
    Tie { span: Span },
    /// `\verb` or `\verb*`.
    Verb {
        /// Ignored whitespace after `\verb`.
        space: String,
        star: bool,
        delim: char,
        content: String,
        span: Span,
    },
}

/// One argument of a command or environment.
#[derive(Debug, Clone, PartialEq)]
pub struct Arg {
    /// Comments and ignored whitespace before the argument.
    pub before: Vec<Node>,
    pub kind: ArgKind,
    pub nodes: Vec<Node>,
    /// Whether the source has the closing delimiter. Always true for kinds
    /// without one.
    pub closed: bool,
    /// Includes the delimiters but not `before`.
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArgKind {
    /// `{...}`
    Brace,
    /// `[...]`
    Bracket,
    /// A single token without braces, as in `\norm x`. In a
    /// definition, the name being defined; one with `@` in it, as in
    /// `\def\a@b{}`, is a control sequence and text.
    Token,
    /// The parameter text of `\def`, such as `#1#2`.
    Parameters,
    /// `*`
    Star,
}

#[cfg(feature = "writer-streaming")]
impl ArgKind {
    pub(crate) fn delimiters(self) -> (&'static str, &'static str) {
        match self {
            ArgKind::Brace => ("{", "}"),
            ArgKind::Bracket => ("[", "]"),
            ArgKind::Token | ArgKind::Parameters => ("", ""),
            ArgKind::Star => ("*", ""),
        }
    }
}

impl Arg {
    pub fn new(kind: ArgKind, nodes: Vec<Node>) -> Self {
        Arg {
            before: Vec::new(),
            kind,
            nodes,
            closed: true,
            span: Span::NONE,
        }
    }
}

impl Node {
    pub fn span(&self) -> Span {
        match self {
            Node::Text { span, .. }
            | Node::Comment { span, .. }
            | Node::IgnoredSpace { span, .. }
            | Node::ParBreak { span, .. }
            | Node::Group { span, .. }
            | Node::ControlSymbol { span, .. }
            | Node::Command { span, .. }
            | Node::Environment { span, .. }
            | Node::Verbatim { span, .. }
            | Node::MathInline { span, .. }
            | Node::MathDisplay { span, .. }
            | Node::AlignTab { span }
            | Node::Tie { span }
            | Node::Verb { span, .. } => *span,
        }
    }

    fn span_mut(&mut self) -> &mut Span {
        match self {
            Node::Text { span, .. }
            | Node::Comment { span, .. }
            | Node::IgnoredSpace { span, .. }
            | Node::ParBreak { span, .. }
            | Node::Group { span, .. }
            | Node::ControlSymbol { span, .. }
            | Node::Command { span, .. }
            | Node::Environment { span, .. }
            | Node::Verbatim { span, .. }
            | Node::MathInline { span, .. }
            | Node::MathDisplay { span, .. }
            | Node::AlignTab { span }
            | Node::Tie { span }
            | Node::Verb { span, .. } => span,
        }
    }
}

fn map_spans(nodes: &mut [Node], f: &mut impl FnMut(Span) -> Span) {
    for node in nodes {
        let span = node.span_mut();
        *span = f(*span);
        match node {
            Node::Group { body, .. } => map_spans(body, f),
            Node::Command { args, .. } => map_arg_spans(args, f),
            Node::Environment { args, body, .. } => {
                map_arg_spans(args, f);
                map_spans(body, f);
            }
            _ => {}
        }
    }
}

fn map_arg_spans(args: &mut [Arg], f: &mut impl FnMut(Span) -> Span) {
    for arg in args {
        arg.span = f(arg.span);
        map_spans(&mut arg.before, f);
        map_spans(&mut arg.nodes, f);
    }
}

impl LatexDoc {
    pub fn strip_spans(&mut self) -> &mut Self {
        self.map_spans(|_| Span::NONE)
    }

    pub(crate) fn map_spans(&mut self, mut f: impl FnMut(Span) -> Span) -> &mut Self {
        map_spans(&mut self.nodes, &mut f);
        self
    }

    /// Brings a document built by hand into the shape `parse()` gives its
    /// emitted source: adjacent `Text` nodes are one node, and a control word
    /// is separated from a letter after it by an `IgnoredSpace`.
    pub fn normalize(&mut self) -> &mut Self {
        normalize(&mut self.nodes);
        self
    }
}

fn normalize(nodes: &mut Vec<Node>) {
    let mut out: Vec<Node> = Vec::with_capacity(nodes.len());
    for mut node in nodes.drain(..) {
        match &mut node {
            Node::Group { body, .. } => normalize(body),
            Node::Command { args, .. } => normalize_args(args),
            Node::Environment { args, body, .. } => {
                normalize_args(args);
                normalize(body);
            }
            Node::Text { value, .. } => {
                if let Some(Node::Text { value: last, .. }) = out.last_mut() {
                    last.push_str(value);
                    continue;
                }
                if value.starts_with(|c: char| c.is_ascii_alphabetic())
                    && out.last().is_some_and(ends_with_control_word)
                {
                    out.push(Node::IgnoredSpace {
                        value: " ".to_string(),
                        span: Span::NONE,
                    });
                }
            }
            _ => {}
        }
        out.push(node);
    }
    *nodes = out;
}

fn normalize_args(args: &mut [Arg]) {
    for arg in args {
        normalize(&mut arg.nodes);
    }
}

fn ends_with_control_word(node: &Node) -> bool {
    match node {
        Node::ControlSymbol { name, .. } => is_control_word(name),
        Node::Command { name, args, .. } => args.is_empty() && is_control_word(name),
        _ => false,
    }
}

/// Whether TeX reads `\name` up to the first non-letter, so that a letter
/// can't follow directly.
pub(crate) fn is_control_word(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphabetic())
}
